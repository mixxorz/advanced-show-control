//! Waves LV1 custom /zDNS discovery.

use crate::lv1::osc::{OscArg, OscError, decode_packet};
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

const MCAST_ADDR: Ipv4Addr = Ipv4Addr::new(225, 1, 1, 1);
pub const MCAST_PORT: u16 = 13337;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct DiscoveryEntry {
    pub service: String,
    pub uuid: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub addresses: Vec<String>,
    pub ipv6: Vec<String>,
    pub source: String,
}

#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    #[error("OSC error: {0}")]
    Osc(#[from] OscError),
    #[error("not a zDNS packet")]
    NotZdns,
}

#[derive(Debug, Clone)]
pub struct DiscoverOptions {
    pub timeout: std::time::Duration,
    pub filter_host_ip: Option<String>,
    pub filter_service: String,
}

impl Default for DiscoverOptions {
    fn default() -> Self {
        Self {
            timeout: std::time::Duration::from_millis(6000),
            filter_host_ip: None,
            filter_service: "_waveslv113._tcp".to_string(),
        }
    }
}

/// @cc [owner:mixxorz,label:connection;fallback] explicit-target-before-discovery
/// When both host and port are supplied they MUST be returned without discovery; otherwise the
/// first entry returned by `discover` supplies only missing fields, and missing target data MUST
/// fail.
pub fn resolve_target(
    host: Option<String>,
    port: Option<u16>,
    timeout_ms: u64,
) -> Result<(String, u16), Box<dyn std::error::Error + Send + Sync>> {
    if let (Some(host), Some(port)) = (host.clone(), port) {
        return Ok((host, port));
    }

    let entries = discover(DiscoverOptions {
        timeout: std::time::Duration::from_millis(timeout_ms),
        filter_host_ip: host.clone(),
        ..DiscoverOptions::default()
    })?;
    let entry = entries.first().ok_or("no LV1 targets discovered")?;
    let target_host = host
        .or_else(|| entry.addresses.first().cloned())
        .ok_or("discovered LV1 did not advertise an IPv4 address")?;
    let target_port = port
        .or(entry.port)
        .ok_or("discovered LV1 did not advertise a TCP port")?;
    Ok((target_host, target_port))
}

pub fn entry_matches(entry: &DiscoveryEntry, service: &str, host_ip: Option<&str>) -> bool {
    if entry.service != service {
        return false;
    }

    match host_ip {
        Some(ip) => entry.addresses.iter().any(|address| address == ip),
        None => true,
    }
}

// One membership per interface, even when an adapter has several IPv4 addresses.
// Link-local addresses are valid on dedicated console networks.
fn interfaces() -> io::Result<BTreeMap<u32, Ipv4Addr>> {
    use getifs::Flags;
    let adapters = getifs::interfaces()?;
    let mut selected = BTreeMap::new();
    for address in getifs::interface_ipv4_addrs()? {
        let ip = address.addr();
        if !ip.is_unspecified()
            && !ip.is_loopback()
            && adapters.iter().any(|adapter| {
                adapter.index() == address.index()
                    && adapter
                        .flags()
                        .contains(Flags::UP | Flags::RUNNING | Flags::MULTICAST)
                    && !adapter.flags().contains(Flags::LOOPBACK)
            })
        {
            selected.entry(address.index()).or_insert(ip);
        }
    }
    Ok(selected)
}

fn bind_socket() -> io::Result<UdpSocket> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MCAST_PORT).into())?;
    socket.set_multicast_loop_v4(true)?;
    Ok(socket.into())
}

// Keep a console through the previous five-second refresh interval plus one collection window.
const EXPIRY: Duration = Duration::from_secs(6);

#[derive(Default)]
pub(crate) struct DiscoveryListener {
    socket: Option<UdpSocket>,
    joined: BTreeMap<u32, Ipv4Addr>,
    seen: BTreeMap<CandidateKey, (Instant, DiscoveryEntry)>,
}

