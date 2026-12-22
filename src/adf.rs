//! Atlassian Document Format to Markdown.

use serde_json::Value;

const MAX_DEPTH: usize = 50;
const TRUNCATED: &str = "[truncated: max depth]";

#[derive(Clone, Copy)]
struct Ctx<'a> {
    base_url: &'a str,
    heading_offset: i64,
    depth: usize,
    list_depth: usize,
}

impl Ctx<'_> {
    fn child(mut self) -> Self {
        self.depth += 1;
        self
    }
}

fn kind(node: &Value) -> &str {
    node["type"].as_str().unwrap_or_default()
}

fn content(node: &Value) -> &[Value] {
    node["content"].as_array().map_or(&[], Vec::as_slice)
}

fn attr<'a>(node: &'a Value, name: &str) -> Option<&'a str> {
    node["attrs"][name].as_str()
}

pub fn to_markdown(doc: &Value, base_url: &str, heading_offset: i64) -> String {
    match doc {
        Value::Null => String::new(),
        Value::String(text) => text.trim().to_string(),
        _ => normalize(&render(doc, Ctx { base_url, heading_offset, depth: 0, list_depth: 0 })),
    }
}

/// Offset that puts the shallowest heading of `doc` at `target`.
pub fn heading_offset(doc: &Value, target: i64) -> i64 {
    fn min(node: &Value, depth: usize) -> Option<i64> {
        if depth > 20 {
            return None;
        }
        let own = (kind(node) == "heading").then(|| node["attrs"]["level"].as_i64()).flatten();
        content(node).iter().filter_map(|c| min(c, depth + 1)).chain(own).min()
    }
    min(doc, 0).map_or(0, |level| target - level)
}

