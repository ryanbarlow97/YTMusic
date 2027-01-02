//! The companion server: lets apps on the network, such as a Stream Deck, see what plays and control
//! it. Each of them has to be allowed once, and has a token from then on.

mod api;
mod live;
mod local;

use crate::types::{IntegrationEvent, PairingDecision};
use api::{Command, Refusal};
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::serve::Listener;
use axum::{Json, Router};
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use live::News;
use mdns_sd::{ServiceDaemon, ServiceInfo};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{broadcast, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tower_http::cors::{Any, CorsLayer};
use ytmusic_core::{PlayerSnapshot, SecretStore};

const API_VERSION: &str = "v1";
/// Apps look for YTMDesktop under this name.
const SERVICE: &str = "_ytmdesktop._tcp.local.";
const CODE_LASTS: Duration = Duration::from_secs(60);
const ANSWER_WITHIN: Duration = Duration::from_secs(30);
/// From the first word of a request until its answer is taken, with `ANSWER_WITHIN` in between.
const REQUEST_WITHIN: Duration = Duration::from_secs(45);
const MOST_CODES: usize = 16;
const MOST_ASKING: usize = 5;
const LONGEST_BODY: usize = 64 * 1024;
const GOODBYE_WITHIN: Duration = Duration::from_millis(200);
const KEYRING_APPS: &str = "companion_authorized_apps";

#[derive(Debug, Clone)]
pub struct CompanionConfig {
    pub address: IpAddr,
    /// With 0 the system picks one.
    pub port: u16,
    /// Whether scripts on web pages may ask too.
    pub web_pages: bool,
    pub is_announced: bool,
    /// Where programs on this computer hear what plays without being allowed.
    pub local: Option<PathBuf>,
    /// Whether the apps that were allowed are kept in the keyring.
    pub is_kept: bool,
}

impl CompanionConfig {
    pub fn new(port: u16, web_pages: bool) -> Self {
        Self {
            address: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            port,
            web_pages,
            is_announced: true,
            local: Some(local::place()),
            is_kept: true,
        }
    }
}

/// An app that was allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedApp {
    pub app_id: String,
    pub app_name: String,
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Known {
    app: AuthorizedApp,
    token_hash: String,
}

struct Shared {
    is_accepting: AtomicBool,
    is_kept: bool,
    /// The codes that were given out, with who has them until when.
    codes: Mutex<HashMap<String, (AuthorizedApp, Instant)>>,
    /// The codes the listener is asked about.
    asked: Mutex<HashMap<String, oneshot::Sender<PairingDecision>>>,
    known: Mutex<Vec<Known>>,
    playlists: Mutex<Vec<(String, String)>>,
    now: watch::Receiver<PlayerSnapshot>,
    events: UnboundedSender<IntegrationEvent>,
    news: broadcast::Sender<News>,
    stop: watch::Receiver<bool>,
}

impl Shared {
    #[cfg(test)]
    fn for_tests(now: watch::Receiver<PlayerSnapshot>, stop: watch::Receiver<bool>) -> Self {
        Self {
            is_accepting: AtomicBool::new(false),
            is_kept: false,
            codes: Mutex::default(),
            asked: Mutex::default(),
            known: Mutex::default(),
            playlists: Mutex::default(),
            now,
            events: tokio::sync::mpsc::unbounded_channel().0,
            news: broadcast::channel(16).0,
            stop,
        }
    }

    /// The hash of the token if it belongs to an app that is allowed.
    fn knows(&self, token: &str) -> Option<String> {
        let hash = hex::encode(Sha256::digest(token.as_bytes()));
        self.has(&hash).then_some(hash)
    }

    fn has(&self, hash: &str) -> bool {
        lock(&self.known).iter().any(|app| app.token_hash == hash)
    }

    fn allow(&self, app: AuthorizedApp) -> String {
        let token = random_hex::<32>();
        self.change_known(|known| {
            known.retain(|other| other.app.app_id != app.app_id);
            let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
            known.push(Known { app, token_hash });
        });
        token
    }

    fn change_known(&self, change: impl FnOnce(&mut Vec<Known>)) {
        // Locked until it is kept, or an app that was just forgotten could be kept after all
        let mut known = lock(&self.known);
        change(&mut known);
        if self.is_kept
            && let Ok(words) = serde_json::to_string(&*known)
            && let Err(why) = SecretStore::set(KEYRING_APPS, &words)
        {
            tracing::warn!("could not keep the companions in the keyring: {why}");
        }
        let _ = self.news.send(News::Forgotten);
        let apps = known.iter().map(|known| known.app.clone()).collect();
        let _ = self.events.send(IntegrationEvent::CompanionsChanged(apps));
    }
}

fn kept_apps() -> Vec<Known> {
    let words = SecretStore::get(KEYRING_APPS);
    let known = words.map(|words| serde_json::from_str(&words));
    known.and_then(Result::ok).unwrap_or_default()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}

fn random_hex<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    rand::rng().fill(&mut bytes);
    hex::encode(bytes)
}

