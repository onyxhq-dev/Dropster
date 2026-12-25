use std::collections::HashMap;
use std::convert::Infallible;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use aws_lc_rs::{constant_time, hmac};
use axum::body::{Body, Bytes};
use axum::extract::connect_info::IntoMakeServiceWithConnectInfo;
use axum::extract::{ConnectInfo, Path as Part, RawQuery, Request as HttpRequest, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use futures_util::stream::unfold;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::spawn_blocking;
use tokio::time::{Sleep, sleep, timeout};
use tower_service::Service;

use crate::campaign::now;
use crate::crew::Crew;
use crate::error::Result;
use crate::http::Http;
use crate::import::token_from_cookies;
use crate::miner::Command;
use crate::vault::{GUARDED, SALT, Vault, stretch};

const COOKIE: &str = "dropster";
const WIDGET: &str = "widget";
const DAYS: i64 = 30;
const KEY: &str = "config/session.key";
const FREE_TRIES: u32 = 5;
const WAIT: i64 = 30;
const MAX_BODY: usize = 1024 * 1024;
const MAX_OPEN: usize = 4 * 1024;
const MAX_HEAD: usize = 64 * 1024;
const GONE: [std::io::ErrorKind; 3] =
    [std::io::ErrorKind::ConnectionAborted, std::io::ErrorKind::ConnectionReset, std::io::ErrorKind::ConnectionRefused];
const SILENCE: i64 = 10 * 60;
pub const SLOW: Duration = Duration::from_secs(30);
const UNSENT: u32 = 64 * 1024;
const PATIENCE: u32 = 10;
const PLACES: usize = 256;
const SHARE: usize = 64;
const MOST: usize = 1000;
const WAITING: usize = 64;
const SAVED: &str = "config/password.hash";
const SHORTEST: usize = 8;
const LONGEST: usize = 1000;
const FAR: &str = "Without a password this address does not open, because strangers or other websites could use it";
const ENDS: [&str; 9] =
    [".local", ".lan", ".home", ".home.arpa", ".internal", ".localdomain", ".localhost", ".fritz.box", ".ts.net"];
const BEAT: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 15 });
const VERSION: &str = env!("CARGO_PKG_VERSION");
const NEWEST: &str = "https://api.github.com/repos/onyxhq-dev/Dropster/releases/latest";
const BUILDS: &str = "https://api.github.com/repos/onyxhq-dev/Dropster/actions/workflows/packages.yml/runs?branch=main&status=success&per_page=1";
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; connect-src 'self'; \
     img-src 'self' data: https://static-cdn.jtvnw.net https://ext.cdn.kick.com https://files.kick.com; manifest-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

const FILES: [(&str, &str, &[u8]); 12] = [
    ("/", "text/html; charset=utf-8", include_bytes!("../web/index.html")),
    ("/app.js", "text/javascript; charset=utf-8", include_bytes!("../web/app.js")),
    ("/look.js", "text/javascript; charset=utf-8", include_bytes!("../web/look.js")),
    ("/style.css", "text/css; charset=utf-8", include_bytes!("../web/style.css")),
    ("/onest.woff2", "font/woff2", include_bytes!("../web/onest.woff2")),
    ("/icon.svg", "image/svg+xml", include_bytes!("../web/icon.svg")),
    ("/icon.png", "image/png", include_bytes!("../web/icon.png")),
    ("/app.png", "image/png", include_bytes!("../web/app.png")),
    ("/app.webmanifest", "application/manifest+json", include_bytes!("../web/app.webmanifest")),
    ("/lang/de.json", "application/json", include_bytes!("../web/lang/de.json")),
    ("/lang/es.json", "application/json", include_bytes!("../web/lang/es.json")),
    ("/lang/fr.json", "application/json", include_bytes!("../web/lang/fr.json")),
];

const PAGES: [&str; 7] =
    ["/mining", "/mining/{part}", "/campaigns", "/activity", "/activity/{part}", "/settings", "/settings/{part}"];

pub struct Web {
    pub password: Option<String>,
    pub crew: Arc<Crew>,
    pub slow: Duration,
}

#[derive(Default)]
struct Kept {
    secret: Vec<u8>,
    guarded: bool,
    floor: i64,
    ended: Vec<(i64, u64)>,
}

struct App {
    door: Mutex<Option<Arc<Door>>>,
    kept: Mutex<Kept>,
    turn: tokio::sync::Mutex<()>,
    ended: watch::Sender<()>,
    newest: tokio::sync::Mutex<(i64, Option<String>)>,
    web: Web,
    build: String,
}

struct Door {
    key: hmac::Key,
    mode: Mode,
    wrong: Mutex<(u32, i64)>,
}

enum Mode {
    None,
    Page(Vec<u8>),
    Container(hmac::Tag),
}

enum Opened {
    Yes(String),
    Wrong,
    Wait(i64),
}

fn cookie(value: &str, age: i64) -> Response {
    [(header::SET_COOKIE, format!("{COOKIE}={value}; HttpOnly; SameSite=Strict; Path=/; Max-Age={age}"))]
        .into_response()
}

impl IntoResponse for Opened {
    fn into_response(self) -> Response {
        match self {
            Opened::Yes(value) => cookie(&value, DAYS * 86400),
            Opened::Wrong => (StatusCode::FORBIDDEN, "Wrong password").into_response(),
            Opened::Wait(s) => {
                (StatusCode::TOO_MANY_REQUESTS, format!("Too many wrong passwords, try again in {s} seconds"))
                    .into_response()
            }
        }
    }
}

impl Kept {
    fn read(vault: &Vault, guarded: bool) -> Result<Kept> {
        let path = vault.root.join(KEY);
        let body = vault.read(&path)?.unwrap_or_default();
        let mut kept = Kept { secret: vec![0; GUARDED], guarded, ..Kept::default() };
        match body.split_at_checked(GUARDED) {
            Some((secret, rest)) => {
                let numbers = rest.get(1..).unwrap_or_default().as_chunks::<8>().0;
                let mut numbers = numbers.iter().map(|number| i64::from_be_bytes(*number));
                kept.secret.copy_from_slice(secret);
                kept.floor = numbers.next().unwrap_or_default();
                kept.ended = std::iter::from_fn(|| Some((numbers.next()?, numbers.next()? as u64))).collect();
            }
            None => getrandom::fill(&mut kept.secret).expect("the system has random numbers"),
        }
        if kept.body() != body {
            vault.write(&path, &kept.body())?;
        }
        Ok(kept)
    }

    fn goes_on(&self, one: &(i64, u64)) -> bool {
        one.0 - DAYS * 86400 > self.floor && !self.ended.contains(one)
    }

    fn body(&self) -> Vec<u8> {
        let ended = self.ended.iter().flat_map(|(ends, id)| [ends.to_be_bytes(), id.to_be_bytes()]).flatten();
        let head = self.secret.iter().copied().chain([self.guarded.into()]);
        head.chain(self.floor.to_be_bytes()).chain(ended).collect()
    }
}

async fn stretched(salt: Vec<u8>, password: String) -> [u8; 32] {
    spawn_blocking(move || stretch(&salt, password.as_bytes())).await.expect("the hash does not fail")
}

async fn lasting(work: impl Future<Output = Response> + Send + 'static) -> Response {
    tokio::spawn(work).await.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

impl Door {
    fn new(secret: &[u8], password: Option<&str>, saved: Option<Vec<u8>>) -> Door {
        let more = password.map(str::as_bytes).or(saved.as_deref()).unwrap_or_default();
        let key = hmac::Key::new(hmac::HMAC_SHA256, &[secret, more].concat());
        let mode = match (password, saved) {
            (Some(password), _) => Mode::Container(hmac::sign(&key, password.as_bytes())),
            (None, Some(saved)) => Mode::Page(saved),
            (None, None) => Mode::None,
        };
        Door { key, mode, wrong: Mutex::new((0, 0)) }
    }

    fn name(&self) -> &'static str {
        match self.mode {
            Mode::None => "none",
            Mode::Page(_) => "page",
            Mode::Container(_) => "container",
        }
    }

    async fn open(&self, password: &str, now: i64) -> Opened {
        let wait = self.wrong.lock().expect("never held while something fails").1 - now;
        if wait > 0 {
            return Opened::Wait(wait);
        }
        let right = match &self.mode {
            Mode::None => false,
            Mode::Page(saved) => {
                let (salt, hash) = saved.split_at_checked(SALT).unwrap_or_default();
                let given = stretched(salt.to_vec(), password.to_owned()).await;
                constant_time::verify_slices_are_equal(&given, hash).is_ok()
            }
            Mode::Container(tag) => hmac::verify(&self.key, password.as_bytes(), tag.as_ref()).is_ok(),
        };
        let mut wrong = self.wrong.lock().expect("never held while something fails");
        if right {
            *wrong = (0, 0);
            return Opened::Yes(self.cookie(now));
        }
        wrong.0 += 1;
        if wrong.0 >= FREE_TRIES {
            wrong.1 = now + WAIT;
        }
        Opened::Wrong
    }

    fn sign(&self, text: &str) -> String {
        hmac::sign(&self.key, text.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn signed(&self, text: &str, hex: &str) -> bool {
        let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
        let tag: Option<Vec<u8>> = hex.as_bytes().chunks(2).map(byte).collect();
        tag.is_some_and(|tag| hmac::verify(&self.key, text.as_bytes(), &tag).is_ok())
    }

    fn cookie(&self, now: i64) -> String {
        let mut id = [0; 8];
        getrandom::fill(&mut id).expect("the system has random numbers");
        let text = format!("{}.{:016x}", now + DAYS * 86400, u64::from_be_bytes(id));
        format!("{text}.{}", self.sign(&text))
    }

    fn knows(&self, cookie: &str, now: i64) -> Option<(i64, u64)> {
        let (text, hex) = cookie.rsplit_once('.')?;
        let ends = text.split('.').next()?.parse().ok().filter(|ends| now < *ends)?;
        let id = u64::from_str_radix(hex.get(..16)?, 16).ok()?;
        self.signed(text, hex).then_some((ends, id))
    }
}

fn local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let shared = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64;
            ip.is_private() || ip.is_loopback() || ip.is_link_local() || shared
        }
        IpAddr::V6(ip) => ip.to_ipv4_mapped().map_or_else(
            || ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
            |ip| local_ip(ip.into()),
        ),
    }
}

fn opens(host: &str, secure: bool) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let port = |(_, port): &(&str, &str)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
    let (name, port) = match host.parse::<Ipv6Addr>() {
        Ok(_) => (&*host, false),
        Err(_) => host.rsplit_once(':').filter(port).map_or((&*host, false), |(name, _)| (name, true)),
    };
    let name = name.strip_suffix('.').unwrap_or(name);
    let name = name.strip_prefix('[').and_then(|name| name.strip_suffix(']')).unwrap_or(name);
    if let Ok(ip) = name.parse() {
        return local_ip(ip);
    }
    let letters = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    let number = name.rsplit('.').next().is_some_and(|last| last.bytes().all(|b| b.is_ascii_digit()));
    let near = !name.contains('.') || ENDS.iter().any(|end| name.ends_with(end));
    letters && (near || !number && (!port || secure))
}

fn at_home(request: &HttpRequest) -> bool {
    let headers = request.headers();
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().is_some_and(|peer| local_ip(peer.0.ip()));
    let secure = headers.contains_key("sec-fetch-site");
    let mut hosts = headers.get_all(header::HOST).iter();
    let host = hosts.next().and_then(|host| host.to_str().ok());
    let near = |(_, host): (&str, &str)| opens(host, secure);
    let origin = |o: &HeaderValue| o.to_str().ok().and_then(|o| o.split_once("://")).is_some_and(near);
    peer && hosts.next().is_none()
        && host.is_some_and(|host| opens(host, secure))
        && headers.get_all(header::ORIGIN).iter().all(origin)
        && request.uri().authority().is_none_or(|target| opens(target.as_str(), secure))
}

impl App {
    fn door(&self) -> Option<Arc<Door>> {
        self.door.lock().expect("never held while something fails").clone()
    }

    fn refused(&self, request: &HttpRequest) -> bool {
        self.door().is_some_and(|door| matches!(door.mode, Mode::None)) && !at_home(request)
    }

    fn sessions(&self, door: &Door, headers: &HeaderMap) -> Vec<(i64, u64)> {
        let cookies = headers.get_all(header::COOKIE).iter().filter_map(|c| c.to_str().ok());
        let ours = cookies.flat_map(|c| c.split(';')).filter_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='));
        let kept = self.kept.lock().expect("never held while something fails");
        ours.filter_map(|c| door.knows(c, now())).filter(|one| kept.goes_on(one)).collect()
    }

    fn signed_in(&self, request: &HttpRequest) -> bool {
        self.door().is_some_and(|door| match door.mode {
            Mode::None => at_home(request),
            _ => !self.sessions(&door, request.headers()).is_empty(),
        })
    }

    fn lock(&self, headers: &HeaderMap) -> Result<()> {
        let (Some(door), now) = (self.door(), now()) else {
            return Ok(());
        };
        let ours = self.sessions(&door, headers);
        if ours.is_empty() {
            return Ok(());
        }
        let mut kept = self.kept.lock().expect("never held while something fails");
        kept.ended.retain(|(ends, _)| *ends > now);
        kept.ended.extend(ours);
        if kept.ended.len() > MOST {
            (kept.floor, kept.ended) = (now, vec![]);
        }
        let saved = self.web.crew.vault.write(&self.web.crew.vault.root.join(KEY), &kept.body());
        drop(kept);
        self.ended.send_replace(());
        saved
    }

