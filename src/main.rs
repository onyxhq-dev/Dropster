use std::process::ExitCode;

use drop_miner::account::data_dir;
use drop_miner::crew::Crew;
use drop_miner::error::{Error, Result};
use drop_miner::http::Http;
use drop_miner::web::{Web, router};
use tokio::net::TcpListener;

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
    let crew = Crew::new(Http::new(), &dir);
    let mines = password.is_some();
    let router = router(Web { password, crew: crew.clone() }, &dir)?;
    let listener = TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|e| Error::User(format!("Port {port} cannot be used: {e}")))?;
    println!("Drop Miner {} is on port {port}", env!("CARGO_PKG_VERSION"));
    if mines {
        crew.start().await?;
    } else {
        println!("PASSWORD is not set, so nothing is mined and the page stays closed");
    }
    tokio::select! {
        done = axum::serve(listener, router) => Ok(done?),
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
