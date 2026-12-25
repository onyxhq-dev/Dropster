use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Net(String),
    Status(u16),
    Login,
    Outdated(&'static str),
    Busy,
    Wait(u32),
    Twitch(String),
    Data(&'static str),
    Io(String),
    User(String),
    Refused(String),
    Unlinked,
}

impl Error {
    pub fn retryable(&self) -> bool {
        matches!(self, Error::Net(_) | Error::Busy | Error::Status(429 | 500..=599))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Net(s) => write!(f, "connection problem: {s}"),
            Error::Status(n) => write!(f, "Twitch answered with status {n}"),
            Error::Login => write!(f, "Twitch does not accept the login any more, sign in again"),
            Error::Outdated(op) => write!(f, "Twitch changed something ({op}), an update is needed"),
            Error::Busy => write!(f, "Twitch is busy"),
            Error::Wait(s) => write!(f, "asked to wait {s} seconds"),
            Error::Twitch(s) => write!(f, "Twitch refused: {s}"),
            Error::Data(s) => write!(f, "unexpected answer: {s}"),
            Error::Io(s) => write!(f, "data folder: {s}"),
            Error::User(s) | Error::Refused(s) => write!(f, "{s}"),
            Error::Unlinked => write!(f, "the game account is not linked"),
        }
    }
}

impl std::error::Error for Error {}

pub const SLOW: &str = "the answer took too long";

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() && !e.is_connect() {
            return Error::Net(SLOW.into());
        }
        let e = e.without_url();
        let mut inner: &dyn std::error::Error = &e;
        while let Some(next) = inner.source() {
            inner = next;
        }
        Error::Net(inner.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_passing_problems_are_retried() {
        for e in [Error::Net("x".into()), Error::Busy, Error::Status(429), Error::Status(500), Error::Status(599)] {
            assert!(e.retryable(), "{e}");
        }
        for e in [Error::Login, Error::Outdated("Inventory"), Error::Status(403), Error::Status(404)] {
            assert!(!e.retryable(), "{e}");
        }
    }
}
