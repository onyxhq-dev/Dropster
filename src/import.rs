//! Finds the login in the `cookies.jar` of the original TwitchDropsMiner.

use serde_json::Value;

const COOKIE: &str = "auth-token";
const TOKEN_LENGTH: usize = 30;

/// Newer files are JSON. Older ones are a Python pickle, of which only the one text is searched, nothing is run.
pub fn token_from_cookies(file: &[u8]) -> Option<String> {
    let is_token = |s: &&str| s.len() == TOKEN_LENGTH && s.bytes().all(|b| b.is_ascii_alphanumeric());
    if file.first() == Some(&b'{') {
        let sites: Value = serde_json::from_slice(file).ok()?;
        let mut tokens = sites.as_object()?.values().filter_map(|site| site[COOKIE]["value"].as_str());
        return tokens.find(is_token).map(str::to_owned);
    }
    let start = file.windows(COOKIE.len()).position(|w| w == COOKIE.as_bytes())? + COOKIE.len();
    // In a pickle a short text is the byte 0x8c, its length, then the text.
    file[start..]
        .windows(2 + TOKEN_LENGTH)
        .filter(|w| w[0] == 0x8c && usize::from(w[1]) == TOKEN_LENGTH)
        .filter_map(|w| std::str::from_utf8(&w[2..]).ok())
        .find(is_token)
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &[u8] = include_bytes!("../tests/fixtures/login-old.jar");
    const NEW: &[u8] = include_bytes!("../tests/fixtures/login-new.jar");

    #[test]
    fn finds_the_login_in_old_and_new_files() {
        for f in [OLD, NEW] {
            assert_eq!(token_from_cookies(f).as_deref(), Some("fake0token0fake0token0fake0tok"));
        }
    }

    #[test]
    fn broken_files_have_no_login() {
        for f in [&b""[..], b"{}", b"rubbish", b"auth-token", b"auth-token\x8c\xff", &OLD[..OLD.len() / 2]] {
            assert_eq!(token_from_cookies(f), None);
        }
    }
}
