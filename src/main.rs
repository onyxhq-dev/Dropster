use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use drop_miner::account::{self, Account, Tokens, Who};
use drop_miner::campaign::now;
use drop_miner::error::{Error, Result};
use drop_miner::http::Http;
use drop_miner::import::token_from_cookies;

const USAGE: &str = "usage:
  drop-miner login                 sign in with a code
  drop-miner import <cookies.jar>  take over the login of TwitchDropsMiner";

const MAX_IMPORT: u64 = 1024 * 1024;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&args).await.unwrap_or_else(|e| {
        eprintln!("{e}");
        ExitCode::FAILURE
    })
}

async fn run(args: &[&str]) -> Result<ExitCode> {
    let dir = account::data_dir();
    let http = Http::new();
    match args {
        ["login"] => login(&http, &dir).await,
        ["import", file] => import(&http, &dir, Path::new(file)).await,
        _ => {
            eprintln!("{USAGE}");
            Ok(ExitCode::FAILURE)
        }
    }
}

async fn login(http: &Http, dir: &Path) -> Result<ExitCode> {
    let device_id = account::new_device_id();
    let code = account::start_login(http, &device_id).await?;
    println!("Open {}\nand confirm the code {}", code.uri, code.user_code);
    let tokens = loop {
        tokio::time::sleep(Duration::from_secs(code.interval)).await;
        if now() >= code.expires_at {
            println!("The code ran out, start again");
            return Ok(ExitCode::FAILURE);
        }
        match account::poll_login(http, &device_id, &code).await {
            Ok(Some(tokens)) => break tokens,
            Ok(None) => {}
            Err(e) if e.retryable() => println!("{e}, trying again"),
            Err(e) => return Err(e),
        }
    };
    let mut account = store(http, dir, tokens, device_id).await?;
    match account::renew(http, &account).await {
        Ok(tokens) => {
            account.access_token = tokens.access;
            account.refresh_token = tokens.refresh.or(account.refresh_token);
            account.save(dir)?;
            println!("Renewing works");
        }
        Err(e) => println!("Renewing does not work: {e}"),
    }
    Ok(ExitCode::SUCCESS)
}

async fn import(http: &Http, dir: &Path, file: &Path) -> Result<ExitCode> {
    if std::fs::metadata(file)?.len() > MAX_IMPORT {
        return Err(Error::Data("this file is too large for a cookies.jar"));
    }
    let token = token_from_cookies(&std::fs::read(file)?).ok_or(Error::Data("no login in this file"))?;
    store(http, dir, Tokens { access: token, refresh: None }, account::new_device_id()).await?;
    Ok(ExitCode::SUCCESS)
}

/// Checks a login with Twitch and only then replaces the stored one.
async fn store(http: &Http, dir: &Path, tokens: Tokens, device_id: String) -> Result<Account> {
    let Who { client_id, user_id, login, expires_in } = account::check(http, &tokens.access).await?;
    if ![account::TV, account::ANDROID].contains(&client_id.as_str()) {
        return Err(Error::Data("this login belongs to a different Twitch app and cannot be used"));
    }
    let account =
        Account { client_id, access_token: tokens.access, refresh_token: tokens.refresh, user_id, login, device_id };
    account.save(dir)?;
    println!("Signed in as {}", account.login);
    match expires_in {
        0 => println!("Twitch gives no end date for this login"),
        s => println!("This login lasts {} days", s / 86400),
    }
    Ok(account)
}
