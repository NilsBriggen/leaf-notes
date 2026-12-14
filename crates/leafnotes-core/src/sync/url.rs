//! Address checks and percent-encoding shared by the WebDAV, Drive and sign-in code.
/// Extract normalized host from the authority part of a URL (after `http://` or `https://`).
/// Rejects embedded credentials (`user@host`) to prevent spoofing like `127.0.0.1@evil.com`.
fn parse_host(rest: &str) -> Option<String> {
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    if auth.is_empty() || auth.contains('@') {
        return None;
    }
    let host = if auth.starts_with('[') {
        auth.split(']').next()?.trim_start_matches('[')
    } else {
        auth.rsplit_once(':').map_or(auth, |(h, _)| h)
    };
    if host.is_empty() {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// True only for loopback addresses (`localhost`, `127.0.0.1`, `::1`, or `127.x.x.x`).
/// Auto-allowed over `http://` because traffic never leaves the local machine.
pub fn is_loopback_host(rest: &str) -> bool {
    let Some(host) = parse_host(rest) else {
        return false;
    };
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => host == "localhost",
    }
}

/// True for non-loopback private LAN / link-local / `.local` hosts where `http://` requires
/// an explicit opt-in (`allow_lan_http`) and warning.
pub fn is_private_lan_host(rest: &str) -> bool {
    let Some(host) = parse_host(rest) else {
        return false;
    };
    if is_loopback_host(rest) {
        return false;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_private() || ip.is_link_local(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_unique_local() || ip.is_unicast_link_local(),
        Err(_) => host.ends_with(".local") && host.len() > 6,
    }
}

/// True when `url` is a non-loopback `http://` address on a private LAN / `.local` host.
pub fn is_unencrypted_lan_url(url: &str) -> bool {
    let u = url.trim();
    u.strip_prefix("http://").is_some_and(is_private_lan_host)
}

/// Validate a remote HTTP(S) URL for WebDAV or AI servers:
/// - `https://` is always allowed.
/// - `http://` on loopback (`localhost`, `127.0.0.1`, `::1`) is auto-allowed.
/// - `http://` on a private LAN / `.local` host requires `allow_lan_http == true`.
/// - `http://` on any public internet host is always rejected.
pub fn validate_http_url(url: &str, allow_lan_http: bool) -> Result<(), String> {
    let u = url.trim();
    if u.starts_with("https://") {
        return Ok(());
    }
    if let Some(rest) = u.strip_prefix("http://") {
        if is_loopback_host(rest) {
            return Ok(());
        }
        if is_private_lan_host(rest) {
            if allow_lan_http {
                return Ok(());
            }
            return Err(crate::tr("Plain http:// on a local network sends your data unencrypted. Use https:// or enable “Allow unencrypted local network (http://)” in Settings.").into());
        }
    }
    Err(crate::tr("The server address must start with https://").into())
}

pub(super) fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub(super) fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                    Ok(x) => {
                        out.push(x);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
