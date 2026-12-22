mod adf;
mod config;
mod error;
mod fields;
mod http;
mod jira;
mod jql;
mod render;
mod setup;
mod slim;

use std::io::{IsTerminal, Write};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use serde_json::json;

use crate::error::{Error, Result};

#[derive(Parser)]
#[command(
    name = "jray",
    version,
    about = "Read Jira from the terminal: compact output for people and AI agents.\nRead-only: it never modifies Jira."
)]
struct Cli {
    #[command(flatten)]
    global: Global,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Global {
    /// Profile to use instead of the folder's link
    #[arg(long, global = true)]
    profile: Option<String>,
    /// Structured JSON instead of Markdown
    #[arg(long, global = true)]
    json: bool,
    /// Untouched Jira payload (issue, search and jql only)
    #[arg(long, global = true)]
    raw: bool,
    /// Truncate Markdown output to this many characters (0 = unlimited)
    #[arg(long, global = true, default_value_t = 20_000)]
    max_chars: usize,
    /// Maximum number of results
    #[arg(long, global = true, default_value_t = 50, value_parser = positive)]
    limit: usize,
    /// Follow search pagination until the limit is reached
    #[arg(long, global = true)]
    all: bool,
}

fn positive(value: &str) -> std::result::Result<usize, String> {
    value.parse().ok().filter(|n| *n > 0).ok_or_else(|| "expected a positive number".into())
}

#[derive(Subcommand)]
enum Command {
    /// Show which profile applies here and verify the login
    Doctor,
    /// Manage Jira logins
    #[command(subcommand)]
    Auth(Auth),
    /// Use a profile (and default project/board) in the current folder
    Link {
        profile: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        board: Option<u64>,
        /// Set the default for unlinked folders instead
        #[arg(long)]
        global: bool,
    },
    /// Remove the current folder's link
    Unlink {
        #[arg(long)]
        global: bool,
    },
    /// Show one issue: metadata, description, subtasks, links, comments
    Issue {
        /// Issue key (DEV-1234) or browse URL
        key: String,
        /// Number of most recent comments (0 to omit)
        #[arg(long, default_value_t = 5)]
        comments: usize,
        /// Extra fields, by id or display name
        #[arg(long, value_delimiter = ',')]
        fields: Vec<String>,
    },
    /// Download attachments
    #[command(subcommand)]
    Attachment(AttachmentCommand),
    /// Search with filters and/or raw JQL
    Search(Box<SearchArgs>),
    /// Shorthand for a raw JQL search
    Jql { query: String },
    /// Boards, columns and board issues
    #[command(subcommand)]
    Board(BoardCommand),
    /// Sprints and sprint issues
    #[command(subcommand)]
    Sprint(SprintCommand),
    /// Install the agent skill
    #[command(subcommand)]
    Skill(SkillCommand),
}

#[derive(Subcommand)]
enum Auth {
    /// Add or update a profile (interactive)
    Add { name: String },
    /// List profiles and links
    List,
    /// Delete a profile and its links
    Remove { name: String },
}

#[derive(Subcommand)]
enum AttachmentCommand {
    /// Save one attachment into jray's cache folder and print its path
    Download { id: u64 },
}

#[derive(Args)]
struct SearchArgs {
    /// Raw JQL, combined with the other filters
    #[arg(long)]
    jql: Option<String>,
    #[arg(long)]
    project: Option<String>,
    #[arg(long, value_delimiter = ',')]
    status: Vec<String>,
    /// "To Do", "In Progress" or "Done"
    #[arg(long)]
    status_category: Option<String>,
    /// Account id, display name, "me" or "unassigned"
    #[arg(long)]
    assignee: Option<String>,
    #[arg(long)]
    reporter: Option<String>,
    #[arg(long = "type", value_delimiter = ',')]
    kind: Vec<String>,
    #[arg(long, value_delimiter = ',')]
    label: Vec<String>,
    #[arg(long, value_delimiter = ',')]
    component: Vec<String>,
    #[arg(long)]
    sprint: Option<String>,
    /// Parent epic key
    #[arg(long)]
    epic: Option<String>,
    /// Free text in summary, description and comments
    #[arg(long)]
    text: Option<String>,
    /// YYYY-MM-DD or relative (7d, 24h, 2w)
    #[arg(long)]
    updated_since: Option<String>,
    #[arg(long)]
    created_since: Option<String>,
    #[arg(long)]
    unresolved: bool,
    #[arg(long)]
    order_by: Option<String>,
}

#[derive(Subcommand)]
enum BoardCommand {
    /// List boards
    List {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        name: Option<String>,
    },
    /// Column to status mapping
    Columns { board: Option<u64> },
    /// Issues on a board
    Issues {
        board: Option<u64>,
        #[arg(long)]
        column: Option<String>,
        #[arg(long)]
        assignee: Option<String>,
        #[arg(long)]
        jql: Option<String>,
        #[arg(long)]
        backlog: bool,
    },
}

#[derive(Subcommand)]
enum SprintCommand {
    /// Sprints of a board
    List {
        #[arg(long)]
        board: Option<u64>,
        #[arg(long, value_parser = ["future", "active", "closed"])]
        state: Option<String>,
    },
    /// Issues in a sprint
    Issues {
        sprint: u64,
        #[arg(long)]
        assignee: Option<String>,
        #[arg(long)]
        jql: Option<String>,
    },
}

#[derive(Subcommand)]
enum SkillCommand {
    /// Write the skill where agent harnesses look for it
    Install,
}

fn print(text: &str) {
    // Ignore a closed pipe, e.g. `jray search ... | head`.
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn print_json(value: &impl Serialize) -> Result<()> {
    let text = if std::io::stdout().is_terminal() {
        serde_json::to_string_pretty(value)
    } else {
        serde_json::to_string(value)
    };
    print(&text.map_err(|e| Error::usage(e.to_string()))?);
    Ok(())
}

fn emit(global: &Global, payload: &impl Serialize, markdown: impl FnOnce() -> String) -> Result<()> {
    if global.json {
        return print_json(payload);
    }
    // Ticket text is written by others: drop escape sequences that could drive the terminal.
    let text: String = markdown().chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
    print(&render::apply_budget(&text, global.max_chars));
    Ok(())
}

fn emit_search(global: &Global, result: &jira::Search, heading: &str) -> Result<()> {
    emit(global, result, || {
        let total = result.total.map(|t| format!(" of {t}")).unwrap_or_default();
        let more = if result.has_more() { " · more available: raise `--limit` and add `--all`" } else { "" };
        format!(
            "{heading}\n\n**{}** issue(s){total} · `{}`{more}\n\n{}",
            result.issues.len(),
            result.jql,
            render::rows(&result.issues)
        )
    })
}

fn context(global: &Global, url_host: Option<&str>) -> Result<jira::Ctx> {
    let file = config::Config::load(&config::config_path())?;
    let env = config::env_from_process()?;
    let cwd = std::env::current_dir().and_then(|d| d.canonicalize()).unwrap_or_default();
    let resolved = config::resolve(&file, &env, global.profile.as_deref(), url_host, &cwd)?;
    let client = http::Client::new(&resolved.profile);
    Ok(jira::Ctx { resolved, client })
}

fn board_id(given: Option<u64>, ctx: &jira::Ctx) -> Result<u64> {
    given.or(ctx.resolved.board).ok_or_else(|| {
        Error::usage("No board id supplied and no default board for this folder.")
            .hint("Find it with `jray board list`, then `jray link <profile> --board <id>`.")
    })
}

fn search(global: &Global, ctx: &jira::Ctx, query: String) -> Result<()> {
    if global.raw {
        let map = ctx.fields(&[])?;
        return print_json(&ctx.search_pages(&query, global.limit, global.all, &map)?);
    }
    emit_search(global, &ctx.search(query, global.limit, global.all)?, "# Search results")
}

fn filtered_search(global: &Global, args: SearchArgs) -> Result<()> {
    let ctx = context(global, None)?;
    // With raw JQL the query is the user's: do not narrow it to the folder's project.
    let default_project = if args.jql.is_none() { ctx.resolved.project.clone() } else { None };
    let filters = jql::Filters {
        project: args.project.or(default_project),
        jql: args.jql,
        status: args.status,
        status_category: args.status_category,
        assignee: args.assignee,
        reporter: args.reporter,
        kind: args.kind,
        label: args.label,
        component: args.component,
        sprint: args.sprint,
        epic: args.epic,
        text: args.text,
        updated_since: args.updated_since,
        created_since: args.created_since,
        unresolved: args.unresolved,
        order_by: args.order_by,
    };
    search(global, &ctx, jql::build(&filters)?)
}

fn run(cli: Cli) -> Result<()> {
    let global = cli.global;
    if global.raw && !matches!(cli.command, Command::Issue { .. } | Command::Search(_) | Command::Jql { .. }) {
        return Err(Error::usage("--raw is only supported by issue, search and jql."));
    }
    match cli.command {
        Command::Auth(Auth::Add { name }) => setup::auth_add(&name)?,
        Command::Auth(Auth::List) => print(&setup::auth_list()?),
        Command::Auth(Auth::Remove { name }) => print(&setup::auth_remove(&name)?),
        Command::Link { profile, project, board, global } => {
            print(&setup::link(&profile, project, board, global)?)
        }
        Command::Unlink { global } => print(&setup::unlink(global)?),
        Command::Skill(SkillCommand::Install) => print(&setup::skill_install()?),
        Command::Doctor => doctor(&global)?,
        Command::Issue { key, comments, fields } => {
            let (key, host) = jira::parse_issue(&key)?;
            let ctx = context(&global, host.as_deref())?;
            let map = ctx.fields(&fields)?;
            let raw = ctx.issue_raw(&key, &fields, &map)?;
            if global.raw {
                return print_json(&raw);
            }
            let issue = slim::issue(&raw, &ctx.client.base_url, &map, comments);
            emit(&global, &issue, || render::issue(&issue))?;
        }
        Command::Attachment(AttachmentCommand::Download { id }) => {
            let (path, bytes, content_type) = context(&global, None)?.download_attachment(id)?;
            let payload = json!({"id": id.to_string(), "path": path, "bytes": bytes, "contentType": content_type});
            emit(&global, &payload, || {
                format!("Downloaded attachment {id} to {} ({bytes} bytes).", path.display())
            })?;
        }
        Command::Search(args) => filtered_search(&global, *args)?,
        Command::Jql { query } => search(&global, &context(&global, None)?, query)?,
        Command::Board(command) => board(&global, command)?,
        Command::Sprint(SprintCommand::List { board, state }) => {
            let ctx = context(&global, None)?;
            let id = board_id(board, &ctx)?;
            let sprints = ctx.sprints(id, state.as_deref(), global.limit)?;
            emit(&global, &sprints, || {
                format!("# Sprints on board {id}\n\n{}", render::sprints(&sprints))
            })?;
        }
        Command::Sprint(SprintCommand::Issues { sprint, assignee, jql }) => {
            let ctx = context(&global, None)?;
            let result = ctx.sprint_issues(sprint, assignee.as_deref(), jql.as_deref(), global.limit)?;
            emit_search(&global, &result, &format!("# Sprint {sprint}"))?;
        }
    }
    Ok(())
}

fn board(global: &Global, command: BoardCommand) -> Result<()> {
    let ctx = context(global, None)?;
    match command {
        BoardCommand::List { project, name } => {
            let project = project.or_else(|| ctx.resolved.project.clone());
            let boards = ctx.boards(project.as_deref(), name.as_deref(), global.limit)?;
            emit(global, &boards, || format!("# Boards\n\n{}", render::boards(&boards)))
        }
        BoardCommand::Columns { board } => {
            let config = ctx.board_config(board_id(board, &ctx)?)?;
            emit(global, &config, || render::board_config(&config))
        }
        BoardCommand::Issues { board, column, assignee, jql, backlog } => {
            let id = board_id(board, &ctx)?;
            let result = ctx.board_issues(
                id,
                column.as_deref(),
                assignee.as_deref(),
                jql.as_deref(),
                backlog,
                global.limit,
            )?;
            let suffix = match &column {
                Some(column) => format!(" — {column}"),
                None if backlog => " backlog".into(),
                None => String::new(),
            };
            emit_search(global, &result, &format!("# Board {id}{suffix}"))
        }
    }
}

fn doctor(global: &Global) -> Result<()> {
    let ctx = context(global, None)?;
    let r = &ctx.resolved;
    // Shown before the network call, so a failing login still says which profile was used.
    eprintln!("Profile {} ({}) -> {}", r.name, r.source, r.profile.base_url);
    let me = ctx.client.get("/rest/api/3/myself", &[])?;
    let fields = ctx.fields(&[])?;
    let display = me["displayName"].as_str().unwrap_or_default();
    let account = me["accountId"].as_str().unwrap_or_default();
    let report = json!({
        "profile": r.name,
        "source": r.source,
        "baseUrl": r.profile.base_url,
        "configPath": config::config_path(),
        "email": r.profile.email,
        "authenticatedAs": {"accountId": account, "displayName": display},
        "project": r.project,
        "board": r.board,
        "resolvedFields": {"sprint": fields.sprint, "storyPoints": fields.story_points, "epicLink": fields.epic_link},
    });
    emit(global, &report, || {
        let board = r.board.map(|b| b.to_string());
        let points = fields.story_points.join(", ");
        [
            "# jray doctor".to_string(),
            String::new(),
            format!("- **Profile:** {} ({})", r.name, r.source),
            format!("- **Base URL:** {}", r.profile.base_url),
            format!("- **Config file:** {}", config::config_path().display()),
            format!("- **Email:** {}", r.profile.email),
            format!("- **Authenticated as:** {display} ({account})"),
            format!("- **Project:** {}", r.project.as_deref().unwrap_or("—")),
            format!("- **Board:** {}", board.as_deref().unwrap_or("—")),
            format!("- **Sprint field:** {}", fields.sprint.as_deref().unwrap_or("not found")),
            format!("- **Story points fields:** {}", if points.is_empty() { "not found" } else { &points }),
            String::new(),
            "Connection OK.".to_string(),
        ]
        .join("\n")
    })
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            return ExitCode::from(u8::from(error.use_stderr()));
        }
    };
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", error.message);
            if let Some(hint) = &error.hint {
                eprintln!("Hint: {hint}");
            }
            if std::env::var("JRAY_JSON_ERRORS").is_ok_and(|v| v == "1") {
                eprintln!("{}", error.to_json());
            }
            ExitCode::from(error.exit_code())
        }
    }
}