/// The running server. It stops when this is dropped.
pub struct CompanionHandle {
    address: SocketAddr,
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    serves: tokio::task::JoinHandle<()>,
    announced: Option<Announced>,
}

impl CompanionHandle {
    /// Has to be called within a Tokio runtime.
    pub fn start(
        config: &CompanionConfig,
        now: watch::Receiver<PlayerSnapshot>,
        events: UnboundedSender<IntegrationEvent>,
    ) -> Result<Self, String> {
        let wanted = SocketAddr::new(config.address, config.port);
        let listener = std::net::TcpListener::bind(wanted)
            .and_then(|listener| listener.set_nonblocking(true).map(|()| listener))
            .and_then(TcpListener::from_std)
            .map_err(|why| format!("Couldn’t listen on port {}: {why}", config.port))?;
        let address = listener.local_addr().map_err(|why| why.to_string())?;
        let (stop, stopped) = watch::channel(false);
        let shared = Arc::new(Shared {
            is_accepting: AtomicBool::new(false),
            is_kept: config.is_kept,
            codes: Mutex::default(),
            asked: Mutex::default(),
            known: Mutex::new(if config.is_kept {
                kept_apps()
            } else {
                Vec::new()
            }),
            playlists: Mutex::default(),
            now,
            events,
            news: broadcast::channel(16).0,
            stop: stopped.clone(),
        });
        let router = router(Arc::clone(&shared), config.web_pages);
        let serves = tokio::spawn(serve(listener, router, stopped));
        if let Some(place) = config.local.clone() {
            tokio::spawn(local::listen(place, Arc::clone(&shared)));
        }
        tracing::info!("the companion server listens on {address}");
        Ok(Self {
            address,
            shared,
            stop,
            serves,
            announced: config
                .is_announced
                .then(|| Announced::new(address))
                .flatten(),
        })
    }

    /// Ends it, and waits until another one can have its port.
    pub async fn end(mut self) {
        self.stop.send_replace(true);
        let _ = (&mut self.serves).await;
    }

    pub fn accept_new(&self, on: bool) {
        self.shared.is_accepting.store(on, Ordering::Relaxed);
    }

    /// The listener's answer about the app that shows `code`.
    pub fn answer(&self, code: &str, decision: PairingDecision) {
        if let Some(asked) = lock(&self.shared.asked).remove(code) {
            let _ = asked.send(decision);
        }
    }

    pub fn forget(&self, app_id: &str) {
        let others = |known: &Known| known.app.app_id != app_id;
        self.shared.change_known(|known| known.retain(others));
    }

    pub fn apps(&self) -> Vec<AuthorizedApp> {
        let known = lock(&self.shared.known);
        known.iter().map(|known| known.app.clone()).collect()
    }

    /// The ids and titles of the listener's playlists.
    pub fn set_playlists(&self, playlists: Vec<(String, String)>) {
        *lock(&self.shared.playlists) = playlists;
    }

