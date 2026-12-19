use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicI64;

use drop_miner::account::data_dir;
use drop_miner::campaign::now;
use drop_miner::error::{Error, Result};
use drop_miner::http::Http;
use drop_miner::miner::Miner;
use drop_miner::web::{Web, router};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let port = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
    let done = match std::env::args().nth(1).as_deref() {
        None => run(port).await,
        Some("health") => health(port).await,
        Some(_) => Err(Error::User("usage: drop-miner, or drop-miner health".into())),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(port: u16) -> Result<()> {
    let dir = data_dir();
    let password = std::env::var("PASSWORD").ok().filter(|p| !p.is_empty());
    let (state, _) = watch::channel(String::new());
    let (requests, inbox) = mpsc::channel(16);
    let beat = Arc::new(AtomicI64::new(now()));
    let miner = Miner::new(Http::new(), &dir, state.clone())?;
    let mines = password.is_some();
    let router = router(Web { password, state, requests, beat: beat.clone() }, &dir)?;
    let listener = TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|e| Error::User(format!("Port {port} cannot be used: {e}")))?;
    println!("Drop Miner {} is on port {port}", env!("CARGO_PKG_VERSION"));
    if !mines {
        println!("PASSWORD is not set, so nothing is mined and the page stays closed");
    }
    let mining = async {
        if mines {
            miner.run(inbox, beat).await;
        }
        std::future::pending::<()>().await;
    };
    tokio::select! {
        done = axum::serve(listener, router) => Ok(done?),
        () = mining => Ok(()),
        () = stopped() => Ok(()),
    }
}

async fn health(port: u16) -> Result<()> {
    match Http::new().send(|c| c.get(format!("http://127.0.0.1:{port}/health"))).await? {
        (200, _) => Ok(()),
        (status, _) => Err(Error::Status(status)),
    }
}

#[cfg(unix)]
async fn stopped() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("signals can be listened to");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[cfg(not(unix))]
async fn stopped() {
    let _ = tokio::signal::ctrl_c().await;
}
