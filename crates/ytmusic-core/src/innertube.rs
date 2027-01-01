use crate::error::{CoreError, CoreResult};
use crate::types::{Identity, LikeStatus};
use chrono::Utc;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex as StdMutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

const MUSIC_ORIGIN: &str = "https://music.youtube.com";
const MUSIC_REFERER: &str = "https://music.youtube.com/";
const MUSIC_BASE_URL: &str = "https://music.youtube.com/youtubei/v1";

const YOUTUBE_ORIGIN: &str = "https://www.youtube.com";
const YOUTUBE_REFERER: &str = "https://www.youtube.com/";
const YOUTUBE_BASE_URL: &str = "https://www.youtube.com/youtubei/v1";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Innertube client identity used when talking to YouTube / YouTube Music endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientKind {
    /// YouTube Music web client (`WEB_REMIX`, client ID `67`).
    WebRemix,
    /// YouTube Music Android app client (`ANDROID_MUSIC`, client ID `21`), used for timed lyrics.
    AndroidMusic,
    /// YouTube Android VR client (`ANDROID_VR`, client ID `28`), fallback stream client.
    AndroidVr,
    /// YouTube visionOS client (`VISIONOS`, client ID `101`), fast direct stream & live HLS resolver.
    VisionOs,
}

impl ClientKind {
    /// Innertube `client.clientName` string.
    pub const fn client_name(self) -> &'static str {
        match self {
            Self::WebRemix => "WEB_REMIX",
            Self::AndroidMusic => "ANDROID_MUSIC",
            Self::AndroidVr => "ANDROID_VR",
            Self::VisionOs => "VISIONOS",
        }
    }

    /// Innertube `client.clientVersion` string.
    ///
    /// `WEB_REMIX` uses YouTube Music's daily version scheme (`1.YYYYMMDD.01.00`).
    pub fn client_version(self) -> String {
        match self {
            Self::WebRemix => format!("1.{}.01.00", Utc::now().format("%Y%m%d")),
            Self::AndroidMusic => "7.27.52".to_string(),
            Self::AndroidVr => "1.60.19".to_string(),
            Self::VisionOs => "0.1".to_string(),
        }
    }

    /// HTTP `User-Agent` header associated with this Innertube client.
    pub const fn user_agent(self) -> &'static str {
        match self {
            Self::WebRemix => {
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
            }
            Self::AndroidMusic => {
                "com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 14) gzip"
            }
            Self::AndroidVr => {
                "com.google.android.apps.youtube.vr.oculus/1.60.19 \
                 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip"
            }
            Self::VisionOs => {
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
                 (KHTML, like Gecko) Version/18.0 Safari/605.1.15"
            }
        }
    }

    /// Numeric `X-YouTube-Client-Name` HTTP header value.
    pub const fn x_youtube_client_name(self) -> &'static str {
        match self {
            Self::WebRemix => "67",
            Self::AndroidMusic => "21",
            Self::AndroidVr => "28",
            Self::VisionOs => "101",
        }
    }

    /// Base Innertube v1 URL for this client.
    pub const fn base_url(self) -> &'static str {
        match self {
            Self::WebRemix | Self::AndroidMusic => MUSIC_BASE_URL,
            Self::AndroidVr | Self::VisionOs => YOUTUBE_BASE_URL,
        }
    }

    /// HTTP `Origin` / `X-Origin` header value matching [`Self::base_url`].
    pub const fn origin(self) -> &'static str {
        match self {
            Self::WebRemix | Self::AndroidMusic => MUSIC_ORIGIN,
            Self::AndroidVr | Self::VisionOs => YOUTUBE_ORIGIN,
        }
    }

    /// HTTP `Referer` header value matching [`Self::base_url`].
    pub const fn referer(self) -> &'static str {
        match self {
            Self::WebRemix | Self::AndroidMusic => MUSIC_REFERER,
            Self::AndroidVr | Self::VisionOs => YOUTUBE_REFERER,
        }
    }

    /// Builds the Innertube `context` JSON object for this client.
    pub fn context(self) -> Value {
        let client_version = self.client_version();
        match self {
            // YouTube Music knows itself which country this is
            Self::WebRemix => json!({
                "client": {
                    "clientName": self.client_name(),
                    "clientVersion": client_version,
                    "hl": language(),
                    "osName": "Windows",
                    "platform": "DESKTOP",
                    "userAgent": self.user_agent(),
                }
            }),
            Self::AndroidMusic => json!({
                "client": {
                    "clientName": self.client_name(),
                    "clientVersion": client_version,
                    "androidSdkVersion": 34,
                    "osName": "Android",
                    "osVersion": "14",
                    "hl": "en",
                    "gl": "US",
                    "userAgent": self.user_agent(),
                }
            }),
            Self::AndroidVr => json!({
                "client": {
                    "clientName": self.client_name(),
                    "clientVersion": client_version,
                    "deviceMake": "Oculus",
                    "deviceModel": "Quest 3",
                    "androidSdkVersion": 32,
                    "osName": "Android",
                    "osVersion": "12L",
                    "hl": "en",
                    "gl": "US",
                    "userAgent": self.user_agent(),
                }
            }),
            Self::VisionOs => json!({
                "client": {
                    "clientName": self.client_name(),
                    "clientVersion": client_version,
                    "osName": "visionOS",
                    "osVersion": "2.0",
                    "hl": "en",
                    "gl": "US",
                }
            }),
        }
    }
}

/// The language that pages come in. The parser goes by a few English words, so it is always a kind of
/// English.
fn language() -> &'static str {
    static LANGUAGE: LazyLock<String> = LazyLock::new(|| {
        let set = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty());
        english_of(&set.unwrap_or_default())
    });
    &LANGUAGE
}

/// `en-GB` for `en_GB.UTF-8`.
fn english_of(locale: &str) -> String {
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    match name.split_once('_') {
        Some(("en", country))
            if country.len() == 2 && country.chars().all(|c| c.is_ascii_uppercase()) =>
        {
            format!("en-{country}")
        }
        _ => "en".to_owned(),
    }
}

/// Computes the Google `SAPISIDHASH` authorization header value.
///
/// Format: `"SAPISIDHASH {timestamp_secs}_{sha1_hex}"` where `sha1_hex` is the lowercase
/// hexadecimal SHA-1 digest of `"{timestamp_secs} {sapisid} {origin}"`.
pub fn compute_sapisidhash(sapisid: &str, origin: &str, timestamp_secs: u64) -> String {
    let payload = format!("{timestamp_secs} {sapisid} {origin}");
    let digest = Sha1::digest(payload.as_bytes());
    let sha1_hex = hex::encode(digest);
    format!("SAPISIDHASH {timestamp_secs}_{sha1_hex}")
}

/// Extracts `SAPISID`, `__Secure-3PAPISID`, or `__Secure-1PAPISID` from a `Cookie` header string.
///
/// When multiple candidates are present, `SAPISID` takes precedence over `__Secure-3PAPISID`,
/// which takes precedence over `__Secure-1PAPISID`.
pub fn extract_sapisid(cookie_header: &str) -> Option<String> {
    let trimmed = cookie_header.trim();
    let stripped = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("cookie:") {
        trimmed[7..].trim()
    } else {
        trimmed
    };

    let mut sapisid = None;
    let mut secure_3p = None;
    let mut secure_1p = None;

    for pair in stripped.split(';') {
        let Some((raw_name, raw_val)) = pair.split_once('=') else {
            continue;
        };
        let name = raw_name.trim();
        let val = raw_val.trim();
        if val.is_empty() {
            continue;
        }
        match name {
            "SAPISID" if sapisid.is_none() => sapisid = Some(val.to_string()),
            "__Secure-3PAPISID" if secure_3p.is_none() => secure_3p = Some(val.to_string()),
            "__Secure-1PAPISID" if secure_1p.is_none() => secure_1p = Some(val.to_string()),
            _ => {}
        }
    }

    sapisid.or(secure_3p).or(secure_1p)
}

