use std::process::ExitCode;

use dropster::account::data_dir;
use dropster::crew::Crew;
use dropster::error::{Error, Result};
use dropster::http::Http;
use dropster::vault::Vault;
use dropster::web::{Web, router};
use tokio::net::TcpListener;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let port = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
    let done = match std::env::args().nth(1).as_deref() {
        None => run(port).await,
        Some("health") => health(port).await,
        Some(_) => Err(Error::User("usage: dropster, or dropster health".into())),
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
    let vault = Vault::open(&dir, std::env::var_os("DATA_KEY").map(|k| k.to_string_lossy().into_owned()).as_deref());
    let crew = Crew::new(Http::new(), vault);
    let mines = password.is_some();
    let closed = crew.vault.closed.clone();
    let router = router(Web { password, crew: crew.clone() })?;
    let listener = TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|e| Error::User(format!("Port {port} cannot be used: {e}")))?;
    println!("Dropster {} is on port {port}", env!("CARGO_PKG_VERSION"));
    for name in &crew.vault.taken {
        println!("{name} was readable and is now encrypted");
    }
    if let Some(text) = closed {
        println!("{text}, so nothing is mined and the page stays closed");
    } else if mines {
        crew.start()?;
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
