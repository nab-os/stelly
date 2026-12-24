//! Who may control a room: the people chosen for it, from anywhere, and when
//! it says so whoever is on the same network as one of its speakers.
//!
//! The network is told from addresses alone, so the answer is no whenever an
//! address says nothing: a container's gateway stands for everyone behind
//! it, and a VPN's range for people anywhere.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use stelly_core::api::{Device, Room, Scope};

/// How long someone who was at home and no longer is keeps a room: a phone
/// on the edge of the wifi goes in and out of it.
const GRACE: Duration = Duration::from_secs(10 * 60);

/// Address ranges that always count as home, comma-separated, like
/// `192.168.0.0/16`: for a setup where the speaker and the phones reach the
/// server by different ways.
const HOME_NETWORKS: &str = "STELLY_HOME_NETWORKS";

/// Where a request comes from, as far as can be told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin(pub Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for Origin {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|ConnectInfo(address)| address.ip());
        // The last line, when a proxy adds its own rather than to the one the
        // client sent.
        let forwarded = parts.headers.get_all("x-forwarded-for").iter().next_back().and_then(|value| value.to_str().ok());
        Ok(Origin(peer.map(|peer| origin(peer, forwarded))))
    }
}

/// The address behind a request from `peer`: what a proxy says of it, when
/// the request comes from beside the server, where a proxy is. The last in
/// the list is the one the proxy saw itself; those before it are only what
/// it was told.
fn origin(peer: IpAddr, forwarded: Option<&str>) -> IpAddr {
    let peer = peer.to_canonical();
    let told = forwarded.and_then(|list| list.rsplit(',').next()).and_then(|last| last.trim().parse::<IpAddr>().ok());
    match told {
        Some(told) if is_private(peer) => told.to_canonical(),
        _ => peer,
    }
}

fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

/// Whether an address tells one network from another: not this machine, nor
/// the gateway of a container, whose first address stands for everyone the
/// host lets in, nor Tailscale's range, whose people may be anywhere.
fn tells(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            let container = a == 172 && (16..32).contains(&b);
            let shared = a == 100 && (64..128).contains(&b);
            !(v4.is_loopback() || v4.is_unspecified() || container || shared)
        }
        // Tailscale's own prefix.
        IpAddr::V6(v6) => !(v6.is_loopback() || v6.is_unspecified() || v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0]),
    }
}

/// Whether both addresses are on one network: the same, or the same private
/// /24, or the same IPv6 /64.
fn same_network(a: IpAddr, b: IpAddr) -> bool {
    if !tells(a) || !tells(b) {
        return false;
    }
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => a == b || (a.is_private() && b.is_private() && a.octets()[..3] == b.octets()[..3]),
        (IpAddr::V6(a), IpAddr::V6(b)) => a.segments()[..4] == b.segments()[..4],
        _ => false,
    }
}

/// An IPv4 range, as `192.168.0.0/16`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Range(Ipv4Addr, u32);

impl Range {
    fn parse(text: &str) -> Option<Range> {
        let (address, bits) = text.trim().split_once('/')?;
        Some(Range(address.parse().ok()?, bits.parse().ok().filter(|bits| *bits <= 32)?))
    }

    fn holds(self, address: IpAddr) -> bool {
        let IpAddr::V4(address) = address else { return false };
        let mask = u32::MAX.checked_shl(32 - self.1).unwrap_or(0);
        u32::from(address) & mask == u32::from(self.0) & mask
    }
}

/// Where the rooms' speakers and the people around them are.
pub struct Presence {
    homes: Vec<Range>,
    /// Where each speaker was last seen, kept while it is away: its wifi
    /// dropping puts nobody out.
    speakers: Mutex<HashMap<i64, IpAddr>>,
    /// When each device was last at home, by room and device.
    seen: Mutex<HashMap<(i64, i64), Instant>>,
}

impl Default for Presence {
    fn default() -> Self {
        let ranges = std::env::var(HOME_NETWORKS).unwrap_or_default();
        let read = |text: &str| {
            let range = Range::parse(text);
            if range.is_none() {
                eprintln!("{HOME_NETWORKS}: “{text}” is not a range like 192.168.0.0/16, left out");
            }
            range
        };
        Self::with(ranges.split(',').filter(|text| !text.trim().is_empty()).filter_map(read).collect())
    }
}

impl Presence {
    fn with(homes: Vec<Range>) -> Self {
        Self { homes, speakers: Mutex::default(), seen: Mutex::default() }
    }

    /// Note where a speaker is; the address when it is a new one, to keep.
    pub fn speaker_at(&self, device: i64, origin: Origin) -> Option<IpAddr> {
        let address = origin.0?;
        (self.speakers.lock().unwrap().insert(device, address) != Some(address)).then_some(address)
    }

    /// Take where speakers were last seen before this server started, for
    /// those not seen since.
    pub fn recall(&self, addresses: &[(i64, String)]) {
        let mut speakers = self.speakers.lock().unwrap();
        for (device, address) in addresses {
            if let (None, Ok(address)) = (speakers.get(device), address.parse()) {
                speakers.insert(*device, address);
            }
        }
    }

