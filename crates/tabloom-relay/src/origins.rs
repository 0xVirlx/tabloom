//! Request checks shared by the HTTP API and the extension WebSocket (cli/src/relay/origins.ts).

use std::collections::HashSet;

/// The chrome-extension origins allowed to open the extension socket: tabloom's own extension, browse's unpacked
/// build (kept for installs that still use it), the store item, and
/// TABLOOM_EXTENSION_ORIGINS (comma or space separated, bare chrome-extension:// origins only).
pub fn allowed_extension_origins() -> HashSet<String> {
    let mut origins: HashSet<String> = [
        format!("chrome-extension://{}", crate::protocol::TABLOOM_EXTENSION_ID),
        crate::protocol::stable_unpacked_origin(),
        format!("chrome-extension://{}", crate::protocol::store_id()),
    ]
    .into();
    if let Ok(raw) = std::env::var("TABLOOM_EXTENSION_ORIGINS") {
        for token in raw.split(|c: char| c == ',' || c.is_whitespace()) {
            let value = token.trim();
            let id = value.strip_prefix("chrome-extension://").unwrap_or("");
            if !id.is_empty() && id.bytes().all(|b| (b'a'..=b'p').contains(&b)) {
                origins.insert(value.to_string());
            }
        }
    }
    origins
}

pub fn validate_host_header(host_header: Option<&str>, host: &str, port: u16) -> Result<(), &'static str> {
    let (hostname, header_port) = parse_host_header(host_header).ok_or("Invalid Host header")?;
    if header_port.is_some_and(|p| p != port) {
        return Err("Invalid Host header port");
    }
    let normalized = host.trim().trim_start_matches('[').trim_end_matches(']').to_lowercase();
    // A relay opened to the network is dialled by an address, not a name: WSL2 and a browser on Windows both ask for
    // this computer's LAN or vEthernet address, and a rebinding page still can't name a private address it doesn't
    // know. Names stay restricted to the relay's own hosts.
    if ["localhost", "127.0.0.1", "::1", normalized.as_str()].contains(&hostname.as_str()) || crate::domain::is_private_address(&hostname) {
        Ok(())
    } else {
        Err("Invalid Host header")
    }
}

fn parse_host_header(header: Option<&str>) -> Option<(String, Option<u16>)> {
    let value = header?.trim().to_lowercase();
    if value.is_empty() {
        return None;
    }
    let port = |text: &str| text.parse::<u16>().ok().filter(|p| *p > 0 && text.bytes().all(|b| b.is_ascii_digit()));
    if let Some(rest) = value.strip_prefix('[') {
        let close = rest.find(']')?;
        let hostname = &rest[..close];
        let tail = &rest[close + 1..];
        if hostname.is_empty() {
            return None;
        }
        if tail.is_empty() {
            return Some((hostname.to_string(), None));
        }
        return Some((hostname.to_string(), Some(port(tail.strip_prefix(':')?)?)));
    }
    if value == "::1" {
        return Some(("::1".into(), None));
    }
    match value.matches(':').count() {
        0 => Some((value, None)),
        1 => {
            let (hostname, text) = value.split_once(':')?;
            if hostname.is_empty() {
                return None;
            }
            Some((hostname.to_string(), Some(port(text)?)))
        }
        _ => None,
    }
}

pub fn validate_fetch_site(value: Option<&str>) -> Result<(), &'static str> {
    match value {
        None | Some("") | Some("same-origin") | Some("none") => Ok(()),
        _ => Err("Cross-origin browser requests are not allowed"),
    }
}

pub fn validate_extension_origin(origin: Option<&str>, allowed: &HashSet<String>) -> Result<(), &'static str> {
    match origin {
        None => Err("Extension WebSocket origin is required"),
        Some(origin) if allowed.contains(origin) => Ok(()),
        Some(_) => Err("Extension WebSocket origin is not allowed"),
    }
}

