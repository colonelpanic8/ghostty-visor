use std::process::{Command, Stdio};

use anyhow::{Result, ensure};

use crate::{HostEntry, RemoteSessionMode, VisorConfig, ssh::ssh_argv};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Session {
    Tmux(String),
    Zellij(String),
}

impl Session {
    pub fn name(&self) -> &str {
        match self {
            Self::Tmux(name) | Self::Zellij(name) => name,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Tmux(_) => "tmux",
            Self::Zellij(_) => "zellij",
        }
    }

    pub fn for_host(host: &HostEntry, config: &VisorConfig, name: Option<&str>) -> Option<Self> {
        if host
            .custom_command
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return None;
        }
        match host.session_mode {
            RemoteSessionMode::Tmux => {
                Some(Self::Tmux(name.unwrap_or(&config.tmux_session_name).into()))
            }
            RemoteSessionMode::Zellij => Some(Self::Zellij(
                name.unwrap_or(&config.zellij_session_name).into(),
            )),
            RemoteSessionMode::Shell => None,
        }
    }

    fn valid(&self) -> bool {
        let name = self.name();
        !name.is_empty()
            && !name.starts_with('-')
            && !name.chars().any(char::is_control)
            && (!matches!(self, Self::Zellij(_)) || !name.contains(['/', ':']))
    }

    pub fn attach_argv(&self, host: &HostEntry) -> Result<Vec<String>> {
        ensure!(self.valid(), "invalid session name");
        let args = match self {
            Self::Tmux(name) => vec![
                "tmux".into(),
                "attach-session".into(),
                "-t".into(),
                format!("={name}"),
            ],
            Self::Zellij(name) => vec!["zellij".into(), "attach".into(), name.clone()],
        };
        if host.is_local {
            return Ok(args);
        }

        let mut argv = ssh_argv(host, true)?;
        let args = args
            .iter()
            .map(|arg| quote(arg))
            .collect::<Vec<_>>()
            .join(" ");
        argv.push(remote_command(&format!("exec {args}")));
        Ok(argv)
    }
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn remote_command(script: &str) -> String {
    let script = format!(
        r#"PATH="$PATH:/opt/homebrew/bin:/usr/local/bin:/run/current-system/sw/bin"; {script}"#
    );
    format!("sh -lc {}", quote(&script))
}

const LIST: &str = r#"
tmux list-sessions -F 'tmux #{session_name}' 2>/dev/null
zellij list-sessions --short --no-formatting 2>/dev/null | sed 's/^/zellij /'
"#;

fn parse_sessions(output: &str) -> Vec<Session> {
    let mut sessions = Vec::new();
    for line in output.lines() {
        let session = match line.split_once(' ') {
            Some(("tmux", name)) => Session::Tmux(name.into()),
            Some(("zellij", name)) => Session::Zellij(name.into()),
            _ => continue,
        };
        if session.valid() && !sessions.contains(&session) {
            sessions.push(session);
        }
    }
    sessions
}

pub fn list_sessions(host: &HostEntry) -> Result<Vec<Session>> {
    let mut command = Command::new("timeout");
    command.args(["-k", "1", "8"]);
    if host.is_local {
        command.args(["/bin/sh", "-c", LIST]);
    } else {
        command
            .args(ssh_argv(host, false)?)
            .arg(remote_command(LIST));
    }
    let output = command.stdin(Stdio::null()).output()?;
    ensure!(
        output.status.success(),
        "Could not list sessions on {}",
        host.label
    );
    Ok(parse_sessions(&String::from_utf8(output.stdout)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_host_list;

    #[test]
    fn distinguishes_multiplexers_and_ignores_noise_and_unsafe_targets() {
        let sessions = parse_sessions(
            "welcome\ntmux work tree\ntmux work tree\nzellij work tree\ntmux \nzellij --help\nzellij https://example.com\ntmux bad\tname\n",
        );
        assert_eq!(
            sessions,
            [
                Session::Tmux("work tree".into()),
                Session::Zellij("work tree".into())
            ]
        );
    }

    #[test]
    fn selects_exact_session_without_creating_it() {
        let hosts = build_host_list(&VisorConfig::default(), None, &["dev".into()], "local");
        let session = Session::Tmux("work".into());
        assert_eq!(
            session.attach_argv(&hosts[0]).unwrap(),
            ["tmux", "attach-session", "-t", "=work"]
        );
        let mut remote = hosts[1].clone();
        remote.user = Some("me".into());
        remote.port = Some(2222);
        let args = Session::Zellij("dev".into()).attach_argv(&remote).unwrap();
        assert_eq!(
            &args[args.len() - 5..args.len() - 1],
            ["-p", "2222", "--", "me@dev"]
        );
        assert!(!args.last().unwrap().contains("--create"));
        assert!(Session::Zellij("-c".into()).attach_argv(&remote).is_err());
    }

    #[test]
    fn remote_names_survive_both_shells_literally() {
        let name = "Bob's $(echo nope) ; $HOME";
        let script = remote_command(&format!("printf %s {}", quote(name)));
        let out = Command::new("/bin/sh")
            .args(["-c", &script])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), name);
    }

    #[test]
    fn local_host_tracks_default_and_overridden_session_modes() {
        let mut cfg = VisorConfig::default();
        let hosts = build_host_list(&cfg, None, &[], "railbird-sf");
        assert_eq!(
            Session::for_host(&hosts[0], &cfg, None),
            Some(Session::Tmux("visor".into()))
        );
        assert_eq!(
            Session::for_host(&hosts[0], &cfg, Some("visor-tab-2")),
            Some(Session::Tmux("visor-tab-2".into()))
        );

        cfg.hosts.push(crate::HostOverride {
            id: "local".into(),
            session: Some(RemoteSessionMode::Shell),
            ..Default::default()
        });
        let hosts = build_host_list(&cfg, None, &[], "railbird-sf");
        assert_eq!(Session::for_host(&hosts[0], &cfg, None), None);
    }
}
