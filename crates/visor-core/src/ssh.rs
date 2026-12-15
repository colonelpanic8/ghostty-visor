use anyhow::{Result, bail};
use shell_quote::{Bash, QuoteRefExt};

use crate::config::{RemoteSessionMode, VisorConfig};
use crate::discovery::HostEntry;

/// Validate an SSH destination, username, or session name so no option
/// injection or control characters can sneak into the spawned command.
pub fn validate_ssh_token(value: &str, label: &str) -> Result<()> {
    if value.is_empty() {
        bail!("{label} must not be empty");
    }
    if value.starts_with('-') {
        bail!("{label} must not start with '-'");
    }
    if value.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(
                c,
                ';' | '&' | '|' | '$' | '`' | '(' | ')' | '<' | '>' | '\'' | '"' | '\\'
            )
    }) {
        bail!("{label} contains disallowed characters: {value:?}");
    }
    Ok(())
}

/// Build the argv passed to `ghostty_surface_new_with_argv` for a host.
/// Returns `None` for the local host only when `session_mode` is `Shell` and no
/// custom command is configured.
pub fn build_host_argv(host: &HostEntry, config: &VisorConfig) -> Result<Option<Vec<String>>> {
    build_host_argv_with_session(host, config, None)
}

fn session_shell_script(
    host: &HostEntry,
    config: &VisorConfig,
    session_override: Option<&str>,
) -> Result<Option<String>> {
    match host.session_mode {
        RemoteSessionMode::Tmux => {
            let session_name = session_override.unwrap_or(&config.tmux_session_name);
            validate_ssh_token(session_name, "tmux_session_name")?;
            let quoted_name: String = session_name.quoted(Bash);
            let bootstrap = if host.is_local {
                format!(
                    "unset TMUX; \
                     if ! tmux list-sessions >/dev/null 2>&1 && command -v systemd-run >/dev/null 2>&1; then \
                       systemd-run --user --collect --quiet -p Type=forking \
                         --working-directory=\"${{PWD:-${{HOME:-/}}}}\" \
                         tmux new-session -d -s {quoted_name} >/dev/null 2>&1 || true; \
                     fi; "
                )
            } else {
                String::new()
            };
            Ok(Some(format!(
                "PATH=\"$PATH:/opt/homebrew/bin:/usr/local/bin:/run/current-system/sw/bin\"; \
                 if command -v tmux >/dev/null 2>&1; then \
                   {bootstrap}exec tmux new-session -A -s {quoted_name}; \
                 else \
                   exec \"${{SHELL:-/bin/sh}}\" -l; \
                 fi"
            )))
        }
        RemoteSessionMode::Zellij => {
            let session_name = session_override.unwrap_or(&config.zellij_session_name);
            validate_ssh_token(session_name, "zellij_session_name")?;
            let quoted_name: String = session_name.quoted(Bash);
            Ok(Some(format!(
                "PATH=\"$PATH:/opt/homebrew/bin:/usr/local/bin:/run/current-system/sw/bin\"; \
                 if command -v zellij >/dev/null 2>&1; then \
                   exec zellij attach --create {quoted_name}; \
                 else \
                   exec \"${{SHELL:-/bin/sh}}\" -l; \
                 fi"
            )))
        }
        RemoteSessionMode::Shell => Ok(None),
    }
}

/// Same as [`build_host_argv`], with an optional tmux/zellij session name
/// override (used for ad-hoc extra tabs).
pub fn build_host_argv_with_session(
    host: &HostEntry,
    config: &VisorConfig,
    session_override: Option<&str>,
) -> Result<Option<Vec<String>>> {
    if let Some(custom) = &host.custom_command {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return Ok(Some(vec![
                "/bin/sh".to_string(),
                "-lc".to_string(),
                trimmed.to_string(),
            ]));
        }
    }

    if host.is_local {
        return Ok(session_shell_script(host, config, session_override)?
            .map(|script| vec!["/bin/sh".to_string(), "-lc".to_string(), script]));
    }

    let mut argv = ssh_argv(host, true)?;

    if let Some(remote_script) = session_shell_script(host, config, session_override)? {
        let quoted_script: String = remote_script.quoted(Bash);
        argv.push(format!("sh -lc {quoted_script}"));
    }

    Ok(Some(argv))
}

