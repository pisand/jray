//! Typed errors. Exit codes are part of the CLI contract: agents branch on them.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Usage,
    Config,
    Auth,
    NotFound,
    Api,
    Permission,
    RateLimit,
    Network,
}

#[derive(Debug)]
pub struct Error {
    pub kind: Kind,
    pub message: String,
    pub hint: Option<String>,
    pub status: Option<u16>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Error { kind, message: message.into(), hint: None, status: None }
    }
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(Kind::Usage, message)
    }
    pub fn config(message: impl Into<String>) -> Self {
        Self::new(Kind::Config, message)
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
    pub fn exit_code(&self) -> u8 {
        match self.kind {
            Kind::Usage => 1,
            Kind::Config | Kind::Auth => 2,
            Kind::NotFound => 3,
            Kind::Api => 4,
            Kind::Permission => 5,
            Kind::RateLimit => 6,
            Kind::Network => 7,
        }
    }
    pub fn to_json(&self) -> serde_json::Value {
        let kind = match self.kind {
            Kind::Usage => "usage",
            Kind::Config => "config",
            Kind::Auth => "auth",
            Kind::NotFound => "not-found",
            Kind::Api => "api",
            Kind::Permission => "permission",
            Kind::RateLimit => "rate-limit",
            Kind::Network => "network",
        };
        serde_json::json!({
            "error": kind,
            "message": self.message,
            "status": self.status,
            "hint": self.hint,
            "exitCode": self.exit_code(),
        })
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error::config(format!("File error: {error}"))
    }
}
