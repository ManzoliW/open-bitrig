//! `rig pair`, `rig node` and `rig sync`.

use std::path::Path;

use anyhow::Context;
use rig_core::client::Client;
use rig_proto::methods::{
    NodeAdd, NodeAddParams, NodeLink, NodeList, NodeListResult, NodeNameParams, NodeRemove,
    PairStart, SyncRun, SyncRunParams,
};

pub async fn pair(client: &Client) -> anyhow::Result<()> {
    let code = client.call::<PairStart>(()).await?;
    println!("Pairing code: {}", code.code);
    println!();
    println!("On the other computer, run:");
    println!("  rig node add {} {}", code.host, code.code);
    if code.port != rig_proto::DEFAULT_NODE_PORT {
        println!("  (add --port {})", code.port);
    }
    println!();
    println!(
        "The code works once, for {} minutes. This node's fingerprint is",
        code.expires_in_s / 60
    );
    println!("  {}", code.fingerprint);
    Ok(())
}

pub async fn add(
    client: &Client,
    host: String,
    code: String,
    port: Option<u16>,
) -> anyhow::Result<()> {
    let node = client
        .call::<NodeAdd>(NodeAddParams { host, code, port })
        .await?;
    println!("Paired with {} ({}:{})", node.name, node.host, node.port);
    println!("  fingerprint {}", node.fingerprint);
    Ok(())
}

pub async fn remove(client: &Client, name: String) -> anyhow::Result<()> {
    client
        .call::<NodeRemove>(NodeNameParams { name: name.clone() })
        .await?;
    println!("Forgot {name}. Its token stays valid on the node until revoked there.");
    Ok(())
}

pub async fn list(client: &Client) -> anyhow::Result<()> {
    let nodes = client.call::<NodeList>(()).await?;
    print!("{}", format_list(&nodes));
    Ok(())
}

/// The paired name, and the name the Mac gives itself now when that
/// differs (macOS renames itself: `mac-6` becomes `mac-7`).
pub fn name_text(node: &rig_proto::methods::PairedNode) -> String {
    match &node.link {
        NodeLink::Connected { info } if info.name != node.entry.name => {
            format!("{} (now {})", node.entry.name, info.name)
        }
        _ => node.entry.name.clone(),
    }
}

pub fn link_text(link: &NodeLink) -> String {
    match link {
        NodeLink::Connecting => "connecting".to_owned(),
        NodeLink::Connected { info } => format!("connected ({} {})", info.os, info.arch),
        NodeLink::Offline { error } => format!("offline: {error}"),
    }
}

fn format_list(nodes: &NodeListResult) -> String {
    let mut out = String::new();
    if nodes.paired.is_empty() {
        out.push_str(
            "No paired nodes. Run `rig pair` on the other machine, then `rig node add`.\n",
        );
    } else {
        out.push_str("Paired:\n");
        for node in &nodes.paired {
            if let Some(machine) = &node.machine {
                out.push_str(&format!(
                    "  {}  {}'s, through the hub  {}\n",
                    node.entry.name,
                    machine.owner.name,
                    link_text(&node.link)
                ));
                continue;
            }
            out.push_str(&format!(
                "  {}  {}:{}  {}\n",
                name_text(node),
                node.entry.host,
                node.entry.port,
                link_text(&node.link)
            ));
        }
    }
    let unpaired: Vec<_> = nodes.discovered.iter().filter(|d| !d.paired).collect();
    if !unpaired.is_empty() {
        out.push_str("On this network:\n");
        for node in unpaired {
            out.push_str(&format!("  {}  {}:{}\n", node.name, node.host, node.port));
        }
    }
    out
}

pub async fn sync(client: &Client, path: &Path, node: Option<String>) -> anyhow::Result<()> {
    let path =
        std::path::absolute(path).with_context(|| format!("cannot resolve {}", path.display()))?;
    let report = client
        .call::<SyncRun>(SyncRunParams {
            path: path.to_string_lossy().into_owned(),
            node,
        })
        .await?;
    println!(
        "Synced {} to {}: {}, {} sent ({}), {} deleted, {} ms",
        report.project,
        report.node,
        count(report.files as usize, "file"),
        report.sent.len(),
        human_bytes(report.sent_bytes),
        report.deleted.len(),
        report.duration_ms
    );
    print_paths("sent", &report.sent);
    print_paths("deleted", &report.deleted);
    Ok(())
}

fn print_paths(what: &str, paths: &[String]) {
    const SHOWN: usize = 20;
    for path in paths.iter().take(SHOWN) {
        println!("  {what:<7} {path}");
    }
    if paths.len() > SHOWN {
        println!("  ... and {} more {what}", paths.len() - SHOWN);
    }
}

fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

fn human_bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KiB", n as f64 / 1024.0),
        _ => format!("{:.1} MiB", n as f64 / 1_048_576.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_proto::methods::{DiscoveredNode, NodeEntry, PairedNode};

    #[test]
    fn list_shows_links_and_unpaired_nodes() {
        let nodes = NodeListResult {
            paired: vec![PairedNode {
                entry: NodeEntry {
                    name: "mac".into(),
                    host: "10.0.0.2".into(),
                    port: 7421,
                    fingerprint: "ab".into(),
                },
                link: NodeLink::Offline {
                    error: "timed out".into(),
                },
                machine: None,
            }],
            discovered: vec![
                DiscoveredNode {
                    name: "mac".into(),
                    host: "10.0.0.2".into(),
                    port: 7421,
                    fingerprint_prefix: "ab".into(),
                    paired: true,
                },
                DiscoveredNode {
                    name: "studio".into(),
                    host: "10.0.0.3".into(),
                    port: 7421,
                    fingerprint_prefix: "cd".into(),
                    paired: false,
                },
            ],
        };
        assert_eq!(
            format_list(&nodes),
            "Paired:\n  mac  10.0.0.2:7421  offline: timed out\nOn this network:\n  studio  10.0.0.3:7421\n"
        );
    }

    #[test]
    fn a_renamed_mac_shows_both_names() {
        let mut node = PairedNode {
            entry: NodeEntry {
                name: "mac-6".into(),
                host: "10.0.0.2".into(),
                port: 7421,
                fingerprint: "ab".into(),
            },
            link: NodeLink::Connecting,
            machine: None,
        };
        assert_eq!(name_text(&node), "mac-6");
        let info = |name: &str| rig_proto::methods::NodeInfo {
            name: name.into(),
            version: "0.1.0".into(),
            protocol_version: 1,
            os: "macos".into(),
            arch: "x86_64".into(),
            uptime_ms: 0,
            targets: vec![],
        };
        node.link = NodeLink::Connected {
            info: info("mac-6"),
        };
        assert_eq!(name_text(&node), "mac-6");
        node.link = NodeLink::Connected {
            info: info("mac-7"),
        };
        assert_eq!(name_text(&node), "mac-6 (now mac-7)");
    }

    #[test]
    fn counts_agree() {
        assert_eq!(count(1, "file"), "1 file");
        assert_eq!(count(0, "file"), "0 files");
        assert_eq!(count(3, "file"), "3 files");
    }

    #[test]
    fn bytes_read_well() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 KiB");
        assert_eq!(human_bytes(3 * 1_048_576), "3.0 MiB");
    }
}