impl DiscoveryListener {
    fn refresh_memberships(&mut self, active: BTreeMap<u32, Ipv4Addr>) -> io::Result<()> {
        if self.socket.is_none() {
            self.socket = Some(bind_socket()?);
        }
        let socket = self.socket.as_ref().unwrap();
        self.joined.retain(|index, address| {
            if active.get(index) == Some(address) {
                return true;
            }
            // An unplugged interface may already have lost its membership.
            let _ = socket.leave_multicast_v4(&MCAST_ADDR, address);
            false
        });
        let mut failure = None;
        for (index, ip) in active {
            if self.joined.contains_key(&index) {
                continue;
            }
            match socket.join_multicast_v4(&MCAST_ADDR, &ip) {
                Ok(()) => {
                    tracing::debug!(event = "lv1_discovery_join", index, %ip, "Listening for LV1 announcements on this interface.");
                    self.joined.insert(index, ip);
                }
                Err(error) => {
                    tracing::debug!(event = "lv1_discovery_join_failed", index, %ip, %error, "Could not join LV1 multicast on this interface.");
                    failure = Some(error);
                }
            }
        }
        if self.joined.is_empty()
            && let Some(error) = failure
        {
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn collect(&mut self, options: DiscoverOptions) -> io::Result<Vec<DiscoveryEntry>> {
        self.refresh_memberships(interfaces()?)?;
        let result = self.receive(options);
        if result.is_err() {
            self.socket = None;
            self.joined.clear();
        }
        result
    }

    fn receive(&mut self, options: DiscoverOptions) -> io::Result<Vec<DiscoveryEntry>> {
        let socket = self.socket.as_ref().unwrap();
        let deadline = Instant::now() + options.timeout;
        let mut buf = [0_u8; 65_536];
        let mut found = BTreeMap::new();
        while let Some(timeout) =
            read_timeout_for(deadline.saturating_duration_since(Instant::now()))
        {
            socket.set_read_timeout(Some(timeout))?;
            match socket.recv_from(&mut buf) {
                Ok((size, source)) => {
                    if let Ok(entry) = parse_zdns_packet(&buf[..size], &source.ip().to_string())
                        && entry_matches(
                            &entry,
                            &options.filter_service,
                            options.filter_host_ip.as_deref(),
                        )
                    {
                        found.entry(candidate_key(&entry)).or_insert(entry);
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(self.update(found, Instant::now()))
    }

    fn update(
        &mut self,
        found: BTreeMap<CandidateKey, DiscoveryEntry>,
        now: Instant,
    ) -> Vec<DiscoveryEntry> {
        for (key, entry) in found {
            self.seen.insert(key, (now, entry));
        }
        self.seen
            .retain(|_, (last, _)| now.duration_since(*last) < EXPIRY);
        // BTreeMap visits each console's candidates from lowest to highest rank.
        // Keep their timestamps independent so a weaker duplicate can't prolong a stale route.
        let mut preferred = BTreeMap::new();
        for ((identity, _), (_, entry)) in &self.seen {
            preferred.insert(identity, entry);
        }
        preferred.into_values().cloned().collect()
    }
}

pub fn discover(options: DiscoverOptions) -> io::Result<Vec<DiscoveryEntry>> {
    DiscoveryListener::default().collect(options)
}

// Apply the same address preference across announcements as within a single packet.
// A packet without a full TCP endpoint ranks below every usable announcement.
type CandidateKey = (String, Option<i32>);

fn candidate_key(entry: &DiscoveryEntry) -> CandidateKey {
    let rank = entry
        .port
        .and_then(|_| entry.addresses.first())
        .and_then(|address| address.parse().ok())
        .map(rank_ip);
    (dedupe_key(entry), rank)
}

fn dedupe_key(entry: &DiscoveryEntry) -> String {
    if let Some(uuid) = &entry.uuid {
        return format!("uuid|{}|{}", entry.service, uuid);
    }

    let mut addresses = entry.addresses.clone();
    addresses.sort();
    let mut ipv6 = entry.ipv6.clone();
    ipv6.sort();

    format!(
        "fallback|{}|{:?}|{:?}|{}|{:?}|{:?}",
        entry.service, entry.host, entry.port, entry.source, addresses, ipv6
    )
}

fn read_timeout_for(remaining: std::time::Duration) -> Option<std::time::Duration> {
    if remaining.is_zero() {
        None
    } else {
        Some(remaining.min(std::time::Duration::from_millis(250)))
    }
}

fn rank_ip(ip: Ipv4Addr) -> i32 {
    let octets = ip.octets();

    if octets[0] == 127 {
        -100
    } else if octets[0] == 169 && octets[1] == 254 {
        -50
    } else if octets[0] == 192 && octets[1] == 168 && octets[2] == 56 {
        20
    } else if octets[0] == 192 && octets[1] == 168 {
        100
    } else if octets[0] == 10 {
        90
    } else if octets[0] == 172 && (16..=31).contains(&octets[1]) {
        80
    } else {
        40
    }
}

/// @cc [owner:mixxorz,label:protocol;parsing] zdns-field-selection
/// Parsing MUST reject non-`/zDNS` packets or a non-string service, treat absent/empty UUID as
/// unknown, place only syntactically valid IP strings in the IPv4/IPv6 address lists, use the first
/// remaining nonempty non-IP string as the hostname, accept only ports in `1025..=65535`, and rank
/// IPv4 candidates.
pub fn parse_zdns_packet(bytes: &[u8], source: &str) -> Result<DiscoveryEntry, DiscoveryError> {
    let msg = decode_packet(bytes)?;
    if msg.address != "/zDNS" {
        return Err(DiscoveryError::NotZdns);
    }

    let Some(OscArg::String(service)) = msg.args.first() else {
        return Err(DiscoveryError::NotZdns);
    };

    let uuid = match msg.args.get(1) {
        Some(OscArg::String(value)) if !value.is_empty() => Some(value.clone()),
        _ => None,
    };

    let mut host = None;
    let mut port = None;
    let mut addresses = Vec::new();
    let mut ipv6 = Vec::new();

    for arg in msg.args.iter().skip(2) {
        match arg {
            OscArg::String(value) => match value.parse::<IpAddr>() {
                Ok(IpAddr::V4(ip)) => {
                    addresses.push((std::cmp::Reverse(rank_ip(ip)), value.clone()))
                }
                Ok(IpAddr::V6(_)) => ipv6.push(value.clone()),
                Err(_) if host.is_none() && !value.is_empty() => host = Some(value.clone()),
                Err(_) => {}
            },
            OscArg::Int(value) if port.is_none() && *value > 1024 && *value < 65536 => {
                port = Some(*value as u16);
            }
            _ => {}
        }
    }

    addresses.sort_by_key(|(rank, _)| *rank);

    Ok(DiscoveryEntry {
        service: service.clone(),
        uuid,
        host,
        port,
        addresses: addresses.into_iter().map(|(_, address)| address).collect(),
        ipv6,
        source: source.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lv1::osc::encode_message;

    #[test]
    fn repeated_announcements_refresh_only_the_matching_console_until_expiry() {
        let mut listener = DiscoveryListener::default();
        let start = Instant::now();
        let announcement = |uuid: &str, address: &str| {
            let entry = DiscoveryEntry {
                service: "_waveslv113._tcp".into(),
                uuid: Some(uuid.into()),
                host: Some("FOH".into()),
                port: Some(50000),
                addresses: vec![address.into()],
                ipv6: vec![],
                source: address.into(),
            };
            (candidate_key(&entry), entry)
        };
        let first = announcement("a", "10.10.10.2");
        let other = announcement("b", "169.254.1.2");
        let moved = announcement("a", "10.10.10.3");
        assert_eq!(
            listener.update(BTreeMap::from([first, other]), start).len(),
            2
        );
        let refresh = start + Duration::from_secs(5);
        assert_eq!(
            listener
                .update(BTreeMap::from([moved.clone()]), refresh)
                .len(),
            2
        );
        assert_eq!(
            listener.update(BTreeMap::new(), start + EXPIRY),
            vec![moved.1]
        );
        assert!(
            listener
                .update(BTreeMap::new(), refresh + EXPIRY)
                .is_empty()
        );
    }

    #[test]
    fn duplicate_console_prefers_a_complete_lan_endpoint_until_it_expires() {
        let entry = |address: &str, port| DiscoveryEntry {
            service: "_waveslv113._tcp".into(),
            uuid: Some("console".into()),
            host: Some("FOH".into()),
            port,
            addresses: vec![address.into()],
            ipv6: vec![],
            source: address.into(),
        };
        let lan = entry("10.10.10.2", Some(50000));
        let local = entry("127.0.0.1", Some(50001));
        let incomplete = entry("192.168.1.1", None);
        let now = Instant::now();
        for entries in [
            [&local, &lan, &incomplete],
            [&incomplete, &lan, &local],
            [&lan, &local, &incomplete],
        ] {
            let mut listener = DiscoveryListener::default();
            let mut found = BTreeMap::new();
            for item in entries {
                found.entry(candidate_key(item)).or_insert(item.clone());
            }
            assert_eq!(listener.update(found, now), vec![lan.clone()]);
            let refresh = BTreeMap::from([(candidate_key(&local), local.clone())]);
            assert_eq!(
                listener.update(refresh, now + Duration::from_secs(5)),
                vec![lan.clone()]
            );
            assert_eq!(
                listener.update(BTreeMap::new(), now + EXPIRY),
                vec![local.clone()]
            );
        }
    }

    #[test]
    fn parses_zdns_packet_and_ranks_ipv4_addresses() {
        let packet = encode_message(
            "/zDNS",
            &[
                OscArg::String("_waveslv113._tcp".to_string()),
                OscArg::String("uuid-1".to_string()),
                OscArg::String("lv1-host".to_string()),
                OscArg::Int(50000),
                OscArg::String("172.20.1.9".to_string()),
                OscArg::String("192.168.1.10".to_string()),
                OscArg::String("fe80::1".to_string()),
            ],
        )
        .unwrap();

        let entry = parse_zdns_packet(&packet, "192.168.1.10").unwrap();

        assert_eq!(entry.service, "_waveslv113._tcp");
        assert_eq!(entry.uuid.as_deref(), Some("uuid-1"));
        assert_eq!(entry.host.as_deref(), Some("lv1-host"));
        assert_eq!(entry.port, Some(50000));
        assert_eq!(entry.addresses, vec!["192.168.1.10", "172.20.1.9"]);
        assert_eq!(entry.ipv6, vec!["fe80::1"]);
        assert_eq!(entry.source, "192.168.1.10");
    }

    #[test]
    fn zdns_preserves_address_text_and_equal_rank_order() {
        let packet = encode_message(
            "/zDNS",
            &[
                OscArg::String("_waveslv113._tcp".to_string()),
                OscArg::String(String::new()),
                OscArg::Int(1024),
                OscArg::Int(65536),
                OscArg::String("10.0.0.2".to_string()),
                OscArg::String("10.0.0.1".to_string()),
                OscArg::String("FE80:0:0:0:0:0:0:1".to_string()),
                OscArg::String("host".to_string()),
                OscArg::Int(65535),
            ],
        )
        .unwrap();

        let entry = parse_zdns_packet(&packet, "10.0.0.2").unwrap();

        assert_eq!(entry.uuid, None);
        assert_eq!(entry.host.as_deref(), Some("host"));
        assert_eq!(entry.port, Some(65535));
        assert_eq!(entry.addresses, ["10.0.0.2", "10.0.0.1"]);
        assert_eq!(entry.ipv6, ["FE80:0:0:0:0:0:0:1"]);
    }

    #[test]
    fn rejects_non_zdns_packets() {
        let packet = encode_message("/not-zdns", &[]).unwrap();
        assert!(matches!(
            parse_zdns_packet(&packet, "127.0.0.1"),
            Err(DiscoveryError::NotZdns)
        ));
    }

    #[test]
    fn ranks_likely_lan_addresses_highest() {
        assert!(rank_ip("192.168.1.10".parse().unwrap()) > rank_ip("172.20.1.9".parse().unwrap()));
        assert!(rank_ip("10.0.0.4".parse().unwrap()) > rank_ip("169.254.1.1".parse().unwrap()));
        assert!(rank_ip("127.0.0.1".parse().unwrap()) < rank_ip("169.254.1.1".parse().unwrap()));
    }

    #[test]
    fn ignores_invalid_address_like_strings() {
        let packet = encode_message(
            "/zDNS",
            &[
                OscArg::String("_waveslv113._tcp".to_string()),
                OscArg::String("uuid-1".to_string()),
                OscArg::String("lv1-host".to_string()),
                OscArg::Int(50000),
                OscArg::String("192.168.001.10".to_string()),
                OscArg::String("lv1-host:control".to_string()),
            ],
        )
        .unwrap();

        let entry = parse_zdns_packet(&packet, "192.168.1.10").unwrap();

        assert_eq!(entry.host.as_deref(), Some("lv1-host"));
        assert!(entry.addresses.is_empty());
        assert!(entry.ipv6.is_empty());
    }

    #[test]
    fn ranks_private_172_addresses_above_public_addresses() {
        assert!(rank_ip("172.16.0.1".parse().unwrap()) > rank_ip("8.8.8.8".parse().unwrap()));
        assert!(rank_ip("172.31.255.254".parse().unwrap()) > rank_ip("8.8.8.8".parse().unwrap()));
        assert!(rank_ip("172.15.255.255".parse().unwrap()) <= rank_ip("8.8.8.8".parse().unwrap()));
        assert!(rank_ip("172.32.0.1".parse().unwrap()) <= rank_ip("8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn filter_entry_by_service_and_host_ip() {
        let entry = DiscoveryEntry {
            service: "_waveslv113._tcp".to_string(),
            uuid: Some("uuid-1".to_string()),
            host: Some("lv1-host".to_string()),
            port: Some(50000),
            addresses: vec!["192.168.1.10".to_string()],
            ipv6: vec![],
            source: "192.168.1.10".to_string(),
        };

        assert!(entry_matches(&entry, "_waveslv113._tcp", None));
        assert!(entry_matches(
            &entry,
            "_waveslv113._tcp",
            Some("192.168.1.10")
        ));
        assert!(!entry_matches(&entry, "_waveslv113._tcp", Some("10.0.0.4")));
        assert!(!entry_matches(&entry, "_other._tcp", None));
    }

    #[test]
    fn discover_returns_empty_when_timeout_elapses_without_packets() {
        let entries = discover(DiscoverOptions {
            timeout: std::time::Duration::ZERO,
            ..DiscoverOptions::default()
        })
        .unwrap();

        assert!(entries.is_empty());
    }

    #[test]
    fn dedupe_key_prefers_uuid_when_present() {
        let mut entry = DiscoveryEntry {
            service: "_waveslv113._tcp".to_string(),
            uuid: Some("uuid-1".to_string()),
            host: Some("lv1-host".to_string()),
            port: Some(50000),
            addresses: vec!["192.168.1.10".to_string()],
            ipv6: vec![],
            source: "192.168.1.10".to_string(),
        };
        let key = dedupe_key(&entry);

        entry.host = Some("renamed-host".to_string());
        entry.port = Some(50001);
        entry.addresses = vec!["10.0.0.4".to_string()];
        entry.source = "10.0.0.4".to_string();

        assert_eq!(dedupe_key(&entry), key);
    }

    #[test]
    fn dedupe_key_without_uuid_keeps_distinct_sources_and_addresses() {
        let mut entry = DiscoveryEntry {
            service: "_waveslv113._tcp".to_string(),
            uuid: None,
            host: Some("lv1-host".to_string()),
            port: Some(50000),
            addresses: vec!["192.168.1.10".to_string()],
            ipv6: vec![],
            source: "192.168.1.10".to_string(),
        };
        let key = dedupe_key(&entry);

        entry.addresses = vec!["192.168.1.11".to_string()];
        entry.source = "192.168.1.11".to_string();

        assert_ne!(dedupe_key(&entry), key);
    }

    #[test]
    fn resolve_target_returns_explicit_host_and_port_without_discovery() {
        let result = resolve_target(Some("192.168.1.10".to_string()), Some(50000), 0).unwrap();

        assert_eq!(result, ("192.168.1.10".to_string(), 50000));
    }

    #[test]
    fn resolve_target_errors_when_discovery_finds_nothing() {
        let err = resolve_target(None, None, 0).unwrap_err();

        assert!(err.to_string().contains("no LV1 targets discovered"));
    }

    #[test]
    fn read_timeout_is_capped_to_remaining_deadline() {
        assert_eq!(
            read_timeout_for(std::time::Duration::from_millis(10)),
            Some(std::time::Duration::from_millis(10))
        );
        assert_eq!(
            read_timeout_for(std::time::Duration::from_secs(1)),
            Some(std::time::Duration::from_millis(250))
        );
        assert_eq!(read_timeout_for(std::time::Duration::ZERO), None);
    }
}
