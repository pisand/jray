//! Read-only Jira HTTP client.

use std::time::Duration;

use base64::Engine;
use serde_json::Value;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Body, http::Response};

use crate::config::Profile;
use crate::error::{Error, Kind, Result};

/// The only paths reachable with POST: Jira's enhanced search needs a request body.
const POST_ALLOWLIST: [&str; 2] = ["/rest/api/3/search/jql", "/rest/api/3/jql/parse"];
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RETRIES: u32 = 3;

pub type Query<'a> = [(&'a str, String)];

pub struct Client {
    agent: Agent,
    pub base_url: String,
    auth: String,
    token: String,
}

impl Client {
    pub fn new(profile: &Profile) -> Client {
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(TIMEOUT))
            .timeout_recv_response(Some(TIMEOUT))
            .timeout_recv_body(Some(Duration::from_secs(300)))
            // System certificate store, so corporate proxies with a private CA work.
            .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
            .build()
            .into();
        let basic =
            base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", profile.email, profile.api_token));
        Client {
            agent,
            base_url: profile.base_url.clone(),
            auth: format!("Basic {basic}"),
            token: profile.api_token.clone(),
        }
    }

    /// Keeps credentials out of errors, logs and agent transcripts.
    fn redact(&self, text: &str) -> String {
        let mut out = text.replace(&self.auth, "<redacted>");
        if !self.token.is_empty() {
            out = out.replace(&self.token, "<redacted>");
        }
        out
    }

    fn send(&self, path: &str, query: &Query, body: Option<&Value>) -> Result<Response<Body>> {
        if body.is_some() && !POST_ALLOWLIST.contains(&path) {
            return Err(Error::usage(format!("Refusing POST {path}: jray is read-only.")));
        }
        let url = format!("{}{path}", self.base_url);
        let mut attempt = 0;
        loop {
            let pairs = query.iter().map(|(k, v)| (*k, v.as_str()));
            let result = match body {
                None => self
                    .agent
                    .get(&url)
                    .query_pairs(pairs)
                    .header("Authorization", &self.auth)
                    .header("Accept", "application/json")
                    .header("User-Agent", "jray")
                    .call(),
                Some(body) => self
                    .agent
                    .post(&url)
                    // A redirected POST could reach a path outside the allowlist.
                    .config()
                    .max_redirects(0)
                    .build()
                    .header("Authorization", &self.auth)
                    .header("Accept", "application/json")
                    .header("Content-Type", "application/json")
                    .header("User-Agent", "jray")
                    .send(body.to_string()),
            };

            let response = match result {
                Ok(response) => response,
                Err(error) => {
                    let timeout = matches!(error, ureq::Error::Timeout(_));
                    if !timeout && attempt < MAX_RETRIES {
                        attempt += 1;
                        std::thread::sleep(Duration::from_millis(250 << attempt));
                        continue;
                    }
                    return Err(Error::new(
                        Kind::Network,
                        self.redact(&format!("Network error calling {path}: {error}")),
                    ));
                }
            };

            let status = response.status().as_u16();
            if (status == 429 || status >= 500) && attempt < MAX_RETRIES {
                attempt += 1;
                let retry_after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .map(|secs| Duration::from_secs(secs.min(60)));
                std::thread::sleep(retry_after.unwrap_or(Duration::from_millis(500 << attempt)));
                continue;
            }
            if (200..300).contains(&status) {
                return Ok(response);
            }
            return Err(self.status_error(path, response));
        }
    }

    fn status_error(&self, path: &str, mut response: Response<Body>) -> Error {
        let status = response.status().as_u16();
        let payload: Value = response
            .body_mut()
            .read_to_string()
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let mut messages: Vec<String> = Vec::new();
        if let Some(list) = payload["errorMessages"].as_array() {
            messages.extend(list.iter().filter_map(Value::as_str).map(String::from));
        }
        if let Some(errors) = payload["errors"].as_object() {
            messages.extend(errors.iter().map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or_default())));
        }
        messages.extend(payload["message"].as_str().map(String::from));
        let detail = if messages.is_empty() {
            response.status().canonical_reason().unwrap_or_default().to_string()
        } else {
            self.redact(&messages.join("; "))
        };

        let mut error = match status {
            401 => Error::new(Kind::Auth, format!("Jira rejected the credentials (401): {detail}"))
                .hint("Re-enter the token with `jray auth add <profile>`, then run `jray doctor`."),
            403 => Error::new(Kind::Permission, format!("Not permitted (403): {detail}")),
            404 => Error::new(Kind::NotFound, format!("Not found (404): {path}. {detail}")),
            429 => Error::new(Kind::RateLimit, "Jira rate limit exceeded; retries exhausted.")
                .hint("Reduce --limit, avoid --all, or retry later."),
            _ => Error::new(Kind::Api, format!("Jira API error {status}: {detail}")),
        };
        error.status = Some(status);
        error
    }

    fn json(&self, path: &str, mut response: Response<Body>) -> Result<Value> {
        let text = response
            .body_mut()
            .with_config()
            .limit(100 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| Error::new(Kind::Network, self.redact(&format!("Reading {path}: {e}"))))?;
        serde_json::from_str(&text)
            .map_err(|_| Error::new(Kind::Api, format!("Jira returned a non-JSON response for {path}.")))
    }

    pub fn get(&self, path: &str, query: &Query) -> Result<Value> {
        self.json(path, self.send(path, query, None)?)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.json(path, self.send(path, &[], Some(body))?)
    }

    pub fn download(&self, path: &str) -> Result<(Option<String>, impl std::io::Read + use<>)> {
        let response = self.send(path, &[], None)?;
        let content_type = response.headers().get("content-type").and_then(|v| v.to_str().ok()).map(String::from);
        Ok((content_type, response.into_body().into_reader()))
    }

    /// Classic `startAt` paging used by the Agile API. Returns items and Jira's total, if given.
    pub fn paginate(
        &self,
        path: &str,
        query: &Query,
        key: &str,
        limit: usize,
        all: bool,
    ) -> Result<(Vec<Value>, Option<u64>)> {
        let mut items: Vec<Value> = Vec::new();
        let mut start = 0;
        loop {
            let size = (limit.saturating_sub(items.len())).clamp(1, 50);
            let mut q: Vec<(&str, String)> = query.to_vec();
            q.push(("startAt", start.to_string()));
            q.push(("maxResults", size.to_string()));
            let page = self.get(path, &q)?;
            let batch = page[key].as_array().cloned().unwrap_or_default();
            let count = batch.len();
            items.extend(batch);
            start += count;
            let total = page["total"].as_u64();
            // Jira may return fewer than requested, so trust `total` and `isLast` first.
            let last = count == 0
                || match (page["isLast"].as_bool(), total) {
                    (Some(is_last), _) => is_last,
                    (None, Some(total)) => start as u64 >= total,
                    (None, None) => count < size,
                };
            if !all || last || items.len() >= limit {
                items.truncate(limit);
                return Ok((items, total));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_writes_before_sending_anything() {
        let client = Client::new(&Profile {
            base_url: "http://127.0.0.1:1".into(),
            email: "a".into(),
            api_token: "secret".into(),
        });
        let error = client.post("/rest/api/3/issue", &Value::Null).unwrap_err();
        assert_eq!(error.kind, Kind::Usage);
        assert_eq!(client.redact("x secret y"), "x <redacted> y");
    }
}
