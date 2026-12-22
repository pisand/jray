//! Slim Markdown output.

use serde_json::Value;

use crate::jira::{Board, BoardConfig, Sprint};
use crate::slim::{Issue, Row};

fn short_date(value: &str) -> &str {
    match value.get(..10) {
        Some(date) if date.as_bytes()[4] == b'-' => date,
        _ => value,
    }
}

fn cell(value: Option<&str>) -> String {
    let text = value.unwrap_or("—").replace('|', "\\|");
    text.split(['\n', '\r']).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn table(headers: &[&str], rows: Vec<Vec<String>>) -> String {
    if rows.is_empty() {
        return "_No results._".into();
    }
    let mut lines = vec![
        format!("| {} |", headers.join(" | ")),
        format!("| {} |", vec!["---"; headers.len()].join(" | ")),
    ];
    lines.extend(rows.iter().map(|r| format!("| {} |", r.join(" | "))));
    lines.join("\n")
}

pub fn rows(rows: &[Row]) -> String {
    table(
        &["Key", "Type", "Status", "Assignee", "Pts", "Summary"],
        rows.iter()
            .map(|r| {
                vec![
                    cell(Some(&r.key)),
                    cell(Some(&r.kind)),
                    cell(Some(&r.status)),
                    cell(r.assignee.as_deref()),
                    cell(r.story_points.as_ref().map(plain).as_deref()),
                    cell(Some(&r.summary)),
                ]
            })
            .collect(),
    )
}

pub fn issue(issue: &Issue) -> String {
    let mut out = vec![format!("# {} — {}", issue.key, issue.summary)];
    let mut meta = vec![format!("- **Type:** {}", issue.kind)];
    meta.push(match &issue.status_category {
        Some(category) => format!("- **Status:** {} ({category})", issue.status),
        None => format!("- **Status:** {}", issue.status),
    });
    let mut add = |label: &str, value: Option<String>| {
        meta.extend(value.filter(|v| !v.trim().is_empty()).map(|v| format!("- **{label}:** {v}")));
    };
    add("Priority", issue.priority.clone());
    add("Assignee", issue.assignee.clone());
    add("Reporter", issue.reporter.clone());
    add("Story points", issue.story_points.as_ref().map(plain));
    add("Sprint", issue.sprint.clone());
    let titled = |key: &str, summary: Option<&str>| match summary {
        Some(s) if !s.is_empty() => format!("{key} — {s}"),
        _ => key.to_string(),
    };
    add("Epic", issue.epic.as_ref().map(|e| titled(&e.key, e.summary.as_deref())));
    let epic_key = issue.epic.as_ref().map(|e| &e.key);
    add(
        "Parent",
        issue.parent.as_ref().filter(|p| Some(&p.key) != epic_key).map(|p| titled(&p.key, p.summary.as_deref())),
    );
    add("Labels", Some(issue.labels.join(", ")));
    add("Components", Some(issue.components.join(", ")));
    add("Fix versions", Some(issue.fix_versions.join(", ")));
    add("Resolution", issue.resolution.clone());
    add("Due", issue.duedate.as_deref().map(|d| short_date(d).to_string()));
    add("Created", issue.created.as_deref().map(|d| short_date(d).to_string()));
    add("Updated", issue.updated.as_deref().map(|d| short_date(d).to_string()));
    add("URL", Some(issue.url.clone()));
    for (label, value) in &issue.custom_fields {
        let rendered = match value {
            Value::Array(list) => list.iter().map(plain).collect::<Vec<_>>().join(", "),
            other => plain(other),
        };
        add(label, Some(rendered));
    }
    out.push(meta.join("\n"));

    if let Some(description) = &issue.description {
        out.push("## Description".into());
        out.push(description.clone());
    }
    if !issue.subtasks.is_empty() {
        out.push("## Subtasks".into());
        let lines: Vec<String> = issue
            .subtasks
            .iter()
            .map(|t| {
                format!(
                    "- {} [{}] {}",
                    t.key,
                    t.status.as_deref().unwrap_or_default(),
                    t.summary.as_deref().unwrap_or_default()
                )
            })
            .collect();
        out.push(lines.join("\n"));
    }
    if !issue.links.is_empty() {
        out.push("## Linked issues".into());
        let lines: Vec<String> = issue
            .links
            .iter()
            .map(|l| {
                let status = l.status.as_ref().map(|s| format!(" [{s}]")).unwrap_or_default();
                let line = format!(
                    "- {} {}{status} {}",
                    l.relation.as_deref().unwrap_or_default(),
                    l.key,
                    l.summary.as_deref().unwrap_or_default()
                );
                line.trim_end().to_string()
            })
            .collect();
        out.push(lines.join("\n"));
    }
    if !issue.attachments.is_empty() {
        out.push("## Attachments".into());
        let lines: Vec<String> = issue
            .attachments
            .iter()
            .map(|a| {
                let mime = a.mime_type.as_ref().map(|m| format!(" ({m})")).unwrap_or_default();
                format!("- {}{mime} — attachment ID: `{}`", a.filename, a.id)
            })
            .collect();
        out.push(lines.join("\n"));
    }
    if !issue.comments.is_empty() {
        out.push(format!("## Comments ({} most recent)", issue.comments.len()));
        let comments: Vec<String> = issue
            .comments
            .iter()
            .map(|c| format!("### {} — {}\n\n{}", c.author, short_date(&c.created), c.body))
            .collect();
        out.push(comments.join("\n\n"));
    }
    out.join("\n\n").trim().to_string()
}

pub fn boards(boards: &[Board]) -> String {
    table(
        &["ID", "Name", "Type", "Project"],
        boards
            .iter()
            .map(|b| {
                vec![b.id.to_string(), cell(Some(&b.name)), cell(Some(&b.kind)), cell(b.project_key.as_deref())]
            })
            .collect(),
    )
}

pub fn board_config(config: &BoardConfig) -> String {
    let rows = config
        .columns
        .iter()
        .map(|c| {
            let statuses = if c.status_names.is_empty() { &c.status_ids } else { &c.status_names };
            vec![cell(Some(&c.name)), cell(Some(&statuses.join(", ")))]
        })
        .collect();
    format!(
        "# Board {} — {} ({})\n\n{}",
        config.id,
        config.name,
        config.kind,
        table(&["Column", "Statuses"], rows)
    )
}

pub fn sprints(sprints: &[Sprint]) -> String {
    table(
        &["ID", "Name", "State", "Start", "End", "Goal"],
        sprints
            .iter()
            .map(|s| {
                vec![
                    s.id.to_string(),
                    cell(Some(&s.name)),
                    cell(Some(&s.state)),
                    cell(s.start_date.as_deref().map(short_date)),
                    cell(s.end_date.as_deref().map(short_date)),
                    cell(s.goal.as_deref()),
                ]
            })
            .collect(),
    )
}

/// Cuts on a line boundary and says so, so nobody reasons about a half-read ticket. 0 = no limit.
pub fn apply_budget(text: &str, max_chars: usize) -> String {
    const MARKER: &str = "\n\n_… output truncated (--max-chars). Re-run with a larger budget for the rest._";
    let cut = |chars: usize| text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i);
    if max_chars == 0 || cut(max_chars) == text.len() {
        return text.to_string();
    }
    let marker = MARKER.chars().count();
    if max_chars <= marker {
        return text[..cut(max_chars)].to_string();
    }
    let sliced = &text[..cut(max_chars - marker)];
    let body = match sliced.rfind('\n') {
        Some(at) if at > sliced.len() / 2 => &sliced[..at],
        _ => sliced,
    };
    format!("{}{MARKER}", body.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_is_respected_and_marked() {
        let text = "é line\n".repeat(100);
        let out = apply_budget(&text, 200);
        assert!(out.chars().count() <= 200 && out.contains("truncated"));
        assert_eq!(apply_budget(&text, 0), text);
        assert_eq!(apply_budget("abc", 2), "ab");
    }
}
