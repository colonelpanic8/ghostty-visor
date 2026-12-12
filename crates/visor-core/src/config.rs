use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::color::Rgb;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteSessionMode {
    #[default]
    Tmux,
    Zellij,
    Shell,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HostOverride {
    /// Hostname or SSH alias (e.g. `jimi-hendnix`, `railbird-sf`, or `local`).
    pub id: String,
    /// Optional display label in the sidebar.
    pub label: Option<String>,
    /// Optional explicit SSH destination (defaults to `id`).
    pub ssh_target: Option<String>,
    /// Optional SSH username override.
    pub user: Option<String>,
    /// Optional SSH port override.
    pub port: Option<u16>,
    /// Dedicated highlight color (`#rrggbb`).
    pub color: Option<String>,
    /// Always show near the top even if offline or otherwise filtered.
    pub pinned: bool,
    /// Exclude from the sidebar.
    pub hidden: bool,
    /// Per-host session mode override.
    pub session: Option<RemoteSessionMode>,
    /// Optional explicit command run inside Ghostty instead of auto-SSH.
    pub command: Option<String>,
}

impl HostOverride {
    pub fn parsed_color(&self) -> Option<Rgb> {
        self.color.as_deref().and_then(Rgb::parse_hex)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct VisorConfig {
    pub sidebar_width: i32,
    pub background_opacity: f64,
    /// Strength (0.0..=0.35) of the subtle per-host terminal background tint.
    pub terminal_tint_strength: f64,
    pub accent_border_width: i32,
    pub discover_tailscale: bool,
    pub discover_ssh_config: bool,
    pub show_offline_hosts: bool,
    pub hide_mobile_os: bool,
    pub hide_windows_os: bool,
    pub own_tailscale_only: bool,
    pub default_remote_session: RemoteSessionMode,
    pub tmux_session_name: String,
    pub zellij_session_name: String,
    pub refresh_interval_secs: u64,
    pub hosts: Vec<HostOverride>,
}

impl Default for VisorConfig {
    fn default() -> Self {
        Self {
            sidebar_width: 188,
            background_opacity: 0.82,
            terminal_tint_strength: 0.11,
            accent_border_width: 3,
            discover_tailscale: true,
            discover_ssh_config: true,
            show_offline_hosts: false,
            hide_mobile_os: true,
            hide_windows_os: true,
            own_tailscale_only: true,
            default_remote_session: RemoteSessionMode::Tmux,
            tmux_session_name: "visor".to_string(),
            zellij_session_name: "visor".to_string(),
            refresh_interval_secs: 15,
            hosts: Vec::new(),
        }
    }
}

impl VisorConfig {
    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("ghostty-visor").join("config.toml"))
    }

    pub fn load_default() -> Self {
        let Some(path) = Self::default_path() else {
            return Self::default();
        };
        Self::load_from_path(&path)
    }

    pub fn load_from_path(path: &Path) -> Self {
        let Ok(contents) = fs::read_to_string(path) else {
            return Self::default();
        };
        match toml::from_str::<Self>(&contents) {
            Ok(mut cfg) => {
                cfg.sanitize();
                cfg
            }
            Err(err) => {
                eprintln!(
                    "ghostty-visor: failed to parse {}: {err}; using defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }

    pub fn sanitize(&mut self) {
        self.sidebar_width = self.sidebar_width.clamp(110, 360);
        self.background_opacity = self.background_opacity.clamp(0.2, 1.0);
        self.terminal_tint_strength = self.terminal_tint_strength.clamp(0.0, 0.35);
        self.accent_border_width = self.accent_border_width.clamp(0, 8);
        self.refresh_interval_secs = self.refresh_interval_secs.clamp(5, 300);
        if self.tmux_session_name.trim().is_empty() {
            self.tmux_session_name = "visor".to_string();
        }
        if self.zellij_session_name.trim().is_empty() {
            self.zellij_session_name = "visor".to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toml_with_host_overrides() {
        let raw = r##"
sidebar_width = 200
terminal_tint_strength = 0.14
default_remote_session = "tmux"

[[hosts]]
id = "jimi-hendnix"
color = "#a78bfa"
pinned = true

[[hosts]]
id = "glkvm"
session = "shell"
color = "#fb7185"
"##;
        let mut cfg: VisorConfig = toml::from_str(raw).unwrap();
        cfg.sanitize();
        assert_eq!(cfg.sidebar_width, 200);
        assert_eq!(cfg.hosts.len(), 2);
        assert_eq!(
            cfg.hosts[0].parsed_color(),
            Some(Rgb::new(0xA7, 0x8B, 0xFA))
        );
        assert_eq!(cfg.hosts[1].session, Some(RemoteSessionMode::Shell));
    }
}
