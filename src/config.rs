//! Profiles (one login per Jira site) and directory links (which profile a folder uses).
//! Nothing is read from project repositories, so a repo can never redirect a token.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub base_url: String,
    pub email: String,
    pub api_token: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Link {
    pub profile: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<u64>,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Config {
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    pub links: BTreeMap<PathBuf, Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Link>,
}

/// Credentials and defaults taken from `JIRA_*` variables.
#[derive(Default)]
pub struct Env {
    pub profile: Option<Profile>,
    pub project: Option<String>,
    pub board: Option<u64>,
}

#[derive(Debug)]
pub struct Resolved {
    pub name: String,
    pub profile: Profile,
    /// Why this profile was chosen, shown by `doctor`.
    pub source: String,
    pub project: Option<String>,
    pub board: Option<u64>,
}

const ENV: &str = "env";

fn dir_from(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => home().join(fallback),
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

pub fn config_path() -> PathBuf {
    dir_from("XDG_CONFIG_HOME", ".config").join("jray/config.json")
}

pub fn cache_dir() -> PathBuf {
    dir_from("XDG_CACHE_HOME", ".cache").join("jray")
}

pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase()
}

pub fn normalize_base_url(value: &str) -> Result<String> {
    let url = value.trim().trim_end_matches('/');
    let local = |host: &str| matches!(host.split(':').next(), Some("127.0.0.1" | "localhost"));
    // Plain http would send the token in clear text; allow it only for local mock servers.
    let ok = (url.starts_with("https://") && !host_of(url).is_empty())
        || (url.starts_with("http://") && local(&host_of(url)));
    if !ok || host_of(url).contains('@') {
        return Err(Error::config(format!("Invalid base URL: {url}"))
            .hint("Use the full site URL, e.g. https://your-site.atlassian.net"));
    }
    Ok(url.to_string())
}

pub fn valid_profile_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name != ENV
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(Error::usage(format!("Invalid profile name \"{name}\"."))
            .hint("Use letters, digits, - and _ (\"env\" is reserved)."))
    }
}

pub fn env_from_process() -> Result<Env> {
    let var = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let profile = match (var("JIRA_BASE_URL"), var("JIRA_EMAIL"), var("JIRA_API_TOKEN")) {
        (Some(url), Some(email), Some(api_token)) => {
            Some(Profile { base_url: normalize_base_url(&url)?, email, api_token })
        }
        _ => None,
    };
    Ok(Env {
        profile,
        project: var("JIRA_DEFAULT_PROJECT"),
        board: var("JIRA_DEFAULT_BOARD").and_then(|v| v.parse().ok()),
    })
}

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(Error::config(format!("Could not read {}: {e}", path.display()))),
        };
        let config: Config = serde_json::from_str(&text).map_err(|e| {
            // serde's message can quote file content, which may include a token.
            Error::config(format!("Malformed config at {} (line {})", path.display(), e.line()))
        })?;
        for name in config.profiles.keys() {
            valid_profile_name(name)?;
        }
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let text = serde_json::to_string_pretty(self).map_err(|e| Error::config(e.to_string()))?;
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        file.write_all(format!("{text}\n").as_bytes())?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    /// The link whose folder is the closest ancestor of `cwd`.
    pub fn link_for(&self, cwd: &Path) -> Option<(&Path, &Link)> {
        self.links
            .iter()
            .filter(|(dir, _)| cwd.starts_with(dir))
            .max_by_key(|(dir, _)| dir.components().count())
            .map(|(dir, link)| (dir.as_path(), link))
    }
}

