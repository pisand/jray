//! Projects raw Jira payloads onto the small shapes that get printed.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::adf;
use crate::fields::FieldMap;

pub const ROW_FIELDS: [&str; 7] = ["summary", "status", "issuetype", "assignee", "priority", "labels", "updated"];

pub const DETAIL_FIELDS: [&str; 19] = [
    "summary",
    "status",
    "issuetype",
    "assignee",
    "reporter",
    "priority",
    "labels",
    "components",
    "fixVersions",
    "created",
    "updated",
    "duedate",
    "resolution",
    "description",
    "parent",
    "subtasks",
    "issuelinks",
    "comment",
    "attachment",
];

#[derive(Serialize, Debug)]
pub struct Row {
    pub key: String,
    pub summary: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    pub labels: Vec<String>,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    #[serde(rename = "storyPoints", skip_serializing_if = "Option::is_none")]
    pub story_points: Option<Value>,
}

#[derive(Serialize)]
pub struct Comment {
    pub author: String,
    pub created: String,
    pub body: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
}

#[derive(Serialize)]
pub struct Linked {
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub key: String,
    pub url: String,
    pub summary: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    pub labels: Vec<String>,
    pub components: Vec<String>,
    pub fix_versions: Vec<String>,
    pub custom_fields: Map<String, Value>,
    pub subtasks: Vec<Linked>,
    pub links: Vec<Linked>,
    pub comments: Vec<Comment>,
    pub attachments: Vec<Attachment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reporter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duedate: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<Linked>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epic: Option<Linked>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub story_points: Option<Value>,
}

fn string(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(String::from)
}

fn first(value: &Value, keys: &[&str]) -> Option<String> {
    string(value).or_else(|| keys.iter().find_map(|k| string(&value[*k])))
}

fn name(value: &Value) -> Option<String> {
    first(value, &["name", "value", "displayName"])
}

fn person(value: &Value) -> Option<String> {
    first(value, &["displayName", "name", "emailAddress"])
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().to_string()
}

/// Jira sends 5.0 for five story points; print it as 5.
fn number(value: &Value) -> Value {
    match value.as_f64() {
        Some(f) if f.fract() == 0.0 && f.abs() < 9e15 => Value::from(f as i64),
        _ => value.clone(),
    }
}

fn points(fields: &Value, map: &FieldMap) -> Option<Value> {
    map.story_points.iter().find_map(|id| match &fields[id.as_str()] {
        value @ Value::Number(_) => Some(number(value)),
        Value::String(s) => s.parse::<f64>().ok().map(|f| number(&Value::from(f))),
        _ => None,
    })
}

fn labels(fields: &Value) -> Vec<String> {
    items(&fields["labels"]).iter().filter_map(string).collect()
}

fn browse(base_url: &str, key: &str) -> String {
    format!("{base_url}/browse/{key}")
}

pub fn row(issue: &Value, base_url: &str, map: &FieldMap) -> Row {
    let fields = &issue["fields"];
    let key = text(&issue["key"]);
    Row {
        summary: text(&fields["summary"]),
        kind: name(&fields["issuetype"]).unwrap_or_else(|| "Unknown".into()),
        status: name(&fields["status"]).unwrap_or_else(|| "Unknown".into()),
        labels: labels(fields),
        url: browse(base_url, &key),
        assignee: person(&fields["assignee"]),
        priority: name(&fields["priority"]),
        updated: string(&fields["updated"]),
        story_points: points(fields, map),
        key,
    }
}

/// Sprints arrive as objects, or on older sites as `...[name=Sprint 12,state=ACTIVE,...]` strings.
fn sprint_name(value: &Value) -> Option<String> {
    let list = match value {
        Value::Array(list) => list.as_slice(),
        other => std::slice::from_ref(other),
    };
    let part = |s: &str, key: &str| {
        let start = s.find(key)? + key.len();
        let rest = &s[start..];
        Some(rest[..rest.find([',', ']']).unwrap_or(rest.len())].to_string())
    };
    let parsed: Vec<(String, Option<String>)> = list
        .iter()
        .filter_map(|entry| match entry {
            Value::String(s) => Some((part(s, "name=")?, part(s, "state="))),
            _ => Some((string(&entry["name"])?, string(&entry["state"]))),
        })
        .collect();
    let active = parsed.iter().find(|(_, state)| state.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("active")));
    active.or_else(|| parsed.last()).map(|(name, _)| name.clone())
}

fn linked(key: &Value, fields: &Value) -> Linked {
    Linked {
        relation: None,
        key: text(key),
        summary: string(&fields["summary"]).map(|s| s.trim().to_string()),
        status: name(&fields["status"]),
        url: None,
    }
}

fn links(value: &Value) -> Vec<Linked> {
    items(value)
        .iter()
        .filter_map(|entry| {
            let (target, direction) = if entry["outwardIssue"].is_object() {
                (&entry["outwardIssue"], "outward")
            } else if entry["inwardIssue"].is_object() {
                (&entry["inwardIssue"], "inward")
            } else {
                return None;
            };
            let relation = string(&entry["type"][direction]).unwrap_or_else(|| "relates to".into());
            Some(Linked { relation: Some(relation), ..linked(&target["key"], &target["fields"]) })
        })
        .collect()
}