    fn guard(&self, guarded: bool) -> Result<()> {
        let mut kept = self.kept.lock().expect("never held while something fails");
        if kept.guarded == guarded {
            return Ok(());
        }
        kept.guarded = guarded;
        let saved = self.web.crew.vault.write(&self.web.crew.vault.root.join(KEY), &kept.body());
        kept.guarded = saved.is_ok() == guarded;
        saved
    }

    fn goes_on(&self, door: &Arc<Door>, sessions: &[(i64, u64)]) -> bool {
        let kept = self.kept.lock().expect("never held while something fails");
        let open = sessions.is_empty() || sessions.iter().any(|one| kept.goes_on(one));
        open && self.door().is_some_and(|now| Arc::ptr_eq(&now, door))
    }

    async fn tell(&self, seat: u32, command: Command) -> Response {
        match self.web.crew.tell(seat, command).await {
            Some(Ok(text)) => text.into_response(),
            Some(Err(text)) => (StatusCode::CONFLICT, text).into_response(),
            None => (StatusCode::GONE, "This account is not here any more").into_response(),
        }
    }

    async fn open(&self, password: String) -> Response {
        let _turn = self.turn.lock().await;
        match self.door().filter(|door| !matches!(door.mode, Mode::None)) {
            Some(door) => door.open(&password, now()).await.into_response(),
            None => (StatusCode::FORBIDDEN, "No password is set").into_response(),
        }
    }

    async fn change(&self, given: Change) -> Response {
        let _turn = self.turn.lock().await;
        let Some(door) = self.door() else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        match door.mode {
            Mode::None => {}
            Mode::Page(_) => match door.open(&given.old, now()).await {
                Opened::Yes(_) => {}
                no => return no.into_response(),
            },
            Mode::Container(_) => {
                return (StatusCode::CONFLICT, "The password is set in the settings of the container").into_response();
            }
        }
        let (vault, removes) = (&self.web.crew.vault, given.new.is_empty() && matches!(door.mode, Mode::Page(_)));
        let path = vault.root.join(SAVED);
        let saved = if removes {
            self.guard(false).and_then(|()| vault.remove(SAVED)).map(|()| None)
        } else if given.new.chars().count() < SHORTEST {
            return (StatusCode::CONFLICT, format!("The password needs at least {SHORTEST} characters"))
                .into_response();
        } else if given.new.chars().count() > LONGEST {
            return (StatusCode::CONFLICT, format!("The password can have at most {LONGEST} characters"))
                .into_response();
        } else {
            let mut body = vec![0; SALT];
            getrandom::fill(&mut body).expect("the system has random numbers");
            body.extend(stretched(body.clone(), given.new).await);
            vault.write(&path, &body).and_then(|()| self.guard(true)).map(|()| Some(body))
        };
        let door = match saved {
            Ok(saved) => {
                let secret = &self.kept.lock().expect("never held while something fails").secret;
                Arc::new(Door::new(secret, None, saved))
            }
            Err(e) => {
                let _ = self.guard(matches!(door.mode, Mode::Page(_)));
                return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
        };
        let answer = if removes { cookie("", 0) } else { cookie(&door.cookie(now()), DAYS * 86400) };
        *self.door.lock().expect("never held while something fails") = Some(door);
        self.ended.send_replace(());
        answer
    }
}

type Shared = State<Arc<App>>;

pub fn router(web: Web) -> Result<(IntoMakeServiceWithConnectInfo<Router, SocketAddr>, &'static str)> {
    let vault = &web.crew.vault;
    let fixed = web.password.as_deref().filter(|p| !p.is_empty());
    let (mut kept, mut door) = (Kept::default(), None);
    if vault.closed.is_none() {
        let saved = vault.read(&vault.root.join(SAVED))?;
        kept = Kept::read(vault, saved.is_some())?;
        door = Some(Arc::new(Door::new(&kept.secret, fixed, saved.filter(|_| fixed.is_none()))));
    }
    let mode = door.as_ref().map_or("none", |door| door.name());
    let mut hasher = DefaultHasher::new();
    (FILES, VERSION).hash(&mut hasher);
    let (turn, ended, build) = (Default::default(), watch::channel(()).0, format!("{:x}", hasher.finish()));
    let app = Arc::new(App {
        door: Mutex::new(door),
        kept: Mutex::new(kept),
        turn,
        ended,
        newest: Default::default(),
        web,
        build: build.clone(),
    });
    let inside = Router::new()
        .route("/api/state/{seat}", get(state))
        .route("/api/command/{seat}", post(command))
        .route("/api/login-file/{seat}", post(login_file))
        .route("/api/search", post(search))
        .route("/api/newest", get(newest))
        .route("/api/add", post(add))
        .route("/api/close", post(close))
        .route("/api/password", post(password))
        .route_layer(from_fn_with_state(app.clone(), only_signed_in));
    let near = Router::new().route("/api/open", post(open)).route_layer(from_fn_with_state(app.clone(), only_near));
    let mut router = Router::new()
        .route("/api/hello", get(hello))
        .route("/health", get(health))
        .route("/api/widget/{seat}", get(widget))
        .merge(inside)
        .merge(near);
    let (_, kind, body) = FILES[0];
    for (path, kind, body) in FILES.into_iter().chain(PAGES.map(|path| (path, kind, body))) {
        let keep = if kind == "font/woff2" { "max-age=31536000, immutable" } else { "no-cache" };
        let build = build.clone();
        let answer = move |headers: HeaderMap| async move {
            let known = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok());
            let tag = [(header::ETAG, format!("\"{build}\"")), (header::CACHE_CONTROL, keep.to_owned())];
            if known.is_some_and(|known| known.contains(&build)) {
                return (StatusCode::NOT_MODIFIED, tag).into_response();
            }
            (tag, [(header::CONTENT_TYPE, kind)], body).into_response()
        };
        router = router.route(path, get(answer));
    }
    let router = router.layer(from_fn(guard)).with_state(app);
    Ok((router.into_make_service_with_connect_info(), mode))
}

struct Steady {
    stream: TcpStream,
    slow: Duration,
    stuck: Option<Pin<Box<Sleep>>>,
}