/// Precedence: browse-URL host > `--profile` > directory link > environment > default > only profile.
pub fn resolve(config: &Config, env: &Env, flag: Option<&str>, url_host: Option<&str>, cwd: &Path) -> Result<Resolved> {
    let link = config.link_for(cwd);
    let get = |name: &str| -> Option<&Profile> {
        if name == ENV { env.profile.as_ref() } else { config.profiles.get(name) }
    };
    let matches_host = |name: &str| {
        url_host.is_none_or(|host| get(name).is_some_and(|p| host_of(&p.base_url) == host))
    };

    let mut preferred: Vec<(&str, String)> = Vec::new();
    if let Some((dir, link)) = link {
        preferred.push((&link.profile, format!("linked folder {}", dir.display())));
    }
    if env.profile.is_some() {
        preferred.push((ENV, "JIRA_* environment variables".into()));
    }
    if let Some(default) = &config.default {
        preferred.push((&default.profile, "global default".into()));
    }

    let (name, source) = if let Some(flag) = flag {
        if get(flag).is_none() {
            return Err(unknown(config, flag));
        }
        if !matches_host(flag) {
            return Err(Error::usage(format!(
                "--profile {flag} does not match the URL host {}.",
                url_host.unwrap_or_default()
            )));
        }
        (flag.to_string(), "--profile".to_string())
    } else if let Some(host) = url_host {
        if let Some((name, why)) = preferred.into_iter().find(|(name, _)| matches_host(name)) {
            (name.to_string(), why)
        } else {
            let found: Vec<&String> = config.profiles.keys().filter(|name| matches_host(name)).collect();
            match found.as_slice() {
                [only] => (only.to_string(), "URL host".to_string()),
                [] => {
                    return Err(Error::config(format!("No profile for {host}."))
                        .hint("Add one with `jray auth add <name>`."));
                }
                _ => {
                    return Err(Error::config(format!("Several profiles use {host}."))
                        .hint("Choose one with --profile."));
                }
            }
        }
    } else if let Some((name, why)) = preferred.into_iter().next() {
        (name.to_string(), why)
    } else {
        match config.profiles.len() {
            1 => (config.profiles.keys().next().cloned().unwrap_or_default(), "only profile".into()),
            0 => {
                return Err(Error::config("No Jira credentials found.").hint(
                    "Run `jray auth add <name>`, or set JIRA_BASE_URL, JIRA_EMAIL and JIRA_API_TOKEN.",
                ));
            }
            _ => {
                return Err(Error::config("Several profiles exist and this folder is not linked to one.")
                    .hint("Run `jray link <profile>` here, or pass --profile."));
            }
        }
    };

    let profile = get(&name).ok_or_else(|| unknown(config, &name))?.clone();
    let profile = Profile { base_url: normalize_base_url(&profile.base_url)?, ..profile };

    let (project, board) = if name == ENV {
        (env.project.clone(), env.board)
    } else {
        link.map(|(_, l)| l)
            .filter(|l| l.profile == name)
            .or_else(|| config.default.as_ref().filter(|d| d.profile == name))
            .map(|l| (l.project.clone(), l.board))
            .unwrap_or_default()
    };

    Ok(Resolved { name, profile, source, project, board })
}

fn unknown(config: &Config, name: &str) -> Error {
    let known: Vec<&str> = config.profiles.keys().map(String::as_str).collect();
    Error::config(format!("Unknown profile \"{name}\""))
        .hint(format!("Configured profiles: {}", if known.is_empty() { "(none)".into() } else { known.join(", ") }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(host: &str) -> Profile {
        Profile { base_url: format!("https://{host}"), email: "a@b.c".into(), api_token: "t".into() }
    }

    fn link(profile: &str, project: &str) -> Link {
        Link { profile: profile.into(), project: Some(project.into()), board: Some(1) }
    }

    fn config() -> Config {
        let mut config = Config::default();
        config.profiles.insert("work".into(), profile("work.atlassian.net"));
        config.profiles.insert("client".into(), profile("client.atlassian.net"));
        config.links.insert("/code".into(), link("work", "DEV"));
        config.links.insert("/code/acme".into(), link("client", "ACME"));
        config
    }

    fn pick(config: &Config, env: &Env, flag: Option<&str>, host: Option<&str>, cwd: &str) -> Result<Resolved> {
        resolve(config, env, flag, host, Path::new(cwd))
    }

    #[test]
    fn closest_linked_folder_wins() {
        let r = pick(&config(), &Env::default(), None, None, "/code/acme/app").unwrap();
        assert_eq!((r.name.as_str(), r.project.as_deref()), ("client", Some("ACME")));
        let r = pick(&config(), &Env::default(), None, None, "/code/acme-other").unwrap();
        assert_eq!(r.name, "work");
    }

    #[test]
    fn never_guesses_between_organisations() {
        let error = pick(&config(), &Env::default(), None, None, "/tmp").unwrap_err();
        assert_eq!(error.exit_code(), 2);
    }

    #[test]
    fn url_host_beats_the_folder_and_rejects_mismatches() {
        let c = config();
        let env = Env::default();
        let r = pick(&c, &env, None, Some("client.atlassian.net"), "/code").unwrap();
        // The folder's project belongs to the other organisation, so it is not carried over.
        assert_eq!((r.name.as_str(), r.project), ("client", None));
        assert!(pick(&c, &env, None, Some("evil.example.com"), "/code").is_err());
        assert!(pick(&c, &env, Some("work"), Some("client.atlassian.net"), "/code").is_err());
    }

    #[test]
    fn link_beats_environment_which_beats_default() {
        let mut c = config();
        c.default = Some(link("client", "DEF"));
        let env = Env { profile: Some(profile("env.atlassian.net")), project: Some("E".into()), board: None };
        assert_eq!(pick(&c, &env, None, None, "/code").unwrap().name, "work");
        assert_eq!(pick(&c, &env, None, None, "/tmp").unwrap().project.as_deref(), Some("E"));
        assert_eq!(pick(&c, &Env::default(), None, None, "/tmp").unwrap().project.as_deref(), Some("DEF"));
        assert_eq!(pick(&c, &env, Some("client"), None, "/code").unwrap().name, "client");
    }

    #[test]
    fn refuses_cleartext_remote_urls() {
        assert!(normalize_base_url("http://x.atlassian.net").is_err());
        assert!(normalize_base_url("http://127.0.0.1:80/").is_ok());
    }
}