    /// Whether `device`, asking from `origin`, may control `room` now.
    pub fn may_enter(&self, room: &Room, device: &Device, origin: Origin) -> bool {
        // A speaker is never locked out of its own room.
        if room.speakers.contains(&device.id) || room.people.contains(&device.user_id) || device.scope == Scope::Admin {
            return true;
        }
        room.home && self.at_home(room, device.id, origin, Instant::now())
    }

    fn at_home(&self, room: &Room, device: i64, origin: Origin, now: Instant) -> bool {
        let near = origin.0.is_some_and(|address| {
            let speakers = self.speakers.lock().unwrap();
            self.homes.iter().any(|home| home.holds(address))
                || room.speakers.iter().filter_map(|speaker| speakers.get(speaker)).any(|&speaker| same_network(address, speaker))
        });
        let mut seen = self.seen.lock().unwrap();
        if near {
            seen.insert((room.id, device), now);
        }
        near || seen.get(&(room.id, device)).is_some_and(|&at| now.duration_since(at) < GRACE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn at(text: &str) -> Origin {
        Origin(Some(ip(text)))
    }

    #[test]
    fn a_proxy_is_believed_only_beside_the_server() {
        assert_eq!(origin(ip("192.168.0.4"), Some("86.1.2.3")), ip("86.1.2.3"));
        assert_eq!(origin(ip("192.168.0.4"), Some("10.0.0.1, 86.1.2.3")), ip("86.1.2.3"), "what the client itself said is not");
        assert_eq!(origin(ip("86.1.2.3"), Some("192.168.1.10")), ip("86.1.2.3"));
        assert_eq!(origin(ip("::ffff:192.168.1.10"), None), ip("192.168.1.10"));
        assert_eq!(origin(ip("127.0.0.1"), Some("nonsense")), ip("127.0.0.1"));
    }

    #[test]
    fn one_network_is_told_from_another_and_doubt_is_no() {
        assert!(same_network(ip("86.1.2.3"), ip("86.1.2.3")));
        assert!(!same_network(ip("86.1.2.3"), ip("86.1.2.4")));
        assert!(same_network(ip("192.168.1.10"), ip("192.168.1.20")));
        assert!(!same_network(ip("192.168.1.10"), ip("192.168.2.10")));
        assert!(same_network(ip("2a01:e0a:1:2::5"), ip("2a01:e0a:1:2:9::1")));
        assert!(!same_network(ip("2a01:e0a:1:2::5"), ip("2a01:e0a:1:3::5")));
        for nothing in ["127.0.0.1", "172.17.0.1", "100.66.1.2", "::1", "fd7a:115c:a1e0::1"] {
            assert!(!same_network(ip(nothing), ip(nothing)), "{nothing}");
        }
        assert!(Range::parse("172.16.0.0/12").unwrap().holds(ip("172.30.0.1")));
        assert!(!Range::parse("192.168.1.0/24").unwrap().holds(ip("192.168.2.1")));
        assert!(Range::parse("0.0.0.0/0").unwrap().holds(ip("8.8.8.8")));
        assert_eq!((Range::parse("home"), Range::parse("10.0.0.0/40")), (None, None));
    }

    fn device(id: i64, user_id: i64, scope: Scope) -> Device {
        Device { id, name: String::new(), scope, created_at: String::new(), last_seen: None, user_id, user: String::new() }
    }

    #[test]
    fn a_room_lets_in_the_chosen_those_at_home_and_its_speaker() {
        let room = Room { id: 1, name: "Living room".into(), speakers: vec![9], people: vec![5], home: true };
        let presence = Presence::with(Vec::new());
        let (chosen, other) = (device(1, 5, Scope::Play), device(2, 6, Scope::Play));
        let away = at("86.1.2.3");
        assert!(presence.may_enter(&room, &chosen, away));
        assert!(presence.may_enter(&room, &device(9, 7, Scope::Play), Origin(None)), "its speaker, whatever");
        assert!(presence.may_enter(&room, &device(3, 7, Scope::Admin), away));
        assert!(!presence.may_enter(&room, &other, at("192.168.1.10")), "nobody knows where the speaker is");
        // Kept from before a restart, then as it is seen.
        presence.recall(&[(9, "192.168.1.2".into())]);
        assert!(presence.at_home(&room, 77, at("192.168.1.10"), Instant::now()));
        assert_eq!(presence.speaker_at(9, at("192.168.1.2")), None, "nothing new to keep");
        assert_eq!(presence.speaker_at(9, at("192.168.1.3")), Some(ip("192.168.1.3")));
        presence.recall(&[(9, "10.0.0.2".into())]);
        assert!(!presence.may_enter(&room, &other, away));
        assert!(presence.may_enter(&room, &other, at("192.168.1.10")));
        assert!(presence.may_enter(&room, &other, away), "for ten minutes yet");
        let later = Instant::now() + GRACE + Duration::from_secs(1);
        assert!(!presence.at_home(&room, other.id, away, later));
        let closed = Room { home: false, ..room };
        assert!(!presence.may_enter(&closed, &other, at("192.168.1.10")));
        assert!(Presence::with(vec![Range::parse("86.0.0.0/8").unwrap()]).may_enter(&Room { home: true, ..closed }, &other, away));
    }
}
