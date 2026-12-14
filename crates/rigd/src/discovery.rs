//! Finding nodes on the LAN with mDNS (`_rig._tcp.local.`).
//!
//! A node advertises itself while its node listener is open. Every rigd
//! browses, so `rig node list` can show Macs without anyone typing an IP.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use rig_proto::methods::DiscoveredNode;
use tokio::sync::Notify;

pub const SERVICE_TYPE: &str = "_rig._tcp.local.";

/// Characters of the fingerprint put in the TXT record.
const FP_PREFIX_LEN: usize = 8;

pub struct Discovery {
    daemon: Option<ServiceDaemon>,
    found: Arc<Mutex<BTreeMap<String, DiscoveredNode>>>,
    advertised: Mutex<Option<String>>,
    /// Signalled when a node appears or goes away.
    changed: Arc<Notify>,
}

impl Discovery {
    /// A discovery that does nothing (tests, or `[node] discovery = false`).
    pub fn off() -> Self {
        Self {
            daemon: None,
            found: Arc::default(),
            advertised: Mutex::new(None),
            changed: Arc::default(),
        }
    }

    /// Starts browsing for nodes in the background.
    pub fn start() -> Self {
        let daemon = match ServiceDaemon::new() {
            Ok(daemon) => daemon,
            Err(e) => {
                tracing::warn!("mDNS is unavailable, nodes must be added by address: {e}");
                return Self::off();
            }
        };
        let found: Arc<Mutex<BTreeMap<String, DiscoveredNode>>> = Arc::default();
        let changed: Arc<Notify> = Arc::default();
        match daemon.browse(SERVICE_TYPE) {
            Ok(events) => {
                let found = Arc::clone(&found);
                let changed = Arc::clone(&changed);
                tokio::spawn(async move {
                    while let Ok(event) = events.recv_async().await {
                        if handle(&found, event) {
                            changed.notify_one();
                        }
                    }
                });
            }
            Err(e) => tracing::warn!("cannot browse for nodes: {e}"),
        }
        Self {
            daemon: Some(daemon),
            found,
            advertised: Mutex::new(None),
            changed,
        }
    }

    /// Signalled (`notify_one`) whenever [`Discovery::found`] may have changed.
    pub fn changes(&self) -> Arc<Notify> {
        Arc::clone(&self.changed)
    }

    /// Nodes seen on the LAN, by instance name.
    pub fn found(&self) -> Vec<DiscoveredNode> {
        lock(&self.found).values().cloned().collect()
    }

    /// The node advertised as `name`, if seen.
    pub fn lookup(&self, name: &str) -> Option<DiscoveredNode> {
        lock(&self.found)
            .values()
            .find(|n| n.name.eq_ignore_ascii_case(name))
            .cloned()
    }

    /// Advertises this machine as a node.
    pub fn advertise(&self, name: &str, port: u16, fingerprint: &str) {
        let Some(daemon) = &self.daemon else {
            return;
        };
        let host = mdns_host(name);
        let properties = [
            ("v", env!("CARGO_PKG_VERSION")),
            ("fp", &fingerprint[..FP_PREFIX_LEN.min(fingerprint.len())]),
        ];
        let info = ServiceInfo::new(SERVICE_TYPE, name, &host, "", port, &properties[..])
            .map(ServiceInfo::enable_addr_auto);
        match info.and_then(|info| {
            let fullname = info.get_fullname().to_owned();
            daemon.register(info).map(|()| fullname)
        }) {
            Ok(fullname) => {
                tracing::info!(name, port, "advertising this node on the LAN");
                *lock(&self.advertised) = Some(fullname);
            }
            Err(e) => tracing::warn!("cannot advertise this node: {e}"),
        }
    }

    /// Stops advertising.
    pub fn withdraw(&self) {
        if let (Some(daemon), Some(fullname)) = (&self.daemon, lock(&self.advertised).take()) {
            let _ = daemon.unregister(&fullname);
        }
    }
}

/// The host name rig answers to on the LAN: the machine's name plus
/// `-rig`. Never the machine's own `name.local`: macOS answers for that
/// itself, and a second answer from rigd made it rename the Mac at every
/// rigd start (`mac-5.local`, then `mac-6.local`, ...).
fn mdns_host(name: &str) -> String {
    format!("{}-rig.local.", name.trim_end_matches(".local"))
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.withdraw();
        if let Some(daemon) = &self.daemon {
            let _ = daemon.shutdown();
        }
    }
}

/// Applies one mDNS event; true if the list of found nodes may have changed.
fn handle(found: &Mutex<BTreeMap<String, DiscoveredNode>>, event: ServiceEvent) -> bool {
    match event {
        ServiceEvent::ServiceResolved(service) => {
            let name = mdns_sd::instance_name_unescaped(service.get_fullname());
            // Prefer IPv4: link-local IPv6 needs a scope to be dialed.
            let mut addrs: Vec<_> = service
                .get_addresses()
                .iter()
                .map(|a| a.to_ip_addr())
                .filter(|a| !a.is_loopback())
                .collect();
            addrs.sort_by_key(|a| !a.is_ipv4());
            let Some(addr) = addrs.first() else {
                return false;
            };
            let node = DiscoveredNode {
                name: name.clone(),
                host: addr.to_string(),
                port: service.get_port(),
                fingerprint_prefix: service
                    .txt_properties
                    .get_property_val_str("fp")
                    .unwrap_or_default()
                    .to_owned(),
                paired: false,
            };
            tracing::debug!(name, host = node.host, "found a node on the LAN");
            lock(found).insert(service.get_fullname().to_owned(), node);
            true
        }
        ServiceEvent::ServiceRemoved(_, fullname) => lock(found).remove(&fullname).is_some(),
        _ => false,
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::mdns_host;

    #[test]
    fn rig_never_claims_the_machines_own_host_name() {
        assert_eq!(
            mdns_host("Williams-MacBook-Pro"),
            "Williams-MacBook-Pro-rig.local."
        );
        assert_eq!(mdns_host("mac.local"), "mac-rig.local.");
    }
}
