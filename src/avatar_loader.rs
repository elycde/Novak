use crate::updater::fetch_https_bytes;
use std::sync::mpsc;
use std::thread;

pub struct AvatarImageData {
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA pixel data ready for Direct2D.
    pub bgra: Vec<u8>,
}

/// Spawns a background thread that fetches `site_url`, parses HTML for the best favicon/icon link,
/// downloads the image from the web, and decodes it into premultiplied BGRA bytes.
pub fn spawn_avatar_fetch(site_url: &'static str) -> mpsc::Receiver<Option<AvatarImageData>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = fetch_and_decode_favicon(site_url);
        let _ = tx.send(result);
    });
    rx
}

fn fetch_and_decode_favicon(site_url: &str) -> Option<AvatarImageData> {
    let html_bytes = fetch_https_bytes(site_url, Some("text/html,*/*"), 1024 * 1024).ok()?;
    let html = String::from_utf8_lossy(&html_bytes);

    let candidates = extract_icon_urls(&html, site_url);
    for icon_url in candidates {
        if let Ok(img_bytes) = fetch_https_bytes(&icon_url, Some("image/*,*/*"), 4 * 1024 * 1024) {
            if let Some(decoded) = decode_to_bgra(&img_bytes) {
                return Some(decoded);
            }
        }
    }
    None
}

/// Extracts icon URLs from `<link ... rel="apple-touch-icon|icon" ... href="...">`,
/// sorted by preference (largest size / apple-touch-icon first, `/favicon.ico` last).
fn extract_icon_urls(html: &str, base_url: &str) -> Vec<String> {
    let mut scored: Vec<(i32, String)> = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut pos = 0;

    while let Some(rel_start) = lower[pos..].find("<link") {
        let start = pos + rel_start;
        let Some(rel_end) = lower[start..].find('>') else {
            break;
        };
        let end = start + rel_end + 1;
        let tag = &html[start..end];
        let tag_lower = &lower[start..end];
        pos = end;

        let Some(rel_val) = extract_attr(tag, tag_lower, "rel") else {
            continue;
        };
        let rel_l = rel_val.to_ascii_lowercase();
        let is_apple = rel_l.contains("apple-touch-icon");
        let is_icon = rel_l.contains("icon");
        if !is_apple && !is_icon {
            continue;
        }

        let Some(href) = extract_attr(tag, tag_lower, "href") else {
            continue;
        };
        let resolved = resolve_url(base_url, href.trim());
        if resolved.is_empty() {
            continue;
        }

        let mut score = if is_apple { 200 } else { 100 };
        if let Some(sizes) = extract_attr(tag, tag_lower, "sizes") {
            if let Some(w_str) = sizes.split(['x', 'X']).next() {
                if let Ok(w) = w_str.trim().parse::<i32>() {
                    score += w;
                }
            }
        }
        if resolved.to_ascii_lowercase().ends_with(".ico") {
            score -= 50;
        }

        if !scored.iter().any(|(_, u)| u == &resolved) {
            scored.push((score, resolved));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0));
    let mut urls: Vec<String> = scored.into_iter().map(|(_, u)| u).collect();

    let fallback = resolve_url(base_url, "/favicon.ico");
    if !fallback.is_empty() && !urls.contains(&fallback) {
        urls.push(fallback);
    }
    urls
}

fn extract_attr<'a>(tag: &'a str, tag_lower: &str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=");
    let mut search = 0;
    while let Some(idx) = tag_lower[search..].find(&needle) {
        let abs = search + idx;
        if abs > 0 {
            let prev = tag_lower.as_bytes()[abs - 1];
            if prev.is_ascii_alphanumeric() || prev == b'-' || prev == b'_' {
                search = abs + needle.len();
                continue;
            }
        }
        let val_start = abs + needle.len();
        let rest = &tag[val_start..];
        let mut chars = rest.chars();
        let quote = chars.next()?;
        if quote == '"' || quote == '\'' {
            let inner = &rest[quote.len_utf8()..];
            let end = inner.find(quote)?;
            return Some(&inner[..end]);
        } else {
            let end = rest
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(rest.len());
            return Some(&rest[..end]);
        }
    }
    None
}

fn resolve_url(base_url: &str, href: &str) -> String {
    if href.starts_with("https://") || href.starts_with("http://") {
        return href.to_string();
    }
    if href.starts_with("//") {
        return format!("https:{href}");
    }
    let origin = if let Some(rest) = base_url.strip_prefix("https://") {
        let host = rest.split('/').next().unwrap_or("");
        format!("https://{host}")
    } else if let Some(rest) = base_url.strip_prefix("http://") {
        let host = rest.split('/').next().unwrap_or("");
        format!("http://{host}")
    } else {
        return String::new();
    };
    if href.starts_with('/') {
        format!("{origin}{href}")
    } else {
        format!("{origin}/{href}")
    }
}

fn decode_to_bgra(bytes: &[u8]) -> Option<AvatarImageData> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let mut bgra = img.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        let r = px[0];
        let g = px[1];
        let b = px[2];
        let a = px[3] as f32 / 255.0;
        px[0] = (b as f32 * a) as u8;
        px[1] = (g as f32 * a) as u8;
        px[2] = (r as f32 * a) as u8;
    }
    Some(AvatarImageData {
        width,
        height,
        bgra,
    })
}
