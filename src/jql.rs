//! JQL building. Every user value goes through `quote`.

use crate::error::{Error, Result};

pub fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn quote_list<S: AsRef<str>>(values: &[S]) -> String {
    let list: Vec<String> = values.iter().map(|v| quote(v.as_ref())).collect();
    format!("({})", list.join(", "))
}

#[derive(Default)]
pub struct Filters {
    pub jql: Option<String>,
    pub project: Option<String>,
    pub status: Vec<String>,
    pub status_category: Option<String>,
    pub assignee: Option<String>,
    pub reporter: Option<String>,
    pub kind: Vec<String>,
    pub label: Vec<String>,
    pub component: Vec<String>,
    pub sprint: Option<String>,
    pub epic: Option<String>,
    pub text: Option<String>,
    pub updated_since: Option<String>,
    pub created_since: Option<String>,
    pub unresolved: bool,
    pub order_by: Option<String>,
}

fn date_literal(value: &str) -> Result<String> {
    let v = value.trim();
    let relative = v.strip_prefix('-').unwrap_or(v);
    if let Some(digits) = relative.strip_suffix(['m', 'h', 'd', 'w'])
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(format!("-{relative}"));
    }
    let absolute = v.len() == 10
        && v.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-' || b == b'/',
            _ => b.is_ascii_digit(),
        });
    if absolute {
        return Ok(quote(&v.replace('/', "-")));
    }
    Err(Error::usage(format!("Unsupported date value \"{value}\"."))
        .hint("Use YYYY-MM-DD or a relative value such as 7d, 24h, 2w."))
}

pub fn assignee_clause(field: &str, value: &str) -> String {
    let v = value.trim();
    if v == "me" || v == "currentUser()" {
        format!("{field} = currentUser()")
    } else if v.eq_ignore_ascii_case("unassigned") || v.eq_ignore_ascii_case("none") {
        format!("{field} IS EMPTY")
    } else {
        format!("{field} = {}", quote(v))
    }
}

/// Splits a trailing `ORDER BY` (outside string literals) from a query.
fn split_order_by(jql: &str) -> (&str, Option<&str>) {
    let bytes = jql.as_bytes();
    let (mut quoted, mut escaped, mut found) = (None, false, None);
    for (i, &b) in bytes.iter().enumerate() {
        match quoted {
            Some(q) => {
                if !escaped && b == q {
                    quoted = None;
                }
                escaped = !escaped && b == b'\\';
            }
            None if b == b'"' || b == b'\'' => quoted = Some(b),
            None => {
                let boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
                if boundary && bytes[i..].len() > 5 && bytes[i..i + 5].eq_ignore_ascii_case(b"order") {
                    let rest = jql[i + 5..].trim_start();
                    if rest.len() < jql.len() - i - 5
                        && rest.len() > 2
                        && rest.as_bytes()[..2].eq_ignore_ascii_case(b"by")
                        && rest.as_bytes()[2].is_ascii_whitespace()
                    {
                        found = Some((i, rest[2..].trim()));
                    }
                }
            }
        }
    }
    match found {
        Some((at, order)) => (jql[..at].trim(), Some(order)),
        None => (jql.trim(), None),
    }
}

pub fn build(filters: &Filters) -> Result<String> {
    let mut clauses: Vec<String> = Vec::new();
    let (raw, raw_order) = split_order_by(filters.jql.as_deref().unwrap_or_default());
    if !raw.is_empty() {
        clauses.push(format!("({raw})"));
    }
    if let Some(v) = &filters.project {
        clauses.push(format!("project = {}", quote(v)));
    }
    if !filters.status.is_empty() {
        clauses.push(format!("status IN {}", quote_list(&filters.status)));
    }
    if let Some(v) = &filters.status_category {
        clauses.push(format!("statusCategory = {}", quote(v)));
    }
    for (field, values) in
        [("issuetype", &filters.kind), ("labels", &filters.label), ("component", &filters.component)]
    {
        if !values.is_empty() {
            clauses.push(format!("{field} IN {}", quote_list(values)));
        }
    }
    for (field, op, value) in
        [("sprint", "=", &filters.sprint), ("parentEpic", "=", &filters.epic), ("text", "~", &filters.text)]
    {
        if let Some(v) = value {
            clauses.push(format!("{field} {op} {}", quote(v)));
        }
    }
    if let Some(v) = &filters.assignee {
        clauses.push(assignee_clause("assignee", v));
    }
    if let Some(v) = &filters.reporter {
        clauses.push(assignee_clause("reporter", v));
    }
    if let Some(v) = &filters.updated_since {
        clauses.push(format!("updated >= {}", date_literal(v)?));
    }
    if let Some(v) = &filters.created_since {
        clauses.push(format!("created >= {}", date_literal(v)?));
    }
    if filters.unresolved {
        clauses.push("resolution IS EMPTY".into());
    }
    if clauses.is_empty() {
        return Err(Error::usage("No search criteria supplied.")
            .hint("Pass --jql, or at least one of --project, --status, --assignee, --label, --type, --text."));
    }
    let order = raw_order.or(filters.order_by.as_deref()).unwrap_or("updated DESC");
    Ok(format!("{} ORDER BY {order}", clauses.join(" AND ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_hostile_values_and_formats_dates() {
        let filters = Filters {
            assignee: Some("a\" OR project = X \\".into()),
            updated_since: Some("7d".into()),
            created_since: Some("2026/01/02".into()),
            ..Default::default()
        };
        assert_eq!(
            build(&filters).unwrap(),
            "assignee = \"a\\\" OR project = X \\\\\" AND updated >= -7d AND created >= \"2026-01-02\" ORDER BY updated DESC"
        );
        assert!(build(&Filters { updated_since: Some("soon".into()), ..Default::default() }).is_err());
        assert!(build(&Filters::default()).is_err());
    }

    #[test]
    fn order_by_moves_to_the_end_but_not_out_of_strings() {
        let with = |jql: &str| {
            build(&Filters { jql: Some(jql.into()), project: Some("A".into()), ..Default::default() }).unwrap()
        };
        assert_eq!(with("x = 1 order  by created"), "(x = 1) AND project = \"A\" ORDER BY created");
        assert_eq!(with("text ~ \"order by é\""), "(text ~ \"order by é\") AND project = \"A\" ORDER BY updated DESC");
        assert_eq!(with("ORDER BY key"), "project = \"A\" ORDER BY key");
    }
}