    pub fn playlist_created(&self, id: &str, title: &str) {
        let about = json!({ "id": id, "title": title });
        let event = "playlist-created";
        let _ = self.shared.news.send(News::Playlist { event, about });
    }

    pub fn playlist_deleted(&self, id: &str) {
        let about = json!(id);
        let event = "playlist-deleted";
        let _ = self.shared.news.send(News::Playlist { event, about });
    }
}

impl Drop for CompanionHandle {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        if let Some(announced) = self.announced.take() {
            announced.end();
        }
        tracing::info!("the companion server on {} has ended", self.address);
    }
}

/// Lets everyone in until it has to stop. `axum::serve` has no time limits, and cannot end a connection that
/// has stalled.
async fn serve(mut listener: TcpListener, router: Router, mut stop: watch::Receiver<bool>) {
    let mut http = http1::Builder::new();
    // One request each, so that the time of a connection is the time of its request. Sockets leave it
    http.keep_alive(false);
    let mut open = JoinSet::new();
    loop {
        tokio::select! {
            (stream, _) = Listener::accept(&mut listener) => {
                let answers = TowerToHyperService::new(router.clone());
                let served = http.serve_connection(TokioIo::new(stream), answers);
                open.spawn(timeout(REQUEST_WITHIN, served.with_upgrades()));
            }
            Some(_) = open.join_next() => {}
            _ = stop.wait_for(|stop| *stop) => break,
        }
    }
    drop(listener);
    let leave = async { while open.join_next().await.is_some() {} };
    let _ = timeout(GOODBYE_WITHIN, leave).await;
    open.shutdown().await;
}

fn router(shared: Arc<Shared>, web_pages: bool) -> Router {
    let router = Router::new()
        .route("/metadata", get(metadata))
        .route("/api/v1/auth/requestcode", post(give_code))
        .route("/api/v1/auth/request", post(ask_listener))
        .route("/api/v1/state", get(state))
        .route("/api/v1/playlists", get(playlists))
        .route("/api/v1/command", post(command))
        .route("/socket.io/", get(live::socket))
        .layer(DefaultBodyLimit::max(LONGEST_BODY))
        .with_state(shared);
    if !web_pages {
        return router;
    }
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
    router.layer(cors)
}

async fn metadata() -> Response {
    Json(json!({ "apiVersions": [API_VERSION] })).into_response()
}

type Asked<T> = Result<Json<T>, JsonRejection>;

fn understood<T>(asked: Asked<T>) -> Result<T, Refusal> {
    let not_understood = |why: JsonRejection| Refusal::NotUnderstood(why.body_text());
    asked.map(|Json(asked)| asked).map_err(not_understood)
}

fn check(app: &AuthorizedApp) -> Result<(), Refusal> {
    let is_plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c);
    let is_shown = |words: &str| !words.trim().is_empty() && !words.chars().any(char::is_control);
    let about = [
        (
            (2..=32).contains(&app.app_id.len()) && app.app_id.chars().all(is_plain),
            "appId takes 2 to 32 of a to z, 0 to 9, _ and -",
        ),
        (
            (2..=48).contains(&app.app_name.chars().count()) && is_shown(&app.app_name),
            "appName takes 2 to 48 characters",
        ),
        (
            app.app_version.len() <= 48
                && is_shown(&app.app_version)
                && app.app_version.split('.').count() >= 3,
            "appVersion takes a version such as 1.0.0",
        ),
    ];
    match about.into_iter().find(|(is_fine, _)| !is_fine) {
        Some((_, why)) => Err(Refusal::NotUnderstood(why.to_owned())),
        None => Ok(()),
    }
}