pub(crate) fn ssh_argv(host: &HostEntry, interactive: bool) -> Result<Vec<String>> {
    validate_ssh_token(&host.ssh_target, "ssh_target")?;
    let destination = match &host.user {
        Some(user) => {
            validate_ssh_token(user, "ssh user")?;
            format!("{user}@{}", host.ssh_target)
        }
        None => host.ssh_target.clone(),
    };

    let mut argv = vec![
        "env".to_string(),
        "TERM=xterm-256color".to_string(),
        "ssh".to_string(),
        if interactive { "-t" } else { "-T" }.to_string(),
        "-o".to_string(),
        "ServerAliveInterval=15".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=3".to_string(),
        "-o".to_string(),
        "ConnectTimeout=5".to_string(),
    ];

    if !interactive {
        argv.extend(
            [
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oClearAllForwardings=yes",
            ]
            .map(String::from),
        );
    }
    if let Some(port) = host.port {
        argv.push("-p".to_string());
        argv.push(port.to_string());
    }

    argv.push("--".to_string());
    argv.push(destination);

    Ok(argv)
}

/// Format an argv list as a single POSIX shell command string suitable for
/// Ghostty's `config.command` field.
pub fn argv_to_command_string(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| -> String { arg.quoted(Bash) })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Rgb;
    use crate::discovery::HostSource;

    fn sample_remote(target: &str, mode: RemoteSessionMode) -> HostEntry {
        HostEntry {
            id: target.to_string(),
            label: target.to_string(),
            ssh_target: target.to_string(),
            user: None,
            port: None,
            is_local: false,
            online: true,
            os: Some("linux".to_string()),
            color: Rgb::new(0x34, 0xD3, 0x99),
            pinned: false,
            source: HostSource::Tailscale,
            session_mode: mode,
            custom_command: None,
        }
    }

    #[test]
    fn builds_auto_tmux_ssh_command_with_shell_fallback() {
        let cfg = VisorConfig::default();
        let host = sample_remote("jimi-hendnix", RemoteSessionMode::Tmux);
        let argv = build_host_argv(&host, &cfg).unwrap().unwrap();
        assert_eq!(argv[0], "env");
        assert_eq!(argv[2], "ssh");
        assert!(argv.contains(&"--".to_string()));
        assert!(argv.contains(&"jimi-hendnix".to_string()));
        let remote_cmd = argv.last().unwrap();
        assert!(remote_cmd.contains("tmux new-session -A -s"));
        assert!(remote_cmd.contains("exec"));
    }

    #[test]
    fn rejects_option_injection_in_target() {
        let cfg = VisorConfig::default();
        let host = sample_remote("-oProxyCommand=evil", RemoteSessionMode::Shell);
        assert!(build_host_argv(&host, &cfg).is_err());
    }

    #[test]
    fn supports_custom_session_override_for_extra_tabs() {
        let cfg = VisorConfig::default();
        let host = sample_remote("railbird-sf", RemoteSessionMode::Tmux);
        let argv = build_host_argv_with_session(&host, &cfg, Some("visor-tab-2"))
            .unwrap()
            .unwrap();
        let remote_cmd = argv.last().unwrap();
        assert!(remote_cmd.contains("visor-tab-2"));
        assert!(build_host_argv_with_session(&host, &cfg, Some(";rm -rf /")).is_err());
    }

    #[test]
    fn builds_auto_tmux_local_command_with_shell_fallback_and_shell_opt_out() {
        let cfg = VisorConfig::default();
        let mut local = sample_remote("railbird-sf", RemoteSessionMode::Tmux);
        local.is_local = true;
        local.source = HostSource::Local;

        let argv = build_host_argv(&local, &cfg).unwrap().unwrap();
        assert_eq!(&argv[..2], ["/bin/sh", "-lc"]);
        assert!(argv[2].contains("unset TMUX"));
        assert!(argv[2].contains("tmux new-session -A -s visor"));
        assert!(argv[2].contains("exec \"${SHELL:-/bin/sh}\" -l"));

        local.session_mode = RemoteSessionMode::Shell;
        assert_eq!(build_host_argv(&local, &cfg).unwrap(), None);
    }
}
