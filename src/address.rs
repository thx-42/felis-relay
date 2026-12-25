//! Whose address a connection comes from, and how many each one holds.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, Once, PoisonError};

use axum::http::HeaderMap;

const FORWARDED_FOR: &str = "x-forwarded-for";

fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(one) => one.is_loopback() || one.is_private() || one.is_link_local(),
        IpAddr::V6(one) => {
            one.is_loopback() || one.is_unique_local() || one.is_unicast_link_local()
        }
    }
}

/// One home holds a whole IPv6 /64: it counts as one address.
fn grouped(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(one) => {
            let network = u128::from(one) & !u128::from(u64::MAX);
            Ipv6Addr::from(network).into()
        }
    }
}

/// The last entry is the one our own proxy wrote; the others are hearsay.
fn forwarded(headers: &HeaderMap) -> Option<IpAddr> {
    let last = headers.get_all(FORWARDED_FOR).iter().next_back()?;
    let entry = last.to_str().ok()?.rsplit(',').next()?;
    entry.trim().parse().ok()
}

/// Only a neighbour, so a proxy, is believed about whom it speaks for. `None`
/// when it does not say: counting everybody as one would shut everybody out.
pub fn seen(peer: SocketAddr, headers: &HeaderMap) -> Option<IpAddr> {
    let peer = peer.ip().to_canonical();
    let address = if is_local(peer) {
        forwarded(headers)
            .map(|one| one.to_canonical())
            .filter(|one| !is_local(*one))
    } else {
        Some(peer)
    };
    address.map(grouped)
}

/// The same, for who opens a connection: the log says when nobody can tell.
pub fn client(peer: SocketAddr, headers: &HeaderMap) -> Option<IpAddr> {
    static SAID: Once = Once::new();
    let address = seen(peer, headers);
    if address.is_none() {
        SAID.call_once(|| {
            tracing::warn!("no public address in X-Forwarded-For: limits per address do not apply");
        });
    }
    address
}

/// How many connections of one kind each address holds.
pub struct Addresses {
    limit: usize,
    held: Mutex<HashMap<IpAddr, usize>>,
}

/// One connection of an address, given back when dropped.
pub struct Place {
    addresses: Arc<Addresses>,
    address: Option<IpAddr>,
}

impl Addresses {
    pub fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            held: Mutex::default(),
        })
    }

    pub fn enter(self: &Arc<Self>, address: Option<IpAddr>) -> Option<Place> {
        if let Some(address) = address {
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            let count = held.get(&address).copied().unwrap_or(0);
            if count >= self.limit {
                return None;
            }
            held.insert(address, count + 1);
        }
        Some(Place {
            addresses: self.clone(),
            address,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let Some(address) = self.address else { return };
        let held = &self.addresses.held;
        let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = held.get_mut(&address) {
            *count -= 1;
            if *count == 0 {
                held.remove(&address);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(peer: &str, said: Option<&str>) -> Option<String> {
        let mut headers = HeaderMap::new();
        if let Some(said) = said {
            headers.insert(FORWARDED_FOR, said.parse().unwrap());
        }
        seen(peer.parse().unwrap(), &headers).map(|one| one.to_string())
    }

    #[test]
    fn believes_only_what_its_own_proxy_wrote() {
        let own = Some("203.0.113.9".to_owned());
        assert_eq!(read("203.0.113.9:1", Some("198.51.100.1")), own);
        assert_eq!(read("172.18.0.1:1", Some("198.51.100.1, 203.0.113.9")), own);
        assert_eq!(read("[::ffff:127.0.0.1]:1", Some("203.0.113.9")), own);
        assert_eq!(read("127.0.0.1:1", None), None);
        // A proxy that itself sees only Docker's gateway.
        assert_eq!(read("127.0.0.1:1", Some("172.18.0.1")), None);
        let home = Some("2001:db8:1:2::".to_owned());
        assert_eq!(read("[2001:db8:1:2:3:4:5:6]:1", None), home);
    }
}
