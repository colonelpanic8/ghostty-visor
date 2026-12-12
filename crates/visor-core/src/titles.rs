use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::Session;

type Labels = BTreeMap<String, String>;

#[derive(Default)]
pub struct Titles {
    path: Option<PathBuf>,
    labels: Labels,
}

impl Titles {
    pub fn load(config_path: Option<&Path>) -> Self {
        let path = config_path.map(|path| path.with_extension("titles.toml"));
        let labels = match path.as_deref().map(read_labels).transpose() {
            Ok(labels) => labels.unwrap_or_default(),
            Err(err) => {
                eprintln!("ghostty-visor: could not read titles: {err}");
                Labels::default()
            }
        };
        Self { path, labels }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.labels.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: String, title: Option<String>) -> Result<()> {
        if let Some(path) = &self.path {
            self.labels = read_labels(path)?;
        }
        if let Some(title) = title {
            self.labels.insert(key, title);
        } else {
            self.labels.remove(&key);
        }
        if let Some(path) = &self.path {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let temp = path.with_extension(format!("{}.tmp", std::process::id()));
            fs::write(&temp, toml::to_string(&self.labels)?)?;
            fs::rename(temp, path)?;
        }
        Ok(())
    }
}

fn read_labels(path: &Path) -> Result<Labels> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(toml::from_str(&raw)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Labels::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn title_key(host: &str, pinned: bool, session: Option<&Session>) -> Option<String> {
    if pinned {
        Some(format!("host:{host}"))
    } else {
        session.map(|s| format!("{}:{host}:{}", s.kind(), s.name()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_are_scoped_and_resettable_after_reopening() {
        let dir = std::env::temp_dir().join(format!("visor-titles-{}", std::process::id()));
        let cfg = dir.join("config.toml");
        let tmux = Session::Tmux("work".into());
        let key = title_key("dev", false, Some(&tmux)).unwrap();
        let mut titles = Titles::load(Some(&cfg));
        titles.set(key.clone(), Some("My build".into())).unwrap();
        let mut reopened = Titles::load(Some(&cfg));
        assert_eq!(reopened.get(&key), Some("My build"));
        for other in [
            title_key("prod", false, Some(&tmux)),
            title_key("dev", true, Some(&tmux)),
            title_key("dev", false, Some(&Session::Zellij("work".into()))),
        ] {
            assert_eq!(reopened.get(&other.unwrap()), None);
        }
        assert_eq!(title_key("dev", false, None), None);
        reopened.set(key.clone(), None).unwrap();
        assert_eq!(Titles::load(Some(&cfg)).get(&key), None);
        fs::remove_file(cfg.with_extension("titles.toml")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
