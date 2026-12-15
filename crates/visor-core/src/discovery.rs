use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use serde::Deserialize;

use crate::color::{Rgb, pick_host_color};
use crate::config::{HostOverride, RemoteSessionMode, VisorConfig};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostSource {
    Local,
    Tailscale,
    SshConfig,
    Manual,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostEntry {
    pub id: String,
    pub label: String,
    pub ssh_target: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub is_local: bool,
    pub online: bool,
    pub os: Option<String>,
    pub color: Rgb,
    pub pinned: bool,
    pub source: HostSource,
    pub session_mode: RemoteSessionMode,
    pub custom_command: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TailscaleStatus {
    #[serde(rename = "Self")]
    self_peer: Option<TailscalePeer>,
    #[serde(rename = "Peer", default)]
    peers: HashMap<String, TailscalePeer>,
}

#[derive(Debug, Deserialize)]
struct TailscalePeer {
    #[serde(rename = "HostName", default)]
    host_name: String,
    #[serde(rename = "DNSName", default)]
    dns_name: String,
    #[serde(rename = "OS", default)]
    os: String,
    #[serde(rename = "UserID", default)]
    user_id: u64,
    #[serde(rename = "Online", default)]
    online: bool,
}

impl TailscalePeer {
    fn short_name(&self) -> String {
        let dns = self.dns_name.trim_end_matches('.');
        if let Some(first) = dns.split('.').next()
            && !first.is_empty()
        {
            return first.to_string();
        }
        self.host_name.trim().to_string()
    }

    fn ssh_target(&self) -> String {
        let short = self.short_name();
        if !short.is_empty() {
            return short;
        }
        self.dns_name.trim_end_matches('.').to_string()
    }
}

/// Discover all hosts using live `tailscale status --json`, `~/.ssh/config`,
/// and `config.hosts` overrides.
pub fn discover_hosts(config: &VisorConfig) -> Vec<HostEntry> {
    let ts_json = if config.discover_tailscale {
        run_tailscale_status_json()
    } else {
        None
    };

    let ssh_aliases = if config.discover_ssh_config {
        dirs::home_dir()
            .map(|h| parse_ssh_config_file(&h.join(".ssh").join("config")))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let fallback_local = hostname_fallback();
    build_host_list(config, ts_json.as_deref(), &ssh_aliases, &fallback_local)
}

fn run_tailscale_status_json() -> Option<String> {
    let output = Command::new("tailscale")
        .args(["status", "--json"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn hostname_fallback() -> String {
    if let Ok(name) = fs::read_to_string("/etc/hostname") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "local".to_string())
}

/// Extract literal top-level `Host` aliases from an OpenSSH config file.
pub fn parse_ssh_config_file(path: &Path) -> Vec<String> {
    let Ok(contents) = fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_ssh_config_str(&contents)
}

pub fn parse_ssh_config_str(contents: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for raw_line in contents.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let rest = if let Some(after) = strip_prefix_ignore_ascii_case(line, "host") {
            let trimmed = after.trim_start();
            if let Some(after_eq) = trimmed.strip_prefix('=') {
                after_eq.trim()
            } else if after.starts_with(char::is_whitespace) {
                trimmed
            } else {
                continue;
            }
        } else {
            continue;
        };

        for token in rest.split_whitespace() {
            let alias = token.trim_matches('"');
            if alias.is_empty()
                || alias.contains('*')
                || alias.contains('?')
                || alias.starts_with('!')
                || alias.starts_with('-')
            {
                continue;
            }
            if seen.insert(alias.to_string()) {
                out.push(alias.to_string());
            }
        }
    }

    out
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn is_mobile_os(os: &str) -> bool {
    let lower = os.to_ascii_lowercase();
    lower == "android" || lower == "ios"
}

fn is_windows_os(os: &str) -> bool {
    os.eq_ignore_ascii_case("windows")
}

/// Pure host list builder for easy testing and deterministic ordering/coloring.
pub fn build_host_list(
    config: &VisorConfig,
    tailscale_json: Option<&str>,
    ssh_aliases: &[String],
    fallback_local_name: &str,
) -> Vec<HostEntry> {
    let overrides: HashMap<String, (usize, &HostOverride)> = config
        .hosts
        .iter()
        .enumerate()
        .map(|(idx, ov)| (ov.id.to_ascii_lowercase(), (idx, ov)))
        .collect();

    let ts_status =
        tailscale_json.and_then(|raw| serde_json::from_str::<TailscaleStatus>(raw).ok());

    let local_id = ts_status
        .as_ref()
        .and_then(|ts| ts.self_peer.as_ref())
        .map(TailscalePeer::short_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_local_name.to_string());

    let self_user_id = ts_status
        .as_ref()
        .and_then(|ts| ts.self_peer.as_ref())
        .map(|p| p.user_id);

    let local_override = overrides
        .get(&local_id.to_ascii_lowercase())
        .or_else(|| overrides.get("local"))
        .map(|(_, ov)| *ov);

    let mut used_colors = HashSet::new();
    // Reserve any explicitly configured colors up front so auto-assigned peers
    // never collide with user-pinned host colors.
    for ov in &config.hosts {
        if let Some(c) = ov.parsed_color() {
            used_colors.insert(c);
        }
    }

    let local_color = local_override
        .and_then(HostOverride::parsed_color)
        .unwrap_or_else(|| pick_host_color(&local_id, true, &mut used_colors));

    let mut result = vec![HostEntry {
        id: local_id.clone(),
        label: local_override
            .and_then(|ov| ov.label.clone())
            .unwrap_or_else(|| local_id.clone()),
        ssh_target: local_id.clone(),
        user: None,
        port: None,
        is_local: true,
        online: true,
        os: Some("linux".to_string()),
        color: local_color,
        pinned: true,
        source: HostSource::Local,
        session_mode: local_override
            .and_then(|ov| ov.session)
            .unwrap_or(config.default_remote_session),
        custom_command: local_override.and_then(|ov| ov.command.clone()),
    }];

    struct RawRemote {
        id: String,
        ssh_target: String,
        online: bool,
        os: Option<String>,
        source: HostSource,
        sort_pin_index: Option<usize>,
        ov: Option<HostOverride>,
    }

    let mut remotes_by_key: HashMap<String, RawRemote> = HashMap::new();

    if let Some(ts) = ts_status {
        for peer in ts.peers.values() {
            let short = peer.short_name();
            if short.is_empty() || short.eq_ignore_ascii_case(&local_id) {
                continue;
            }
            let key = short.to_ascii_lowercase();
            let ov_entry = overrides.get(&key).copied();
            let pinned = ov_entry.is_some_and(|(_, ov)| ov.pinned);
            let hidden = ov_entry.is_some_and(|(_, ov)| ov.hidden);

            if hidden {
                continue;
            }
            if !pinned {
                if config.own_tailscale_only
                    && let Some(my_uid) = self_user_id
                    && peer.user_id != my_uid
                {
                    continue;
                }
                if config.hide_mobile_os && is_mobile_os(&peer.os) {
                    continue;
                }
                if config.hide_windows_os && is_windows_os(&peer.os) {
                    continue;
                }
                if !config.show_offline_hosts && !peer.online {
                    continue;
                }
            }

            remotes_by_key.insert(
                key,
                RawRemote {
                    id: short,
                    ssh_target: peer.ssh_target(),
                    online: peer.online,
                    os: (!peer.os.is_empty()).then(|| peer.os.clone()),
                    source: HostSource::Tailscale,
                    sort_pin_index: ov_entry.filter(|(_, ov)| ov.pinned).map(|(i, _)| i),
                    ov: ov_entry.map(|(_, ov)| ov.clone()),
                },
            );
        }
    }

    for alias in ssh_aliases {
        if alias.eq_ignore_ascii_case(&local_id) {
            continue;
        }
        let key = alias.to_ascii_lowercase();
        if remotes_by_key.contains_key(&key) {
            continue;
        }
        let ov_entry = overrides.get(&key).copied();
        if ov_entry.is_some_and(|(_, ov)| ov.hidden) {
            continue;
        }
        remotes_by_key.insert(
            key,
            RawRemote {
                id: alias.clone(),
                ssh_target: alias.clone(),
                online: true,
                os: None,
                source: HostSource::SshConfig,
                sort_pin_index: ov_entry.filter(|(_, ov)| ov.pinned).map(|(i, _)| i),
                ov: ov_entry.map(|(_, ov)| ov.clone()),
            },
        );
    }

    // Add manually configured hosts that weren't discovered dynamically.
    for (idx, ov) in config.hosts.iter().enumerate() {
        if ov.hidden || ov.id.eq_ignore_ascii_case("local") || ov.id.eq_ignore_ascii_case(&local_id)
        {
            continue;
        }
        let key = ov.id.to_ascii_lowercase();
        remotes_by_key.entry(key).or_insert_with(|| RawRemote {
            id: ov.id.clone(),
            ssh_target: ov.ssh_target.clone().unwrap_or_else(|| ov.id.clone()),
            online: true,
            os: None,
            source: HostSource::Manual,
            sort_pin_index: ov.pinned.then_some(idx),
            ov: Some(ov.clone()),
        });
    }

    let mut remotes: Vec<RawRemote> = remotes_by_key.into_values().collect();
    remotes.sort_by(|a, b| match (a.sort_pin_index, b.sort_pin_index) {
        (Some(ai), Some(bi)) => ai.cmp(&bi),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b
            .online
            .cmp(&a.online)
            .then_with(|| a.id.to_ascii_lowercase().cmp(&b.id.to_ascii_lowercase())),
    });

    for remote in remotes {
        let ov = remote.ov.as_ref();
        let color = ov
            .and_then(HostOverride::parsed_color)
            .unwrap_or_else(|| pick_host_color(&remote.id, false, &mut used_colors));
        result.push(HostEntry {
            label: ov
                .and_then(|o| o.label.clone())
                .unwrap_or_else(|| remote.id.clone()),
            ssh_target: ov
                .and_then(|o| o.ssh_target.clone())
                .unwrap_or(remote.ssh_target),
            user: ov.and_then(|o| o.user.clone()),
            port: ov.and_then(|o| o.port),
            is_local: false,
            online: remote.online,
            os: remote.os,
            color,
            pinned: ov.is_some_and(|o| o.pinned),
            source: remote.source,
            session_mode: ov
                .and_then(|o| o.session)
                .unwrap_or(config.default_remote_session),
            custom_command: ov.and_then(|o| o.command.clone()),
            id: remote.id,
        });
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_TS: &str = r#"{
        "Self": {
            "HostName": "ryzen-shine",
            "DNSName": "ryzen-shine.taileb3aad.ts.net.",
            "OS": "linux",
            "UserID": 100,
            "Online": true
        },
        "Peer": {
            "k1": {
                "HostName": "jimi-hendnix",
                "DNSName": "jimi-hendnix.taileb3aad.ts.net.",
                "OS": "linux",
                "UserID": 100,
                "Online": true
            },
            "k2": {
                "HostName": "pixel-11-pro-fold",
                "DNSName": "pixel-11-pro-fold.taileb3aad.ts.net.",
                "OS": "android",
                "UserID": 100,
                "Online": true
            },
            "k3": {
                "HostName": "alexanders-macbook-air",
                "DNSName": "alexanders-macbook-air.tail40f15e.ts.net.",
                "OS": "macOS",
                "UserID": 200,
                "Online": true
            },
            "k4": {
                "HostName": "strixi-minaj",
                "DNSName": "strixi-minaj.taileb3aad.ts.net.",
                "OS": "linux",
                "UserID": 100,
                "Online": false
            },
            "k5": {
                "HostName": "mac-demarco-mini",
                "DNSName": "mac-demarco-mini.taileb3aad.ts.net.",
                "OS": "macOS",
                "UserID": 100,
                "Online": true
            }
        }
    }"#;

    #[test]
    fn filters_mobile_and_other_users_and_orders_online_first() {
        let mut cfg = VisorConfig::default();
        // Default hides offline hosts unless pinned or enabled.
        let online_only = build_host_list(&cfg, Some(SAMPLE_TS), &[], "fallback");
        let online_ids: Vec<&str> = online_only.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            online_ids,
            vec!["ryzen-shine", "jimi-hendnix", "mac-demarco-mini"]
        );

        cfg.show_offline_hosts = true;
        let hosts = build_host_list(&cfg, Some(SAMPLE_TS), &[], "fallback");
        let ids: Vec<&str> = hosts.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "ryzen-shine",
                "jimi-hendnix",
                "mac-demarco-mini",
                "strixi-minaj"
            ]
        );
        assert!(hosts[0].is_local);
        assert!(hosts[1].online);
        assert!(!hosts[3].online);
    }

    #[test]
    fn parses_literal_ssh_config_aliases_only() {
        let raw = r#"
# Comment
Host *
  ServerAliveInterval 60

Host dev-box prod.internal *.wildcard !excluded
  User root

Host=custom-alias
"#;
        let aliases = parse_ssh_config_str(raw);
        assert_eq!(aliases, vec!["dev-box", "prod.internal", "custom-alias"]);
    }
}
