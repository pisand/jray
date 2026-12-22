//! The Jira operations behind each command.

use std::io::Read;
use std::path::PathBuf;

use serde::Serialize;
use serde_json::{Value, json};

use crate::config::{self, Resolved};
use crate::error::{Error, Kind, Result};
use crate::fields::{self, FieldMap};
use crate::http::Client;
use crate::{fsutil, jql, slim};

pub struct Ctx {
    pub resolved: Resolved,
    pub client: Client,
}

#[derive(Serialize)]
pub struct Search {
    pub issues: Vec<slim::Row>,
    pub jql: String,
    #[serde(rename = "nextPageToken", skip_serializing_if = "Option::is_none")]
    pub next_page_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

impl Search {
    pub fn has_more(&self) -> bool {
        self.next_page_token.is_some() || self.total.is_some_and(|t| t > self.issues.len() as u64)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    pub id: u64,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub name: String,
    pub status_ids: Vec<String>,
    pub status_names: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardConfig {
    pub id: u64,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub columns: Vec<Column>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimation_field: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sprint {
    pub id: u64,
    pub name: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board_id: Option<u64>,
}

fn string(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(String::from)
}

fn is_issue_key(key: &str) -> bool {
    key.split_once('-').is_some_and(|(project, number)| {
        project.len() >= 2
            && project.starts_with(|c: char| c.is_ascii_alphabetic())
            && project.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Accepts a key or a browse URL; returns the key and, for URLs, the host.
pub fn parse_issue(input: &str) -> Result<(String, Option<String>)> {
    let trimmed = input.trim();
    let (candidate, host) = if trimmed.contains("://") {
        let key =
            trimmed.split_once("/browse/").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default());
        (key.unwrap_or_default(), Some(config::host_of(trimmed)))
    } else {
        (trimmed, None)
    };
    if !is_issue_key(candidate) {
        return Err(Error::usage(format!("\"{input}\" is not a Jira issue key."))
            .hint("Expected something like DEV-1234, or a https://site.atlassian.net/browse/DEV-1234 URL."));
    }
    Ok((candidate.to_ascii_uppercase(), host))
}

impl Ctx {
    pub fn fields(&self, wanted: &[String]) -> Result<FieldMap> {
        fields::load(&self.client, &self.resolved.profile.email, wanted)
    }

    fn base_url(&self) -> &str {
        &self.client.base_url
    }

    pub fn issue_raw(&self, key: &str, extra: &[String], map: &FieldMap) -> Result<Value> {
        let mut wanted: Vec<&str> = slim::DETAIL_FIELDS.to_vec();
        let special = [&map.sprint, &map.epic_link];
        wanted.extend(special.into_iter().flatten().map(String::as_str));
        wanted.extend(map.story_points.iter().map(String::as_str));
        wanted.extend(extra.iter().map(|name| map.id_for(name)));
        self.client
            .get(&format!("/rest/api/3/issue/{key}"), &[("fields", wanted.join(",")), ("expand", "names".into())])
    }

    fn row_fields<'a>(&self, map: &'a FieldMap) -> Vec<&'a str> {
        let mut wanted: Vec<&str> = slim::ROW_FIELDS.to_vec();
        wanted.extend(map.story_points.iter().map(String::as_str));
        wanted
    }

    pub fn search_pages(&self, jql: &str, limit: usize, all: bool, map: &FieldMap) -> Result<Vec<Value>> {
        let fields = self.row_fields(map);
        let mut pages = Vec::new();
        let mut collected = 0;
        let mut token: Option<String> = None;
        loop {
            let mut body = json!({
                "jql": jql,
                "fields": fields,
                "maxResults": (limit - collected).min(100),
            });
            if let Some(token) = &token {
                body["nextPageToken"] = json!(token);
            }
            let page = self.client.post("/rest/api/3/search/jql", &body)?;
            let count = page["issues"].as_array().map_or(0, Vec::len);
            collected += count;
            token = string(&page["nextPageToken"]);
            let done = token.is_none() || page["isLast"] == true || count == 0;
            pages.push(page);
            if !all || done || collected >= limit {
                return Ok(pages);
            }
        }
    }

    pub fn search(&self, jql: String, limit: usize, all: bool) -> Result<Search> {
        let map = self.fields(&[])?;
        let pages = self.search_pages(&jql, limit, all, &map)?;
        let last = pages.last();
        Ok(Search {
            next_page_token: last.filter(|p| p["isLast"] != true).and_then(|p| string(&p["nextPageToken"])),
            total: last.and_then(|p| p["total"].as_u64()),
            issues: pages
                .iter()
                .flat_map(|p| p["issues"].as_array().into_iter().flatten())
                .take(limit)
                .map(|raw| slim::row(raw, self.base_url(), &map))
                .collect(),
            jql,
        })
    }

    pub fn boards(&self, project: Option<&str>, name: Option<&str>, limit: usize) -> Result<Vec<Board>> {
        let mut query = Vec::new();
        query.extend(project.map(|p| ("projectKeyOrId", p.to_string())));
        query.extend(name.map(|n| ("name", n.to_string())));
        let (boards, _) = self.client.paginate("/rest/agile/1.0/board", &query, "values", limit, true)?;
        Ok(boards
            .iter()
            .map(|b| Board {
                id: b["id"].as_u64().unwrap_or_default(),
                name: string(&b["name"]).unwrap_or_default(),
                kind: string(&b["type"]).unwrap_or_default(),
                project_key: string(&b["location"]["projectKey"]),
                project_name: string(&b["location"]["projectName"]),
            })
            .collect())
    }

    pub fn board_config(&self, id: u64) -> Result<BoardConfig> {
        let config = self.client.get(&format!("/rest/agile/1.0/board/{id}/configuration"), &[])?;
        // Status names are a nicety: without them, columns show ids.
        let statuses = self.client.get("/rest/api/3/status", &[]).unwrap_or_default();
        let name_of = |id: &str| {
            statuses.as_array()?.iter().find(|s| s["id"].as_str() == Some(id)).and_then(|s| string(&s["name"]))
        };
        let columns = config["columnConfig"]["columns"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|column| {
                let status_ids: Vec<String> =
                    column["statuses"].as_array().into_iter().flatten().filter_map(|s| string(&s["id"])).collect();
                Column {
                    name: string(&column["name"]).unwrap_or_default(),
                    status_names: status_ids.iter().filter_map(|id| name_of(id)).collect(),
                    status_ids,
                }
            })
            .collect();
        Ok(BoardConfig {
            id: config["id"].as_u64().unwrap_or(id),
            name: string(&config["name"]).unwrap_or_else(|| format!("Board {id}")),
            kind: string(&config["type"]).unwrap_or_else(|| "unknown".into()),
            columns,
            filter_id: string(&config["filter"]["id"]),
            estimation_field: string(&config["estimation"]["field"]["displayName"]),
        })
    }

    fn agile_issues(&self, path: &str, clauses: Vec<String>, label: String, limit: usize) -> Result<Search> {
        let map = self.fields(&[])?;
        let jql = clauses.join(" AND ");
        let mut query = vec![("fields", self.row_fields(&map).join(","))];
        if !jql.is_empty() {
            query.push(("jql", jql.clone()));
        }
        let (issues, total) = self.client.paginate(path, &query, "issues", limit, true)?;
        Ok(Search {
            issues: issues.iter().map(|raw| slim::row(raw, self.base_url(), &map)).collect(),
            jql: if jql.is_empty() { label } else { jql },
            next_page_token: None,
            total,
        })
    }

    fn issue_clauses(assignee: Option<&str>, extra: Option<&str>) -> Vec<String> {
        let mut clauses = Vec::new();
        clauses.extend(assignee.map(|a| jql::assignee_clause("assignee", a)));
        clauses.extend(extra.map(str::trim).filter(|j| !j.is_empty()).map(|j| format!("({j})")));
        clauses
    }

    pub fn board_issues(
        &self,
        id: u64,
        column: Option<&str>,
        assignee: Option<&str>,
        extra: Option<&str>,
        backlog: bool,
        limit: usize,
    ) -> Result<Search> {
        let mut clauses = Vec::new();
        if let Some(wanted) = column {
            let config = self.board_config(id)?;
            let column = find_column(&config, wanted)?;
            if !column.status_names.is_empty() && column.status_names.len() == column.status_ids.len() {
                clauses.push(format!("status IN {}", jql::quote_list(&column.status_names)));
            } else if !column.status_ids.is_empty() {
                clauses.push(format!("status IN ({})", column.status_ids.join(", ")));
            } else {
                return Err(Error::new(Kind::NotFound, format!("Column \"{}\" maps to no statuses.", column.name)));
            }
        }
        clauses.extend(Self::issue_clauses(assignee, extra));
        let suffix = if backlog { "backlog" } else { "issue" };
        let label = format!("board {id}{}", if backlog { " backlog" } else { "" });
        self.agile_issues(&format!("/rest/agile/1.0/board/{id}/{suffix}"), clauses, label, limit)
    }

    pub fn sprint_issues(&self, id: u64, assignee: Option<&str>, extra: Option<&str>, limit: usize) -> Result<Search> {
        let clauses = Self::issue_clauses(assignee, extra);
        self.agile_issues(&format!("/rest/agile/1.0/sprint/{id}/issue"), clauses, format!("sprint {id}"), limit)
    }

    pub fn sprints(&self, board: u64, state: Option<&str>, limit: usize) -> Result<Vec<Sprint>> {
        let query: Vec<(&str, String)> = state.map(|s| ("state", s.to_string())).into_iter().collect();
        let path = format!("/rest/agile/1.0/board/{board}/sprint");
        let (sprints, _) = self.client.paginate(&path, &query, "values", limit, true)?;
        Ok(sprints
            .iter()
            .map(|s| Sprint {
                id: s["id"].as_u64().unwrap_or_default(),
                name: string(&s["name"]).unwrap_or_default(),
                state: string(&s["state"]).unwrap_or_default(),
                start_date: string(&s["startDate"]),
                end_date: string(&s["endDate"]),
                complete_date: string(&s["completeDate"]),
                goal: string(&s["goal"]),
                board_id: s["originBoardId"].as_u64(),
            })
            .collect())
    }

    /// Saves into jray's own cache folder only, so it can never overwrite the user's files.
    pub fn download_attachment(&self, id: u64) -> Result<(PathBuf, u64, Option<String>)> {
        let meta = self.client.get(&format!("/rest/api/3/attachment/{id}"), &[])?;
        let name = safe_filename(meta["filename"].as_str().unwrap_or_default());
        let (content_type, mut reader) = self.client.download(&format!("/rest/api/3/attachment/content/{id}"))?;

        let dir = config::cache_dir().join("attachments").join(&self.resolved.name).join(id.to_string());
        fsutil::private_dir(&dir)?;
        let path = dir.join(&name);
        // Sanitized names never start with a dot, so this cannot collide with a real attachment.
        let tmp = dir.join(format!(".{}.part", std::process::id()));
        let mut file = fsutil::private_file().create(true).truncate(true).open(&tmp)?;
        let bytes = copy(&mut reader, &mut file).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        std::fs::rename(&tmp, &path)?;
        Ok((path, bytes, content_type))
    }
}

fn copy(reader: &mut impl Read, file: &mut std::fs::File) -> Result<u64> {
    std::io::copy(reader, file).map_err(|e| Error::new(Kind::Network, format!("Download failed: {e}")))
}

/// The name comes from whoever uploaded the file, so keep nothing that could leave the folder.
pub fn safe_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut clean: String =
        base.chars().map(|c| if c.is_alphanumeric() || " ._-()".contains(c) { c } else { '_' }).collect();
    // Trim from the front so the extension survives.
    while clean.len() > 200 {
        clean.remove(0);
    }
    // Windows silently drops trailing dots and spaces, and treats names like NUL.txt as devices.
    let clean = clean.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']);
    let stem = clean.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    match clean {
        "" => "file".into(),
        name if device => format!("_{name}"),
        name => name.into(),
    }
}

pub fn find_column<'a>(config: &'a BoardConfig, wanted: &str) -> Result<&'a Column> {
    let wanted_lower = wanted.trim().to_lowercase();
    if let Some(exact) = config.columns.iter().find(|c| c.name.trim().to_lowercase() == wanted_lower) {
        return Ok(exact);
    }
    let partial: Vec<&Column> =
        config.columns.iter().filter(|c| c.name.to_lowercase().contains(&wanted_lower)).collect();
    if let [only] = partial.as_slice() {
        return Ok(only);
    }
    let names: Vec<&str> = config.columns.iter().map(|c| c.name.as_str()).collect();
    Err(Error::new(Kind::NotFound, format!("Board {} has no column matching \"{wanted}\".", config.id))
        .hint(format!("Available columns: {}", names.join(", "))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_keys_and_urls() {
        assert_eq!(parse_issue(" dev-12 ").unwrap(), ("DEV-12".into(), None));
        assert_eq!(
            parse_issue("https://X.atlassian.net/browse/DEV-1?a=b").unwrap(),
            ("DEV-1".into(), Some("x.atlassian.net".into()))
        );
        for bad in ["DEV", "1-2", "DEV-1/../x", "https://x.net/issues/DEV-1"] {
            assert!(parse_issue(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hostile_filenames_stay_inside_the_folder() {
        assert_eq!(safe_filename("../../.zshrc"), "zshrc");
        assert_eq!(safe_filename("a\\b\\c\n.pdf"), "c_.pdf");
        assert_eq!(safe_filename(".."), "file");
        assert_eq!(safe_filename("nul.txt"), "_nul.txt");
        assert_eq!(safe_filename("report. . "), "report");
        assert!(safe_filename(&format!("{}.png", "é".repeat(300))).ends_with(".png"));
    }
}
