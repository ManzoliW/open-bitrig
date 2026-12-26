//! Limits on guessing: an address that keeps presenting wrong secrets may
//! not claim an invite or a pairing code for a while.
//!
//! Tokens stay accepted from such an address. They are 256 random bits, so
//! refusing them would stop no guess, and it would let one bad client lock
//! out everyone behind the same router.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Wrong secrets allowed per address in one [`WINDOW`].
pub const TRIES: u32 = 10;
pub const WINDOW: Duration = Duration::from_secs(60);
/// Addresses remembered at once.
const ADDRESSES: usize = 10_000;

#[derive(Default)]
pub struct Throttle(Mutex<HashMap<IpAddr, (u32, Instant)>>);

/// One home or server has a whole IPv6 /64 to itself.
pub(crate) fn key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => {
            let s = ip.segments();
            Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0).into()
        }
        v4 => v4,
    }
}

impl Throttle {
    pub fn blocked(&self, ip: IpAddr, now: Instant) -> bool {
        let seen = self.0.lock().unwrap_or_else(|p| p.into_inner());
        seen.get(&key(ip))
            .is_some_and(|(tries, since)| *tries >= TRIES && now < *since + WINDOW)
    }

    pub fn failed(&self, ip: IpAddr, now: Instant) {
        let mut seen = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if seen.len() >= ADDRESSES {
            seen.retain(|_, (_, since)| now < *since + WINDOW);
        }
        if seen.len() >= ADDRESSES && !seen.contains_key(&key(ip)) {
            return;
        }
        let (tries, since) = seen.entry(key(ip)).or_insert((0, now));
        if now >= *since + WINDOW {
            (*tries, *since) = (0, now);
        }
        *tries += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_blocked_after_too_many_tries_for_a_while() {
        let throttle = Throttle::default();
        let now = Instant::now();
        let bad: IpAddr = "2001:db8::1".parse().unwrap();
        for _ in 0..TRIES {
            assert!(!throttle.blocked(bad, now));
            throttle.failed(bad, now);
        }
        assert!(throttle.blocked("2001:db8::ffff".parse().unwrap(), now));
        assert!(!throttle.blocked("2001:db8:0:1::1".parse().unwrap(), now));
        assert!(!throttle.blocked(bad, now + WINDOW));
        throttle.failed(bad, now + WINDOW);
        assert!(!throttle.blocked(bad, now + WINDOW));
    }
}