async fn give_code(
    State(shared): State<Arc<Shared>>,
    asked: Asked<AuthorizedApp>,
) -> Result<Response, Refusal> {
    let app = understood(asked)?;
    check(&app)?;
    if !shared.is_accepting.load(Ordering::Relaxed) {
        return Err(Refusal::NotAccepting);
    }
    let mut codes = lock(&shared.codes);
    codes.retain(|_, (_, until)| *until > Instant::now());
    if codes.len() >= MOST_CODES {
        return Err(Refusal::NoCodeLeft);
    }
    let code = loop {
        let code = format!("{:04}", rand::rng().random_range(0..10_000));
        if !codes.contains_key(&code) {
            break code;
        }
    };
    codes.insert(code.clone(), (app, Instant::now() + CODE_LASTS));
    Ok(Json(json!({ "code": code })).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WithCode {
    app_id: String,
    code: String,
}

/// Ends the question however it goes, even if the app gives up.
struct Question {
    shared: Arc<Shared>,
    code: String,
}

impl Drop for Question {
    fn drop(&mut self) {
        lock(&self.shared.asked).remove(&self.code);
        let code = std::mem::take(&mut self.code);
        let over = IntegrationEvent::CompanionAuthOver { code };
        let _ = self.shared.events.send(over);
    }
}

async fn ask_listener(
    State(shared): State<Arc<Shared>>,
    asked: Asked<WithCode>,
) -> Result<Response, Refusal> {
    let WithCode { app_id, code } = understood(asked)?;
    if lock(&shared.asked).len() >= MOST_ASKING {
        return Err(Refusal::TooManyAsk);
    }
    if !shared.is_accepting.load(Ordering::Relaxed) {
        return Err(Refusal::NotAccepting);
    }
    let app = {
        let mut codes = lock(&shared.codes);
        let is_right = |(app, until): &(AuthorizedApp, Instant)| {
            app.app_id == app_id && *until > Instant::now()
        };
        if !codes.get(&code).is_some_and(is_right) {
            return Err(Refusal::WrongCode);
        }
        codes.remove(&code).ok_or(Refusal::WrongCode)?.0
    };
    let (tell, answer) = oneshot::channel();
    lock(&shared.asked).insert(code.clone(), tell);
    let question = Question {
        shared: Arc::clone(&shared),
        code: code.clone(),
    };
    let app_name = app.app_name.clone();
    let ask = IntegrationEvent::CompanionAuthRequested { app_name, code };
    shared.events.send(ask).map_err(|_| Refusal::AppIsGone)?;
    let mut stop = shared.stop.clone();
    let answer = tokio::select! {
        answer = timeout(ANSWER_WITHIN, answer) => answer,
        _ = stop.wait_for(|stop| *stop) => return Err(Refusal::NotAllowed),
    };
    drop(question);
    match answer {
        Ok(Ok(PairingDecision::Allow)) => {
            shared.is_accepting.store(false, Ordering::Relaxed);
            let token = shared.allow(app);
            Ok(Json(json!({ "token": token })).into_response())
        }
        _ => Err(Refusal::NotAllowed),
    }
}

fn is_allowed(shared: &Shared, headers: &HeaderMap) -> Result<(), Response> {
    let given = headers.get(header::AUTHORIZATION);
    let given = given.and_then(|given| given.to_str().ok());
    let token = given.map(|given| given.strip_prefix("Bearer ").unwrap_or(given));
    if token.is_some_and(|token| shared.knows(token.trim()).is_some()) {
        return Ok(());
    }
    let why = Json(json!({ "error": "UNAUTHORIZED" }));
    Err((StatusCode::UNAUTHORIZED, why).into_response())
}

async fn state(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    is_allowed(&shared, &headers)?;
    let state = api::state_of(&shared.now.borrow());
    Ok(Json(state).into_response())
}

async fn playlists(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    is_allowed(&shared, &headers)?;
    let playlists = lock(&shared.playlists);
    let playlists = playlists
        .iter()
        .map(|(id, title)| json!({ "id": id, "title": title }));
    Ok(Json(playlists.collect::<Vec<_>>()).into_response())
}

async fn command(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    asked: Asked<Command>,
) -> Result<Response, Response> {
    is_allowed(&shared, &headers)?;
    let command = understood(asked).map_err(IntoResponse::into_response)?;
    let event = command.event(&shared.now.borrow());
    if let Some(event) = event.map_err(IntoResponse::into_response)? {
        let sent = shared.events.send(event);
        sent.map_err(|_| Refusal::AppIsGone.into_response())?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Tells the network that the server is there. It works without, if one knows the address.
struct Announced {
    daemon: ServiceDaemon,
    name: String,
}

impl Announced {
    fn new(address: SocketAddr) -> Option<Self> {
        let daemon = ServiceDaemon::new();
        let daemon = daemon.map_err(|why| tracing::warn!("nobody hears of the server: {why}"));
        let daemon = daemon.ok()?;
        let host = host_name();
        let of_host = format!("{host}.local.");
        let about = ServiceInfo::new(SERVICE, &host, &of_host, "", address.port(), None);
        let name = about.and_then(|about| {
            let about = about.enable_addr_auto();
            let name = about.get_fullname().to_owned();
            daemon.register(about).map(|()| name)
        });
        match name {
            Ok(name) => Some(Self { daemon, name }),
            Err(why) => {
                tracing::warn!("nobody hears of the server: {why}");
                let _ = daemon.shutdown();
                None
            }
        }
    }

    fn end(self) {
        if let Ok(gone) = self.daemon.unregister(&self.name) {
            let _ = gone.recv_timeout(GOODBYE_WITHIN);
        }
        if let Ok(gone) = self.daemon.shutdown() {
            let _ = gone.recv_timeout(GOODBYE_WITHIN);
        }
    }
}

fn host_name() -> String {
    let named = ["HOSTNAME", "COMPUTERNAME"];
    let name = named.into_iter().find_map(|name| std::env::var(name).ok());
    let name = name.or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok());
    let name = name.unwrap_or_default();
    let name = name.trim().split('.').next().unwrap_or_default();
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(48)
        .collect();
    match name.trim_matches('-') {
        "" => "ytmusic".to_owned(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::Client;
    use serde_json::Value;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::sync::mpsc::{self, UnboundedReceiver};

    const TEXT: u8 = 1;
    const PING: u8 = 9;
    const PONG: u8 = 10;
    const SOON: Duration = Duration::from_secs(5);

    struct Running {
        server: CompanionHandle,
        events: UnboundedReceiver<IntegrationEvent>,
        now: watch::Sender<PlayerSnapshot>,
        web: Client,
    }

    impl Running {
        fn new(web_pages: bool) -> Self {
            let config = CompanionConfig {
                address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                is_announced: false,
                local: None,
                is_kept: false,
                ..CompanionConfig::new(0, web_pages)
            };
            let (now, seen) = watch::channel(PlayerSnapshot::default());
            let (tell, events) = mpsc::unbounded_channel();
            Self {
                server: CompanionHandle::start(&config, seen, tell).unwrap(),
                events,
                now,
                web: Client::new(),
            }
        }

        fn at(&self, path: &str) -> String {
            format!("http://{}{path}", self.server.address)
        }

        async fn post(&self, path: &str, body: Value) -> (u16, Value) {
            let sent = self.web.post(self.at(path)).json(&body);
            let got = sent.send().await.unwrap();
            (got.status().as_u16(), got.json().await.unwrap_or_default())
        }

        async fn code(&self) -> String {
            let app = json!({ "appId": "deck", "appName": "Deck", "appVersion": "1.0.0" });
            let (status, got) = self.post("/api/v1/auth/requestcode", app).await;
            assert_eq!(status, 200, "{got}");
            got["code"].as_str().unwrap().to_owned()
        }

        async fn answered(&mut self, decision: PairingDecision) -> (u16, Value) {
            let code = self.code().await;
            let body = json!({ "appId": "deck", "code": code });
            let url = self.at("/api/v1/auth/request");
            let asking = tokio::spawn(self.web.post(url).json(&body).send());
            let Some(IntegrationEvent::CompanionAuthRequested {
                app_name,
                code: shown,
            }) = self.events.recv().await
            else {
                panic!("the listener is not asked");
            };
            assert_eq!((app_name.as_str(), &shown), ("Deck", &code));
            self.server.answer(&code, decision);
            let got = asking.await.unwrap().unwrap();
            let over = self.events.recv().await;
            assert!(
                matches!(over, Some(IntegrationEvent::CompanionAuthOver { code: over }) if over == code)
            );
            (got.status().as_u16(), got.json().await.unwrap())
        }

        async fn get(&self, path: &str, token: &str) -> (u16, Value) {
            let sent = self.web.get(self.at(path)).header("Authorization", token);
            let got = sent.send().await.unwrap();
            (got.status().as_u16(), got.json().await.unwrap_or_default())
        }

        /// A connection that says just this, and only reads when it is told to.
        async fn says(&self, words: &str) -> TcpStream {
            let mut stream = TcpStream::connect(self.server.address).await.unwrap();
            stream.write_all(words.as_bytes()).await.unwrap();
            stream
        }

        async fn socket(&self) -> TcpStream {
            let asks = "GET /socket.io/?EIO=4&transport=websocket HTTP/1.1\r\nHost: a\r\n\
                 Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                 Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
            let mut stream = self.says(asks).await;
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(stream.read_u8().await.unwrap());
            }
            assert!(head.starts_with(b"HTTP/1.1 101"));
            assert!(heard(&mut stream).await.1.starts_with(b"0{"));
            stream
        }

        fn token(&self) -> String {
            self.server.shared.allow(AuthorizedApp {
                app_id: "deck".to_owned(),
                app_name: "Deck".to_owned(),
                app_version: "1.0.0".to_owned(),
            })
        }

        /// A socket that hears what changes.
        async fn listener(&self, token: &str) -> TcpStream {
            let mut stream = self.socket().await;
            let join = format!(r#"40/api/v1/realtime,{{"token":"{token}"}}"#);
            let join = frame(TEXT, join.as_bytes());
            stream.write_all(&join).await.unwrap();
            let (_, joined) = heard(&mut stream).await;
            assert!(joined.starts_with(b"40/api/v1/realtime,"));
            stream
        }

        /// More than a connection takes in while nobody reads.
        fn has_a_long_queue(&self) {
            let mut playing = api::tests::playing();
            playing.queue[0].track.title = "a".repeat(1024);
            playing.queue = vec![playing.queue[0].clone(); 10_000];
            self.now.send_replace(playing);
        }

        async fn stalled(&self) -> [(&str, TcpStream); 4] {
            let token = self.token();
            let listener = self.listener(&token).await;
            self.has_a_long_queue();
            let head = "GET /api/v1/state HTTP/1.1\r\nHost: a\r\n";
            let answer = format!("{head}Authorization: {token}\r\n\r\n");
            let body = "POST /api/v1/auth/request HTTP/1.1\r\nHost: a\r\n\
                 Content-Type: application/json\r\nContent-Length: 9999\r\n\r\n{";
            [
                ("half a head", self.says(head).await),
                ("half a body", self.says(body).await),
                ("an answer nobody reads", self.says(&answer).await),
                ("a socket nobody reads", listener),
            ]
        }
    }

    fn frame(kind: u8, words: &[u8]) -> Vec<u8> {
        assert!(words.len() < 126);
        // A mask of zeros leaves the words as they are
        let head = [0x80 | kind, 0x80 | words.len() as u8, 0, 0, 0, 0];
        [&head, words].concat()
    }

    async fn heard(stream: &mut TcpStream) -> (u8, Vec<u8>) {
        let kind = stream.read_u8().await.unwrap() & 0x0f;
        let long = match stream.read_u8().await.unwrap() {
            126 => stream.read_u16().await.unwrap().into(),
            127 => stream.read_u64().await.unwrap(),
            long => long.into(),
        };
        let mut words = vec![0; long as usize];
        stream.read_exact(&mut words).await.unwrap();
        (kind, words)
    }

    async fn is_closed(stream: &mut TcpStream) -> bool {
        let mut rest = Vec::new();
        timeout(SOON, stream.read_to_end(&mut rest)).await.is_ok()
    }

    /// Whether the server gives up on it in time. Reading from it would end what has stalled.
    async fn is_let_go(stream: &mut TcpStream) -> bool {
        let started = Instant::now();
        while started.elapsed() < SOON {
            tokio::time::sleep(Duration::from_millis(20)).await;
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(46)).await;
            tokio::time::resume();
            if stream.write_all(b"a").await.is_err() {
                return true;
            }
        }
        false
    }

    #[tokio::test]
    async fn pings_wait_until_their_answers_are_read() {
        let running = Running::new(false);
        let mut stream = running.socket().await;
        stream.write_all(&frame(PING, b"one")).await.unwrap();
        stream.write_all(&frame(PING, b"two")).await.unwrap();
        stream.write_all(&frame(TEXT, b"40/other")).await.unwrap();
        assert_eq!(heard(&mut stream).await, (PONG, b"one".to_vec()));
        assert_eq!(heard(&mut stream).await, (PONG, b"two".to_vec()));
        assert!(heard(&mut stream).await.1.starts_with(b"44/other,"));

        let pings = frame(PING, &[0; 125]).repeat(8192);
        for _ in 0..64 {
            let sent = timeout(Duration::from_secs(2), stream.write_all(&pings)).await;
            if sent.is_err() {
                return;
            }
        }
        panic!("it keeps an answer to every ping");
    }

    #[tokio::test]
    async fn nobody_holds_a_connection_open() {
        let running = Running::new(false);
        let mut held = Vec::new();
        for (what, mut stream) in running.stalled().await {
            if !is_let_go(&mut stream).await {
                held.push(what);
            }
        }
        assert!(held.is_empty(), "{held:?}");
    }

    #[tokio::test]
    async fn a_long_queue_arrives_whole() {
        let running = Running::new(false);
        let mut stream = running.listener(&running.token()).await;
        running.has_a_long_queue();
        let (_, state) = heard(&mut stream).await;
        let state = state.strip_prefix(b"42/api/v1/realtime,").unwrap();
        let state: Value = serde_json::from_slice(state).unwrap();
        let items = state[1]["player"]["queue"]["items"].as_array();
        assert_eq!(items.unwrap().len(), 10_000);
    }

    #[tokio::test]
    async fn a_frame_that_is_too_long_is_not_waited_for() {
        let running = Running::new(false);
        let mut stream = running.socket().await;
        let head = [0x80 | TEXT, 0x80 | 127, 0, 0, 0, 0, 0, 0x10, 0, 0];
        stream.write_all(&head).await.unwrap();
        stream.write_all(&[0; 4]).await.unwrap();
        assert!(is_closed(&mut stream).await);
    }

    #[tokio::test]
    async fn nobody_is_left_when_it_has_ended() {
        let running = Running::new(false);
        let _stalled = running.stalled().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let shared = Arc::downgrade(&running.server.shared);
        running.server.end().await;
        let started = Instant::now();
        while shared.strong_count() > 0 {
            let left = shared.strong_count();
            assert!(started.elapsed() < Duration::from_secs(1), "{left} left");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn an_app_is_allowed_once_and_then_controls_the_player() {
        let mut running = Running::new(false);
        let app = json!({ "appId": "deck", "appName": "Deck", "appVersion": "1.0.0" });
        let (status, got) = running.post("/api/v1/auth/requestcode", app.clone()).await;
        assert_eq!(
            (status, got["code"].as_str()),
            (403, Some("AUTHORIZATION_DISABLED"))
        );
        running.server.accept_new(true);
        let (status, got) = running.answered(PairingDecision::Deny).await;
        assert_eq!(
            (status, got["code"].as_str()),
            (403, Some("AUTHORIZATION_DENIED"))
        );
        let (status, got) = running.answered(PairingDecision::Allow).await;
        assert_eq!(status, 200);
        let token = got["token"].as_str().unwrap().to_owned();
        assert_eq!(running.server.apps().len(), 1);
        assert!(matches!(
            running.events.recv().await,
            Some(IntegrationEvent::CompanionsChanged(apps)) if apps.len() == 1
        ));
        // It takes one at a time
        let (status, _) = running.post("/api/v1/auth/requestcode", app).await;
        assert_eq!(status, 403);

        running.now.send_modify(|now| now.volume = 0.4);
        for token in [token.clone(), format!("Bearer {token}")] {
            let (status, state) = running.get("/api/v1/state", &token).await;
            assert_eq!(
                (status, state["player"]["volume"].as_u64()),
                (200, Some(40))
            );
        }
        let playlists = vec![("PL1".to_owned(), "Mine".to_owned())];
        running.server.set_playlists(playlists);
        let (_, got) = running.get("/api/v1/playlists", &token).await;
        assert_eq!(got, json!([{ "id": "PL1", "title": "Mine" }]));

        let command = |body: Value| {
            let sent = running.web.post(running.at("/api/v1/command"));
            sent.header("Authorization", &token).json(&body).send()
        };
        let next = command(json!({ "command": "next" })).await.unwrap();
        assert_eq!(next.status().as_u16(), 204);
        let wrong = command(json!({ "command": "setVolume", "data": 200 })).await;
        let wrong: Value = wrong.unwrap().json().await.unwrap();
        assert_eq!(wrong["code"], "INVALID_VOLUME");
        assert_eq!(wrong["statusCode"], 400);
        assert!(matches!(
            running.events.recv().await,
            Some(IntegrationEvent::Next)
        ));

        running.server.forget("deck");
        let (status, got) = running.get("/api/v1/state", &token).await;
        assert_eq!((status, got), (401, json!({ "error": "UNAUTHORIZED" })));
    }

    #[tokio::test]
    async fn it_starts_again_at_the_same_port() {
        let running = Running::new(false);
        let config = CompanionConfig {
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            is_announced: false,
            local: None,
            is_kept: false,
            ..CompanionConfig::new(running.server.address.port(), true)
        };
        let (_now, seen) = watch::channel(PlayerSnapshot::default());
        running.server.end().await;
        let again = CompanionHandle::start(&config, seen, mpsc::unbounded_channel().0);
        again.map(drop).unwrap();
    }

    #[tokio::test]
    async fn a_code_works_once_and_for_the_app_that_has_it() {
        let running = Running::new(false);
        running.server.accept_new(true);
        let code = running.code().await;
        let ask = |id: &str, code: &str| {
            let body = json!({ "appId": id, "code": code });
            running.post("/api/v1/auth/request", body)
        };
        let (status, got) = ask("other", &code).await;
        assert_eq!(
            (status, got["code"].as_str()),
            (400, Some("AUTHORIZATION_INVALID"))
        );
        lock(&running.server.shared.codes).get_mut(&code).unwrap().1 = Instant::now();
        let (status, _) = ask("deck", &code).await;
        assert_eq!(status, 400);
        for wrong in [
            json!({ "appId": "Deck!", "appName": "Deck", "appVersion": "1.0.0" }),
            json!({ "appId": "deck", "appName": "D", "appVersion": "1.0.0" }),
            json!({ "appId": "deck", "appName": "Deck", "appVersion": "one" }),
            json!({ "appId": "deck" }),
        ] {
            let (status, _) = running.post("/api/v1/auth/requestcode", wrong).await;
            assert!((400..500).contains(&status));
        }
    }

    #[tokio::test]
    async fn web_pages_ask_only_if_they_may() {
        for may in [false, true] {
            let running = Running::new(may);
            let sent = running.web.get(running.at("/metadata"));
            let got = sent.header("Origin", "https://a.example").send().await;
            let got = got.unwrap();
            let allows = got.headers().contains_key("access-control-allow-origin");
            assert_eq!(allows, may);
            assert_eq!(
                got.json::<Value>().await.unwrap(),
                json!({ "apiVersions": ["v1"] })
            );
        }
    }

    #[tokio::test]
    async fn the_port_is_free_again_afterwards() {
        let running = Running::new(false);
        let address = running.server.address;
        drop(running);
        for _ in 0..50 {
            if std::net::TcpListener::bind(address).is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("something still listens on {address}");
    }
}