pub fn is_local_peer(address: &std::net::SocketAddr) -> bool {
    match address.ip() {
        std::net::IpAddr::V4(ip) => ip.is_loopback(),
        std::net::IpAddr::V6(ip) => ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
    }
}

/// An address only this computer's own network hands out: loopback, private, CGNAT (Tailscale and WSL2's vEthernet),
/// link-local or unique-local.
pub fn is_private_peer(address: &std::net::SocketAddr) -> bool {
    is_local_peer(address) || crate::domain::is_private_address(&address.ip().to_string())
}

/// Whether the relay answers this peer at all. Loopback always; on a relay opened to other computers
/// (`tabloom set hostname 0.0.0.0`) the network it was opened to as well, which is how an agent inside WSL2 reaches a
/// relay running on Windows. The relay token still guards every call either way.
pub fn accepts_peer(address: &std::net::SocketAddr, exposed: bool) -> bool {
    is_local_peer(address) || (exposed && is_private_peer(address))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_headers() {
        assert!(validate_host_header(Some("127.0.0.1:19988"), "127.0.0.1", 19988).is_ok());
        assert!(validate_host_header(Some("localhost"), "127.0.0.1", 19988).is_ok());
        assert!(validate_host_header(Some("[::1]:19988"), "127.0.0.1", 19988).is_ok());
        assert!(validate_host_header(Some("evil.com:19988"), "127.0.0.1", 19988).is_err());
        assert!(validate_host_header(Some("127.0.0.1:1"), "127.0.0.1", 19988).is_err());
        assert!(validate_host_header(None, "127.0.0.1", 19988).is_err());
    }

    // A relay opened to the network is asked for by the address the caller dialled: WSL2's vEthernet, the LAN, or
    // Tailscale. A name still has to be the relay's own.
    #[test]
    fn an_opened_relay_answers_the_address_it_was_dialled_on() {
        assert!(validate_host_header(Some("172.29.240.1:19988"), "0.0.0.0", 19988).is_ok());
        assert!(validate_host_header(Some("192.168.1.20:19988"), "0.0.0.0", 19988).is_ok());
        assert!(validate_host_header(Some("100.101.102.103:19988"), "0.0.0.0", 19988).is_ok());
        assert!(validate_host_header(Some("[fd00::1]:19988"), "0.0.0.0", 19988).is_ok());
        assert!(validate_host_header(Some("192.168.1.20:1"), "0.0.0.0", 19988).is_err(), "the port is still the relay's");
        assert!(validate_host_header(Some("geo.example.com:19988"), "0.0.0.0", 19988).is_err());
        assert!(validate_host_header(Some("172.29.240.1:19988"), "127.0.0.1", 19988).is_ok(), "the address is private either way");
    }

    #[test]
    fn only_loopback_and_an_opened_relay_s_own_network_are_served() {
        let peer = |address: &str| address.parse::<std::net::SocketAddr>().unwrap();
        let wsl = peer("172.29.240.7:51000");
        let tailscale = peer("100.101.102.103:51000");
        let public = peer("8.8.8.8:51000");
        assert!(accepts_peer(&peer("127.0.0.1:51000"), false), "an agent here always reaches the relay");
        assert!(!accepts_peer(&wsl, false), "a closed relay answers no one else, WSL2 included");
        assert!(accepts_peer(&wsl, true), "opened to the network, WSL2 is inside it");
        assert!(accepts_peer(&tailscale, true));
        assert!(!accepts_peer(&public, true), "and the open internet still isn't");
    }

    #[test]
    fn extension_origins() {
        let allowed = allowed_extension_origins();
        assert!(validate_extension_origin(Some(&crate::protocol::stable_unpacked_origin()), &allowed).is_ok());
        assert!(validate_extension_origin(Some("https://example.com"), &allowed).is_err());
        assert!(validate_extension_origin(None, &allowed).is_err());
    }
}
