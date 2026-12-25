use serde::Deserialize;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER,
};

#[derive(Debug, Clone)]
pub enum UpdateStatus {
    Checking,
    UpToDate,
    Downloading { version: String, progress: f32 },
    ReadyToRestart { version: String },
    UpdateAvailable { version: String, url: String },
    NotConfigured,
    Offline,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn parse_version(v: &str) -> Vec<u32> {
    v.trim_start_matches(['v', 'V'])
        .split('.')
        .map(|part| {
            part.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u32>()
                .unwrap_or(0)
        })
        .collect()
}

fn is_newer(remote: &str, local: &str) -> bool {
    let r = parse_version(remote);
    let l = parse_version(local);
    let max_len = r.len().max(l.len());
    for i in 0..max_len {
        let rv = *r.get(i).unwrap_or(&0);
        let lv = *l.get(i).unwrap_or(&0);
        if rv > lv {
            return true;
        }
        if rv < lv {
            return false;
        }
    }
    false
}

/// Removes leftover `.old` / `.new` files from a previous self-update.
pub fn cleanup_old_binary() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let old_path = exe.with_extension("exe.old");
    let new_path = exe.with_extension("exe.new");
    let _ = fs::remove_file(old_path);
    let _ = fs::remove_file(new_path);
}

/// Relaunches the freshly installed executable after a self-update.
pub fn relaunch_self() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).spawn();
    }
}

pub fn spawn_update_check(
    repo: &'static str,
    current_version: &'static str,
) -> mpsc::Receiver<UpdateStatus> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        if repo.trim().is_empty() || !repo.contains('/') {
            let _ = tx.send(UpdateStatus::NotConfigured);
            return;
        }
        check_and_self_update(repo, current_version, &tx);
    });
    rx
}

fn check_and_self_update(repo: &str, current_version: &str, tx: &mpsc::Sender<UpdateStatus>) {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let Ok(bytes) = fetch_https_bytes(&url, Some("application/vnd.github+json"), 512 * 1024) else {
        let _ = tx.send(UpdateStatus::Offline);
        return;
    };
    let Ok(body) = String::from_utf8(bytes) else {
        let _ = tx.send(UpdateStatus::Offline);
        return;
    };
    let Ok(release) = serde_json::from_str::<GithubRelease>(&body) else {
        let _ = tx.send(UpdateStatus::UpToDate);
        return;
    };

    if !is_newer(&release.tag_name, current_version) {
        let _ = tx.send(UpdateStatus::UpToDate);
        return;
    }

    // Prefer exact novak-studio.exe asset, otherwise any .exe asset
    let exe_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("novak-studio.exe"))
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        });

    let Some(asset) = exe_asset else {
        let _ = tx.send(UpdateStatus::UpdateAvailable {
            version: release.tag_name,
            url: release.html_url,
        });
        return;
    };

    match download_and_replace_exe(&asset.browser_download_url, &release.tag_name, tx) {
        Ok(()) => {
            let _ = tx.send(UpdateStatus::ReadyToRestart {
                version: release.tag_name,
            });
        }
        Err(_) => {
            // Fall back to clickable release URL if download/replace failed (e.g. read-only folder)
            let _ = tx.send(UpdateStatus::UpdateAvailable {
                version: release.tag_name,
                url: release.html_url,
            });
        }
    }
}

fn download_and_replace_exe(
    url: &str,
    version: &str,
    tx: &mpsc::Sender<UpdateStatus>,
) -> Result<(), String> {
    let exe_path: PathBuf = std::env::current_exe().map_err(|e| e.to_string())?;
    let new_path = exe_path.with_extension("exe.new");
    let old_path = exe_path.with_extension("exe.old");

    let _ = tx.send(UpdateStatus::Downloading {
        version: version.to_string(),
        progress: 0.02,
    });

    let dl_res = download_https_to_file(url, &new_path, 32 * 1024 * 1024, |progress| {
        let _ = tx.send(UpdateStatus::Downloading {
            version: version.to_string(),
            progress,
        });
    });

    if let Err(e) = dl_res {
        let _ = fs::remove_file(&new_path);
        return Err(e);
    }

    // Verify downloaded file is a valid Windows PE executable ("MZ" header, non-trivial size)
    let header = fs::read(&new_path).map_err(|e| e.to_string())?;
    if header.len() < 64 * 1024 || header.get(0..2) != Some(b"MZ") {
        let _ = fs::remove_file(&new_path);
        return Err("Скачанный файл не является корректным EXE".to_string());
    }

    // Windows allows renaming a running executable, then putting the new binary in its place
    let _ = fs::remove_file(&old_path);
    fs::rename(&exe_path, &old_path).map_err(|e| {
        let _ = fs::remove_file(&new_path);
        e.to_string()
    })?;

    if let Err(e) = fs::rename(&new_path, &exe_path) {
        // Roll back immediately so the app stays usable
        let _ = fs::rename(&old_path, &exe_path);
        let _ = fs::remove_file(&new_path);
        return Err(e.to_string());
    }

    Ok(())
}

/// Parses an HTTPS/HTTP URL into (host, port, path_and_query).
fn parse_https_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| "Неподдерживаемый URL".to_string())?;
    let default_port = if url.starts_with("http://") { 80 } else { 443 };

    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };

    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().unwrap_or(default_port)),
        None => (authority, default_port),
    };

    if host.is_empty() {
        return Err("Пустой хост".to_string());
    }
    Ok((host.to_string(), port, path.to_string()))
}

