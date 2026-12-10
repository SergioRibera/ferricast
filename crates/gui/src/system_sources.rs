//! Enumerators that back the Settings tab's "pick from a real list"
//! selectors — network interfaces for AirPlay binding, monitors for the
//! default capture source. Returning `(key, label)` pairs so callers
//! store the stable key but render the pretty label.

use std::net::IpAddr;

/// Network interfaces this host currently has an IP on, plus an
/// explicit "auto" entry at the top. Duplicates are collapsed (one row
/// per interface, IPv4 taking precedence over IPv6 in the label).
#[must_use]
pub fn interfaces() -> Vec<(String, String)> {
    let mut out = vec![(String::new(), "auto (let the OS pick)".to_owned())];
    let Ok(ifs) = if_addrs::get_if_addrs() else {
        return out;
    };
    let mut seen = std::collections::BTreeMap::<String, (Option<IpAddr>, Option<IpAddr>)>::new();
    for iface in ifs {
        let addrs = seen.entry(iface.name).or_insert((None, None));
        match iface.addr.ip() {
            ip @ IpAddr::V4(_) if addrs.0.is_none() => addrs.0 = Some(ip),
            ip @ IpAddr::V6(_) if addrs.1.is_none() => addrs.1 = Some(ip),
            _ => {}
        }
    }
    for (name, (v4, v6)) in seen {
        let label = match v4.or(v6) {
            Some(a) => format!("{name} · {a}"),
            None => name.clone(),
        };
        out.push((name, label));
    }
    out
}

/// Monitors the capture layer sees. Hits the same enumerator the
/// picker uses, so the two surfaces always agree. Returns `None` if
/// no enumerator was installed (e.g. headless test).
pub async fn monitors() -> Vec<(String, String)> {
    let mut out = vec![(String::new(), "Primary (auto)".to_owned())];
    let Some(enumerator) = crate::local::sources() else {
        return out;
    };
    let Ok(listed) = enumerator.list_monitors().await else {
        return out;
    };
    for m in listed {
        let label = if m.geometry.width == 0 || m.geometry.height == 0 {
            m.name.clone()
        } else {
            format!("{} · {}×{}", m.name, m.geometry.width, m.geometry.height)
        };
        out.push((m.id.clone(), label));
    }
    out
}

/// Interfaces discovery listens on: every non-loopback interface with an
/// IPv4 address, in name order (`wlan0`, `eth0`).
#[must_use]
pub fn listening_interfaces() -> Vec<String> {
    let Ok(ifs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let names: std::collections::BTreeSet<String> = ifs
        .into_iter()
        .filter(|i| !i.is_loopback() && i.addr.ip().is_ipv4())
        .map(|i| i.name)
        .collect();
    names.into_iter().collect()
}
