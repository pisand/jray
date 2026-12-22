//! Commands that manage profiles, folder links and the agent skill.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;

use crate::config::{self, Config, Link, Profile};
use crate::error::{Error, Result};

const SKILL: &str = include_str!("../skill/SKILL.md");

fn ask(label: &str, current: Option<&str>) -> Result<String> {
    match current {
        Some(current) => print!("{label} [{current}]: "),
        None => print!("{label}: "),
    }
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let line = line.trim();
    Ok(if line.is_empty() { current.unwrap_or_default().to_string() } else { line.to_string() })
}

pub fn auth_add(name: &str) -> Result<()> {
    config::valid_profile_name(name)?;
    if !std::io::stdin().is_terminal() {
        return Err(Error::usage("`jray auth add` needs an interactive terminal.")
            .hint("Elsewhere, set JIRA_BASE_URL, JIRA_EMAIL and JIRA_API_TOKEN."));
    }
    let path = config::config_path();
    let mut file = Config::load(&path)?;
    let current = file.profiles.get(name).cloned();

    println!("Create an API token at https://id.atlassian.com/manage-profile/security/api-tokens\n");
    let url = ask("Jira base URL (https://you.atlassian.net)", current.as_ref().map(|p| p.base_url.as_str()))?;
    let base_url = config::normalize_base_url(&url)?;
    let email = ask("Atlassian account email", current.as_ref().map(|p| p.email.as_str()))?;
    let keep = if current.is_some() { " (Enter keeps the current one)" } else { "" };
    let mut api_token = rpassword::prompt_password(format!("API token, hidden{keep}: "))?.trim().to_string();
    if api_token.is_empty()
        && let Some(current) = current
    {
        // A kept token must not follow the profile to a different site.
        if config::host_of(&current.base_url) != config::host_of(&base_url) {
            return Err(Error::config("The site changed, so enter the token again."));
        }
        api_token = current.api_token;
    }
    if email.is_empty() || api_token.is_empty() {
        return Err(Error::config("Base URL, email and API token are all required."));
    }

    file.profiles.insert(name.into(), Profile { base_url, email, api_token });
    file.save(&path)?;
    println!("\nSaved profile \"{name}\" to {}.", path.display());
    println!("Next: `cd <project> && jray link {name} --project KEY`, then `jray doctor`.");
    Ok(())
}

pub fn auth_list() -> Result<String> {
    let file = Config::load(&config::config_path())?;
    let mut lines = Vec::new();
    for (name, p) in &file.profiles {
        lines.push(format!("{name}\t{}\t{}", p.base_url, p.email));
    }
    for (dir, link) in &file.links {
        lines.push(format!("link\t{}\t{}", dir.display(), describe(link)));
    }
    if let Some(default) = &file.default {
        lines.push(format!("default\t{}", describe(default)));
    }
    if lines.is_empty() {
        lines.push("No profiles. Run `jray auth add <name>`.".into());
    }
    Ok(lines.join("\n"))
}

fn describe(link: &Link) -> String {
    let project = link.project.as_ref().map(|p| format!(" project={p}")).unwrap_or_default();
    let board = link.board.map(|b| format!(" board={b}")).unwrap_or_default();
    format!("{}{project}{board}", link.profile)
}

pub fn auth_remove(name: &str) -> Result<String> {
    let path = config::config_path();
    let mut file = Config::load(&path)?;
    if file.profiles.remove(name).is_none() {
        return Err(Error::config(format!("Unknown profile \"{name}\"")));
    }
    file.links.retain(|_, link| link.profile != name);
    file.default = file.default.filter(|d| d.profile != name);
    file.save(&path)?;
    Ok(format!("Removed profile \"{name}\" and its links."))
}

fn current_dir() -> Result<PathBuf> {
    Ok(std::env::current_dir()?.canonicalize()?)
}

pub fn link(profile: &str, project: Option<String>, board: Option<u64>, global: bool) -> Result<String> {
    let path = config::config_path();
    let mut file = Config::load(&path)?;
    if !file.profiles.contains_key(profile) {
        return Err(Error::config(format!("Unknown profile \"{profile}\""))
            .hint(format!("Create it with `jray auth add {profile}`.")));
    }
    let entry = Link { profile: profile.into(), project, board };
    let summary = describe(&entry);
    let target = if global {
        file.default = Some(entry);
        "Global default".to_string()
    } else {
        let dir = current_dir()?;
        let shown = dir.display().to_string();
        file.links.insert(dir, entry);
        shown
    };
    file.save(&path)?;
    Ok(format!("{target} -> {summary}"))
}

pub fn unlink(global: bool) -> Result<String> {
    let path = config::config_path();
    let mut file = Config::load(&path)?;
    let removed = if global {
        file.default.take().is_some()
    } else {
        file.links.remove(&current_dir()?).is_some()
    };
    if !removed {
        return Err(Error::config("Nothing is linked here.").hint("`jray auth list` shows all links."));
    }
    file.save(&path)?;
    Ok("Unlinked.".into())
}

pub fn skill_install() -> Result<String> {
    let home = config::home();
    // (root that must already exist, skills directory); ~/.agents is shared by several harnesses.
    let targets = [
        (None, ".agents/skills"),
        (Some(".claude"), ".claude/skills"),
        (Some(".config/opencode"), ".config/opencode/skills"),
    ];
    let mut lines = Vec::new();
    for (root, skills) in targets {
        if root.is_some_and(|r| !home.join(r).is_dir()) {
            continue;
        }
        let file = home.join(skills).join("jray/SKILL.md");
        std::fs::create_dir_all(file.parent().unwrap_or(&home))?;
        // Replace a symlink itself rather than writing through it.
        if file.is_symlink() {
            std::fs::remove_file(&file)?;
        }
        std::fs::write(&file, SKILL)?;
        lines.push(format!("Installed {}", file.display()));
    }
    Ok(lines.join("\n"))
}