fn download_https_to_file<F: Fn(f32)>(
    url: &str,
    dest_path: &PathBuf,
    max_bytes: usize,
    on_progress: F,
) -> Result<(), String> {
    let (host, port, path) = parse_https_url(url)?;
    let is_https = url.starts_with("https://");

    unsafe {
        let user_agent = to_wide("NovakStudio-Updater/1.0 (+https://github.com/elycde/Novak)");
        let h_session = WinHttpOpen(
            PCWSTR(user_agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("Не удалось открыть WinHTTP".to_string());
        }

        let _ = WinHttpSetTimeouts(h_session, 5000, 5000, 10000, 20000);
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        let _ = WinHttpSetOption(
            Some(h_session),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy.to_ne_bytes()),
        );

        let host_w = to_wide(&host);
        let h_connect = WinHttpConnect(h_session, PCWSTR(host_w.as_ptr()), port, 0);
        if h_connect.is_null() {
            let _ = WinHttpCloseHandle(h_session);
            return Err("Нет подключения к серверу".to_string());
        }

        let verb = to_wide("GET");
        let path_w = to_wide(&path);
        let flags = if is_https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let h_request = WinHttpOpenRequest(
            h_connect,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if h_request.is_null() {
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("Ошибка запроса".to_string());
        }

        let sent = WinHttpSendRequest(h_request, None, None, 0, 0, 0);
        if sent.is_err() || WinHttpReceiveResponse(h_request, std::ptr::null_mut()).is_err() {
            let _ = WinHttpCloseHandle(h_request);
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("Сервер недоступен".to_string());
        }

        let mut content_len: u32 = 0;
        let mut len_size = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            h_request,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut content_len as *mut _ as *mut _),
            &mut len_size,
            std::ptr::null_mut(),
        );

        let mut file = match File::create(dest_path) {
            Ok(f) => f,
            Err(e) => {
                let _ = WinHttpCloseHandle(h_request);
                let _ = WinHttpCloseHandle(h_connect);
                let _ = WinHttpCloseHandle(h_session);
                return Err(e.to_string());
            }
        };

        let mut total_read: usize = 0;
        let mut last_pct: i32 = -1;
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(h_request, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            if WinHttpReadData(h_request, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err()
                || read == 0
            {
                break;
            }
            total_read += read as usize;
            if total_read > max_bytes {
                let _ = WinHttpCloseHandle(h_request);
                let _ = WinHttpCloseHandle(h_connect);
                let _ = WinHttpCloseHandle(h_session);
                return Err("Файл слишком большой".to_string());
            }
            if let Err(e) = file.write_all(&chunk[..read as usize]) {
                let _ = WinHttpCloseHandle(h_request);
                let _ = WinHttpCloseHandle(h_connect);
                let _ = WinHttpCloseHandle(h_session);
                return Err(e.to_string());
            }
            if content_len > 0 {
                let frac = (total_read as f32 / content_len as f32).clamp(0.0, 1.0);
                let pct = (frac * 100.0) as i32;
                if pct != last_pct {
                    last_pct = pct;
                    on_progress(frac);
                }
            }
        }
        let _ = file.flush();

        let _ = WinHttpCloseHandle(h_request);
        let _ = WinHttpCloseHandle(h_connect);
        let _ = WinHttpCloseHandle(h_session);
    }

    Ok(())
}

pub fn fetch_https_bytes(
    url: &str,
    accept: Option<&str>,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let (host, port, path) = parse_https_url(url)?;
    let is_https = url.starts_with("https://");

    unsafe {
        let user_agent = to_wide("NovakStudio/1.0 (+https://novak-elena.ru/)");
        let h_session = WinHttpOpen(
            PCWSTR(user_agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("Не удалось открыть WinHTTP".to_string());
        }

        let _ = WinHttpSetTimeouts(h_session, 3000, 3000, 3000, 4500);
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        let _ = WinHttpSetOption(
            Some(h_session),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy.to_ne_bytes()),
        );

        let host_w = to_wide(&host);
        let h_connect = WinHttpConnect(h_session, PCWSTR(host_w.as_ptr()), port, 0);
        if h_connect.is_null() {
            let _ = WinHttpCloseHandle(h_session);
            return Err("Нет подключения к серверу".to_string());
        }

        let verb = to_wide("GET");
        let path_w = to_wide(&path);
        let accept_w = accept.map(to_wide);
        let accept_arr = if let Some(ref aw) = accept_w {
            vec![PCWSTR(aw.as_ptr()), PCWSTR::null()]
        } else {
            Vec::new()
        };
        let accept_ptr = if accept_arr.is_empty() {
            std::ptr::null()
        } else {
            accept_arr.as_ptr()
        };

        let flags = if is_https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let h_request = WinHttpOpenRequest(
            h_connect,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            accept_ptr,
            flags,
        );
        if h_request.is_null() {
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("Ошибка запроса".to_string());
        }

        let sent = WinHttpSendRequest(h_request, None, None, 0, 0, 0);
        if sent.is_err() || WinHttpReceiveResponse(h_request, std::ptr::null_mut()).is_err() {
            let _ = WinHttpCloseHandle(h_request);
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("Сервер недоступен".to_string());
        }

        let mut buf: Vec<u8> = Vec::new();
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(h_request, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read: u32 = 0;
            if WinHttpReadData(h_request, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err()
                || read == 0
            {
                break;
            }
            chunk.truncate(read as usize);
            buf.extend_from_slice(&chunk);
            if buf.len() > max_bytes {
                break;
            }
        }

        let _ = WinHttpCloseHandle(h_request);
        let _ = WinHttpCloseHandle(h_connect);
        let _ = WinHttpCloseHandle(h_session);

        Ok(buf)
    }
}