#[derive(Debug, Clone)]
enum InflightError {
    Offline,
    AuthRequired(String),
    Api { status: u16, message: String },
    Parse(String),
    Other(String),
}

impl From<&CoreError> for InflightError {
    fn from(err: &CoreError) -> Self {
        match err {
            CoreError::Offline => Self::Offline,
            CoreError::AuthRequired(msg) => Self::AuthRequired(msg.clone()),
            CoreError::Api { status, message } => Self::Api {
                status: *status,
                message: message.clone(),
            },
            CoreError::Parse(msg) => Self::Parse(msg.clone()),
            other => Self::Other(other.to_string()),
        }
    }
}

impl InflightError {
    fn into_core_error(self) -> CoreError {
        match self {
            Self::Offline => CoreError::Offline,
            Self::AuthRequired(msg) => CoreError::AuthRequired(msg),
            Self::Api { status, message } => CoreError::Api { status, message },
            Self::Parse(msg) => CoreError::Parse(msg),
            Self::Other(msg) => CoreError::Other(msg),
        }
    }
}

type InflightPayload = Option<Result<Value, InflightError>>;
type InflightMap = HashMap<String, Arc<watch::Sender<InflightPayload>>>;

struct InflightGuard {
    key: String,
    map: Arc<StdMutex<InflightMap>>,
    tx: Arc<watch::Sender<InflightPayload>>,
    completed: bool,
}

impl InflightGuard {
    fn finish(mut self, result: &CoreResult<Value>) {
        self.completed = true;
        {
            let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
            if map
                .get(&self.key)
                .is_some_and(|existing| Arc::ptr_eq(existing, &self.tx))
            {
                map.remove(&self.key);
            }
        }
        if self.tx.receiver_count() > 0 {
            let payload = match result {
                Ok(val) => Ok(val.clone()),
                Err(err) => Err(InflightError::from(err)),
            };
            let _ = self.tx.send(Some(payload));
        }
    }
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if !self.completed {
            let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
            if map
                .get(&self.key)
                .is_some_and(|existing| Arc::ptr_eq(existing, &self.tx))
            {
                map.remove(&self.key);
            }
        }
    }
}

enum InflightSlot {
    Leader(InflightGuard),
    Follower(watch::Receiver<InflightPayload>),
}

/// Thread-safe, cloneable YouTube Music Innertube HTTP client with strict offline enforcement
/// and in-flight read request coalescing.
#[derive(Clone)]
pub struct InnertubeClient {
    http: reqwest::Client,
    cookie_header: Arc<RwLock<Option<String>>>,
    identity: Arc<RwLock<Identity>>,
    /// Goes up whenever someone else is signed in from then on.
    session: Arc<AtomicU64>,
    visitor_data: Arc<RwLock<Option<String>>>,
    offline: Arc<AtomicBool>,
    inflight: Arc<StdMutex<InflightMap>>,
    #[cfg(test)]
    base_url_override: Option<String>,
}

impl fmt::Debug for InnertubeClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InnertubeClient")
            .field("signed_in", &self.is_signed_in())
            .field("offline", &self.is_offline())
            .finish()
    }
}

impl InnertubeClient {
    /// Creates a new [`InnertubeClient`] with gzip/brotli/deflate support and sensible timeouts.
    pub fn new(cookie_header: Option<String>, offline: bool) -> CoreResult<Self> {
        let http = reqwest::Client::builder()
            .gzip(true)
            .brotli(true)
            .deflate(true)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()?;

        Ok(Self {
            http,
            cookie_header: Arc::new(RwLock::new(normalize_cookie(cookie_header))),
            identity: Arc::default(),
            session: Arc::default(),
            visitor_data: Arc::new(RwLock::new(None)),
            offline: Arc::new(AtomicBool::new(offline)),
            inflight: Arc::new(StdMutex::new(HashMap::new())),
            #[cfg(test)]
            base_url_override: None,
        })
    }

    #[cfg(test)]
    fn with_base_url_override(
        cookie_header: Option<String>,
        offline: bool,
        base_url: String,
    ) -> CoreResult<Self> {
        let mut client = Self::new(cookie_header, offline)?;
        client.base_url_override = Some(base_url);
        Ok(client)
    }

    /// Enables or disables offline mode. When enabled, all network calls fail immediately
    /// with [`CoreError::Offline`].
    pub fn set_offline(&self, offline: bool) {
        self.offline.store(offline, Ordering::SeqCst);
    }

    /// Returns `true` when offline mode is active.
    pub fn is_offline(&self) -> bool {
        self.offline.load(Ordering::SeqCst)
    }