impl AsyncRead for Steady {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Steady {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let wrote = Pin::new(&mut self.stream).poll_write(cx, buf);
        if wrote.is_ready() {
            self.stuck = None;
            return wrote;
        }
        let longest = self.slow * 4;
        ready!(self.stuck.get_or_insert_with(|| Box::pin(sleep(longest))).as_mut().poll(cx));
        let _ = self.stream.set_zero_linger();
        Poll::Ready(Err(std::io::ErrorKind::TimedOut.into()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

pub fn listen(at: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = TcpSocket::new_v4()?;
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.set_send_buffer_size(UNSENT)?;
    socket.bind(at)?;
    socket.listen(128)
}

pub async fn serve(
    listener: TcpListener,
    mut make: IntoMakeServiceWithConnectInfo<Router, SocketAddr>,
    slow: Duration,
) -> std::io::Result<()> {
    let (places, callers) = (Arc::new(Semaphore::new(PLACES)), Arc::new(Mutex::new(HashMap::new())));
    let mut builder = Builder::new(TokioExecutor::new()).http1_only();
    builder.http1().timer(TokioTimer::new()).header_read_timeout(slow).max_buf_size(MAX_HEAD);
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(caller) => caller,
            Err(e) if GONE.contains(&e.kind()) => continue,
            Err(_) => {
                sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        let own = peer.ip() == Ipv4Addr::LOCALHOST;
        let taken = move |callers: &Mutex<HashMap<IpAddr, usize>>, by: isize| {
            let mut callers = callers.lock().expect("never held while something fails");
            let open = callers.entry(peer.ip()).or_default();
            *open = open.saturating_add_signed(by);
            let mine = *open;
            callers.retain(|_, open| *open > 0);
            let others: usize =
                callers.iter().filter(|(ip, _)| **ip != Ipv4Addr::LOCALHOST).map(|(_, open)| open).sum();
            mine > SHARE || !own && others > PLACES + WAITING
        };
        if taken(&callers, 1) {
            taken(&callers, -1);
            continue;
        }
        let service = TowerToHyperService::new(make.call(peer).await.unwrap_or_else(|never| match never {}));
        let (builder, callers, places) = (builder.clone(), callers.clone(), places.clone());
        tokio::spawn(async move {
            let _place = if own { None } else { places.acquire_owned().await.ok() };
            let stream = Steady { stream, slow, stuck: None };
            let _ = builder.serve_connection(TokioIo::new(stream), service).await;
            taken(&callers, -1);
        });
    }
}

async fn whole(
    app: &App,
    request: HttpRequest,
    most: usize,
    longest: u32,
) -> std::result::Result<HttpRequest, Response> {
    let (head, body) = request.into_parts();
    let (slow, mut parts) = (app.web.slow, body.into_data_stream());
    let read = async {
        let mut all = vec![];
        loop {
            match timeout(slow, parts.next()).await {
                Ok(Some(Ok(part))) if all.len() + part.len() <= most => all.extend(part),
                Ok(Some(_)) => return Err(StatusCode::PAYLOAD_TOO_LARGE),
                Ok(None) => return Ok(all),
                Err(_) => return Err(StatusCode::REQUEST_TIMEOUT),
            }
        }
    };
    match timeout(slow * longest, read).await {
        Ok(Ok(body)) => Ok(HttpRequest::from_parts(head, Body::from(body))),
        Ok(Err(status)) => Err(status.into_response()),
        Err(_) => Err(StatusCode::REQUEST_TIMEOUT.into_response()),
    }
}

fn from_another_site(request: &HttpRequest) -> bool {
    let text = |name: HeaderName| request.headers().get(name).and_then(|v| v.to_str().ok());
    let here = text(header::HOST).unwrap_or_default();
    let ours = text(HeaderName::from_static("x-dropster")) == Some("1")
        && request.headers().get_all("sec-fetch-site").iter().all(|site| site == "same-origin");
    request.method() == Method::POST
        && !ours
        && text(header::ORIGIN).is_some_and(|o| o.split_once("://").is_none_or(|(_, host)| host != here))
}

async fn guard(request: HttpRequest, next: Next) -> Response {
    let private = request.uri().path().starts_with("/api/");
    let mut response = if from_another_site(&request) {
        (StatusCode::FORBIDDEN, "This was sent by another website").into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if private && !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

async fn only_signed_in(State(app): Shared, request: HttpRequest, next: Next) -> Response {
    if app.signed_in(&request) {
        let session = app.door().is_some_and(|door| !matches!(door.mode, Mode::None));
        match whole(&app, request, MAX_BODY, if session { PATIENCE } else { 1 }).await {
            Ok(request) => next.run(request).await,
            Err(answer) => answer,
        }
    } else if app.refused(&request) {
        (StatusCode::FORBIDDEN, FAR).into_response()
    } else {
        (StatusCode::UNAUTHORIZED, "Enter the password first").into_response()
    }
}

async fn only_near(State(app): Shared, request: HttpRequest, next: Next) -> Response {
    if app.refused(&request) {
        return (StatusCode::FORBIDDEN, FAR).into_response();
    }
    match whole(&app, request, MAX_OPEN, 1).await {
        Ok(request) => next.run(request).await,
        Err(answer) => answer,
    }
}

async fn hello(State(app): Shared, request: HttpRequest) -> Json<Value> {
    let (signed_in, door, vault) = (app.signed_in(&request), app.door(), &app.web.crew.vault);
    Json(json!({
        "password": door.as_ref().map_or("none", |door| door.name()), "signed_in": signed_in,
        "refused": app.refused(&request), "now": now(), "version": signed_in.then(version), "build": app.build,
        "widget": door.filter(|_| signed_in).map(|door| door.sign(WIDGET)),
        "closed": vault.closed, "encrypted": signed_in.then(|| vault.encrypted()),
    }))
}

async fn widget(State(app): Shared, Part(seat): Part<u32>, RawQuery(query): RawQuery) -> Response {
    let key =
        query.as_deref().and_then(|q| q.split('&').find_map(|part| part.strip_prefix("key="))).unwrap_or_default();
    if !app.door().is_some_and(|door| door.signed(WIDGET, key)) {
        return (StatusCode::UNAUTHORIZED, "Copy the address from the settings again").into_response();
    }
    let state = app.web.crew.state(seat).map(|state| state.borrow().clone()).unwrap_or_default();
    let text = app.web.crew.people.borrow().get(&seat).map(|p| p.text.clone());
    let state: Value = serde_json::from_str(&state).unwrap_or_default();
    let state = if state["seat"] == seat { state } else { Value::Null };
    Json(summary(&state, text, now())).into_response()
}

fn summary(state: &Value, status: Option<String>, now: i64) -> Value {
    let find = |list: &Value, id: &Value| list.as_array()?.iter().find(|one| one["id"] == *id).cloned();
    let current = &state["current"];
    let campaign = find(&state["campaigns"], &current["campaign"]).unwrap_or_default();
    let drop = find(&campaign["drops"], &current["drop"]).unwrap_or_default();
    let number = |value: &Value| value.as_i64().unwrap_or(0);
    let sign = current["confirmed"].as_i64().unwrap_or(number(&current["since"]));
    let ahead = (now.min(sign + 180) - number(&current["from"])).max(0);
    let minutes = ((number(&drop["need"]) * 60 - ahead).max(0) + 59) / 60;
    let percent = (number(&drop["minutes"]) * 60 + ahead) * 100 / (number(&drop["required"]).max(1) * 60);
    let time = if minutes < 60 { format!("{minutes} min") } else { format!("{} h {} min", minutes / 60, minutes % 60) };
    let running = !drop.is_null();
    json!({
        "status": status, "game": campaign["game"], "drop": drop["name"], "channel": current["channel"], "image": drop["image"],
        "percent": running.then_some(percent.min(100)), "minutes_left": running.then_some(minutes),
        "time_left": running.then_some(time), "next": state["queue"].as_array().map_or(0, Vec::len),
    })
}

#[derive(Deserialize)]
struct Password {
    password: String,
}

#[derive(Deserialize)]
struct Change {
    #[serde(default)]
    old: String,
    new: String,
}

async fn open(State(app): Shared, Json(given): Json<Password>) -> Response {
    lasting(async move { app.open(given.password).await }).await
}

async fn password(State(app): Shared, Json(given): Json<Change>) -> Response {
    lasting(async move { app.change(given).await }).await
}

async fn close(State(app): Shared, headers: HeaderMap) -> Response {
    match app.lock(&headers) {
        Ok(()) => cookie("", 0),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn command(State(app): Shared, Part(seat): Part<u32>, Json(command): Json<Command>) -> Response {
    app.tell(seat, command).await
}

async fn search(State(app): Shared, Json(name): Json<String>) -> Response {
    match crate::twitch::search(&app.web.crew.http, &name).await {
        Ok(found) => Json(found).into_response(),
        Err(_) => (StatusCode::BAD_GATEWAY, "Twitch cannot be reached, trying again").into_response(),
    }
}

fn nightly() -> Option<u64> {
    option_env!("NIGHTLY")?.parse().ok()
}

pub fn version() -> String {
    nightly().map_or(VERSION.into(), |build| format!("{VERSION} nightly {build}"))
}

fn newer(version: &str) -> bool {
    let numbers = |v: &str| v.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u32>>>();
    numbers(version).is_some_and(|found| found.len() == 3 && Some(found) > numbers(VERSION))
}

async fn look(http: &Http, nightly: Option<u64>) -> Option<Option<String>> {
    let address = if nightly.is_some() { BUILDS } else { NEWEST };
    let answer = http.send(|c| c.get(address).header("user-agent", "Dropster")).await;
    let (_, body) = answer.ok().filter(|(status, _)| *status == 200)?;
    let told: Value = serde_json::from_slice(&body).ok()?;
    let Some(mine) = nightly else {
        return Some(told["tag_name"].as_str()?.strip_prefix('v').filter(|v| newer(v)).map(str::to_owned));
    };
    let last = told["workflow_runs"][0]["run_number"].as_u64()?;
    Some((last > mine).then(|| format!("nightly {last}")))
}

async fn newest(State(app): Shared) -> Json<Option<String>> {
    let mut known = app.newest.lock().await;
    if known.0 <= now() {
        *known = match look(&app.web.crew.http, nightly()).await {
            Some(found) => (now() + 6 * 3600, found),
            None => (now() + 3600, known.1.take()),
        };
    }
    Json(known.1.clone())
}

async fn add(State(app): Shared) -> Response {
    match app.web.crew.add() {
        Ok(seat) => seat.to_string().into_response(),
        Err(e) => (StatusCode::CONFLICT, e.to_string()).into_response(),
    }
}

async fn login_file(State(app): Shared, Part(seat): Part<u32>, file: Bytes) -> Response {
    match token_from_cookies(&file) {
        Some(token) => app.tell(seat, Command::Token { token }).await,
        None => (StatusCode::CONFLICT, "No login was found in this file").into_response(),
    }
}

async fn state(State(app): Shared, Part(seat): Part<u32>, headers: HeaderMap) -> Response {
    let (Some(mut page), Some(door)) = (app.web.crew.state(seat), app.door()) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let (mut people, ended) = (app.web.crew.people.subscribe(), app.ended.subscribe());
    page.mark_changed();
    people.mark_changed();
    let who = (app.clone(), app.sessions(&door, &headers), door);
    let stream = unfold((page, people, ended, who), |(mut page, mut people, mut ended, who)| async move {
        loop {
            let event = tokio::select! {
                biased;
                _ = ended.changed() => {
                    if who.0.goes_on(&who.2, &who.1) {
                        continue;
                    }
                    return None;
                }
                changed = people.changed() => {
                    changed.ok()?;
                    let all: Vec<Value> = people.borrow_and_update().iter().map(|(id, p)| json!({"id": id, "person": p})).collect();
                    Event::default().event("people").data(Value::from(all).to_string())
                }
                changed = page.changed() => {
                    changed.ok()?;
                    let text = page.borrow_and_update().clone();
                    if text.is_empty() {
                        continue;
                    }
                    Event::default().data(text)
                }
            };
            return Some((Ok::<_, Infallible>(event), (page, people, ended, who)));
        }
    });
    let beat = KeepAlive::new().interval(BEAT).event(Event::default().event("beat").data("1"));
    ([("x-accel-buffering", "no")], Sse::new(stream).keep_alive(beat)).into_response()
}

async fn health(State(app): Shared) -> StatusCode {
    if app.door().is_none() || app.web.crew.quiet(now()) < SILENCE {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::tests::temp_dir;
    use crate::crew::{Person, Seat};
    use crate::miner::Request;
    use crate::vault::tests::{KEY, files, holds};
    use reqwest::{Client, RequestBuilder, Response};
    use std::path::Path;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::time::Instant;
    use tokio::net::{TcpSocket, TcpStream};
    use tokio::sync::{mpsc, watch};

    struct Page {
        at: String,
        client: Client,
        crew: Arc<Crew>,
        state: watch::Sender<String>,
        beat: Arc<AtomicI64>,
    }

    fn seat(name: &'static str) -> Seat {
        let (requests, mut inbox) = mpsc::channel::<Request>(8);
        let task = tokio::spawn(async move {
            while let Some(r) = inbox.recv().await {
                let _ = r.reply.send(match r.command {
                    Command::Games { games } => Ok(format!("{name}{}", games.join("+"))),
                    Command::Token { token } => Ok(token),
                    _ => Err("not now".into()),
                });
            }
        });
        Seat { state: watch::channel(String::new()).0, requests, beat: Arc::new(AtomicI64::new(now())), task }
    }

    async fn page(dir: &Path, password: Option<&str>) -> Page {
        page_with(Vault::open(dir, None), password).await
    }

    async fn page_with(vault: Arc<Vault>, password: Option<&str>) -> Page {
        page_on(Http::new(), vault, password).await
    }

    async fn page_on(http: Http, vault: Arc<Vault>, password: Option<&str>) -> Page {
        page_for(http, vault, password, SLOW).await
    }

    async fn hasty_page(password: Option<&str>) -> Page {
        page_for(Http::new(), Vault::open(&temp_dir(), None), password, Duration::from_secs(1)).await
    }

    async fn page_for(http: Http, vault: Arc<Vault>, password: Option<&str>, slow: Duration) -> Page {
        let (crew, first) = (Crew::new(http, vault), seat(""));
        let (state, beat) = (first.state.clone(), first.beat.clone());
        crew.put(1, first);
        let web = Web { password: password.map(Into::into), crew: crew.clone(), slow };
        let listener = listen((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let router = router(web).unwrap().0;
        tokio::spawn(serve(listener, router, slow));
        Page { at, client: Client::new(), crew, state, beat }
    }

    impl Page {
        fn get(&self, path: &str) -> RequestBuilder {
            self.client.get(format!("{}{path}", self.at))
        }
        fn post(&self, path: &str, body: &str) -> RequestBuilder {
            let request = self.client.post(format!("{}{path}", self.at));
            request.header("content-type", "application/json").body(body.to_owned())
        }
        async fn open(&self, password: &str) -> Response {
            self.post("/api/open", &format!("{{\"password\":\"{password}\"}}")).send().await.unwrap()
        }
        async fn cookie(&self, password: &str) -> String {
            cookie_of(&self.open(password).await)
        }
        async fn hello(&self, cookie: &str) -> Value {
            let text = self.get("/api/hello").header("cookie", cookie).send().await.unwrap().text().await.unwrap();
            serde_json::from_str(&text).unwrap()
        }
        async fn change(&self, cookie: &str, body: Value) -> Response {
            self.post("/api/password", &body.to_string()).header("cookie", cookie).send().await.unwrap()
        }
        async fn signed_in(&self, cookie: &str) -> bool {
            let hello = self.get("/api/hello").header("cookie", cookie).send().await.unwrap().text().await.unwrap();
            hello.contains("\"signed_in\":true")
        }
    }

    fn cookie_of(answer: &Response) -> String {
        assert_eq!(answer.status(), 200);
        let cookie = answer.headers()["set-cookie"].to_str().unwrap().to_owned();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"), "{cookie}");
        cookie.split(';').next().unwrap().to_owned()
    }

    async fn raw(p: &Page, from: &str, text: &str) -> TcpStream {
        let socket = TcpSocket::new_v4().unwrap();
        socket.bind(format!("{from}:0").parse().unwrap()).unwrap();
        let stream = socket.connect(p.at["http://".len()..].parse().unwrap()).await.unwrap();
        assert_eq!(stream.try_write(text.as_bytes()).unwrap(), text.len());
        stream
    }

    async fn all_of(stream: &TcpStream) -> String {
        let (mut all, mut part) = (vec![], [0; 4096]);
        while stream.readable().await.is_ok() {
            match stream.try_read(&mut part) {
                Ok(0) => break,
                Ok(n) => all.extend(&part[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&all).into_owned()
    }

    async fn said(answer: Response) -> (u16, String) {
        (answer.status().as_u16(), answer.text().await.unwrap())
    }

    const GAMES: &str = "{\"do\":\"games\",\"games\":[\"a\"]}";
    const SHORT: &str = "The password needs at least 8 characters";
    const FIXED: &str = "The password is set in the settings of the container";

    const LANGUAGES: [&str; 3] = ["de", "fr", "es"];

    fn language(name: &str) -> Value {
        serde_json::from_slice(&std::fs::read(format!("web/lang/{name}.json")).unwrap()).unwrap()
    }

    fn quoted(code: &str) -> Vec<String> {
        let (mut found, mut rest) = (vec![], code);
        while let Some(start) = rest.find(['\'', '"', '`']) {
            let mark = rest[start..].chars().next().unwrap();
            let Some(end) = rest[start + 1..].find(mark) else { break };
            found.push(rest[start + 1..start + 1 + end].to_owned());
            rest = &rest[start + end + 2..];
        }
        found
    }

    fn first_part(code: &str) -> &str {
        let (mut depth, mut mark) = (0, None);
        for (i, c) in code.char_indices() {
            match (mark, c) {
                (Some(m), _) if m == c => mark = None,
                (Some(_), _) => {}
                (None, '\'' | '"' | '`') => mark = Some(c),
                (None, '(' | '[') => depth += 1,
                (None, ',' | ')') if depth == 0 => return &code[..i],
                (None, ')' | ']') => depth -= 1,
                _ => {}
            }
        }
        code
    }

    fn texts_of_the_page() -> Vec<String> {
        let script = include_str!("../web/app.js");
        let mut texts = vec![];
        for (i, _) in script.match_indices("t(") {
            if !script[..i].ends_with(|c: char| c.is_alphanumeric() || "._$".contains(c)) {
                texts.extend(quoted(first_part(&script[i + 2..])));
            }
        }
        for name in ["MODES", "PARTS", "VIEWS", "ABOUT", "CHARTS", "FILTERS"] {
            let start = script.find(&format!("const {name} = [")).unwrap();
            let end = start + script[start..].find("];").unwrap();
            texts.extend(quoted(&script[start..end]).into_iter().filter(|t| t.starts_with(char::is_uppercase)));
        }
        let page = include_str!("../web/index.html").split_once("<body>").unwrap().1;
        for piece in page.split('<').filter_map(|p| p.split_once('>')) {
            texts.push(piece.1.trim().to_owned());
            for name in [" title=\"", " placeholder=\"", " aria-label=\""] {
                texts.extend(piece.0.split_once(name).map(|(_, t)| t.split('"').next().unwrap().to_owned()));
            }
        }
        texts.retain(|t| !["", "Dropster", "Dr", "pster"].contains(&t.as_str()));
        texts
    }

    #[test]
    fn every_text_of_the_page_is_there_in_every_language() {
        let texts = texts_of_the_page();
        assert!(texts.len() > 140, "{}", texts.len());
        for name in LANGUAGES {
            let words = language(name);
            let missing: Vec<_> = texts.iter().filter(|t| !words["page"][t.as_str()].is_string()).collect();
            assert!(missing.is_empty(), "{name}: {missing:?}");
        }
    }

    #[test]
    fn a_translation_keeps_the_gaps_for_names_and_numbers() {
        let first = language(LANGUAGES[0]);
        for name in LANGUAGES {
            let words = language(name);
            for part in ["page", "said"] {
                let keys = |v: &Value| v[part].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
                assert_eq!(keys(&words), keys(&first), "{name}");
                for (text, other) in words[part].as_object().unwrap() {
                    let gaps = |t: &str| t.matches("{}").count();
                    assert_eq!(gaps(text), gaps(other.as_str().unwrap()), "{name}: {text}");
                }
            }
        }
    }

    #[test]
    fn what_is_said_about_the_key_is_there_in_every_language() {
        let dir = temp_dir();
        Vault::open(&dir, Some(KEY)).write(&dir.join("settings.json"), b"{}").unwrap();
        let said = [
            Vault::open(&dir, None).closed.clone().unwrap(),
            Vault::open(&dir, Some("another key for it")).closed.clone().unwrap(),
            Vault::open(&temp_dir(), Some("no real key")).closed.clone().unwrap(),
            "{} in the data folder is damaged".into(),
            "{} in the data folder is missing and only PASSWORD in the settings of the container opens Dropster again".into(),
            "{} in the data folder is not encrypted and only PASSWORD in the settings of the container opens Dropster again"
                .into(),
            "{} in the data folder cannot be moved to {}: {}".into(),
        ];
        for name in LANGUAGES {
            let words = language(name);
            let missing: Vec<_> = said.iter().filter(|t| !words["said"][t.as_str()].is_string()).collect();
            assert!(missing.is_empty(), "{name}: {missing:?}");
        }
    }

    #[tokio::test]
    async fn every_page_has_its_own_address() {
        let page = page(&temp_dir(), Some("right")).await;
        for path in [
            "/",
            "/mining",
            "/mining/plan",
            "/campaigns",
            "/activity",
            "/activity/codes",
            "/settings",
            "/settings/accounts",
        ] {
            let answer = page.client.get(format!("{}{path}", page.at)).send().await.unwrap();
            assert_eq!(answer.status(), 200, "{path}");
            assert_eq!(answer.text().await.unwrap(), include_str!("../web/index.html"), "{path}");
        }
        let answer = page.client.get(format!("{}/nothing", page.at)).send().await.unwrap();
        assert_eq!(answer.status(), 404);
    }

    #[tokio::test]
    async fn every_file_the_page_asks_for_is_served() {
        let page = page(&temp_dir(), Some("right")).await;
        let html = include_str!("../web/index.html");
        let head = html.split("</head>").next().unwrap();
        let files: Vec<&str> = head.split("=\"/").skip(1).map(|part| part.split('"').next().unwrap()).collect();
        assert!(files.len() >= 5 && files.contains(&"look.js"), "{files:?}");
        for file in files {
            let answer = page.client.get(format!("{}/{file}", page.at)).send().await.unwrap();
            assert_eq!(answer.status(), 200, "{file}");
        }
        let app: Value = serde_json::from_slice(include_bytes!("../web/app.webmanifest")).unwrap();
        for icon in app["icons"].as_array().unwrap() {
            let answer = page.client.get(format!("{}{}", page.at, icon["src"].as_str().unwrap())).send().await.unwrap();
            assert_eq!(answer.status(), 200, "{icon}");
            assert_eq!(answer.headers()["content-type"], icon["type"].as_str().unwrap());
            let body = answer.bytes().await.unwrap();
            let side = |at: usize| u32::from_be_bytes(body[at..at + 4].try_into().unwrap());
            assert_eq!(format!("{}x{}", side(16), side(20)), icon["sizes"], "{icon}");
        }
        assert!(html.contains("rel=\"manifest\"") && POLICY.contains("manifest-src 'self'"));
    }

    #[tokio::test]
    async fn the_languages_are_served() {
        let page = page(&temp_dir(), Some("right")).await;
        for name in LANGUAGES {
            let answer = page.client.get(format!("{}/lang/{name}.json", page.at)).send().await.unwrap();
            assert_eq!(answer.status(), 200, "{name}");
            assert_eq!(serde_json::from_slice::<Value>(&answer.bytes().await.unwrap()).unwrap(), language(name));
        }
    }

    #[tokio::test]
    async fn a_file_the_browser_has_is_not_sent_again() {
        let page = page(&temp_dir(), None).await;
        for path in ["/", "/app.js", "/style.css", "/lang/de.json", "/settings/general"] {
            let ask = |known: &str| page.client.get(format!("{}{path}", page.at)).header("if-none-match", known).send();
            let first = ask("\"old\"").await.unwrap();
            assert_eq!(first.status(), 200, "{path}");
            assert_eq!(first.headers()["cache-control"], "no-cache", "{path}");
            let tag = first.headers()["etag"].to_str().unwrap().to_owned();
            assert!(!first.bytes().await.unwrap().is_empty());
            for known in [tag.clone(), format!("W/{tag}")] {
                let again = ask(&known).await.unwrap();
                assert_eq!(
                    (again.status(), again.headers()["etag"] == tag),
                    (StatusCode::NOT_MODIFIED, true),
                    "{path}"
                );
                assert!(
                    again.headers().contains_key("content-security-policy") && again.bytes().await.unwrap().is_empty()
                );
            }
        }
    }

    #[tokio::test]
    async fn nothing_without_the_password() {
        let p = page(&temp_dir(), Some("right")).await;
        p.state.send_replace("{\"secret\":1}".into());
        for path in ["/api/state/1", "/api/newest"] {
            assert_eq!(p.get(path).send().await.unwrap().status(), 401, "{path}");
        }
        for path in ["/api/command/1", "/api/login-file/1", "/api/add", "/api/close"] {
            assert_eq!(p.post(path, "{\"do\":\"pause\"}").send().await.unwrap().status(), 401, "{path}");
        }
        let wrong = p.open("wrong").await;
        assert_eq!(wrong.status(), 403);
        assert!(wrong.headers().get("set-cookie").is_none());
        for path in ["/", "/app.js", "/style.css", "/onest.woff2", "/icon.png", "/icon.svg"] {
            let answer = p.get(path).send().await.unwrap();
            assert_eq!(answer.status(), 200, "{path}");
            assert!(answer.headers()["content-security-policy"].to_str().unwrap().contains("default-src 'none'"));
        }
        assert_eq!(p.get("/account.json").send().await.unwrap().status(), 404);
    }

    #[tokio::test]
    async fn without_a_password_the_page_is_open_at_home() {
        for password in [None, Some("")] {
            let p = page(&temp_dir(), password).await;
            let hello = p.hello("").await;
            assert!(hello["password"] == "none" && hello["signed_in"] == true && hello["refused"] == false, "{hello}");
            assert!(hello["password_set"].is_null() && hello["encrypted"] == false, "{hello}");
            let key = hello["widget"].as_str().unwrap();
            assert_eq!(p.get("/api/state/1").send().await.unwrap().status(), 200);
            assert_eq!(p.post("/api/command/1", GAMES).send().await.unwrap().text().await.unwrap(), "a");
            let other = p.post("/api/command/1", GAMES).header("origin", "https://evil.example").send().await.unwrap();
            assert_eq!(other.status(), 403);
            assert_eq!(said(p.open("").await).await, (403, "No password is set".into()));
            assert_eq!(p.get(&format!("/api/widget/1?key={key}")).send().await.unwrap().status(), 200);
            assert_eq!(p.get("/api/widget/1").send().await.unwrap().status(), 401);
            p.beat.store(now() - 601, Ordering::Relaxed);
            assert_eq!(p.get("/health").send().await.unwrap().status(), 503);
        }
    }

    #[tokio::test]
    async fn without_a_password_the_page_opens_behind_a_proxy() {
        let p = page(&temp_dir(), None).await;
        for through in [
            &[("host", "dropster.example")][..],
            &[("host", "dropster.example:8443"), ("sec-fetch-site", "same-origin")],
            &[("host", "dropster.example:8443"), ("sec-fetch-site", "none")],
            &[("x-forwarded-host", "dropster.example:8443")],
            &[("forwarded", "for=203.0.113.5;host=dropster.example")],
            &[("x-forwarded-for", "203.0.113.5, 192.168.1.2"), ("x-real-ip", "203.0.113.5")],
        ] {
            let with = |mut request: RequestBuilder| {
                for (name, value) in through {
                    request = request.header(*name, *value);
                }
                request.send()
            };
            let hello: Value =
                serde_json::from_str(&with(p.get("/api/hello")).await.unwrap().text().await.unwrap()).unwrap();
            assert!(
                hello["refused"] == false && hello["signed_in"] == true && hello["widget"].is_string(),
                "{through:?}"
            );
            assert_eq!(with(p.get("/api/state/1")).await.unwrap().status(), 200, "{through:?}");
            assert_eq!(
                said(with(p.post("/api/command/1", GAMES)).await.unwrap()).await,
                (200, "a".into()),
                "{through:?}"
            );
        }
    }

    #[tokio::test]
    async fn without_a_password_a_click_from_a_strange_page_is_refused() {
        let p = page(&temp_dir(), None).await;
        let click = |origin: &str, site: Option<&str>| {
            let request = p.post("/api/command/1", GAMES).header("origin", origin).header("x-dropster", "1");
            site.into_iter().fold(request, |r, site| r.header("sec-fetch-site", site)).send()
        };
        for (origin, site) in [
            ("http://evil.example:8080", None),
            ("http://203.0.113.5", None),
            ("https://203.0.113.5:8443", Some("same-origin")),
            ("null", None),
            ("null", Some("same-origin")),
            ("evil.example", None),
        ] {
            assert_eq!(said(click(origin, site).await.unwrap()).await, (403, FAR.into()), "{origin}");
        }
        for (origin, site) in [
            (&*p.at, None),
            ("http://tower:8477", None),
            ("http://192.168.1.10:8477", None),
            ("http://dropster.example", None),
            ("https://dropster.example", Some("same-origin")),
            ("https://dropster.example:8443", Some("same-origin")),
        ] {
            assert_eq!(said(click(origin, site).await.unwrap()).await, (200, "a".into()), "{origin}");
        }
        let two = p.post("/api/command/1", GAMES).header("x-dropster", "1").header("origin", &p.at);
        let two = two.header("origin", "http://evil.example:8080").send();
        assert_eq!(said(two.await.unwrap()).await, (403, FAR.into()));
    }

    #[tokio::test]
    async fn without_a_password_a_strange_address_opens_nothing() {
        let p = page(&temp_dir(), None).await;
        let widget = format!("/api/widget/1?key={}", p.hello("").await["widget"].as_str().unwrap());
        for (value, site) in [
            ("dropster.example:8477", None),
            ("203.0.113.5", None),
            ("203.0.113.5:8080", Some("same-origin")),
            ("dropster.example, tower", None),
        ] {
            let with = |request: RequestBuilder| {
                site.into_iter().fold(request.header("host", value), |r, site| r.header("sec-fetch-site", site)).send()
            };
            let private = [
                p.get("/api/state/1"),
                p.post("/api/command/1", GAMES),
                p.post("/api/add", ""),
                p.post("/api/close", ""),
                p.post("/api/open", "{\"password\":\"\"}"),
                p.post("/api/password", "{\"new\":\"long enough\"}"),
            ];
            for request in private {
                assert_eq!(said(with(request).await.unwrap()).await, (403, FAR.into()), "{value}");
            }
            for path in ["/", "/app.js", "/settings", "/health", &widget] {
                assert_eq!(with(p.get(path)).await.unwrap().status(), 200, "{value} {path}");
            }
            assert_eq!(with(p.get("/api/widget/1")).await.unwrap().status(), 401, "{value}");
            let hello: Value =
                serde_json::from_str(&with(p.get("/api/hello")).await.unwrap().text().await.unwrap()).unwrap();
            assert!(hello["refused"] == true && hello["signed_in"] == false && hello["password"] == "none", "{hello}");
            assert!(hello["widget"].is_null() && hello["encrypted"].is_null(), "{hello}");
        }
        assert!(p.hello("").await["password"] == "none" && !p.crew.vault.root.join(SAVED).exists());
        let p = page(&temp_dir(), Some("one")).await;
        let cookie = p.cookie("one").await;
        let far = |path: &str| p.get(path).header("cookie", &cookie).header("host", "203.0.113.5:8080").send();
        assert_eq!(far("/api/state/1").await.unwrap().status(), 200);
        let hello: Value = serde_json::from_str(&far("/api/hello").await.unwrap().text().await.unwrap()).unwrap();
        assert!(hello["refused"] == false && hello["signed_in"] == true && hello["password"] == "container", "{hello}");
    }

    #[tokio::test]
    async fn a_password_is_added_changed_and_removed_on_the_page() {
        let dir = temp_dir();
        let p = page(&dir, None).await;
        let widget = p.hello("").await["widget"].clone();
        for short in ["", "1234567", "\u{e4}\u{f6}\u{fc}\u{e4}\u{f6}\u{fc}\u{e4}"] {
            assert_eq!(said(p.change("", json!({"new": short})).await).await, (409, SHORT.into()), "{short}");
        }
        assert_eq!(p.hello("").await["password"], "none");
        let cookie = cookie_of(&p.change("", json!({"new": "the first one"})).await);
        let hello = p.hello(&cookie).await;
        assert!(hello["password"] == "page" && hello["signed_in"] == true && hello["refused"] == false, "{hello}");
        assert!(hello["widget"].is_string() && hello["widget"] != widget, "{hello}");
        let nobody = p.hello("").await;
        assert!(nobody["password"] == "page" && nobody["signed_in"] == false && nobody["widget"].is_null());
        assert_eq!(p.get("/api/state/1").send().await.unwrap().status(), 401);
        assert_eq!(p.change("", json!({"old": "the first one", "new": ""})).await.status(), 401);
        let saved = files(&dir);
        assert!(saved.iter().any(|(name, body)| name.ends_with(SAVED) && body.len() == 48), "{}", saved.len());
        assert!(saved.iter().all(|(_, body)| !holds(body, "the first one")));
        assert_eq!(said(p.open("the wrong one").await).await, (403, "Wrong password".into()));
        let other = p.cookie("the first one").await;
        let p = page(&dir, None).await;
        assert!(p.signed_in(&cookie).await && p.signed_in(&other).await && p.hello("").await["password"] == "page");
        for wrong in [json!({"old": "the wrong one", "new": "the second one"}), json!({"new": "the second one"})] {
            assert_eq!(said(p.change(&cookie, wrong).await).await, (403, "Wrong password".into()));
        }
        let short = p.change(&cookie, json!({"old": "the first one", "new": "short"})).await;
        assert_eq!(said(short).await, (409, SHORT.into()));
        let second = cookie_of(&p.change(&cookie, json!({"old": "the first one", "new": "the second one"})).await);
        assert!(!p.signed_in(&cookie).await && !p.signed_in(&other).await && p.signed_in(&second).await);
        assert_eq!(p.open("the first one").await.status(), 403);
        assert_eq!(p.open("the second one").await.status(), 200);
        let gone = p.change(&second, json!({"old": "the second one", "new": ""})).await;
        assert_eq!(gone.status(), 200);
        assert!(gone.headers()["set-cookie"].to_str().unwrap().contains("Max-Age=0"));
        let hello = p.hello("").await;
        assert!(hello["password"] == "none" && hello["signed_in"] == true && hello["widget"] == widget, "{hello}");
        assert!(!dir.join(SAVED).exists());
        assert_eq!(page(&dir, None).await.hello("").await["password"], "none");
    }

    #[tokio::test]
    async fn with_a_key_the_saved_password_is_encrypted() {
        let dir = temp_dir();
        let p = page_with(Vault::open(&dir, Some(KEY)), None).await;
        let cookie = cookie_of(&p.change("", json!({"new": "the first one"})).await);
        let saved = files(&dir);
        assert!(saved.iter().any(|(name, _)| name.ends_with(SAVED)));
        assert!(saved.iter().all(|(_, body)| body.starts_with(b"DROPSTER") && !holds(body, "the first one")));
        let closed = page(&dir, None).await;
        let hello = closed.hello(&cookie).await;
        assert!(hello["closed"].is_string() && hello["signed_in"] == false && hello["refused"] == false, "{hello}");
        assert_eq!(closed.get("/api/state/1").send().await.unwrap().status(), 401);
        assert_eq!(closed.change("", json!({"new": "the second one"})).await.status(), 401);
        assert_eq!(files(&dir), saved);
        assert!(page_with(Vault::open(&dir, Some(KEY)), None).await.signed_in(&cookie).await);
        let plain = temp_dir();
        assert_eq!(page(&plain, None).await.change("", json!({"new": "the first one"})).await.status(), 200);
        assert!(Vault::open(&plain, Some(KEY)).taken.contains(&SAVED.to_owned()));
    }

    async fn closed(dir: &Path, name: &str) -> bool {
        let p = page_with(Vault::open_for(dir, Some(KEY), false), None).await;
        let hello = p.hello("").await;
        let text = hello["closed"].as_str().unwrap_or_default();
        assert_eq!(
            hello["signed_in"] == false && p.get("/api/state/1").send().await.unwrap().status() == 401,
            !text.is_empty()
        );
        text.starts_with(name) && text.contains("PASSWORD in the settings of the container")
    }

    #[tokio::test]
    async fn with_a_key_a_removed_or_swapped_door_file_does_not_open_the_page() {
        let dir = temp_dir();
        let strict = || Vault::open_for(&dir, Some(KEY), false);
        let (hash, key, aside) = (dir.join(SAVED), dir.join(super::KEY), dir.join("aside"));
        let p = page_with(strict(), None).await;
        let widget = p.hello("").await["widget"].clone();
        let cookie = cookie_of(&p.change("", json!({"new": "the first one"})).await);
        assert_eq!(p.change(&cookie, json!({"old": "the first one", "new": ""})).await.status(), 200);
        assert_eq!(page_with(strict(), None).await.hello("").await["password"], "none");
        let cookie = cookie_of(&p.change("", json!({"new": "the first one"})).await);
        p.crew.vault.write(&dir.join("config/settings.json"), b"{}").unwrap();
        assert!(page_with(strict(), None).await.signed_in(&cookie).await);
        let saved = files(&dir);
        let mut forged = vec![1; SALT];
        forged.extend(stretch(&forged, b"of a stranger"));
        std::fs::rename(&hash, &aside).unwrap();
        assert!(closed(&dir, SAVED).await);
        std::fs::write(&hash, &forged).unwrap();
        assert!(closed(&dir, SAVED).await);
        assert_eq!(std::fs::read(&hash).unwrap(), forged);
        std::fs::rename(&aside, &hash).unwrap();
        std::fs::rename(&key, &aside).unwrap();
        assert!(closed(&dir, super::KEY).await);
        std::fs::write(&key, [7; 32]).unwrap();
        assert!(closed(&dir, super::KEY).await);
        std::fs::remove_file(&hash).unwrap();
        assert!(closed(&dir, super::KEY).await);
        std::fs::remove_file(&key).unwrap();
        assert!(closed(&dir, super::KEY).await);
        std::fs::write(&hash, &forged).unwrap();
        assert!(closed(&dir, SAVED).await);
        std::fs::rename(&aside, &key).unwrap();
        std::fs::remove_file(&hash).unwrap();
        assert!(closed(&dir, SAVED).await);
        std::fs::write(&hash, &forged).unwrap();
        let owner = page_with(Vault::open_for(&dir, Some(KEY), true), Some("from the container")).await;
        assert!(owner.hello("").await["closed"].is_null() && owner.open("of a stranger").await.status() == 403);
        let inside = owner.cookie("from the container").await;
        assert!(owner.hello(&inside).await["widget"] != widget && !hash.exists());
        let p = page_with(strict(), None).await;
        let hello = p.hello("").await;
        assert!(hello["closed"].is_null() && hello["password"] == "none" && hello["widget"] == widget, "{hello}");
        for (name, body) in &saved {
            std::fs::write(name, body).unwrap();
        }
        assert!(page_with(strict(), None).await.signed_in(&cookie).await);
    }

    #[tokio::test]
    async fn data_from_before_opens_with_a_key_and_is_guarded_from_then_on() {
        let secret = [7; 32];
        let mut saved = vec![1; SALT];
        saved.extend(stretch(&saved, b"the old one"));
        let door = Door::new(&secret, None, Some(saved.clone()));
        let (dir, cookie, widget) = (temp_dir(), format!("dropster={}", door.cookie(now())), door.sign(WIDGET));
        let before = Vault::open(&dir, Some(KEY));
        for (name, body) in [(super::KEY, &secret[..]), (SAVED, &saved), ("config/settings.json", b"{}")] {
            before.write(&dir.join(name), body).unwrap();
        }
        let p = page_with(Vault::open_for(&dir, Some(KEY), false), None).await;
        let hello = p.hello(&cookie).await;
        assert!(hello["signed_in"] == true && hello["password"] == "page" && hello["widget"] == *widget, "{hello}");
        std::fs::remove_file(dir.join(SAVED)).unwrap();
        assert!(closed(&dir, SAVED).await);
        let dir = temp_dir();
        let before = Vault::open(&dir, Some(KEY));
        before.write(&dir.join(super::KEY), &secret).unwrap();
        before.write(&dir.join("config/settings.json"), b"{}").unwrap();
        let hello = page_with(Vault::open_for(&dir, Some(KEY), false), None).await.hello("").await;
        assert!(hello["closed"].is_null() && hello["password"] == "none", "{hello}");
        assert!(!closed(&dir, "").await);
        let dir = temp_dir();
        let before = Vault::open(&dir, Some(KEY));
        before.write(&dir.join("session.key"), &secret).unwrap();
        before.write(&dir.join("settings.json"), b"{}").unwrap();
        let hello = page_with(Vault::open_for(&dir, Some(KEY), true), Some("one")).await.hello("").await;
        assert!(hello["closed"].is_null() && hello["password"] == "container", "{hello}");
    }

    #[tokio::test]
    async fn without_a_key_deleting_the_saved_password_opens_the_page() {
        let dir = temp_dir();
        let strict = || Vault::open_for(&dir, None, false);
        let p = page_with(strict(), None).await;
        assert_eq!(p.change("", json!({"new": "the first one"})).await.status(), 200);
        p.crew.vault.write(&dir.join("config/settings.json"), b"{}").unwrap();
        assert_eq!(page_with(strict(), None).await.hello("").await["password"], "page");
        std::fs::remove_file(dir.join(SAVED)).unwrap();
        let hello = page_with(strict(), None).await.hello("").await;
        assert!(hello["closed"].is_null() && hello["password"] == "none" && hello["signed_in"] == true, "{hello}");
        assert!(Vault::open_for(&dir, Some(KEY), false).closed.is_none());
    }

    #[tokio::test]
    async fn the_password_of_the_container_wins_and_is_not_changed_on_the_page() {
        let dir = temp_dir();
        let cookie = cookie_of(&page(&dir, None).await.change("", json!({"new": "from the page"})).await);
        let saved = files(&dir);
        let p = page(&dir, Some("from the container")).await;
        assert!(p.hello("").await["password"] == "container" && !p.signed_in(&cookie).await);
        assert_eq!(p.open("from the page").await.status(), 403);
        let inside = p.cookie("from the container").await;
        for body in [
            json!({"new": "another one"}),
            json!({"old": "from the container", "new": "another one"}),
            json!({"old": "from the page", "new": ""}),
        ] {
            assert_eq!(said(p.change(&inside, body).await).await, (409, FIXED.into()));
        }
        assert_eq!(p.change("", json!({"new": "another one"})).await.status(), 401);
        assert!(p.signed_in(&inside).await);
        assert_eq!(files(&dir), saved);
        let p = page(&dir, None).await;
        assert!(p.hello("").await["password"] == "page" && p.signed_in(&cookie).await);
    }

    #[tokio::test]
    async fn a_wrong_old_password_counts_like_a_wrong_sign_in() {
        let p = page(&temp_dir(), None).await;
        let cookie = cookie_of(&p.change("", json!({"new": "the first one"})).await);
        for _ in 0..3 {
            assert_eq!(p.change(&cookie, json!({"old": "the wrong one", "new": ""})).await.status(), 403);
        }
        for _ in 0..2 {
            assert_eq!(p.open("the wrong one").await.status(), 403);
        }
        for answer in
            [p.change(&cookie, json!({"old": "the first one", "new": ""})).await, p.open("the first one").await]
        {
            let (status, text) = said(answer).await;
            assert!(status == 429 && text.starts_with("Too many wrong passwords, try again in "), "{status} {text}");
        }
        assert!(p.hello("").await["password"] == "page" && p.signed_in(&cookie).await);
    }

    #[tokio::test]
    async fn when_saving_fails_nothing_changes() {
        let dir = temp_dir();
        let (p, file) = (page(&dir, None).await, dir.join(SAVED));
        std::fs::create_dir(&file).unwrap();
        let failed = p.change("", json!({"new": "the first one"})).await;
        assert!(failed.status() == 500 && failed.headers().get("set-cookie").is_none());
        assert!(!failed.text().await.unwrap().contains("the first one"));
        assert_eq!(p.hello("").await["password"], "none");
        std::fs::remove_dir(&file).unwrap();
        let cookie = cookie_of(&p.change("", json!({"new": "the first one"})).await);
        let saved = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        for new in ["", "the second one"] {
            let failed = p.change(&cookie, json!({"old": "the first one", "new": new})).await;
            assert!(failed.status() == 500 && failed.headers().get("set-cookie").is_none(), "{new}");
        }
        assert!(p.hello("").await["password"] == "page" && p.signed_in(&cookie).await);
        assert_eq!(p.open("the first one").await.status(), 200);
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, saved).unwrap();
        assert!(page(&dir, None).await.signed_in(&cookie).await);
    }

    #[tokio::test]
    async fn a_removed_password_does_not_come_back_from_an_older_file() {
        let dir = temp_dir();
        let p = page(&dir, None).await;
        let cookie = cookie_of(&p.change("", json!({"new": "the first one"})).await);
        std::fs::copy(dir.join(SAVED), dir.join("password.hash")).unwrap();
        assert_eq!(p.change(&cookie, json!({"old": "the first one", "new": ""})).await.status(), 200);
        assert_eq!(page(&dir, None).await.hello("").await["password"], "none");
    }

    #[tokio::test]
    async fn a_new_password_ends_the_open_streams() {
        let p = page(&temp_dir(), None).await;
        let open = |cookie: String| async {
            let mut stream = p.get("/api/state/1").header("cookie", cookie).send().await.unwrap();
            assert!(stream.chunk().await.unwrap().unwrap().starts_with(b"event: people"));
            stream
        };
        let mut stream = open(String::new()).await;
        let first = cookie_of(&p.change("", json!({"new": "the first one"})).await);
        assert!(stream.chunk().await.unwrap().is_none());
        let mut stream = open(first.clone()).await;
        let second = cookie_of(&p.change(&first, json!({"old": "the first one", "new": "the second one"})).await);
        assert!(stream.chunk().await.unwrap().is_none());
        let mut stream = open(second.clone()).await;
        assert_eq!(p.change(&second, json!({"old": "the second one", "new": ""})).await.status(), 200);
        assert!(stream.chunk().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_cookie_and_a_widget_address_from_before_still_fit() {
        let dir = temp_dir();
        std::fs::write(dir.join("session.key"), [7; 32]).unwrap();
        let key = hmac::Key::new(hmac::HMAC_SHA256, &[&[7; 32][..], b"one"].concat());
        let hex = |text: &str| -> String {
            hmac::sign(&key, text.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect()
        };
        let ends = (now() + 1000).to_string();
        let p = page(&dir, Some("one")).await;
        let cookie = format!("dropster={ends}.{}", hex(&ends));
        assert!(p.signed_in(&cookie).await);
        assert_eq!(p.get(&format!("/api/widget/1?key={}", hex(WIDGET))).send().await.unwrap().status(), 200);
        assert_eq!(p.post("/api/close", "").header("cookie", &cookie).send().await.unwrap().status(), 200);
        assert!(!p.signed_in(&cookie).await && !page(&dir, Some("one")).await.signed_in(&cookie).await);
        assert_eq!(p.get(&format!("/api/widget/1?key={}", hex(WIDGET))).send().await.unwrap().status(), 200);
    }

    #[tokio::test]
    async fn locking_a_browser_ends_its_session_and_no_other() {
        for key in [None, Some(KEY)] {
            let dir = temp_dir();
            let p = page_with(Vault::open(&dir, key), Some("one")).await;
            let (mine, other) = (p.cookie("one").await, p.cookie("one").await);
            assert_ne!(mine, other);
            let widget = p.hello(&mine).await["widget"].clone();
            let open = |cookie: String| async {
                let mut stream = p.get("/api/state/1").header("cookie", cookie).send().await.unwrap();
                assert!(stream.chunk().await.unwrap().unwrap().starts_with(b"event: people"));
                stream
            };
            let (mut ended, mut stays) = (open(mine.clone()).await, open(other.clone()).await);
            let closed = p.post("/api/close", "").header("cookie", &mine).send().await.unwrap();
            let sent = closed.headers()["set-cookie"].to_str().unwrap();
            assert!(closed.status() == 200 && sent.contains("Max-Age=0") && !sent.contains("Secure"), "{sent}");
            assert!(!p.signed_in(&mine).await && p.signed_in(&other).await);
            assert_eq!(p.get("/api/state/1").header("cookie", &mine).send().await.unwrap().status(), 401);
            assert!(ended.chunk().await.unwrap().is_none());
            p.state.send_replace("{\"n\":1}".into());
            assert_eq!(&stays.chunk().await.unwrap().unwrap()[..], b"data: {\"n\":1}\n\n");
            assert_eq!(p.hello(&other).await["widget"], widget);
            assert_eq!(files(&dir).iter().all(|(_, body)| body.starts_with(b"DROPSTER")), key.is_some());
            let p = page_with(Vault::open(&dir, key), Some("one")).await;
            assert!(!p.signed_in(&mine).await && p.signed_in(&other).await);
            assert_eq!(p.hello(&other).await["widget"], widget);
        }
    }

    #[tokio::test]
    async fn the_list_of_locked_browsers_has_a_limit() {
        let dir = temp_dir();
        let p = page(&dir, Some("one")).await;
        let (first, other) = (p.cookie("one").await, p.cookie("one").await);
        let lock = |cookie: String| async {
            assert_eq!(p.post("/api/close", "").header("cookie", cookie).send().await.unwrap().status(), 200);
        };
        lock(first.clone()).await;
        assert!(p.signed_in(&other).await);
        for _ in 0..MOST {
            lock(p.cookie("one").await).await;
        }
        assert!(std::fs::read(dir.join(super::KEY)).unwrap().len() <= 40 + 16 * MOST);
        assert!(!p.signed_in(&first).await && !p.signed_in(&other).await);
        sleep(Duration::from_millis(1100)).await;
        let new = p.cookie("one").await;
        assert!(p.signed_in(&new).await && page(&dir, Some("one")).await.signed_in(&new).await);
        assert!(!page(&dir, Some("one")).await.signed_in(&first).await);
    }

    #[tokio::test]
    async fn data_that_cannot_be_opened_closes_the_page_and_is_kept() {
        let dir = temp_dir();
        let cookie = page_with(Vault::open(&dir, Some(KEY)), Some("one")).await.cookie("one").await;
        let saved = files(&dir);
        assert!(saved.len() == 1 && saved[0].1.len() > 32 && saved[0].1.starts_with(b"DROPSTER"));
        let hello = |p: Page, cookie: String| async move {
            let text = p.get("/api/hello").header("cookie", cookie).send().await.unwrap().text().await.unwrap();
            serde_json::from_str::<Value>(&text).unwrap()
        };
        let p = page(&dir, Some("one")).await;
        assert_eq!(p.open("one").await.status(), 403);
        assert!(!p.signed_in(&cookie).await);
        p.beat.store(now() - 601, Ordering::Relaxed);
        assert_eq!(p.get("/health").send().await.unwrap().status(), 200);
        let hello_closed = hello(p, cookie.clone()).await;
        assert!(hello_closed["closed"].as_str().unwrap().contains("DATA_KEY is not set"), "{hello_closed}");
        assert!(hello_closed["signed_in"] == false && hello_closed["encrypted"].is_null());
        assert_eq!(files(&dir), saved);
        let p = page_with(Vault::open(&dir, Some(KEY)), Some("one")).await;
        assert!(p.signed_in(&cookie).await);
        let nobody = hello(page_with(Vault::open(&dir, Some(KEY)), Some("one")).await, String::new()).await;
        assert!(nobody["closed"].is_null() && nobody["encrypted"].is_null());
        let hello_open = hello(p, cookie).await;
        assert!(hello_open["closed"].is_null() && hello_open["encrypted"] == true, "{hello_open}");
        let plain = page(&temp_dir(), Some("one")).await;
        let cookie = plain.cookie("one").await;
        assert!(hello(plain, cookie).await["encrypted"] == false);
    }

    #[tokio::test]
    async fn the_cookie_survives_a_restart_but_not_a_new_password() {
        let dir = temp_dir();
        let cookie = page(&dir, Some("one")).await.cookie("one").await;
        assert!(page(&dir, Some("one")).await.signed_in(&cookie).await);
        assert!(!page(&dir, Some("two")).await.signed_in(&cookie).await);
        assert!(!page(&temp_dir(), Some("one")).await.signed_in(&cookie).await);
    }

    #[tokio::test]
    async fn a_forged_or_expired_cookie_is_refused() {
        let p = page(&temp_dir(), Some("one")).await;
        let cookie = p.cookie("one").await;
        assert!(p.signed_in(&format!("other=1; {cookie}")).await);
        let (head, tag) = cookie.split_once('.').unwrap();
        let later = format!("dropster={}.{tag}", now() + 99_999_999);
        for bad in [head.to_owned(), format!("{head}."), format!("{head}.00"), later, "dropster=".into()] {
            assert!(!p.signed_in(&bad).await, "{bad}");
        }
        let door = Door::new(b"secret", Some("one"), None);
        let cookie = door.cookie(1000);
        assert!(
            door.knows(&cookie, 1000 + DAYS * 86400 - 1).is_some()
                && door.knows(&cookie, 1000 + DAYS * 86400).is_none()
        );
    }

    #[tokio::test]
    async fn wrong_passwords_are_slowed_down() {
        let mut saved = b"sixteen letters!".to_vec();
        saved.extend(stretch(&saved, b"right"));
        for door in [Door::new(b"secret", Some("right"), None), Door::new(b"secret", None, Some(saved))] {
            for _ in 0..4 {
                assert!(matches!(door.open("wrong", 100).await, Opened::Wrong));
            }
            assert!(matches!(door.open("right", 100).await, Opened::Yes(_)));
            for _ in 0..5 {
                assert!(matches!(door.open("wrong", 100).await, Opened::Wrong));
            }
            assert!(matches!(door.open("right", 129).await, Opened::Wait(1)));
            assert!(matches!(door.open("wrong", 130).await, Opened::Wrong));
            assert!(matches!(door.open("right", 131).await, Opened::Wait(29)));
            assert!(matches!(door.open("right", 160).await, Opened::Yes(_)));
        }
    }

    #[tokio::test]
    async fn a_damaged_saved_password_opens_for_nobody() {
        for saved in [vec![], b"short".to_vec(), vec![0; 47], vec![0; 49]] {
            let door = Door::new(b"secret", None, Some(saved));
            assert!(door.name() == "page" && matches!(door.open("", 100).await, Opened::Wrong));
        }
    }

    #[test]
    fn an_address_opens_when_it_is_local_or_a_name_from_a_proxy() {
        let near = [
            "192.168.1.5",
            "192.168.1.5:8080",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255:80",
            "127.0.0.1",
            "169.254.3.4",
            "100.64.0.1",
            "100.127.255.255",
            "192.168.1.5.",
            "[::1]",
            "[::1]:8080",
            "::1",
            "[fd12:3456::1]:8080",
            "[fe80::1]",
            "[::ffff:192.168.1.5]:8080",
            "localhost",
            "LocalHost:8080",
            "tower",
            "Tower.:8080",
            "tower.local",
            "TOWER.LOCAL.:8080",
            "nas.lan",
            "nas.home",
            "nas.home.arpa",
            "nas.internal",
            "nas.localdomain",
            "dropster.localhost",
            "a.b.lan",
            "tower.fritz.box:8477",
            "Tower.Tail1234.ts.net.:8477",
        ];
        for host in near {
            assert!(opens(host, false) && opens(host, true), "{host}");
        }
        let named = [
            "dropster.example",
            "Dropster.Example.",
            "192.168.1.5.evil.example",
            "localhost.evil.example",
            "evil.xlocal",
            "nas.fritz.box.evil.example",
            "nas.tail1234.ts.net.evil.example",
            "evilfritz.box",
            "evilts.net",
            "nas.arpa",
        ];
        for host in named {
            assert!(opens(host, false) && opens(host, true), "{host}");
            let port = format!("{host}:8443");
            assert!(!opens(&port, false) && opens(&port, true), "{port}");
        }
        let far = [
            "8.8.8.8:443",
            "[2001:db8::1]:443",
            "dropster.example:",
            "dropster.example:80:80",
            "192.168.1",
            "dropster.example.8",
            "",
            ".",
            ":8080",
            "evil.example:192.168.1.5",
            "192.168.1.5@evil.example",
            "evil.example/tower",
            "evil.example#.local",
            "evil.example?.local",
            "8.8.8.8",
            "203.0.113.5:8080",
            "172.32.0.1",
            "100.128.0.1",
            "100.63.255.255",
            "0.0.0.0",
            "192.168.1.5:port",
            "192.168.1.5:",
            "[2001:db8::1]",
            "2001:db8::1",
            "[::ffff:8.8.8.8]",
            "[::]",
            "[192.168.1.5",
            "[fe80::1%25eth0]",
            "tower local",
            "t\u{f6}wer",
        ];
        for host in far {
            assert!(!opens(host, false) && !opens(host, true), "{host}");
        }
    }

    #[test]
    fn at_home_needs_a_local_caller_and_one_address_that_opens() {
        let ask = |peer: Option<&str>, uri: &str, headers: &[(&str, &str)]| {
            let mut request = HttpRequest::builder().uri(uri);
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            let mut request = request.body(axum::body::Body::empty()).unwrap();
            if let Some(peer) = peer {
                request.extensions_mut().insert(ConnectInfo(SocketAddr::new(peer.parse().unwrap(), 5000)));
            }
            at_home(&request)
        };
        let host = ("host", "192.168.1.5:8080");
        assert!(ask(Some("192.168.1.9"), "/api/add", &[host]));
        assert!(ask(Some("172.17.0.1"), "/api/add", &[("host", "tower.local")]));
        assert!(ask(Some("::ffff:10.0.0.2"), "http://tower:8080/api/add", &[host]));
        let through = [
            host,
            ("x-forwarded-for", "192.168.1.9, 10.0.0.1"),
            ("x-forwarded-host", "tower"),
            ("x-real-ip", "fd00::2"),
        ];
        assert!(ask(Some("127.0.0.1"), "/api/add", &through));
        assert!(ask(
            Some("127.0.0.1"),
            "/api/add",
            &[host, ("forwarded", "for=\"[fd00::2]:4711\";Host=tower;proto=http, FOR=unknown")]
        ));
        assert!(!ask(None, "/api/add", &[host]));
        assert!(!ask(Some("203.0.113.5"), "/api/add", &[host]));
        assert!(!ask(Some("2001:db8::1"), "/api/add", &[host]));
        assert!(!ask(Some("192.168.1.9"), "/api/add", &[]));
        assert!(!ask(Some("192.168.1.9"), "/api/add", &[host, ("host", "dropster.example")]));
        assert!(!ask(Some("192.168.1.9"), "/api/add", &[host, host]));
        assert!(!ask(Some("192.168.1.9"), "http://203.0.113.5/api/add", &[host]));
        assert!(!ask(Some("192.168.1.9"), "http://dropster.example:8477/api/add", &[host]));
        assert!(!ask(Some("192.168.1.9"), "http://tower@dropster.example/api/add", &[host]));
        assert!(ask(Some("192.168.1.9"), "http://dropster.example/api/add", &[host]));
        let named = ("host", "dropster.example:8443");
        assert!(ask(Some("172.17.0.1"), "/api/add", &[("host", "dropster.example")]));
        assert!(!ask(Some("172.17.0.1"), "/api/add", &[named]));
        assert!(ask(Some("172.17.0.1"), "/api/add", &[named, ("sec-fetch-site", "same-origin")]));
        assert!(!ask(Some("203.0.113.5"), "/api/add", &[named, ("sec-fetch-site", "same-origin")]));
        assert!(!ask(Some("172.17.0.1"), "/api/add", &[("host", "203.0.113.5:8443"), ("sec-fetch-site", "none")]));
        let secure = ("sec-fetch-site", "same-origin");
        assert!(ask(Some("172.17.0.1"), "/api/add", &[host, ("origin", "http://tower.local:8477")]));
        assert!(ask(Some("172.17.0.1"), "/api/add", &[host, ("origin", "https://dropster.example")]));
        assert!(ask(Some("172.17.0.1"), "/api/add", &[host, secure, ("origin", "https://dropster.example:8443")]));
        assert!(!ask(Some("172.17.0.1"), "/api/add", &[host, ("origin", "http://dropster.example:8477")]));
        assert!(!ask(Some("172.17.0.1"), "/api/add", &[host, secure, ("origin", "null")]));
        assert!(!ask(
            Some("172.17.0.1"),
            "/api/add",
            &[host, ("origin", "http://tower"), ("origin", "http://e.example:1")]
        ));
        for (name, value) in [
            ("x-forwarded-host", "dropster.example:8443"),
            ("x-forwarded-for", "192.168.1.9, 203.0.113.5"),
            ("x-real-ip", "203.0.113.5"),
            ("forwarded", "for=203.0.113.5;host=dropster.example"),
        ] {
            assert!(ask(Some("127.0.0.1"), "/api/add", &[host, (name, value)]), "{name}: {value}");
        }
    }

    #[tokio::test]
    async fn commands_reach_the_miner_and_other_websites_cannot_send_them() {
        let p = page(&temp_dir(), Some("one")).await;
        let cookie = p.cookie("one").await;
        let games = || p.post("/api/command/1", "{\"do\":\"games\",\"games\":[\"a\",\"b\"]}").header("cookie", &cookie);
        assert_eq!(games().send().await.unwrap().text().await.unwrap(), "a+b");
        assert_eq!(games().header("origin", &p.at).send().await.unwrap().status(), 200);
        for other in ["https://evil.example", "null", "http://127.0.0.1:1"] {
            assert_eq!(games().header("origin", other).send().await.unwrap().status(), 403, "{other}");
        }
        let proxied = |name, value| games().header("origin", "https://dropster.example").header(name, value).send();
        assert_eq!(proxied("x-dropster", "1").await.unwrap().status(), 200);
        for (name, value) in [("sec-fetch-site", "same-origin"), ("x-dropster", "0"), ("x-other", "1")] {
            assert_eq!(proxied(name, value).await.unwrap().status(), 403, "{name}: {value}");
        }
        let ours = |site| {
            games()
                .header("origin", "https://dropster.example")
                .header("x-dropster", "1")
                .header("sec-fetch-site", site)
                .send()
        };
        assert_eq!(ours("same-origin").await.unwrap().status(), 200);
        for site in ["cross-site", "same-site", "none", "Same-Origin", ""] {
            assert_eq!(ours(site).await.unwrap().status(), 403, "{site}");
            let same = games().header("origin", &p.at).header("x-dropster", "1").header("sec-fetch-site", site);
            assert_eq!(same.send().await.unwrap().status(), 200, "{site}");
        }
        let refused = p.post("/api/command/1", "{\"do\":\"pause\"}").header("cookie", &cookie).send().await.unwrap();
        assert_eq!((refused.status().as_u16(), refused.text().await.unwrap().as_str()), (409, "not now"));
        for bad in ["{\"do\":\"token\",\"token\":\"x\"}", "{\"do\":\"dance\"}", "nothing"] {
            let answer = p.post("/api/command/1", bad).header("cookie", &cookie).send().await.unwrap();
            assert!(answer.status().is_client_error() && answer.status() != 409, "{bad}");
        }
    }

    #[tokio::test]
    async fn channels_are_searched_only_for_the_one_who_is_signed_in() {
        let world = Arc::new(Mutex::new(crate::fake::World::new(now())));
        let http = Http::fake(crate::fake::serve(&world).await);
        let p = page_on(http, Vault::open(&temp_dir(), None), Some("one")).await;
        assert_eq!(p.post("/api/search", "\"kai\"").send().await.unwrap().status(), 401);
        let cookie = p.cookie("one").await;
        let ask = || p.post("/api/search", "\"kai\"").header("cookie", &cookie);
        assert_eq!(ask().header("origin", "https://evil.example").send().await.unwrap().status(), 403);
        assert_eq!(world.lock().unwrap().asked("Search"), 0);
        let found: Value = serde_json::from_str(&ask().send().await.unwrap().text().await.unwrap()).unwrap();
        assert_eq!((&found[1]["login"], &found[1]["live"]), (&serde_json::json!("kaicenat"), &Value::Bool(false)));
        world.lock().unwrap().down = true;
        assert_eq!(ask().send().await.unwrap().status(), 502);
    }

    #[tokio::test]
    async fn a_command_goes_to_the_account_in_the_address_or_nowhere() {
        let p = page(&temp_dir(), Some("one")).await;
        let cookie = p.cookie("one").await;
        p.crew.put(2, seat("second "));
        for (id, status, text) in
            [("1", 200, "a"), ("2", 200, "second a"), ("3", 410, "This account is not here any more")]
        {
            let body = "{\"do\":\"games\",\"games\":[\"a\"]}";
            let answer = p.post(&format!("/api/command/{id}"), body).header("cookie", &cookie).send().await.unwrap();
            assert_eq!((answer.status().as_u16(), answer.text().await.unwrap().as_str()), (status, text));
        }
    }

    #[tokio::test]
    async fn a_login_file_is_read_and_a_wrong_one_explained() {
        let p = page(&temp_dir(), Some("one")).await;
        let cookie = p.cookie("one").await;
        let send = |body: Vec<u8>| p.post("/api/login-file/1", "").body(body).header("cookie", &cookie).send();
        let jar = include_bytes!("../tests/fixtures/login-old.jar");
        assert_eq!(send(jar.to_vec()).await.unwrap().status(), 200);
        let wrong = send(b"rubbish".to_vec()).await.unwrap();
        assert_eq!(wrong.status(), 409);
        assert!(wrong.text().await.unwrap().contains("No login"));
        assert_eq!(send(vec![0; 1024 * 1024 + 1]).await.unwrap().status(), 413);
    }

    #[tokio::test]
    async fn state_arrives_and_updates() {
        let p = page(&temp_dir(), Some("one")).await;
        let cookie = p.cookie("one").await;
        assert_eq!(p.state.receiver_count(), 0);
        let person = Person { login: Some("someone".into()), user_id: Some("PRIVATE".into()), ..Person::default() };
        p.crew.people.send_modify(|all| {
            all.insert(1, person);
        });
        let mut stream = p.get("/api/state/1").header("cookie", &cookie).send().await.unwrap();
        assert_eq!(stream.headers()["x-accel-buffering"], "no");
        let people = stream.chunk().await.unwrap().unwrap();
        let people = std::str::from_utf8(&people).unwrap();
        assert!(people.starts_with("event: people\ndata: [{") && people.contains("someone"), "{people}");
        assert!(!people.contains("PRIVATE"));
        for text in ["{\"n\":1}", "{\"n\":2}"] {
            p.state.send_replace(text.into());
            let chunk = stream.chunk().await.unwrap().unwrap();
            assert_eq!(std::str::from_utf8(&chunk).unwrap(), format!("data: {text}\n\n"));
        }
        let beat = timeout(BEAT * 10, stream.chunk()).await.unwrap().unwrap().unwrap();
        assert_eq!(std::str::from_utf8(&beat).unwrap(), "event: beat\ndata: 1\n\n");
        assert_eq!(p.state.receiver_count(), 1);
    }

    #[tokio::test]
    async fn the_widget_has_its_own_key_and_shows_the_current_drop() {
        let p = page(&temp_dir(), Some("one")).await;
        let cookie = p.cookie("one").await;
        let hello = |cookie: String| async {
            let text = p.get("/api/hello").header("cookie", cookie).send().await.unwrap().text().await.unwrap();
            serde_json::from_str::<Value>(&text).unwrap()["widget"].clone()
        };
        assert!(hello(String::new()).await.is_null());
        let key = hello(cookie.clone()).await.as_str().unwrap().to_owned();
        assert!(!p.signed_in(&format!("dropster={key}")).await);
        let other = if key.starts_with('0') { "1" } else { "0" };
        for bad in ["", "?key=", "?key=00", &format!("?key={other}{}", &key[1..]), &format!("?key={}", &key[..62])] {
            assert_eq!(p.get(&format!("/api/widget/1{bad}")).send().await.unwrap().status(), 401, "{bad}");
        }
        assert_eq!(p.get("/api/widget/1").header("cookie", &cookie).send().await.unwrap().status(), 401);
        p.crew.people.send_modify(|all| {
            all.insert(1, Person { text: "Mining Rust".into(), ..Person::default() });
        });
        let ask = || async {
            let answer = p.get(&format!("/api/widget/1?key={key}")).send().await.unwrap();
            serde_json::from_str::<Value>(&answer.text().await.unwrap()).unwrap()
        };
        let nothing = ask().await;
        assert_eq!((&nothing["status"], &nothing["drop"]), (&json!("Mining Rust"), &Value::Null));
        let drop = json!({"id": "d", "name": "Skin", "image": "x.png", "required": 200, "minutes": 99, "need": 101});
        let current = json!({"campaign": "c", "drop": "d", "from": now() - 60, "since": 0, "confirmed": now() - 60, "channel": "one"});
        let campaigns = json!([{"id": "b"}, {"id": "c", "game": "Rust", "drops": [drop]}]);
        p.state.send_replace(
            json!({"seat": 1, "current": current, "campaigns": campaigns, "queue": ["x", "y"]}).to_string(),
        );
        assert_eq!(
            ask().await,
            json!({"status": "Mining Rust", "game": "Rust", "drop": "Skin", "channel": "one", "image": "x.png",
                "percent": 50, "minutes_left": 100, "time_left": "1 h 40 min", "next": 2})
        );
        let gone = p.get(&format!("/api/widget/2?key={key}")).send().await.unwrap().text().await.unwrap();
        assert!(!gone.contains("Rust") && !gone.contains("Skin"), "{gone}");
    }

    #[tokio::test]
    async fn before_the_password_only_a_small_body_is_read() {
        let p = page(&temp_dir(), Some("one")).await;
        assert_eq!(p.open(&"a".repeat(8 * 1024)).await.status(), 413);
        assert_eq!(p.open(&"a".repeat(1024)).await.status(), 403);
        assert_eq!(p.open("one").await.status(), 200);
    }

    #[tokio::test]
    async fn a_request_that_is_not_finished_is_closed() {
        let p = hasty_page(Some("one")).await;
        let cookie = p.cookie("one").await;
        let post = |path: &str| {
            format!(
                "POST {path} HTTP/1.1\r\nhost: x\r\ncookie: {cookie}\r\ncontent-length: 100\r\n\r\n{{\"password\":\""
            )
        };
        let starts = [
            (String::new(), ""),
            ("GET / HTTP/1.1\r\nho".into(), ""),
            ("GET /health HTTP/1.1\r\nhost: x\r\n\r\n".into(), "HTTP/1.1 200"),
            (post("/api/open"), "HTTP/1.1 408"),
        ];
        for (start, answer) in starts {
            let (stream, from) = (raw(&p, "127.0.0.1", &start).await, Instant::now());
            let drip = async {
                loop {
                    sleep(Duration::from_millis(200)).await;
                    let _ = stream.try_write(b"a");
                }
            };
            let all = tokio::select! {
                all = timeout(Duration::from_secs(10), all_of(&stream)) => all.expect(&start),
                () = drip => unreachable!(),
            };
            assert!(all.starts_with(answer), "{start}: {all}");
            assert!(from.elapsed() >= Duration::from_millis(900), "{start}");
        }
    }

    async fn dripped(p: &Page, head: &str, body: &[u8]) -> (String, Duration) {
        let (stream, from) = (raw(p, "127.0.0.1", head).await, Instant::now());
        let drip = async {
            for part in body.chunks(3) {
                sleep(Duration::from_millis(200)).await;
                let _ = stream.try_write(part);
            }
            std::future::pending::<()>().await
        };
        let all = tokio::select! {
            all = timeout(Duration::from_secs(30), all_of(&stream)) => all.expect(head),
            () = drip => unreachable!(),
        };
        (all.chars().take(12).collect(), from.elapsed())
    }

    #[tokio::test]
    async fn a_body_that_keeps_coming_gets_more_time_but_only_with_a_session() {
        let p = hasty_page(Some("one")).await;
        let cookie = p.cookie("one").await;
        let head = |cookie: &str, length: usize| {
            format!(
                "POST /api/command/1 HTTP/1.1\r\nhost: x\r\ncookie: {cookie}\r\ncontent-type: application/json\r\n\
                 content-length: {length}\r\n\r\n"
            )
        };
        let seconds = |from: u64, to: u64| Duration::from_millis(from * 1000 - 100)..Duration::from_secs(to);
        let (answer, took) = dripped(&p, &head(&cookie, GAMES.len()), GAMES.as_bytes()).await;
        assert!(answer == "HTTP/1.1 200" && took > Duration::from_secs(2), "{answer} {took:?}");
        let (answer, took) = dripped(&p, &head(&cookie, 100), b"{").await;
        assert!(answer == "HTTP/1.1 408" && seconds(1, 5).contains(&took), "{answer} {took:?}");
        let (answer, took) = dripped(&p, &head(&cookie, 1000), &[b' '; 900]).await;
        assert!(answer == "HTTP/1.1 408" && seconds(10, 15).contains(&took), "{answer} {took:?}");
        let p = hasty_page(None).await;
        let (answer, took) = dripped(&p, &head("", 1000), &[b' '; 900]).await;
        assert!(answer == "HTTP/1.1 408" && seconds(1, 5).contains(&took), "{answer} {took:?}");
    }

    async fn greedy(p: &Page, times: usize, room: u32) -> TcpStream {
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(room).unwrap();
        socket.bind("127.0.0.2:0".parse().unwrap()).unwrap();
        let stream = socket.connect(p.at["http://".len()..].parse().unwrap()).await.unwrap();
        let text = "GET /app.js HTTP/1.1\r\nhost: x\r\n\r\n".repeat(times);
        assert_eq!(stream.try_write(text.as_bytes()).unwrap(), text.len());
        stream
    }

    #[tokio::test]
    async fn an_answer_that_nobody_reads_ends_the_connection() {
        let p = hasty_page(Some("one")).await;
        let stream = greedy(&p, 40, 4096).await;
        sleep(Duration::from_secs(6)).await;
        let all = timeout(Duration::from_secs(20), all_of(&stream)).await.unwrap();
        let answers = all.matches("HTTP/1.1 200").count();
        assert!(answers < 40, "{answers}");
    }

    #[tokio::test]
    async fn an_answer_that_is_read_slowly_arrives_whole() {
        let p = hasty_page(Some("one")).await;
        let stream = greedy(&p, 40, 65536).await;
        let (mut first, mut part) = (vec![], [0; 32768]);
        for _ in 0..20 {
            sleep(Duration::from_millis(200)).await;
            if let Ok(n) = stream.try_read(&mut part) {
                first.extend(&part[..n]);
            }
        }
        let rest = timeout(Duration::from_secs(20), all_of(&stream)).await.unwrap();
        let all = String::from_utf8_lossy(&first).into_owned() + &rest;
        assert_eq!(all.matches("HTTP/1.1 200").count(), 40);
    }

    #[tokio::test]
    async fn an_answer_may_wait_longer_than_a_request() {
        let p = hasty_page(Some("one")).await;
        let stream = greedy(&p, 40, 4096).await;
        sleep(Duration::from_secs(3)).await;
        let all = timeout(Duration::from_secs(20), all_of(&stream)).await.unwrap();
        assert_eq!(all.matches("HTTP/1.1 200").count(), 40);
    }

    #[tokio::test]
    async fn an_answer_that_nobody_reads_leaves_nothing_behind() {
        let p = hasty_page(Some("one")).await;
        let stream = greedy(&p, 40, 4096).await;
        sleep(Duration::from_secs(6)).await;
        let mut part = [0; 4096];
        let end = async {
            loop {
                stream.readable().await.unwrap();
                match stream.try_read(&mut part) {
                    Ok(0) => break None,
                    Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => break Some(e.kind()),
                    _ => {}
                }
            }
        };
        let end = timeout(Duration::from_secs(20), end).await.unwrap();
        assert_eq!(end, Some(std::io::ErrorKind::ConnectionReset));
    }

    #[tokio::test]
    async fn a_password_longer_than_the_sign_in_reads_is_refused() {
        let p = page(&temp_dir(), None).await;
        let long = "The password can have at most 1000 characters";
        let over = p.change("", json!({"new": "\u{1f600}".repeat(1001)})).await;
        assert_eq!(said(over).await, (409, long.into()));
        assert_eq!(p.hello("").await["password"], "none");
        let most = "\u{1f600}".repeat(1000);
        cookie_of(&p.change("", json!({"new": most})).await);
        assert_eq!(p.open(&most).await.status(), 200);
        for name in LANGUAGES {
            assert!(language(name)["said"][long].is_string(), "{name}");
        }
    }

    #[tokio::test]
    async fn an_open_stream_stays_longer_than_a_request_may_take() {
        let p = hasty_page(Some("one")).await;
        let cookie = p.cookie("one").await;
        let mut stream = p.get("/api/state/1").header("cookie", &cookie).send().await.unwrap();
        assert!(stream.chunk().await.unwrap().unwrap().starts_with(b"event: people"));
        sleep(Duration::from_millis(2500)).await;
        p.state.send_replace("{\"n\":1}".into());
        assert_eq!(&stream.chunk().await.unwrap().unwrap()[..], b"data: {\"n\":1}\n\n");
    }

    #[tokio::test]
    async fn a_command_that_takes_long_is_still_answered() {
        let p = hasty_page(Some("one")).await;
        let cookie = p.cookie("one").await;
        let (requests, mut inbox) = mpsc::channel::<Request>(8);
        let task = tokio::spawn(async move {
            while let Some(r) = inbox.recv().await {
                sleep(Duration::from_millis(2500)).await;
                let _ = r.reply.send(Ok("late".into()));
            }
        });
        let state = watch::channel(String::new()).0;
        p.crew.put(2, Seat { state, requests, beat: Arc::new(AtomicI64::new(now())), task });
        let answer = p.post("/api/command/2", GAMES).header("cookie", &cookie).send().await.unwrap();
        assert_eq!(said(answer).await, (200, "late".into()));
    }

    #[tokio::test]
    async fn one_visitor_gets_a_share_of_the_places_and_others_wait_for_a_free_one() {
        let p = page(&temp_dir(), Some("one")).await;
        let health = "GET /health HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n";
        let brief = Duration::from_millis(500);
        let mut held = vec![];
        for _ in 0..SHARE {
            held.push(raw(&p, "127.0.0.2", "").await);
        }
        let over = raw(&p, "127.0.0.2", health).await;
        assert_eq!(timeout(Duration::from_secs(5), all_of(&over)).await.unwrap(), "");
        assert!(all_of(&raw(&p, "127.0.0.1", health).await).await.starts_with("HTTP/1.1 200"));
        for from in ["127.0.0.3", "127.0.0.4", "127.0.0.5"] {
            for _ in 0..SHARE {
                held.push(raw(&p, from, "").await);
            }
        }
        assert_eq!(held.len(), PLACES);
        let waiting = raw(&p, "127.0.0.6", health).await;
        assert!(timeout(brief, all_of(&waiting)).await.is_err());
        for _ in 1..WAITING {
            held.push(raw(&p, "127.0.0.6", "").await);
        }
        let over = raw(&p, "127.0.0.7", health).await;
        assert_eq!(timeout(Duration::from_secs(5), all_of(&over)).await.unwrap(), "");
        assert!(all_of(&raw(&p, "127.0.0.1", health).await).await.starts_with("HTTP/1.1 200"));
        held.swap_remove(0);
        assert!(timeout(Duration::from_secs(5), all_of(&waiting)).await.unwrap().starts_with("HTTP/1.1 200"));
    }

    #[tokio::test]
    async fn answers_with_private_data_are_not_kept_by_browsers_or_proxies() {
        let p = page(&temp_dir(), Some("one")).await;
        let cookie = p.cookie("one").await;
        let key = p.hello(&cookie).await["widget"].as_str().unwrap().to_owned();
        let paths = [format!("/api/widget/1?key={key}"), "/api/widget/1".into(), "/api/hello".into()];
        for path in paths {
            let answer = p.get(&path).header("cookie", &cookie).send().await.unwrap();
            assert_eq!(answer.headers()["cache-control"], "no-store", "{path}");
        }
        let answer = p.post("/api/command/1", GAMES).header("cookie", &cookie).send().await.unwrap();
        assert_eq!(answer.headers()["cache-control"], "no-store");
        assert_eq!(p.open("one").await.headers()["cache-control"], "no-store");
        assert_eq!(p.get("/api/state/1").header("cookie", &cookie).send().await.unwrap().status(), 200);
        assert_eq!(p.get("/app.js").send().await.unwrap().headers()["cache-control"], "no-cache");
    }

    #[tokio::test]
    async fn the_version_is_told_only_after_signing_in() {
        let p = page(&temp_dir(), Some("one")).await;
        let (nobody, inside) = (p.hello("").await, p.hello(&p.cookie("one").await).await);
        assert!(nobody["version"].is_null() && nobody["build"].is_string(), "{nobody}");
        assert!(inside["version"] == VERSION && inside["build"] == nobody["build"], "{inside}");
        assert_eq!(page(&temp_dir(), None).await.hello("").await["version"], VERSION);
    }

    #[tokio::test]
    async fn a_newer_version_is_looked_up_once_and_not_for_a_strange_address() {
        for (status, body, found) in [
            (200, json!({"tag_name": "v999.0.1"}).to_string(), json!("999.0.1")),
            (200, json!({"tag_name": format!("v{VERSION}")}).to_string(), Value::Null),
            (200, json!({"tag_name": "v0.0.1"}).to_string(), Value::Null),
            (200, json!({"tag_name": "v999.0.1-beta"}).to_string(), Value::Null),
            (200, json!({"tag_name": "v999.0"}).to_string(), Value::Null),
            (200, "busy".into(), Value::Null),
            (503, json!({"tag_name": "v999.0.1"}).to_string(), Value::Null),
        ] {
            let asked: Arc<Mutex<Vec<String>>> = Arc::default();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let http = Http::fake(listener.local_addr().unwrap());
            let (log, text) = (asked.clone(), body.clone());
            let github = Router::new().fallback(move |request: HttpRequest| async move {
                assert!(request.headers().contains_key("user-agent"));
                log.lock().unwrap().push(request.uri().to_string());
                (StatusCode::from_u16(status).unwrap(), text)
            });
            tokio::spawn(async move { axum::serve(listener, github).await });
            let p = page_on(http, Vault::open(&temp_dir(), None), None).await;
            let far = p.get("/api/newest").header("host", "203.0.113.5").send().await.unwrap();
            assert_eq!(said(far).await, (403, FAR.into()));
            assert!(asked.lock().unwrap().is_empty());
            for _ in 0..2 {
                let (status, text) = said(p.get("/api/newest").send().await.unwrap()).await;
                assert_eq!((status, serde_json::from_str::<Value>(&text).unwrap()), (200, found.clone()), "{body}");
            }
            assert_eq!(*asked.lock().unwrap(), ["/api.github.com/repos/onyxhq-dev/Dropster/releases/latest"]);
        }
    }

    #[tokio::test]
    async fn a_nightly_build_looks_for_a_later_build_and_not_for_a_release() {
        let runs = |number: Value| json!({"total_count": 1, "workflow_runs": [{"run_number": number}]}).to_string();
        for (status, body, found) in [
            (200, runs(json!(27)), Some(Some("nightly 27"))),
            (200, runs(json!(26)), Some(None)),
            (200, runs(json!(25)), Some(None)),
            (200, runs(json!("27")), None),
            (200, json!({"total_count": 0, "workflow_runs": []}).to_string(), None),
            (200, json!({"tag_name": "v999.0.1"}).to_string(), None),
            (200, "busy".into(), None),
            (403, runs(json!(27)), None),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let http = Http::fake(listener.local_addr().unwrap());
            let text = body.clone();
            let github = Router::new().fallback(move |request: HttpRequest| async move {
                let builds = "/repos/onyxhq-dev/Dropster/actions/workflows/packages.yml/runs";
                let asked = request.uri().to_string();
                assert_eq!(asked, format!("/api.github.com{builds}?branch=main&status=success&per_page=1"));
                (StatusCode::from_u16(status).unwrap(), text)
            });
            tokio::spawn(async move { axum::serve(listener, github).await });
            assert_eq!(look(&http, Some(26)).await, found.map(|f| f.map(str::to_owned)), "{status} {body}");
        }
    }

    #[tokio::test]
    async fn health_follows_the_miner() {
        let p = page(&temp_dir(), Some("one")).await;
        assert_eq!(p.get("/health").send().await.unwrap().status(), 200);
        p.beat.store(now() - 601, Ordering::Relaxed);
        assert_eq!(p.get("/health").send().await.unwrap().status(), 503);
    }
}
