use std::process::ExitCode;

use dropster::account::data_dir;
use dropster::crew::Crew;
use dropster::error::{Error, Result};
use dropster::http::Http;
use dropster::vault::Vault;
use dropster::web::{SLOW, Web, router, serve};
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
    let key = std::env::var_os("DATA_KEY").map(|k| k.to_string_lossy().into_owned());
    let vault = Vault::open_for(&dir, key.as_deref(), password.is_some());
    let crew = Crew::new(Http::new(), vault);
    let closed = crew.vault.closed.clone();
    let (router, mode) = router(Web { password, crew: crew.clone(), slow: SLOW })?;
    let listener = TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|e| Error::User(format!("Port {port} cannot be used: {e}")))?;
    println!("Dropster {} is on port {port}", env!("CARGO_PKG_VERSION"));
    if crew.vault.sorted {
        println!("The files in the data folder are now sorted into config, logs and cache");
    }
    for name in &crew.vault.stays {
        println!("{name} is not used, Dropster uses the files in config and logs. Delete it if you do not need it");
    }
    for name in &crew.vault.taken {
        println!("{name} was readable and is now encrypted");
    }
    if let Some(text) = closed {
        println!("{text}, so nothing is mined and the page stays closed");
    } else {
        if mode == "none" {
            println!(
                "No password is set, everybody who can reach the page can use it. Add one before it can be reached from the internet"
            );
        }
        crew.start()?;
    }
    tokio::select! {
        done = serve(listener, router, SLOW) => Ok(done?),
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
