use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use dropster::account::data_dir;
use dropster::crew::Crew;
use dropster::error::{Error, Result};
use dropster::http::Http;
use dropster::vault::Vault;
use dropster::web::{SLOW, Web, listen, router, serve, version};
use tokio::time::sleep;

const LOOK: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 60_000 });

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
    let owner = password.is_some();
    let vault = Vault::open_for(&dir, key.as_deref(), owner);
    let crew = Crew::new(Http::new(), vault);
    let closed = crew.vault.closed.clone();
    let (router, mode) = router(Web { password, crew: crew.clone(), slow: SLOW })?;
    let listener = listen((std::net::Ipv4Addr::UNSPECIFIED, port).into())
        .map_err(|e| Error::User(format!("Port {port} cannot be used: {e}")))?;
    println!("Dropster {} is on port {port}", version());
    if std::env::var("PORT").is_ok_and(|p| !p.is_empty() && p.parse::<u16>().is_err()) {
        println!("PORT is not the number of a port, so {port} is used");
    }
    if crew.vault.sorted {
        println!("The files in the data folder are now sorted into config, logs and cache");
    }
    for name in &crew.vault.stays {
        println!("{name} is not used, Dropster uses the files in config and logs. Delete it if you do not need it");
    }
    for name in &crew.vault.taken {
        println!("{name} was readable and is now encrypted");
    }
    if let Some(text) = &closed {
        println!("{text}, so nothing is mined and the page stays closed");
    } else {
        if mode == "none" {
            println!(
                "No password is set, everybody who can reach the page can use it. Add one before it can be reached from the internet"
            );
        }
        crew.start()?;
    }
    let done = tokio::select! {
        done = serve(listener, router, SLOW) => done,
        () = stopped() => Ok(()),
        () = writable(&dir, key.as_deref(), owner, closed.as_deref()) => {
            return Err(Error::User("The data folder can be written again, so Dropster starts again".into()));
        }
    };
    crew.stop().await;
    Ok(done?)
}

async fn writable(dir: &Path, key: Option<&str>, owner: bool, closed: Option<&str>) {
    if !closed.is_some_and(|text| text.starts_with("data folder: ")) {
        std::future::pending().await
    }
    loop {
        sleep(LOOK).await;
        if Vault::open_for(dir, key, owner).closed.is_none() {
            return;
        }
    }
}

async fn health(port: u16) -> Result<()> {
    match Http::new().strict().send(|c| c.get(format!("http://127.0.0.1:{port}/health"))).await? {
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

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;

    #[tokio::test]
    async fn a_data_folder_that_works_again_ends_the_waiting() {
        let dir = std::env::temp_dir().join(format!("dropster-writable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config"), b"a file and no folder").unwrap();
        let closed = Vault::open_for(&dir, None, true).closed.clone();
        let wait = Duration::from_millis(300);
        assert!(closed.as_ref().is_some_and(|text| text.starts_with("data folder: ")), "{closed:?}");
        assert!(timeout(wait, writable(&dir, None, true, closed.as_deref())).await.is_err());
        std::fs::remove_file(dir.join("config")).unwrap();
        assert!(timeout(wait, writable(&dir, None, true, closed.as_deref())).await.is_ok());
        for other in [None, Some("DATA_KEY is not the key of the saved data")] {
            assert!(timeout(wait, writable(&dir, None, true, other)).await.is_err(), "{other:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn the_health_check_asks_its_own_port_over_plain_http() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let count = asked.clone();
        let app = axum::Router::new().route(
            "/health",
            axum::routing::get(move || async move {
                match count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
                    0 => axum::http::StatusCode::OK,
                    _ => axum::http::StatusCode::SERVICE_UNAVAILABLE,
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        assert!(health(port).await.is_ok());
        assert!(matches!(health(port).await, Err(Error::Status(503))));
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 2);
    }
}
