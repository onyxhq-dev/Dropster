use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong, safe to print: no text ever holds an address or a token.
#[derive(Debug)]
pub enum Error {
    Net(String),
    Status(u16),
    Login,
    Outdated(&'static str),
    Busy,
    Twitch(String),
    Data(&'static str),
    Io(String),
    /// Something the person has to do, shown as it is.
    User(&'static str),
}

impl Error {
    /// True when the same request can work a little later.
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
            Error::Twitch(s) => write!(f, "Twitch refused: {s}"),
            Error::Data(s) => write!(f, "unexpected answer: {s}"),
            Error::Io(s) => write!(f, "data folder: {s}"),
            Error::User(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        // Stream addresses are signed, so the address must not survive here.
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
