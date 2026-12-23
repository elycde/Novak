use serde::Deserialize;
use std::sync::mpsc;
use std::thread;
use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
};

#[derive(Debug, Clone)]
pub enum UpdateStatus {
    Checking,
    UpToDate,
    UpdateAvailable { version: String, url: String },
    NotConfigured,
    Offline(String),
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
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
        let status = check_github_release(repo, current_version);
        let _ = tx.send(status);
    });
    rx
}

fn check_github_release(repo: &str, current_version: &str) -> UpdateStatus {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    match fetch_https_bytes(&url, Some("application/vnd.github+json"), 512 * 1024) {
        Ok(bytes) => {
            let Ok(body) = String::from_utf8(bytes) else {
                return UpdateStatus::Offline("Некорректный ответ".to_string());
            };
            match serde_json::from_str::<GithubRelease>(&body) {
                Ok(release) => {
                    if is_newer(&release.tag_name, current_version) {
                        UpdateStatus::UpdateAvailable {
                            version: release.tag_name,
                            url: release.html_url,
                        }
                    } else {
                        UpdateStatus::UpToDate
                    }
                }
                Err(_) => UpdateStatus::UpToDate,
            }
        }
        Err(e) => UpdateStatus::Offline(e),
    }
}

/// Parses an HTTPS URL into (host, port, path_and_query).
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