    /// Replaces the stored `Cookie` header string (or clears it when `None` or blank).
    pub fn set_cookie_header(&self, cookie: Option<String>) {
        let mut guard = self
            .cookie_header
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let cookie = normalize_cookie(cookie);
        let who = |cookie: &Option<String>| cookie.as_deref().and_then(extract_sapisid);
        let is_other = who(&guard) != who(&cookie);
        *guard = cookie;
        if is_other {
            self.session.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The same number for as long as the same account is signed in. Renewed cookies change nothing.
    pub fn session(&self) -> u64 {
        self.session.load(Ordering::SeqCst)
    }

    /// What belongs to one account must not turn up in another.
    fn is_still(&self, session: u64) -> CoreResult<()> {
        if self.session() == session {
            Ok(())
        } else {
            Err(CoreError::Other("The account was switched".into()))
        }
    }

    /// Which account of the session everything is asked for from now on.
    pub fn set_identity(&self, identity: Identity) {
        let mut now = self.identity.write().unwrap_or_else(|e| e.into_inner());
        if *now != identity {
            *now = identity;
            self.session.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn identity(&self) -> Identity {
        let identity = self.identity.read().unwrap_or_else(|e| e.into_inner());
        identity.clone()
    }

    /// Says which account of the session is meant.
    pub(crate) fn identified(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let Identity { account, page } = self.identity();
        let request = request.header("X-Goog-AuthUser", account.to_string());
        match page {
            Some(page) => request.header("X-Goog-PageId", page),
            None => request,
        }
    }

    /// Returns a clone of the current `Cookie` header string, if set.
    pub fn cookie_header(&self) -> Option<String> {
        self.cookie_header
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns `true` if a `Cookie` header containing a `SAPISID` / `__Secure-*PAPISID`
    /// credential is currently configured.
    pub fn is_signed_in(&self) -> bool {
        self.cookie_header()
            .as_deref()
            .and_then(extract_sapisid)
            .is_some()
    }

    /// Returns a reference to the underlying shared [`reqwest::Client`].
    pub fn http_client(&self) -> &reqwest::Client {
        &self.http
    }

    /// Returns a cached Innertube `visitorData` token, or fetches a fresh one once (~70 ms)
    /// from `/youtubei/v1/visitor_id` so anonymous `VISIONOS` `/player` calls work instantly.
    pub async fn ensure_visitor_data(&self) -> Option<String> {
        if let Some(existing) = self.cached_visitor_data() {
            return Some(existing);
        }
        if self.is_offline() {
            return None;
        }

        let url = self.endpoint_url(ClientKind::VisionOs, "visitor_id");
        let body = json!({
            "context": {
                "client": {
                    "clientName": "IOS",
                    "clientVersion": "20.10.4",
                    "hl": "en",
                    "gl": "US",
                }
            }
        });

        let resp = self
            .http
            .post(&url)
            .header("Accept", "application/json")
            .header(
                "User-Agent",
                "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
            )
            .json(&body)
            .send()
            .await
            .ok()?;

        if !resp.status().is_success() {
            return None;
        }
        let val: Value = resp.json().await.ok()?;
        let vd = val
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?
            .to_string();
        self.remember_visitor_data(&vd);
        Some(vd)
    }

    /// Has [`Self::ensure_visitor_data`] get a new one, for when YouTube has had enough of this one.
    pub(crate) fn forget_visitor_data(&self) {
        *self.visitor_data.write().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn cached_visitor_data(&self) -> Option<String> {
        self.visitor_data
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn remember_visitor_data(&self, vd: &str) {
        if vd.is_empty() {
            return;
        }
        let mut guard = self.visitor_data.write().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(vd.to_string());
        }
    }

    pub(crate) fn ensure_online(&self) -> CoreResult<()> {
        if self.is_offline() {
            return Err(CoreError::Offline);
        }
        Ok(())
    }

    pub(crate) fn require_signed_in(&self, action: &str) -> CoreResult<()> {
        if !self.is_signed_in() {
            return Err(CoreError::AuthRequired(format!(
                "sign in to YouTube Music to {action}"
            )));
        }
        Ok(())
    }

    fn endpoint_url(&self, client: ClientKind, endpoint: &str) -> String {
        #[cfg(test)]
        let base = self
            .base_url_override
            .as_deref()
            .unwrap_or_else(|| client.base_url());
        #[cfg(not(test))]
        let base = client.base_url();

        let base = base.trim_end_matches('/');
        let sep = if endpoint.contains('?') { '&' } else { '?' };
        format!("{base}/{endpoint}{sep}prettyPrint=false")
    }

    /// Sends a raw Innertube `POST` request to `endpoint` (e.g. `"browse"`, `"next"`,
    /// `"search"`, `"player"`).
    ///
    /// Automatically injects `context` if absent, attaches `SAPISIDHASH` authentication headers
    /// when `!anonymous` and signed in, enforces offline mode, and coalesces concurrent identical
    /// read requests (`browse`, `next`, `search`, `player`).
    pub async fn post_raw(
        &self,
        client: ClientKind,
        endpoint: &str,
        body: Value,
        anonymous: bool,
    ) -> CoreResult<Value> {
        self.ensure_online()?;
        let session = self.session();
        let normalized_endpoint = endpoint.trim_start_matches('/');

        if !is_coalesceable_endpoint(normalized_endpoint) {
            return self
                .execute_post(client, normalized_endpoint, body, anonymous, session)
                .await;
        }

        let cookie_snapshot = if anonymous {
            None
        } else {
            self.cookie_header()
        };
        let dedup_key = build_dedup_key(
            client,
            normalized_endpoint,
            anonymous,
            cookie_snapshot.as_deref(),
            session,
            &body,
        );

        loop {
            self.ensure_online()?;

            let slot = {
                let mut map = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(existing) = map.get(&dedup_key) {
                    InflightSlot::Follower(existing.subscribe())
                } else {
                    let (tx, _initial_rx) = watch::channel(None);
                    let tx = Arc::new(tx);
                    map.insert(dedup_key.clone(), Arc::clone(&tx));
                    InflightSlot::Leader(InflightGuard {
                        key: dedup_key.clone(),
                        map: Arc::clone(&self.inflight),
                        tx,
                        completed: false,
                    })
                }
            };

            match slot {
                InflightSlot::Leader(guard) => {
                    let result = self
                        .execute_post(client, normalized_endpoint, body, anonymous, session)
                        .await;
                    guard.finish(&result);
                    return result;
                }
                InflightSlot::Follower(mut rx) => {
                    tracing::trace!(
                        client = client.client_name(),
                        endpoint = normalized_endpoint,
                        "coalescing concurrent innertube request"
                    );
                    match rx.wait_for(|payload| payload.is_some()).await {
                        Ok(observed) => {
                            if let Some(outcome) = observed.as_ref() {
                                return match outcome {
                                    Ok(val) => Ok(val.clone()),
                                    Err(err) => Err(err.clone().into_core_error()),
                                };
                            }
                        }
                        Err(_) => {
                            // Leader future was dropped/cancelled before completing; retry cleanly.
                            continue;
                        }
                    }
                }
            }
        }
    }

    async fn execute_post(
        &self,
        client: ClientKind,
        endpoint: &str,
        body: Value,
        anonymous: bool,
        session: u64,
    ) -> CoreResult<Value> {
        self.ensure_online()?;

        let url = self.endpoint_url(client, endpoint);
        let mut payload = attach_context(body, client);
        let client_version = client.client_version();
        // Without it, YouTube answers every request for more of a playlist with its beginning. An
        // account's cookies say who it is.
        let signed_out = anonymous || self.cookie_header().is_none();
        let visitor =
            if client == ClientKind::VisionOs || (client == ClientKind::WebRemix && signed_out) {
                self.cached_visitor_data()
            } else {
                None
            };
        if let Some(ref vd) = visitor
            && let Some(c) = payload
                .pointer_mut("/context/client")
                .and_then(Value::as_object_mut)
        {
            c.insert("visitorData".into(), Value::String(vd.clone()));
        }

        let mut req = self
            .http
            .post(&url)
            .header("Accept", "application/json")
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("User-Agent", client.user_agent())
            .header("X-YouTube-Client-Name", client.x_youtube_client_name())
            .header("X-YouTube-Client-Version", &client_version);
        if let Some(ref vd) = visitor {
            req = req.header("X-Goog-Visitor-Id", vd.as_str());
        }

        if !anonymous {
            if let Some(cookie) = self.cookie_header() {
                if let Some(sapisid) = extract_sapisid(&cookie) {
                    let origin = client.origin();
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let auth = compute_sapisidhash(&sapisid, origin, ts);
                    req = self
                        .identified(req)
                        .header("Authorization", auth)
                        .header("Cookie", cookie)
                        .header("Origin", origin)
                        .header("Referer", client.referer())
                        .header("X-Origin", origin);
                }
            } else if client == ClientKind::WebRemix {
                req = req
                    .header("Origin", client.origin())
                    .header("Referer", client.referer())
                    .header("X-Origin", client.origin());
            }
        }

        tracing::debug!(
            client = client.client_name(),
            endpoint,
            anonymous,
            "sending innertube request"
        );

        let response = req.json(&payload).send().await?;
        let status = response.status();
        let bytes = response.bytes().await?;

        if !status.is_success() {
            let text = String::from_utf8_lossy(&bytes);
            let message = extract_api_error_message(&text, status.as_u16());
            return Err(CoreError::Api {
                status: status.as_u16(),
                message,
            });
        }

        if !anonymous && only_reads(endpoint) {
            self.is_still(session)?;
        }

        let value: Value = serde_json::from_slice(&bytes)?;
        if let Some(vd) = value
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.remember_visitor_data(vd);
        }
        if let Some(err_obj) = value.get("error").and_then(Value::as_object) {
            let code = err_obj.get("code").and_then(Value::as_u64).unwrap_or(500) as u16;
            let message = err_obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Innertube returned an error")
                .to_string();
            return Err(CoreError::Api {
                status: code,
                message,
            });
        }

        Ok(value)
    }

    /// Fetches a YouTube Music browse page (or its continuation) using `WEB_REMIX`.
    pub async fn browse(
        &self,
        browse_id: &str,
        params: Option<&str>,
        continuation: Option<&str>,
    ) -> CoreResult<Value> {
        let body = build_browse_body(browse_id, params, continuation);
        let answer = self
            .post_raw(ClientKind::WebRemix, "browse", body, false)
            .await?;
        if continuation.is_none() && !has_page(&answer) {
            tracing::warn!(
                browse_id,
                logged_in = says_logged_in(&answer),
                "YouTube has no page for this"
            );
            return Err(CoreError::NoPage);
        }
        Ok(answer)
    }

    /// Fetches a browse page anonymously (no cookies or auth headers) using `WEB_REMIX`.
    pub async fn browse_anonymous(
        &self,
        browse_id: &str,
        params: Option<&str>,
    ) -> CoreResult<Value> {
        let body = build_browse_body(browse_id, params, None);
        self.post_raw(ClientKind::WebRemix, "browse", body, true)
            .await
    }

    /// Fetches a browse page anonymously using `ANDROID_MUSIC` (used to retrieve timed lyrics).
    pub async fn browse_android_music(&self, browse_id: &str) -> CoreResult<Value> {
        self.post_raw(
            ClientKind::AndroidMusic,
            "browse",
            json!({ "browseId": browse_id }),
            true,
        )
        .await
    }

    /// Searches YouTube Music (or fetches a search continuation) using `WEB_REMIX`.
    pub async fn search(
        &self,
        query: &str,
        params: Option<&str>,
        continuation: Option<&str>,
    ) -> CoreResult<Value> {
        let body = if let Some(token) = continuation.filter(|s| !s.is_empty()) {
            json!({ "continuation": token })
        } else {
            let mut map = Map::new();
            map.insert("query".into(), Value::String(query.to_string()));
            if let Some(p) = params.filter(|s| !s.is_empty()) {
                map.insert("params".into(), Value::String(p.to_string()));
            }
            Value::Object(map)
        };

        self.post_raw(ClientKind::WebRemix, "search", body, false)
            .await
    }

    /// Fetches autocomplete search suggestions from `music/get_search_suggestions`.
    pub async fn search_suggestions(&self, input: &str) -> CoreResult<Value> {
        self.post_raw(
            ClientKind::WebRemix,
            "music/get_search_suggestions",
            json!({ "input": input }),
            false,
        )
        .await
    }

    /// Fetches the watch-next queue, lyrics/related tab references, or queue continuation.
    pub async fn next(
        &self,
        video_id: Option<&str>,
        playlist_id: Option<&str>,
        params: Option<&str>,
        continuation: Option<&str>,
    ) -> CoreResult<Value> {
        let mut map = Map::new();
        map.insert("enablePersistentPlaylistPanel".into(), Value::Bool(true));
        map.insert("isAudioOnly".into(), Value::Bool(true));
        map.insert(
            "tunerSettingValue".into(),
            Value::String("AUTOMIX_SETTING_NORMAL".to_string()),
        );

        if let Some(token) = continuation.filter(|s| !s.is_empty()) {
            map.insert("continuation".into(), Value::String(token.to_string()));
        } else {
            if let Some(vid) = video_id.filter(|s| !s.is_empty()) {
                map.insert("videoId".into(), Value::String(vid.to_string()));
            }
            if let Some(pid) = playlist_id.filter(|s| !s.is_empty()) {
                map.insert(
                    "playlistId".into(),
                    Value::String(normalize_playlist_id(pid).to_string()),
                );
            }
            if let Some(p) = params.filter(|s| !s.is_empty()) {
                map.insert("params".into(), Value::String(p.to_string()));
            }
        }

        self.post_raw(ClientKind::WebRemix, "next", Value::Object(map), false)
            .await
    }

    /// Fetches playback metadata and streaming formats from `player`.
    pub async fn player(
        &self,
        client: ClientKind,
        video_id: &str,
        playlist_id: Option<&str>,
        anonymous: bool,
    ) -> CoreResult<Value> {
        let mut map = Map::new();
        map.insert("videoId".into(), Value::String(video_id.to_string()));
        map.insert("contentCheckOk".into(), Value::Bool(true));
        map.insert("racyCheckOk".into(), Value::Bool(true));
        if let Some(pid) = playlist_id.filter(|s| !s.is_empty()) {
            map.insert("playlistId".into(), Value::String(pid.to_string()));
        }

        self.post_raw(client, "player", Value::Object(map), anonymous)
            .await
    }

    /// Sets the like/dislike/indifferent rating on a track (`like/like`, `like/dislike`,
    /// or `like/removelike`). Requires sign-in.
    pub async fn like(&self, video_id: &str, status: LikeStatus) -> CoreResult<()> {
        self.ensure_online()?;
        self.require_signed_in("rate tracks")?;

        let endpoint = match status {
            LikeStatus::Like => "like/like",
            LikeStatus::Dislike => "like/dislike",
            LikeStatus::Indifferent | LikeStatus::Unknown => "like/removelike",
        };

        self.post_raw(
            ClientKind::WebRemix,
            endpoint,
            json!({ "target": { "videoId": video_id } }),
            false,
        )
        .await?;
        Ok(())
    }

    /// Puts an album or a playlist into the library, or takes it out. Requires sign-in.
    pub async fn save_collection(&self, playlist_id: &str, save: bool) -> CoreResult<()> {
        self.ensure_online()?;
        self.require_signed_in("update your library")?;
        self.post_raw(
            ClientKind::WebRemix,
            if save { "like/like" } else { "like/removelike" },
            json!({ "target": { "playlistId": normalize_playlist_id(playlist_id) } }),
            false,
        )
        .await?;
        Ok(())
    }

    /// Subscribes to or unsubscribes from an artist/channel. Requires sign-in.
    pub async fn subscribe(&self, channel_id: &str, subscribe: bool) -> CoreResult<()> {
        self.ensure_online()?;
        self.require_signed_in("manage subscriptions")?;

        let endpoint = if subscribe {
            "subscription/subscribe"
        } else {
            "subscription/unsubscribe"
        };

        self.post_raw(
            ClientKind::WebRemix,
            endpoint,
            json!({ "channelIds": [channel_id] }),
            false,
        )
        .await?;
        Ok(())
    }

    /// Sends a library add/remove feedback token to the `feedback` endpoint. Requires sign-in.
    pub async fn library_feedback(&self, token: &str) -> CoreResult<()> {
        self.ensure_online()?;
        self.require_signed_in("update your library")?;

        self.post_raw(
            ClientKind::WebRemix,
            "feedback",
            json!({ "feedbackTokens": [token] }),
            false,
        )
        .await?;
        Ok(())
    }

    /// Appends one or more tracks to a user playlist via `browse/edit_playlist`. Requires sign-in.
    /// Returns whether they were added. Songs that are there already are left out, unless they may be in it
    /// `twice`.
    pub async fn add_to_playlist(
        &self,
        playlist_id: &str,
        video_ids: &[String],
        twice: bool,
    ) -> CoreResult<bool> {
        self.ensure_online()?;
        self.require_signed_in("edit playlists")?;
        if video_ids.is_empty() {
            return Ok(true);
        }

        let actions: Vec<Value> = video_ids
            .iter()
            .map(|vid| {
                let mut action = json!({
                    "action": "ACTION_ADD_VIDEO",
                    "addedVideoId": vid,
                });
                // This skips the check, and not the song
                if twice {
                    action["dedupeOption"] = json!("DEDUPE_OPTION_SKIP");
                }
                action
            })
            .collect();

        let resp = self
            .post_raw(
                ClientKind::WebRemix,
                "browse/edit_playlist",
                json!({
                    "playlistId": normalize_playlist_id(playlist_id),
                    "actions": actions,
                }),
                false,
            )
            .await?;
        match resp.get("status").and_then(Value::as_str) {
            // It offers to add it anyway, with the option from above
            Some("STATUS_FAILED") if resp.to_string().contains("DEDUPE_OPTION_SKIP") => Ok(false),
            Some(status) if status != "STATUS_SUCCEEDED" => {
                Err(CoreError::Other("YouTube did not accept it".to_owned()))
            }
            _ => Ok(true),
        }
    }

    /// Removes `(video_id, set_video_id)` entries from a playlist via `browse/edit_playlist`.
    /// Requires sign-in.
    pub async fn remove_from_playlist(
        &self,
        playlist_id: &str,
        entries: &[(String, String)],
    ) -> CoreResult<()> {
        self.ensure_online()?;
        self.require_signed_in("edit playlists")?;
        if entries.is_empty() {
            return Ok(());
        }

        let actions: Vec<Value> = entries
            .iter()
            .map(|(video_id, set_video_id)| {
                json!({
                    "action": "ACTION_REMOVE_VIDEO",
                    "removedVideoId": video_id,
                    "setVideoId": set_video_id,
                })
            })
            .collect();

        let resp = self
            .post_raw(
                ClientKind::WebRemix,
                "browse/edit_playlist",
                json!({
                    "playlistId": normalize_playlist_id(playlist_id),
                    "actions": actions,
                }),
                false,
            )
            .await?;
        check_edit_playlist_status(&resp)
    }

    /// Creates a new playlist via `playlist/create` and returns its `playlistId`. Requires sign-in.
    pub async fn create_playlist(
        &self,
        title: &str,
        description: &str,
        privacy: &str,
        video_ids: &[String],
    ) -> CoreResult<String> {
        self.ensure_online()?;
        self.require_signed_in("create playlists")?;

        let privacy_status = normalize_privacy_status(privacy);
        let mut body = Map::new();
        body.insert("title".into(), Value::String(title.to_string()));
        body.insert("description".into(), Value::String(description.to_string()));
        body.insert(
            "privacyStatus".into(),
            Value::String(privacy_status.to_string()),
        );
        if !video_ids.is_empty() {
            body.insert("videoIds".into(), json!(video_ids));
        }

        let resp = self
            .post_raw(
                ClientKind::WebRemix,
                "playlist/create",
                Value::Object(body),
                false,
            )
            .await?;

        resp.get("playlistId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| {
                CoreError::Parse("missing playlistId in playlist/create response".to_string())
            })
    }

    /// Renames a playlist and optionally updates its description via `browse/edit_playlist`.
    /// Requires sign-in.
    pub async fn rename_playlist(
        &self,
        playlist_id: &str,
        title: &str,
        description: Option<&str>,
    ) -> CoreResult<()> {
        self.ensure_online()?;
        self.require_signed_in("edit playlists")?;

        let mut actions = vec![json!({
            "action": "ACTION_SET_PLAYLIST_NAME",
            "playlistName": title,
        })];
        if let Some(desc) = description {
            actions.push(json!({
                "action": "ACTION_SET_PLAYLIST_DESCRIPTION",
                "playlistDescription": desc,
            }));
        }

        let resp = self
            .post_raw(
                ClientKind::WebRemix,
                "browse/edit_playlist",
                json!({
                    "playlistId": normalize_playlist_id(playlist_id),
                    "actions": actions,
                }),
                false,
            )
            .await?;
        check_edit_playlist_status(&resp)
    }

    /// Deletes a user playlist via `playlist/delete`. Requires sign-in.
    pub async fn delete_playlist(&self, playlist_id: &str) -> CoreResult<()> {
        self.ensure_online()?;
        self.require_signed_in("delete playlists")?;

        self.post_raw(
            ClientKind::WebRemix,
            "playlist/delete",
            json!({ "playlistId": normalize_playlist_id(playlist_id) }),
            false,
        )
        .await?;
        Ok(())
    }

    /// Moves a playlist item immediately after `predecessor_set_video_id` using
    /// `ACTION_MOVE_VIDEO_AFTER` (or to the start of the playlist when `None`).
    /// Requires sign-in.
    pub async fn move_playlist_item(
        &self,
        playlist_id: &str,
        set_video_id: &str,
        predecessor_set_video_id: Option<&str>,
    ) -> CoreResult<()> {
        self.ensure_online()?;
        self.require_signed_in("reorder playlists")?;

        let mut action = Map::new();
        action.insert(
            "action".into(),
            Value::String("ACTION_MOVE_VIDEO_AFTER".to_string()),
        );
        action.insert("setVideoId".into(), Value::String(set_video_id.to_string()));
        if let Some(pred) = predecessor_set_video_id.filter(|s| !s.is_empty()) {
            action.insert(
                "movedSetVideoIdPredecessor".into(),
                Value::String(pred.to_string()),
            );
        }

        let resp = self
            .post_raw(
                ClientKind::WebRemix,
                "browse/edit_playlist",
                json!({
                    "playlistId": normalize_playlist_id(playlist_id),
                    "actions": [Value::Object(action)],
                }),
                false,
            )
            .await?;
        check_edit_playlist_status(&resp)
    }

    /// Moves a playlist item immediately before `successor_set_video_id` using
    /// `ACTION_MOVE_VIDEO_BEFORE` (or to the end of the playlist when `None`).
    /// Requires sign-in.
    pub async fn move_playlist_item_before(
        &self,
        playlist_id: &str,
        set_video_id: &str,
        successor_set_video_id: Option<&str>,
    ) -> CoreResult<()> {
        self.ensure_online()?;
        self.require_signed_in("reorder playlists")?;

        let mut action = Map::new();
        action.insert(
            "action".into(),
            Value::String("ACTION_MOVE_VIDEO_BEFORE".to_string()),
        );
        action.insert("setVideoId".into(), Value::String(set_video_id.to_string()));
        if let Some(succ) = successor_set_video_id.filter(|s| !s.is_empty()) {
            action.insert(
                "movedSetVideoIdSuccessor".into(),
                Value::String(succ.to_string()),
            );
        }

        let resp = self
            .post_raw(
                ClientKind::WebRemix,
                "browse/edit_playlist",
                json!({
                    "playlistId": normalize_playlist_id(playlist_id),
                    "actions": [Value::Object(action)],
                }),
                false,
            )
            .await?;
        check_edit_playlist_status(&resp)
    }

    /// Fetches the signed-in user's account menu payload (`account/account_menu`).
    /// Requires sign-in.
    pub async fn account_menu(&self) -> CoreResult<Value> {
        self.ensure_online()?;
        self.require_signed_in("load account information")?;

        self.post_raw(
            ClientKind::WebRemix,
            "account/account_menu",
            json!({
                "deviceTheme": "DEVICE_THEME_SUPPORTED",
                "userInterfaceTheme": "USER_INTERFACE_THEME_DARK",
            }),
            false,
        )
        .await
    }

    /// Fetches which accounts the session can switch to. Requires sign-in.
    pub async fn accounts(&self) -> CoreResult<Value> {
        self.ensure_online()?;
        self.require_signed_in("list the accounts")?;
        let session = self.session();
        let client = ClientKind::WebRemix;
        let origin = client.origin();
        #[cfg(test)]
        let origin = self.base_url_override.as_deref().unwrap_or(origin);
        let request = self
            .http
            .get(format!("{origin}/getAccountSwitcherEndpoint"))
            .header("User-Agent", client.user_agent())
            .header("Referer", client.referer())
            .header("Cookie", self.cookie_header().unwrap_or_default());
        let answer = self.identified(request).send().await?;
        let answer = answer.error_for_status()?.text().await?;
        self.is_still(session)?;
        // Something that no script can run is in front
        let start = answer.find('{').unwrap_or(answer.len());
        Ok(serde_json::from_str(&answer[start..])?)
    }

    /// Fetches the user's playlists and membership status for `video_id`
    /// (`playlist/get_add_to_playlist`). Requires sign-in.
    pub async fn add_to_playlist_options(&self, video_id: &str) -> CoreResult<Value> {
        self.ensure_online()?;
        self.require_signed_in("load playlist options")?;

        self.post_raw(
            ClientKind::WebRemix,
            "playlist/get_add_to_playlist",
            json!({
                "videoIds": [video_id],
                "excludeWatchLater": true,
            }),
            false,
        )
        .await
    }
}

fn is_coalesceable_endpoint(endpoint: &str) -> bool {
    matches!(endpoint, "browse" | "next" | "search" | "player")
}

fn only_reads(endpoint: &str) -> bool {
    is_coalesceable_endpoint(endpoint)
        || matches!(
            endpoint,
            "account/account_menu" | "playlist/get_add_to_playlist"
        )
}

fn normalize_cookie(cookie: Option<String>) -> Option<String> {
    cookie.and_then(|raw| {
        let cleaned: String = raw
            .trim()
            .chars()
            .filter(|&c| c != '\r' && c != '\n')
            .collect();
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    })
}

fn normalize_playlist_id(playlist_id: &str) -> &str {
    playlist_id.strip_prefix("VL").unwrap_or(playlist_id)
}

fn normalize_privacy_status(privacy: &str) -> &'static str {
    if privacy.eq_ignore_ascii_case("PUBLIC") {
        "PUBLIC"
    } else if privacy.eq_ignore_ascii_case("UNLISTED") {
        "UNLISTED"
    } else {
        "PRIVATE"
    }
}

fn build_browse_body(browse_id: &str, params: Option<&str>, continuation: Option<&str>) -> Value {
    if let Some(token) = continuation.filter(|s| !s.is_empty()) {
        return json!({ "continuation": token });
    }
    let mut map = Map::new();
    map.insert("browseId".into(), Value::String(browse_id.to_string()));
    if let Some(p) = params.filter(|s| !s.is_empty()) {
        map.insert("params".into(), Value::String(p.to_string()));
    }
    Value::Object(map)
}

/// Of what is gone, or not for this account, YouTube sends no error but an answer without a page.
fn has_page(answer: &Value) -> bool {
    answer.get("contents").is_some() || answer.get("header").is_some()
}

/// Whether YouTube took the request for one of an account, in its own words.
fn says_logged_in(answer: &Value) -> Option<&str> {
    answer["responseContext"]["serviceTrackingParams"]
        .as_array()?
        .iter()
        .filter_map(|service| service["params"].as_array())
        .flatten()
        .find(|param| param["key"] == "logged_in")?["value"]
        .as_str()
}

fn attach_context(body: Value, client: ClientKind) -> Value {
    match body {
        Value::Object(mut map) => {
            if !map.contains_key("context") {
                map.insert("context".into(), client.context());
            }
            Value::Object(map)
        }
        Value::Null => json!({ "context": client.context() }),
        other => other,
    }
}

fn build_dedup_key(
    client: ClientKind,
    endpoint: &str,
    anonymous: bool,
    cookie: Option<&str>,
    session: u64,
    body: &Value,
) -> String {
    let auth_tag = if anonymous {
        "anon".to_string()
    } else if let Some(c) = cookie {
        let digest = Sha1::digest(c.as_bytes());
        format!("{}:{session}", hex::encode(&digest[..8]))
    } else {
        format!("guest:{session}")
    };
    let body_serialized = serde_json::to_string(body).unwrap_or_default();
    format!(
        "{}|{}|{}|{}",
        client.client_name(),
        endpoint,
        auth_tag,
        body_serialized
    )
}

fn check_edit_playlist_status(resp: &Value) -> CoreResult<()> {
    if resp.get("status").and_then(Value::as_str) == Some("STATUS_FAILED") {
        let msg = resp
            .get("actions")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|v| v.to_string().into())
            .unwrap_or_else(|| "playlist edit failed".to_string());
        return Err(CoreError::Api {
            status: 400,
            message: msg,
        });
    }
    Ok(())
}

fn extract_api_error_message(body: &str, fallback_status: u16) -> String {
    if let Ok(json) = serde_json::from_str::<Value>(body)
        && let Some(msg) = json
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    {
        return msg.to_string();
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        format!("HTTP {fallback_status}")
    } else if trimmed.len() > 240 {
        let mut end = 240;
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &trimmed[..end])
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn sapisidhash_matches_known_sha1_vector() {
        // SHA-1("1700000000 test_sapisid_value https://music.youtube.com")
        //   = 03ec2c2bc483b1a755a1be799a9dde00f8482477
        let actual = compute_sapisidhash(
            "test_sapisid_value",
            "https://music.youtube.com",
            1_700_000_000,
        );
        assert_eq!(
            actual,
            "SAPISIDHASH 1700000000_03ec2c2bc483b1a755a1be799a9dde00f8482477"
        );
    }

    #[test]
    fn extract_sapisid_supports_standard_and_secure_cookies() {
        let with_sapisid =
            "VISITOR_INFO1_LIVE=xyz; SAPISID=abc/123==; __Secure-3PAPISID=other/456; HSID=foo";
        assert_eq!(extract_sapisid(with_sapisid).as_deref(), Some("abc/123=="));

        let with_3p_only = "PREF=tz=UTC; __Secure-3PAPISID=sec3p_token/99; SID=bar";
        assert_eq!(
            extract_sapisid(with_3p_only).as_deref(),
            Some("sec3p_token/99")
        );

        let with_1p_only = "Cookie: PREF=tz=UTC; __Secure-1PAPISID=sec1p_token/77";
        assert_eq!(
            extract_sapisid(with_1p_only).as_deref(),
            Some("sec1p_token/77")
        );

        let precedence = "__Secure-1PAPISID=one; __Secure-3PAPISID=three; SAPISID=primary";
        assert_eq!(extract_sapisid(precedence).as_deref(), Some("primary"));

        assert_eq!(extract_sapisid("PREF=tz=UTC; VISITOR_INFO1_LIVE=abc"), None);
        assert_eq!(extract_sapisid("SAPISID=   ; __Secure-3PAPISID="), None);
    }

    #[test]
    fn client_kind_metadata_and_contexts_are_accurate() {
        let web_ctx = ClientKind::WebRemix.context();
        assert_eq!(ClientKind::WebRemix.client_name(), "WEB_REMIX");
        assert_eq!(ClientKind::WebRemix.x_youtube_client_name(), "67");
        assert!(ClientKind::WebRemix.client_version().starts_with("1."));
        assert_eq!(web_ctx["client"]["clientName"], "WEB_REMIX");
        let language = web_ctx["client"]["hl"].as_str().unwrap();
        assert!(language.starts_with("en"));
        assert!(web_ctx["client"].get("gl").is_none());

        let android_ctx = ClientKind::AndroidMusic.context();
        assert_eq!(ClientKind::AndroidMusic.client_name(), "ANDROID_MUSIC");
        assert_eq!(ClientKind::AndroidMusic.x_youtube_client_name(), "21");
        assert_eq!(android_ctx["client"]["clientName"], "ANDROID_MUSIC");
        assert_eq!(android_ctx["client"]["osName"], "Android");
        assert!(
            android_ctx["client"]["androidSdkVersion"]
                .as_u64()
                .is_some()
        );
        assert_eq!(android_ctx["client"]["hl"], "en");
        assert_eq!(android_ctx["client"]["gl"], "US");

        let vr_ctx = ClientKind::AndroidVr.context();
        assert_eq!(ClientKind::AndroidVr.client_name(), "ANDROID_VR");
        assert_eq!(ClientKind::AndroidVr.x_youtube_client_name(), "28");
        assert_eq!(vr_ctx["client"]["clientName"], "ANDROID_VR");
        assert_eq!(vr_ctx["client"]["osName"], "Android");
        assert!(vr_ctx["client"]["androidSdkVersion"].as_u64().is_some());
        assert_eq!(vr_ctx["client"]["hl"], "en");
        assert_eq!(vr_ctx["client"]["gl"], "US");

        let vision_ctx = ClientKind::VisionOs.context();
        assert_eq!(ClientKind::VisionOs.client_name(), "VISIONOS");
        assert_eq!(ClientKind::VisionOs.x_youtube_client_name(), "101");
        assert_eq!(vision_ctx["client"]["clientName"], "VISIONOS");
        assert_eq!(vision_ctx["client"]["osName"], "visionOS");
        assert_eq!(vision_ctx["client"]["hl"], "en");
        assert_eq!(vision_ctx["client"]["gl"], "US");
    }

    #[test]
    fn language_is_the_english_of_the_computer() {
        for (locale, language) in [
            ("en_GB.UTF-8", "en-GB"),
            ("en_US", "en-US"),
            ("en_AU.UTF-8@latin", "en-AU"),
            ("de_DE.UTF-8", "en"),
            ("C.UTF-8", "en"),
            ("en", "en"),
            ("", "en"),
        ] {
            assert_eq!(english_of(locale), language, "{locale}");
        }
    }

    #[tokio::test]
    async fn offline_mode_immediately_rejects_every_network_call() {
        let client = InnertubeClient::new(Some("SAPISID=token123".into()), true).unwrap();
        assert!(client.is_offline());
        assert!(client.is_signed_in());

        assert!(matches!(
            client
                .post_raw(ClientKind::WebRemix, "browse", json!({}), false)
                .await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.browse("FEmusic_home", None, None).await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.browse_anonymous("FEmusic_home", None).await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.browse_android_music("MPLYt_123").await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.search("daft punk", None, None).await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.search_suggestions("daft").await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.next(Some("dQw4w9WgXcQ"), None, None, None).await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client
                .player(ClientKind::AndroidVr, "dQw4w9WgXcQ", None, true)
                .await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.like("dQw4w9WgXcQ", LikeStatus::Like).await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.subscribe("UC12345", true).await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.library_feedback("tok").await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client
                .add_to_playlist("PL123", &["dQw4w9WgXcQ".into()], false)
                .await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client
                .remove_from_playlist("PL123", &[("dQw4w9WgXcQ".into(), "SET1".into())])
                .await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.create_playlist("My List", "", "PRIVATE", &[]).await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.rename_playlist("PL123", "Renamed", None).await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.delete_playlist("PL123").await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client
                .move_playlist_item("PL123", "SET2", Some("SET1"))
                .await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.account_menu().await,
            Err(CoreError::Offline)
        ));
        assert!(matches!(
            client.add_to_playlist_options("dQw4w9WgXcQ").await,
            Err(CoreError::Offline)
        ));
    }

    #[tokio::test]
    async fn signed_out_mutations_return_auth_required() {
        let client = InnertubeClient::new(None, false).unwrap();
        assert!(!client.is_offline());
        assert!(!client.is_signed_in());

        assert!(matches!(
            client.like("vid1", LikeStatus::Like).await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client.subscribe("UC1", true).await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client.library_feedback("tok1").await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client.add_to_playlist("PL1", &["vid1".into()], false).await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client
                .remove_from_playlist("PL1", &[("vid1".into(), "set1".into())])
                .await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client
                .create_playlist("Title", "Desc", "PRIVATE", &[])
                .await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client.rename_playlist("PL1", "New", Some("Desc")).await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client.delete_playlist("PL1").await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client.move_playlist_item("PL1", "set2", None).await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client.account_menu().await,
            Err(CoreError::AuthRequired(_))
        ));
        assert!(matches!(
            client.add_to_playlist_options("vid1").await,
            Err(CoreError::AuthRequired(_))
        ));

        // Cookies without SAPISID also count as signed out.
        client.set_cookie_header(Some("VISITOR_INFO1_LIVE=guest".into()));
        assert!(!client.is_signed_in());
        assert!(matches!(
            client.like("vid1", LikeStatus::Dislike).await,
            Err(CoreError::AuthRequired(_))
        ));
    }

    async fn spawn_mock_server(
        delay_ms: u64,
        response_status: u16,
        response_body: String,
    ) -> (
        String,
        Arc<AtomicUsize>,
        Arc<StdMutex<Vec<(String, String, String)>>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let recorded = Arc::new(StdMutex::new(Vec::new()));

        let count_clone = Arc::clone(&count);
        let recorded_clone = Arc::clone(&recorded);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let count_inner = Arc::clone(&count_clone);
                let recorded_inner = Arc::clone(&recorded_clone);
                let body_out = response_body.clone();
                tokio::spawn(async move {
                    count_inner.fetch_add(1, Ordering::SeqCst);
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let header_end;
                    loop {
                        let n = stream.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = pos + 4;
                            break;
                        }
                    }
                    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            if k.eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);

                    while buf.len() < header_end + content_len {
                        let n = stream.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let req_line = head.lines().next().unwrap_or_default().to_string();
                    let req_body =
                        String::from_utf8_lossy(&buf[header_end..header_end + content_len])
                            .to_string();
                    recorded_inner
                        .lock()
                        .unwrap()
                        .push((req_line, head, req_body));

                    if delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    }

                    let reason = if response_status == 200 {
                        "OK"
                    } else {
                        "Bad Request"
                    };
                    let http_resp = format!(
                        "HTTP/1.1 {response_status} {reason}\r\n\
                         Content-Type: application/json\r\n\
                         Content-Length: {}\r\n\
                         Connection: close\r\n\r\n\
                         {body_out}",
                        body_out.len()
                    );
                    let _ = stream.write_all(http_resp.as_bytes()).await;
                });
            }
        });

        (format!("http://{addr}/youtubei/v1"), count, recorded)
    }

    #[tokio::test]
    async fn concurrent_identical_reads_coalesce_into_single_http_request() {
        let (base_url, count, recorded) =
            spawn_mock_server(80, 200, r#"{"contents":{"ok":true}}"#.to_string()).await;
        let client = InnertubeClient::with_base_url_override(
            Some("SAPISID=secret_sapisid".into()),
            false,
            base_url,
        )
        .unwrap();

        let mut handles = Vec::new();
        for _ in 0..5 {
            let c = client.clone();
            handles.push(tokio::spawn(async move {
                c.browse("FEmusic_home", None, None).await
            }));
        }

        for h in handles {
            let val = h.await.unwrap().unwrap();
            assert_eq!(val["contents"]["ok"], true);
        }

        assert_eq!(count.load(Ordering::SeqCst), 1);
        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (req_line, headers, req_body) = &calls[0];
        assert!(req_line.starts_with("POST /youtubei/v1/browse?prettyPrint=false "));
        let headers_lower = headers.to_ascii_lowercase();
        assert!(headers_lower.contains("authorization: sapisidhash "));
        assert!(headers_lower.contains("cookie: sapisid=secret_sapisid"));
        assert!(headers_lower.contains("origin: https://music.youtube.com"));
        assert!(headers_lower.contains("referer: https://music.youtube.com/"));
        assert!(headers_lower.contains("x-origin: https://music.youtube.com"));
        assert!(headers_lower.contains("x-goog-authuser: 0"));
        assert!(headers_lower.contains("x-youtube-client-name: 67"));

        let parsed: Value = serde_json::from_str(req_body).unwrap();
        assert_eq!(parsed["browseId"], "FEmusic_home");
        assert_eq!(parsed["context"]["client"]["clientName"], "WEB_REMIX");
    }

    #[tokio::test]
    async fn an_answer_without_a_page_is_an_error() {
        // All that YouTube sends for a playlist that is gone or someone else's
        let answer = json!({
            "responseContext": { "serviceTrackingParams": [
                { "service": "CSI", "params": [{ "key": "c", "value": "WEB_REMIX" }] },
                { "service": "GFEEDBACK", "params": [{ "key": "logged_in", "value": "0" }] },
            ] },
            "trackingParams": "CAAQhGciEwib",
            "microformat": { "microformatDataRenderer": { "noindex": true } },
        });
        let (url, ..) = spawn_mock_server(0, 200, answer.to_string()).await;
        let client = InnertubeClient::with_base_url_override(None, false, url).unwrap();
        assert!(matches!(
            client.browse("VLLRYR1", None, None).await,
            Err(CoreError::NoPage)
        ));
        // More of a page never has a page around it
        assert!(client.browse("", None, Some("token")).await.is_ok());
    }

    #[tokio::test]
    async fn every_request_says_which_account_it_is_for() {
        let answer = r#"{"contents":{}}"#.to_string();
        let (url, _, recorded) = spawn_mock_server(150, 200, answer).await;
        let cookie = Some("SAPISID=tok".into());
        let client = InnertubeClient::with_base_url_override(cookie, false, url).unwrap();
        let band = Identity {
            account: 1,
            page: Some("123".into()),
        };
        client.set_identity(band.clone());
        client.browse("FEmusic_home", None, None).await.unwrap();
        let headers = recorded.lock().unwrap()[0].1.to_ascii_lowercase();
        assert!(headers.contains("x-goog-authuser: 1"));
        assert!(headers.contains("x-goog-pageid: 123"));

        // What was asked for before a switch is for nobody
        let asks = client.clone();
        let asked = tokio::spawn(async move { asks.browse("FEmusic_home", None, None).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        client.set_identity(Identity::default());
        client.set_identity(band);
        // Back again, it is asked for anew
        assert!(client.browse("FEmusic_home", None, None).await.is_ok());
        assert!(asked.await.unwrap().is_err());

        // Nor is what was asked for before signing out, while renewed cookies are still the same account
        for (cookie, is_same) in [(Some("SAPISID=tok; SIDCC=2"), true), (None, false)] {
            let asks = client.clone();
            let asked = tokio::spawn(async move { asks.account_menu().await });
            tokio::time::sleep(Duration::from_millis(50)).await;
            client.set_cookie_header(cookie.map(str::to_owned));
            assert_eq!(asked.await.unwrap().is_ok(), is_same);
        }
    }

    #[tokio::test]
    async fn songs_are_added_to_playlists_once() {
        let songs = ["songA".to_string(), "songB".to_string()];
        let answer = |body: &str| spawn_mock_server(0, 200, body.to_string());
        let client = |url| {
            InnertubeClient::with_base_url_override(Some("SAPISID=tok".into()), false, url).unwrap()
        };

        let (url, _, recorded) = answer(r#"{"status":"STATUS_SUCCEEDED"}"#).await;
        let api = client(url);
        assert!(api.add_to_playlist("VLPL1", &songs, false).await.unwrap());
        assert!(api.add_to_playlist("VLPL1", &songs, true).await.unwrap());
        {
            let calls = recorded.lock().unwrap();
            assert!(calls[0].0.contains("/browse/edit_playlist?"));
            let sent = |call: usize| serde_json::from_str::<Value>(&calls[call].2).unwrap();
            assert_eq!(sent(0)["playlistId"], "PL1");
            let add = |id| json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": id });
            assert_eq!(sent(0)["actions"], json!([add("songA"), add("songB")]));
            let option = &sent(1)["actions"][0]["dedupeOption"];
            assert_eq!(option, "DEDUPE_OPTION_SKIP");
        }

        // What YouTube answered to a second time on 31 December 2026, in short
        let (url, ..) = answer(
            r#"{"status":"STATUS_FAILED","actions":[{"playlistEditEndpoint":{"actions":[
                {"action":"ACTION_ADD_VIDEO","dedupeOption":"DEDUPE_OPTION_SKIP"}]}}]}"#,
        )
        .await;
        let added = client(url).add_to_playlist("PL1", &songs, false).await;
        assert!(!added.unwrap());

        let (url, ..) = answer(r#"{"status":"STATUS_FAILED"}"#).await;
        let reason = client(url).add_to_playlist("PL1", &songs, false).await;
        assert_eq!(reason.unwrap_err().to_string(), "YouTube did not accept it");

        let (url, _, recorded) = answer(r#"{"playlistId":"PLnew"}"#).await;
        let client = client(url);
        let made = client.create_playlist("Road trip", "", "UNLISTED", &songs);
        assert_eq!(made.await.unwrap(), "PLnew");
        let calls = recorded.lock().unwrap();
        assert!(calls[0].0.contains("/playlist/create?"));
        let sent: Value = serde_json::from_str(&calls[0].2).unwrap();
        assert_eq!(sent["title"], "Road trip");
        assert_eq!(sent["privacyStatus"], "UNLISTED");
        assert_eq!(sent["videoIds"], json!(songs));
    }

    #[tokio::test]
    async fn anonymous_android_music_omits_auth_headers_and_sets_client_context() {
        let (base_url, _count, recorded) =
            spawn_mock_server(0, 200, r#"{"lyrics":"timed"}"#.to_string()).await;
        let client = InnertubeClient::with_base_url_override(
            Some("SAPISID=should_not_leak".into()),
            false,
            base_url,
        )
        .unwrap();

        let val = client.browse_android_music("MPLYt_abc").await.unwrap();
        assert_eq!(val["lyrics"], "timed");

        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (_req_line, headers, req_body) = &calls[0];
        let headers_lower = headers.to_ascii_lowercase();
        assert!(!headers_lower.contains("authorization:"));
        assert!(!headers_lower.contains("cookie:"));
        assert!(!headers_lower.contains("x-goog-authuser:"));
        assert!(headers_lower.contains("x-youtube-client-name: 21"));

        let parsed: Value = serde_json::from_str(req_body).unwrap();
        assert_eq!(parsed["browseId"], "MPLYt_abc");
        assert_eq!(parsed["context"]["client"]["clientName"], "ANDROID_MUSIC");
        assert_eq!(parsed["context"]["client"]["osName"], "Android");
    }

    #[tokio::test]
    async fn playlist_create_and_move_payloads_and_error_handling() {
        let (base_url, _count, recorded) =
            spawn_mock_server(0, 200, r#"{"playlistId":"PLnew123"}"#.to_string()).await;
        let client =
            InnertubeClient::with_base_url_override(Some("SAPISID=tok".into()), false, base_url)
                .unwrap();

        let created = client
            .create_playlist("Road Trip", "Songs", "unlisted", &["vidA".into()])
            .await
            .unwrap();
        assert_eq!(created, "PLnew123");

        client
            .move_playlist_item("VLPLnew123", "SET_B", Some("SET_A"))
            .await
            .unwrap();
        client
            .move_playlist_item("PLnew123", "SET_B", None)
            .await
            .unwrap();

        {
            let calls = recorded.lock().unwrap();
            assert_eq!(calls.len(), 3);

            let create_body: Value = serde_json::from_str(&calls[0].2).unwrap();
            assert_eq!(create_body["title"], "Road Trip");
            assert_eq!(create_body["privacyStatus"], "UNLISTED");
            assert_eq!(create_body["videoIds"][0], "vidA");

            let move_after_body: Value = serde_json::from_str(&calls[1].2).unwrap();
            assert_eq!(move_after_body["playlistId"], "PLnew123");
            assert_eq!(
                move_after_body["actions"][0]["action"],
                "ACTION_MOVE_VIDEO_AFTER"
            );
            assert_eq!(move_after_body["actions"][0]["setVideoId"], "SET_B");
            assert_eq!(
                move_after_body["actions"][0]["movedSetVideoIdPredecessor"],
                "SET_A"
            );

            let move_top_body: Value = serde_json::from_str(&calls[2].2).unwrap();
            assert_eq!(
                move_top_body["actions"][0]["action"],
                "ACTION_MOVE_VIDEO_AFTER"
            );
            assert!(
                move_top_body["actions"][0]
                    .get("movedSetVideoIdPredecessor")
                    .is_none()
            );
        }

        let (err_url, _, _) = spawn_mock_server(
            0,
            403,
            r#"{"error":{"code":403,"message":"Request forbidden"}}"#.to_string(),
        )
        .await;
        let err_client = InnertubeClient::with_base_url_override(None, false, err_url).unwrap();
        let err = err_client
            .browse_anonymous("FEmusic_home", None)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::Api {
                status: 403,
                ref message
            } if message == "Request forbidden"
        ));
    }
}
