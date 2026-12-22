//! Custom-field ids differ per site. The field list is cached on disk for a day.

use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use crate::config;
use crate::error::Result;
use crate::http::Client;

const TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
pub struct FieldMap {
    pub id_to_name: HashMap<String, String>,
    /// Lowercased name to id.
    name_to_id: HashMap<String, String>,
    pub sprint: Option<String>,
    /// Company-managed and team-managed projects use different fields on the same site.
    pub story_points: Vec<String>,
    pub epic_link: Option<String>,
    pub rank: Option<String>,
}

impl FieldMap {
    fn parse(list: &Value) -> FieldMap {
        let mut map = FieldMap::default();
        for field in list.as_array().into_iter().flatten() {
            let (Some(id), Some(name)) = (field["id"].as_str(), field["name"].as_str()) else {
                continue;
            };
            let lower = name.to_lowercase();
            map.id_to_name.insert(id.into(), name.into());
            map.name_to_id.insert(lower.clone(), id.into());
            match field["schema"]["custom"].as_str() {
                Some("com.pyxis.greenhopper.jira:gh-sprint") => map.sprint = Some(id.into()),
                Some("com.pyxis.greenhopper.jira:gh-epic-link") => map.epic_link = Some(id.into()),
                Some("com.pyxis.greenhopper.jira:gh-lexo-rank") => {
                    map.rank.get_or_insert_with(|| id.into());
                }
                _ => {}
            }
            if field["custom"] == true
                && ["story points", "story point estimate", "story point"].contains(&lower.as_str())
            {
                map.story_points.push(id.into());
            }
        }
        map
    }

    fn knows(&self, name_or_id: &str) -> bool {
        self.id_to_name.contains_key(name_or_id) || self.name_to_id.contains_key(&name_or_id.to_lowercase())
    }

    pub fn id_for<'a>(&'a self, name_or_id: &'a str) -> &'a str {
        self.name_to_id.get(&name_or_id.to_lowercase()).map_or(name_or_id, String::as_str)
    }
}

fn cache_file(client: &Client, account: &str) -> PathBuf {
    let key: String = format!("{}_{account}", config::host_of(&client.base_url))
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '_' })
        .collect();
    config::cache_dir().join("fields").join(format!("{key}.json"))
}

/// `wanted` are field names the user asked for: an unknown one forces a refetch.
pub fn load(client: &Client, account: &str, wanted: &[String]) -> Result<FieldMap> {
    let path = cache_file(client, account);
    let fresh = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < TTL);
    if fresh
        && let Some(list) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok())
    {
        let map = FieldMap::parse(&list);
        if wanted.iter().all(|w| map.knows(w)) {
            return Ok(map);
        }
    }
    let list = client.get("/rest/api/3/field", &[])?;
    // Best effort: a read-only home directory must not break reading tickets.
    let _ = write_cache(&path, &list);
    Ok(FieldMap::parse(&list))
}

fn write_cache(path: &std::path::Path, list: &Value) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    file.write_all(list.to_string().as_bytes())?;
    std::fs::rename(tmp, path)
}