pub fn to_plain_text(doc: &Value) -> String {
    let text = match doc {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        _ => plain(doc, 0),
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize(markdown: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in markdown.split('\n') {
        let line = line.trim_end_matches([' ', '\t']);
        blank = if line.is_empty() { blank + 1 } else { 0 };
        if blank < 2 {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

fn blocks(nodes: &[Value], ctx: Ctx) -> String {
    nodes.iter().map(|n| render(n, ctx)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
}

fn inline(nodes: &[Value], ctx: Ctx) -> String {
    nodes.iter().map(|n| render(n, ctx)).collect()
}

fn render(node: &Value, ctx: Ctx) -> String {
    if ctx.depth > MAX_DEPTH {
        return TRUNCATED.into();
    }
    let c = ctx.child();
    match kind(node) {
        "paragraph" => inline(content(node), c),
        "text" => text_node(node, ctx.base_url),
        "hardBreak" => "  \n".into(),
        "heading" => {
            let level = (node["attrs"]["level"].as_i64().unwrap_or(1) + ctx.heading_offset).clamp(1, 6);
            format!("{} {}", "#".repeat(level as usize), inline(content(node), c))
        }
        "bulletList" => list(node, "listItem", c),
        "orderedList" => list(node, "listItem", c),
        "taskList" => list(node, "taskItem", c),
        "decisionList" => list(node, "decisionItem", c),
        "listItem" | "decisionItem" => list_item(node, "- ", c),
        "taskItem" => list_item(node, task_marker(node), c),
        "codeBlock" => {
            let code = raw_text(content(node), ctx.depth);
            let fence = "`".repeat((longest_backticks(&code) + 1).max(3));
            format!("{fence}{}\n{code}\n{fence}", attr(node, "language").unwrap_or_default())
        }
        "blockquote" => quote(&blocks(content(node), c)),
        "rule" => "---".into(),
        "panel" => {
            let panel = attr(node, "panelType").unwrap_or("info");
            let mut label = panel.to_string();
            if let Some(first) = label.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            let body = blocks(content(node), c);
            quote(&if body.is_empty() { format!("**{label}**") } else { format!("**{label}**\n{body}") })
        }
        "table" => table(node, c),
        "mediaGroup" | "mediaSingle" => {
            let parts: Vec<String> =
                content(node).iter().map(|n| render(n, c)).filter(|s| !s.is_empty()).collect();
            if parts.is_empty() { media(node) } else { parts.join("\n") }
        }
        "media" => media(node),
        "mention" => mention(node),
        "emoji" => emoji(node),
        "inlineCard" | "blockCard" => {
            let url = absolutize(attr(node, "url").unwrap_or_default(), ctx.base_url);
            if url.is_empty() { url } else { format!("[{url}]({url})") }
        }
        "status" => inline_code(attr(node, "text").unwrap_or_default()),
        "date" => date(node),
        "expand" | "nestedExpand" => {
            let title = escape(attr(node, "title").unwrap_or("Details"));
            let body = blocks(content(node), c);
            if body.is_empty() { format!("**{title}**") } else { format!("**{title}**\n\n{body}") }
        }
        "extension" | "bodiedExtension" | "inlineExtension" => {
            let body = blocks(content(node), c);
            if body.is_empty() { format!("[unsupported: {}]", kind(node)) } else { body }
        }
        _ => blocks(content(node), c),
    }
}

fn text_node(node: &Value, base_url: &str) -> String {
    let text = node["text"].as_str().unwrap_or_default();
    let marks = node["marks"].as_array().map_or(&[][..], Vec::as_slice);
    let has = |name: &str| marks.iter().any(|m| kind(m) == name);
    if has("code") {
        return inline_code(text);
    }
    let mut out = escape(text);
    for (mark, wrap) in [("strong", "**"), ("em", "*"), ("strike", "~~")] {
        if has(mark) {
            out = format!("{wrap}{out}{wrap}");
        }
    }
    let href = marks.iter().find(|m| kind(m) == "link").and_then(|m| attr(m, "href"));
    match href {
        Some(href) if !href.is_empty() => format!("[{out}]({})", absolutize(href, base_url)),
        _ => out,
    }
}

fn list(node: &Value, item: &str, ctx: Ctx) -> String {
    let mut order = node["attrs"]["order"].as_i64().unwrap_or(1);
    content(node)
        .iter()
        .filter(|child| kind(child) == item)
        .map(|child| {
            let marker = match kind(node) {
                "orderedList" => {
                    order = order.saturating_add(1);
                    format!("{}. ", order - 1)
                }
                "taskList" => task_marker(child).to_string(),
                _ => "- ".to_string(),
            };
            list_item(child, &marker, ctx)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn list_item(node: &Value, marker: &str, ctx: Ctx) -> String {
    let indent = "  ".repeat(ctx.list_depth);
    let continuation = format!("{indent}  ");
    let mut lines: Vec<String> = Vec::new();
    let mut marked = false;
    for child in content(node) {
        if matches!(kind(child), "bulletList" | "orderedList" | "taskList" | "decisionList") {
            lines.push(render(child, Ctx { list_depth: ctx.list_depth + 1, ..ctx }));
            continue;
        }
        let rendered = render(child, ctx);
        if rendered.is_empty() {
            continue;
        }
        for (i, line) in rendered.split('\n').enumerate() {
            if i == 0 && !marked {
                lines.push(format!("{indent}{marker}{line}"));
            } else {
                lines.push(format!("{continuation}{line}"));
            }
        }
        marked = true;
    }
    if !marked {
        lines.insert(0, format!("{indent}{}", marker.trim_end()));
    }
    lines.retain(|l| !l.is_empty());
    lines.join("\n")
}

fn table(node: &Value, ctx: Ctx) -> String {
    let mut rows: Vec<Vec<String>> = content(node)
        .iter()
        .filter(|r| kind(r) == "tableRow")
        .map(|row| {
            content(row)
                .iter()
                .filter(|c| matches!(kind(c), "tableHeader" | "tableCell"))
                .map(|cell| {
                    let body = blocks(content(cell), ctx);
                    let lines: Vec<&str> = body.split('\n').filter(|l| !l.is_empty()).collect();
                    lines.join("<br>").replace('|', "\\|").trim().to_string()
                })
                .collect()
        })
        .collect();
    let Some(columns) = rows.iter().map(Vec::len).max() else {
        return String::new();
    };
    let columns = columns.max(1);
    for row in &mut rows {
        row.resize(columns, String::new());
    }
    rows.insert(1, vec!["---".to_string(); columns]);
    rows.iter().map(|r| format!("| {} |", r.join(" | "))).collect::<Vec<_>>().join("\n")
}

fn task_marker(node: &Value) -> &'static str {
    if attr(node, "state") == Some("DONE") { "- [x] " } else { "- [ ] " }
}

fn media(node: &Value) -> String {
    let name = attr(node, "alt").or_else(|| attr(node, "id")).unwrap_or("file");
    format!("[attachment: {}]", escape(name))
}

fn mention(node: &Value) -> String {
    let text = attr(node, "text").or_else(|| attr(node, "id")).unwrap_or("user");
    format!("@{}", text.trim_start_matches('@'))
}

fn emoji(node: &Value) -> String {
    attr(node, "text").or_else(|| attr(node, "shortName")).unwrap_or_default().to_string()
}

fn date(node: &Value) -> String {
    let raw = match &node["attrs"]["timestamp"] {
        Value::Null => &node["attrs"]["date"],
        value => value,
    };
    let millis = raw.as_i64().or_else(|| raw.as_str().and_then(|s| s.parse().ok()));
    millis.map_or_else(String::new, |ms: i64| civil_date(ms.div_euclid(86_400_000)))
}

/// Days since 1970-01-01 to YYYY-MM-DD (Howard Hinnant's `civil_from_days`).
fn civil_date(days: i64) -> String {
    // Outside this range the value is not a date (and the arithmetic could overflow).
    if days.abs() > 3_000_000 {
        return String::new();
    }
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn plain(node: &Value, depth: usize) -> String {
    if depth > MAX_DEPTH {
        return TRUNCATED.into();
    }
    match kind(node) {
        "text" => node["text"].as_str().unwrap_or_default().into(),
        "hardBreak" => "\n".into(),
        "mention" => mention(node),
        "emoji" => emoji(node),
        "status" => attr(node, "text").unwrap_or_default().into(),
        "date" => date(node),
        "inlineCard" | "blockCard" => attr(node, "url").unwrap_or_default().into(),
        "media" => attr(node, "alt").or_else(|| attr(node, "id")).unwrap_or("file").into(),
        "codeBlock" => raw_text(content(node), depth),
        other => {
            let separator = if matches!(other, "paragraph" | "heading") { "" } else { "\n" };
            content(node)
                .iter()
                .map(|c| plain(c, depth + 1))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(separator)
        }
    }
}

fn raw_text(nodes: &[Value], depth: usize) -> String {
    if depth > MAX_DEPTH {
        return TRUNCATED.into();
    }
    nodes
        .iter()
        .map(|n| match kind(n) {
            "text" => n["text"].as_str().unwrap_or_default().to_string(),
            "hardBreak" => "\n".into(),
            _ => raw_text(content(n), depth + 1),
        })
        .collect()
}

fn quote(text: &str) -> String {
    text.split('\n')
        .map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") })
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '[' | ']' | '*' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn longest_backticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

fn inline_code(text: &str) -> String {
    let fence = "`".repeat(longest_backticks(text) + 1);
    if text.starts_with('`') || text.ends_with('`') {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

fn absolutize(url: &str, base_url: &str) -> String {
    let has_scheme = url.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if url.is_empty() || base_url.is_empty() || has_scheme {
        return url.to_string();
    }
    let base = base_url.trim_end_matches('/');
    if url.starts_with("//") {
        format!("{}:{url}", base.split(':').next().unwrap_or("https"))
    } else if url.starts_with('/') {
        let host_start = base.find("://").map_or(0, |i| i + 3);
        let origin_end = base[host_start..].find('/').map_or(base.len(), |i| host_start + i);
        format!("{}{url}", &base[..origin_end])
    } else {
        format!("{base}/{url}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn md(content: Value) -> String {
        to_markdown(&json!({"type": "doc", "content": content}), "https://s.atlassian.net", 0)
    }

    fn p(text: &str) -> Value {
        json!({"type": "paragraph", "content": [{"type": "text", "text": text}]})
    }

    #[test]
    fn marks_and_inline_nodes() {
        let out = md(json!([{"type": "paragraph", "content": [
            {"type": "text", "text": "n", "marks": [{"type": "strong"}, {"type": "em"}, {"type": "strike"}]},
            {"type": "text", "text": "*c*", "marks": [{"type": "code"}, {"type": "strong"}]},
            {"type": "status", "attrs": {"text": "READY"}},
            {"type": "emoji", "attrs": {"shortName": ":x:"}},
            {"type": "inlineCard", "attrs": {"url": "/browse/A-1"}},
        ]}]));
        assert_eq!(
            out,
            "~~***n***~~`*c*``READY`:x:[https://s.atlassian.net/browse/A-1](https://s.atlassian.net/browse/A-1)"
        );
    }

    #[test]
    fn task_lists_quotes_media_and_blank_lines() {
        let out = md(json!([
            {"type": "taskList", "content": [
                {"type": "taskItem", "attrs": {"state": "DONE"}, "content": [p("a")]},
                {"type": "taskItem", "content": [p("b")]},
            ]},
            {"type": "blockquote", "content": [p("Outer"), {"type": "blockquote", "content": [p("Inner")]}]},
            {"type": "mediaGroup", "content": [{"type": "media", "attrs": {"alt": "s.png"}}]},
            {"type": "unknownEmpty"},
            {"type": "mystery", "content": [p("kept")]},
        ]));
        assert_eq!(out, "- [x] a\n- [ ] b\n\n> Outer\n>\n> > Inner\n\n[attachment: s.png]\n\nkept");
    }

    #[test]
    fn legacy_strings_depth_limit_and_plain_text() {
        assert_eq!(to_markdown(&json!("  wiki  "), "", 0), "wiki");
        assert_eq!(to_markdown(&Value::Null, "", 0), "");
        let mut deep = p("bottom");
        for _ in 0..55 {
            deep = json!({"type": "unknown", "content": [deep]});
        }
        assert!(to_markdown(&deep, "", 0).contains(TRUNCATED));
        assert_eq!(to_plain_text(&json!({"type": "doc", "content": [p("a"), p("b")]})), "a b");
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(i64::MAX), "");
    }
}