fn comments(value: &Value, base_url: &str, limit: usize) -> Vec<Comment> {
    let list = items(if value["comments"].is_array() { &value["comments"] } else { value });
    list[list.len().saturating_sub(limit)..]
        .iter()
        .map(|entry| Comment {
            author: person(&entry["author"]).unwrap_or_else(|| "Unknown".into()),
            created: text(&entry["created"]),
            body: adf::to_markdown(&entry["body"], base_url, adf::heading_offset(&entry["body"], 4)),
        })
        .filter(|c| !c.body.is_empty() || c.author != "Unknown")
        .collect()
}

fn attachments(value: &Value) -> Vec<Attachment> {
    items(value)
        .iter()
        .filter_map(|entry| {
            let id = match &entry["id"] {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return None,
            };
            Some(Attachment {
                id,
                filename: string(&entry["filename"]).unwrap_or_else(|| "file".into()),
                mime_type: string(&entry["mimeType"]),
                size: entry["size"].as_u64(),
                created: string(&entry["created"]),
            })
        })
        .collect()
}

/// Meaningful custom fields that are not already first-class properties; empty ones are dropped.
fn custom_fields(fields: &Value, map: &FieldMap) -> Map<String, Value> {
    let promoted = [&map.sprint, &map.epic_link, &map.rank];
    let mut out = Map::new();
    for (id, value) in fields.as_object().into_iter().flatten() {
        if !id.starts_with("customfield_")
            || map.story_points.contains(id)
            || promoted.iter().any(|p| p.as_deref() == Some(id))
        {
            continue;
        }
        let simplified = match value {
            Value::Null => continue,
            Value::Array(list) if list.is_empty() => continue,
            Value::Array(list) => {
                Value::Array(list.iter().map(|v| name(v).map_or_else(|| v.clone(), Value::from)).collect())
            }
            Value::Object(_) => match name(value) {
                Some(n) => n.into(),
                None if value["type"] == "doc" => adf::to_plain_text(value).into(),
                None => continue,
            },
            other => number(other),
        };
        out.insert(map.id_to_name.get(id).unwrap_or(id).clone(), simplified);
    }
    out
}

pub fn issue(raw: &Value, base_url: &str, map: &FieldMap, max_comments: usize) -> Issue {
    let fields = &raw["fields"];
    let key = text(&raw["key"]);
    let names = |v: &Value| items(v).iter().filter_map(name).collect();

    let parent = string(&fields["parent"]["key"]).map(|_| {
        let parent = &fields["parent"];
        Linked {
            status: None,
            summary: Some(text(&parent["fields"]["summary"])),
            ..linked(&parent["key"], &parent["fields"])
        }
    });
    let epic_link = map.epic_link.as_deref().and_then(|id| string(&fields[id]));
    let epic = match epic_link {
        Some(key) => Some(Linked { relation: None, key, summary: None, status: None, url: None }),
        None if name(&fields["parent"]["fields"]["issuetype"]).is_some_and(|t| t.to_lowercase().contains("epic")) => {
            parent.as_ref().map(|p| Linked {
                relation: None,
                key: p.key.clone(),
                summary: p.summary.clone(),
                status: None,
                url: None,
            })
        }
        None => None,
    };
    let description =
        adf::to_markdown(&fields["description"], base_url, adf::heading_offset(&fields["description"], 3));

    Issue {
        url: browse(base_url, &key),
        summary: text(&fields["summary"]),
        kind: name(&fields["issuetype"]).unwrap_or_else(|| "Unknown".into()),
        status: name(&fields["status"]).unwrap_or_else(|| "Unknown".into()),
        labels: labels(fields),
        components: names(&fields["components"]),
        fix_versions: names(&fields["fixVersions"]),
        custom_fields: custom_fields(fields, map),
        subtasks: items(&fields["subtasks"])
            .iter()
            .map(|s| {
                let mut sub = linked(&s["key"], &s["fields"]);
                sub.status.get_or_insert_with(|| "Unknown".into());
                sub.summary.get_or_insert_default();
                sub.url = Some(browse(base_url, &sub.key));
                sub
            })
            .collect(),
        links: links(&fields["issuelinks"]),
        comments: comments(&fields["comment"], base_url, max_comments),
        attachments: attachments(&fields["attachment"]),
        status_category: string(&fields["status"]["statusCategory"]["name"]),
        priority: name(&fields["priority"]),
        assignee: person(&fields["assignee"]),
        reporter: person(&fields["reporter"]),
        created: string(&fields["created"]),
        updated: string(&fields["updated"]),
        duedate: string(&fields["duedate"]),
        resolution: name(&fields["resolution"]),
        description: (!description.is_empty()).then_some(description),
        parent,
        epic,
        sprint: map.sprint.as_deref().and_then(|id| sprint_name(&fields[id])),
        story_points: points(fields, map),
        key,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[allow(clippy::field_reassign_with_default)] // a private field rules out struct syntax
    fn story_points_come_from_whichever_field_is_set() {
        let mut map = FieldMap::default();
        map.story_points = vec!["customfield_1".into(), "customfield_2".into()];
        let of = |fields: Value| row(&json!({"key": "A-1", "fields": fields}), "", &map).story_points;
        assert_eq!(of(json!({"customfield_1": null, "customfield_2": 5.0})), Some(json!(5)));
        assert_eq!(of(json!({"customfield_1": null})), None);
        assert_eq!(of(json!({"customfield_1": 0})), Some(json!(0)));
    }
}
