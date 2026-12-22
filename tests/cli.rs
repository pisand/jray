//! Runs the real binary against a fake Jira and compares with output recorded from the Node version.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use serde_json::Value;

/// Serves the fixtures. `redirect` sends attachment content to another host.
/// Returns the base URL and the log of requests (request line, headers, body).
fn serve(redirect: Option<String>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let fixtures: Value = serde_json::from_str(include_str!("fixtures/jira.json")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(value) = lower.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            head.push_str(&String::from_utf8_lossy(&body));
            seen.lock().unwrap().push(head.clone());

            let mut words = head.split_whitespace();
            let method = words.next().unwrap_or_default();
            let path = words.next().unwrap_or_default().split('?').next().unwrap();
            let (status, extra, payload) = if path == "/rest/api/3/attachment/10001" {
                ("200 OK", String::new(), r#"{"filename": "../../design.pdf"}"#.to_string())
            } else if path == "/rest/api/3/attachment/content/10001" {
                match &redirect {
                    Some(to) => ("303 See Other", format!("Location: {to}/file\r\n"), String::new()),
                    None => ("200 OK", String::new(), "PDF".to_string()),
                }
            } else if path == "/file" {
                ("200 OK", String::new(), "PDF".to_string())
            } else {
                match fixtures.get(format!("{method} {path}")) {
                    Some(value) => ("200 OK", String::new(), value.to_string()),
                    None => ("404 Not Found", String::new(), "{}".to_string()),
                }
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
        }
    });
    (base, log)
}

struct Sandbox(PathBuf);

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let dir = std::env::temp_dir().join(format!("jray-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Sandbox(dir)
    }

    fn command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_jray"));
        command.args(args).current_dir(cwd).env_clear().env("HOME", &self.0).env("USERPROFILE", &self.0);
        // Windows cannot open sockets without it.
        if let Some(root) = std::env::var_os("SYSTEMROOT") {
            command.env("SYSTEMROOT", root);
        }
        command
    }

    fn run(&self, cwd: &Path, args: &[&str]) -> Output {
        self.command(cwd, args).output().unwrap()
    }

    fn env_run(&self, base: &str, args: &[&str]) -> Output {
        self.command(&self.0, args)
            .envs([("JIRA_BASE_URL", base), ("JIRA_EMAIL", "ada@example.com"), ("JIRA_API_TOKEN", "secret")])
            .output()
            .unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout(output: &Output) -> String {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn matches_the_node_version() {
    let (base, _) = serve(None);
    let sandbox = Sandbox::new("golden");
    let golden = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
        std::fs::read_to_string(path).unwrap().replace("{BASE}", &base)
    };
    let cases: [(&str, &[&str]); 9] = [
        ("issue.md", &["issue", "DEV-1234"]),
        ("issue.json", &["issue", "DEV-1234", "--json"]),
        ("search.md", &["search", "--project", "DEV", "--assignee", "me", "--updated-since", "7d"]),
        ("search.json", &["search", "--project", "DEV", "--status", "To Do,Done", "--json"]),
        ("boards.md", &["board", "list"]),
        ("columns.md", &["board", "columns", "77"]),
        ("board-issues.md", &["board", "issues", "77", "--column", "To Do"]),
        ("sprints.md", &["sprint", "list", "--board", "77"]),
        ("sprint-issues.md", &["sprint", "issues", "5"]),
    ];
    for (name, args) in cases {
        let actual = stdout(&sandbox.env_run(&base, args));
        let mut expected = golden(name);
        if name.ends_with(".json") {
            let parse = |s: &str| serde_json::from_str::<Value>(s).unwrap();
            assert_eq!(parse(&actual), parse(&expected), "{name}");
            continue;
        }
        // Intentional difference: agile listings now report Jira's total.
        if name == "board-issues.md" || name == "sprint-issues.md" {
            expected = expected.replace("**1** issue(s)", "**1** issue(s) of 1");
        }
        assert_eq!(actual, expected, "{name}");
    }
}

#[test]
fn each_linked_folder_talks_to_its_own_organisation() {
    let (work, work_log) = serve(None);
    let (client, client_log) = serve(None);
    let sandbox = Sandbox::new("tenants");
    let profile = |url: &str| serde_json::json!({"baseUrl": url, "email": "a@b.c", "apiToken": "tok"});
    let config = sandbox.0.join(".config/jray");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.json"),
        serde_json::json!({"profiles": {"work": profile(&work), "client": profile(&client)}}).to_string(),
    )
    .unwrap();
    let a = sandbox.0.join("app");
    let b = sandbox.0.join("client-app/src");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();

    let unlinked = sandbox.run(&a, &["search", "--assignee", "me"]);
    assert_eq!(unlinked.status.code(), Some(2));

    stdout(&sandbox.run(&a, &["link", "work", "--project", "DEV", "--board", "77"]));
    stdout(&sandbox.run(b.parent().unwrap(), &["link", "client", "--project", "ACME"]));
    stdout(&sandbox.run(&a, &["search"]));
    stdout(&sandbox.run(&b, &["search"]));

    let jql = |log: &Arc<Mutex<Vec<String>>>| log.lock().unwrap().join("\n");
    assert!(jql(&work_log).contains(r#"project = \"DEV\""#) && !jql(&work_log).contains("ACME"));
    assert!(jql(&client_log).contains(r#"project = \"ACME\""#) && !jql(&client_log).contains("DEV\\"));

    // A browse URL picks its organisation; an unknown host gets no credentials.
    let url = format!("{client}/browse/DEV-1234");
    assert!(stdout(&sandbox.run(&a, &["issue", &url])).contains(&url));
    let unknown = sandbox.run(&a, &["issue", "https://evil.example.com/browse/DEV-1"]);
    assert_eq!(unknown.status.code(), Some(2));
}

#[test]
fn attachments_stay_in_the_cache_and_credentials_stay_on_jira() {
    let (media, media_log) = serve(None);
    let (base, log) = serve(Some(media));
    let sandbox = Sandbox::new("attachment");
    let out = stdout(&sandbox.env_run(&base, &["attachment", "download", "10001"]));
    let parts = [".cache", "jray", "attachments", "env", "10001", "design.pdf"];
    let path = parts.iter().fold(sandbox.0.clone(), |path, part| path.join(part));
    assert!(out.contains(path.to_str().unwrap()), "{out}");
    assert_eq!(std::fs::read(path).unwrap(), b"PDF");
    assert!(log.lock().unwrap()[0].to_lowercase().contains("authorization: basic"));
    assert!(!media_log.lock().unwrap()[0].to_lowercase().contains("authorization"));
}

#[test]
fn errors_keep_the_exit_code_contract() {
    let (base, _) = serve(None);
    let sandbox = Sandbox::new("errors");
    let code = |args: &[&str]| sandbox.env_run(&base, args).status.code();
    assert_eq!(code(&["issue", "DEV-999"]), Some(3));
    assert_eq!(code(&["issue", "nonsense"]), Some(1));
    assert_eq!(code(&["search", "--nope"]), Some(1));
    assert_eq!(code(&["board", "list", "--raw"]), Some(1));
    assert_eq!(code(&["--help"]), Some(0));
}
