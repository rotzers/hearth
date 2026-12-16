//! LAN remote: control playback from any phone or computer on the same network, in a browser.
//!
//! Off unless the user turns it on. Security, in order of what it stops:
//!
//! * **PIN.** A random 6-digit PIN (shown in the app) is exchanged for a session cookie
//!   (`HttpOnly`, `SameSite=Strict`, random 128-bit token). After 5 wrong PINs, logins are
//!   refused for a minute, which keeps guessing below ~7 000 tries a day.
//! * **Cross-site requests.** Commands must be `POST` with an `X-Hearth: 1` header, which a
//!   form on another website can't add, and the cookie is never sent cross-site.
//! * **DNS rebinding.** Only requests whose `Host` is an IP address or `localhost` are served, so a
//!   website can't point its own domain name at this machine and read the API.
//! * **Nothing external.** The page loads no outside resources (strict Content-Security-Policy).
//!
//! It is plain HTTP: anyone who can watch your Wi-Fi traffic can see what's playing and reuse
//! the cookie. The PIN changes every time the remote is started.

use std::collections::HashSet;
use std::io::Read;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::engine::{EnqueuePosition, PlaybackState, Player};
use crate::error::{Error, Result};
use crate::library::Library;

pub const DEFAULT_PORT: u16 = 8765;
const MAX_FAILURES: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(60);
const MAX_BODY: u64 = 64 * 1024;
/// A whole library's history (hundreds of thousands of plays) fits comfortably.
const MAX_SYNC_BODY: u64 = 256 * 1024 * 1024;

const PAGE: &str = include_str!("remote/index.html");
const SCRIPT: &str = include_str!("remote/app.js");

/// Where to find the remote, for the app to show.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RemoteInfo {
    pub port: u16,
    pub pin: String,
    /// e.g. `http://192.168.1.20:8765` (best guess at this machine's LAN address).
    pub urls: Vec<String>,
}

pub struct RemoteHandle {
    info: RemoteInfo,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl RemoteHandle {
    pub fn info(&self) -> &RemoteInfo {
        &self.info
    }
}

impl Drop for RemoteHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // tiny_http closes its listening socket on a background thread shortly after the server
        // is dropped. Wait for that, so turning the remote off and on again can reuse the port.
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.info.port));
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while std::time::Instant::now() < deadline
            && std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok()
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| Error::Other(format!("no randomness: {e}")))?;
    Ok(b)
}

fn new_pin() -> Result<String> {
    // Rejection sampling so every PIN is equally likely.
    loop {
        let n = u32::from_le_bytes(random_bytes::<4>()?);
        if n < u32::MAX - u32::MAX % 1_000_000 {
            return Ok(format!("{:06}", n % 1_000_000));
        }
    }
}

fn new_token() -> Result<String> {
    Ok(random_bytes::<16>()?.iter().map(|b| format!("{b:02x}")).collect())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// This machine's address on the LAN: the source address the OS would use to reach a public
/// address. Connecting a UDP socket sends nothing.
fn lan_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

struct Auth {
    pin: String,
    tokens: HashSet<String>,
    failures: u32,
    locked_until: Option<Instant>,
}

/// Called after another device pushed its data here (the app refreshes its views).
pub type OnSync = Arc<dyn Fn(&str, &crate::library::sync::SyncReport) + Send + Sync>;

struct Ctx {
    player: Arc<Player>,
    library: Arc<Mutex<Library>>,
    auth: Mutex<Auth>,
    on_sync: OnSync,
}

/// Start serving on `port` (0 = any free port) on all interfaces.
pub fn start(player: Arc<Player>, library: Arc<Mutex<Library>>, port: u16, on_sync: OnSync) -> Result<RemoteHandle> {
    let server = Server::http(SocketAddr::from(([0, 0, 0, 0], port)))
        .map_err(|e| Error::Other(format!("can't listen on port {port}: {e}")))?;
    let port = server.server_addr().to_ip().map(|a| a.port()).unwrap_or(port);
    let pin = new_pin()?;
    let mut urls = Vec::new();
    if let Some(ip) = lan_ip() {
        urls.push(format!("http://{ip}:{port}"));
    }
    urls.push(format!("http://localhost:{port}"));
    let info = RemoteInfo { port, pin: pin.clone(), urls };
    let ctx = Arc::new(Ctx {
        player,
        library,
        auth: Mutex::new(Auth { pin, tokens: HashSet::new(), failures: 0, locked_until: None }),
        on_sync,
    });
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let thread = std::thread::Builder::new()
        .name("hearth-remote".into())
        .spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                match server.recv_timeout(Duration::from_millis(200)) {
                    Ok(Some(req)) => {
                        // Each request is quick; handle inline (one client at a time is plenty).
                        handle(&ctx, req);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        log::warn!("remote: {e}");
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
        })
        .map_err(|e| Error::Other(e.to_string()))?;
    Ok(RemoteHandle { info, stop, thread: Some(thread) })
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("valid header")
}

fn security_headers<R: Read>(mut r: Response<R>) -> Response<R> {
    for (k, v) in [
        (
            "Content-Security-Policy",
            "default-src 'self'; img-src 'self' blob:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'",
        ),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
    ] {
        r.add_header(header(k, v));
    }
    r
}

fn json_response(status: u16, v: Value) -> Response<std::io::Cursor<Vec<u8>>> {
    security_headers(
        Response::from_data(v.to_string().into_bytes())
            .with_status_code(StatusCode(status))
            .with_header(header("Content-Type", "application/json")),
    )
}

fn get_header<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str())
}

/// Host must be an IP literal or localhost (DNS-rebinding protection).
fn host_ok(req: &Request) -> bool {
    let Some(host) = get_header(req, "Host") else { return false };
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<IpAddr>().is_ok()
}

fn cookie_token(req: &Request) -> Option<String> {
    get_header(req, "Cookie")?.split(';').find_map(|c| c.trim().strip_prefix("hearth=").map(String::from))
}

fn read_json(req: &mut Request) -> Option<Value> {
    let mut body = String::new();
    req.as_reader().take(MAX_BODY).read_to_string(&mut body).ok()?;
    serde_json::from_str(&body).ok()
}

fn state_name(s: PlaybackState) -> &'static str {
    match s {
        PlaybackState::Playing => "playing",
        PlaybackState::Paused => "paused",
        PlaybackState::Stopped => "stopped",
    }
}

fn handle(ctx: &Ctx, mut req: Request) {
    if !host_ok(&req) {
        let _ = req.respond(json_response(403, json!({"error": "use the IP address shown in the app"})));
        return;
    }
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    let method = req.method().clone();

    // Static page: no login needed to load the login screen.
    if method == Method::Get && (path == "/" || path == "/app.js") {
        let (body, ty) = if path == "/" { (PAGE, "text/html; charset=utf-8") } else { (SCRIPT, "text/javascript") };
        let r = Response::from_string(body).with_header(header("Content-Type", ty));
        let _ = req.respond(security_headers(r));
        return;
    }

    // Commands need the custom header (blocks cross-site form posts).
    if method == Method::Post && get_header(&req, "X-Hearth") != Some("1") {
        let _ = req.respond(json_response(403, json!({"error": "missing X-Hearth header"})));
        return;
    }

    if method == Method::Post && path == "/api/login" {
        let body = read_json(&mut req);
        let pin = body.as_ref().and_then(|b| b["pin"].as_str()).unwrap_or("").trim().to_string();
        let mut auth = ctx.auth.lock();
        if auth.locked_until.map(|t| Instant::now() < t).unwrap_or(false) {
            let _ = req.respond(json_response(429, json!({"error": "too many wrong PINs; wait a minute"})));
            return;
        }
        if constant_time_eq(pin.as_bytes(), auth.pin.as_bytes()) {
            auth.failures = 0;
            let Ok(token) = new_token() else {
                let _ = req.respond(json_response(500, json!({"error": "no randomness"})));
                return;
            };
            auth.tokens.insert(token.clone());
            let r = json_response(200, json!({"ok": true})).with_header(header(
                "Set-Cookie",
                &format!("hearth={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=2592000"),
            ));
            let _ = req.respond(r);
        } else {
            auth.failures += 1;
            if auth.failures >= MAX_FAILURES {
                auth.failures = 0;
                auth.locked_until = Some(Instant::now() + LOCKOUT);
            }
            let _ = req.respond(json_response(401, json!({"error": "wrong PIN"})));
        }
        return;
    }

    let authed = cookie_token(&req).map(|t| ctx.auth.lock().tokens.contains(&t)).unwrap_or(false);
    if !authed {
        let _ = req.respond(json_response(401, json!({"error": "log in with the PIN"})));
        return;
    }

    let player = &ctx.player;
    let response = match (method, path) {
        (Method::Get, "/api/status") => {
            let s = player.status();
            let queue = player.queue();
            let cur = s.queue_index.and_then(|i| queue.get(i));
            json_response(
                200,
                json!({
                    "state": state_name(s.state),
                    "title": cur.and_then(|q| q.title.clone()),
                    "artist": cur.and_then(|q| q.artist.clone()),
                    "album": cur.and_then(|q| q.album.clone()),
                    "track_id": cur.and_then(|q| q.track_id),
                    "position": s.position_secs,
                    "duration": s.duration_secs,
                    "queue_index": s.queue_index,
                    "queue_len": s.queue_len,
                    "volume": s.settings.volume,
                    "shuffle": s.settings.shuffle,
                }),
            )
        }
        (Method::Get, "/api/queue") => {
            let q: Vec<Value> = player
                .queue()
                .iter()
                .map(|i| json!({"title": i.title, "artist": i.artist, "track_id": i.track_id}))
                .collect();
            json_response(200, json!(q))
        }
        (Method::Get, "/api/artwork") => {
            let id = query.split('&').find_map(|kv| kv.strip_prefix("id=")).and_then(|v| v.parse::<i64>().ok());
            match id.map(|id| crate::api::track_artwork(&ctx.library, id)) {
                Some(Ok(Some((mime, bytes)))) => {
                    security_headers(Response::from_data(bytes).with_header(header("Content-Type", &mime)))
                }
                _ => json_response(404, json!({"error": "no artwork"})),
            }
        }
        (Method::Get, "/api/search") => {
            let q = query.split('&').find_map(|kv| kv.strip_prefix("q=")).map(percent_decode).unwrap_or_default();
            match ctx.library.lock().search(&q, 30) {
                Ok(r) => json_response(
                    200,
                    json!(r
                        .tracks
                        .iter()
                        .map(
                            |t| json!({"id": t.id, "title": t.title, "artist": t.artists.join(", "), "album": t.album})
                        )
                        .collect::<Vec<_>>()),
                ),
                Err(e) => json_response(500, json!({"error": e.to_string()})),
            }
        }
        // Device sync: the other device pulls our data, then pushes its own.
        (Method::Get, "/api/sync") => {
            let since = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("since="))
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            match ctx.library.lock().export_sync(since) {
                Ok(b) => match serde_json::to_vec(&b) {
                    Ok(bytes) => security_headers(
                        Response::from_data(bytes).with_header(header("Content-Type", "application/json")),
                    ),
                    Err(e) => json_response(500, json!({"error": e.to_string()})),
                },
                Err(e) => json_response(500, json!({"error": e.to_string()})),
            }
        }
        (Method::Post, "/api/sync") => {
            let mut body = Vec::new();
            if req.as_reader().take(MAX_SYNC_BODY).read_to_end(&mut body).is_err() {
                let _ = req.respond(json_response(400, json!({"error": "could not read body"})));
                return;
            }
            match serde_json::from_slice::<crate::library::sync::SyncBundle>(&body) {
                Ok(bundle) => {
                    let result = ctx.library.lock().import_sync(&bundle);
                    match result {
                        Ok(report) => {
                            (ctx.on_sync)(&bundle.device_name, &report);
                            json_response(200, serde_json::to_value(&report).unwrap_or(Value::Null))
                        }
                        Err(e) => json_response(400, json!({"error": e.to_string()})),
                    }
                }
                Err(e) => json_response(400, json!({"error": format!("not a sync bundle: {e}")})),
            }
        }
        (Method::Post, "/api/command") => {
            let body = read_json(&mut req).unwrap_or(Value::Null);
            match body["cmd"].as_str().unwrap_or("") {
                "toggle" => player.toggle_pause(),
                "play" => player.play(),
                "pause" => player.pause(),
                "next" => player.next(),
                "previous" => player.previous(),
                "seek" => player.seek(body["value"].as_f64().unwrap_or(0.0).max(0.0)),
                "jump" => player.jump_to(body["value"].as_u64().unwrap_or(0) as usize),
                "volume" => {
                    let v = body["value"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
                    player.update_settings(|s| s.volume = v);
                }
                "play_tracks" | "play_next" | "add" => {
                    let ids: Vec<i64> = body["ids"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|v| v.as_i64()).take(500).collect())
                        .unwrap_or_default();
                    let items = {
                        let lib = ctx.library.lock();
                        match lib.tracks_by_ids(&ids) {
                            Ok(t) => crate::api::queue_items_for(&lib, &t),
                            Err(e) => {
                                let _ = req.respond(json_response(500, json!({"error": e.to_string()})));
                                return;
                            }
                        }
                    };
                    match body["cmd"].as_str() {
                        Some("play_tracks") => player.set_queue(items, 0, true),
                        Some("play_next") => player.enqueue(items, EnqueuePosition::Next),
                        _ => player.enqueue(items, EnqueuePosition::End),
                    }
                }
                other => {
                    let _ = req.respond(json_response(400, json!({"error": format!("unknown command {other:?}")})));
                    return;
                }
            }
            json_response(200, json!({"ok": true}))
        }
        _ => json_response(404, json!({"error": "not found"})),
    };
    let _ = req.respond(response);
}

/// Result of syncing with another device over the LAN.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PeerSyncReport {
    pub device_name: String,
    /// What changed here.
    pub received: crate::library::sync::SyncReport,
    /// What changed there.
    pub sent: crate::library::sync::SyncReport,
}

/// Client side of device sync: log in to `url` (another Hearth's remote) with its PIN, merge
/// its data here, then send ours. Only plays newer than the last sync with that device travel.
pub fn sync_with(library: &Mutex<Library>, url: &str, pin: &str) -> Result<PeerSyncReport> {
    use crate::library::sync::{SyncBundle, SyncReport};
    let base = url.trim().trim_end_matches('/');
    let base = if base.starts_with("http://") || base.starts_with("https://") {
        base.to_string()
    } else {
        format!("http://{base}")
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .into();
    let err = |e: ureq::Error| Error::Other(format!("can't reach {base}: {e}"));
    let fail = |status: u16, body: String| -> Error {
        let msg = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v["error"].as_str().map(String::from))
            .unwrap_or(body);
        Error::Other(format!("{base} said {status}: {msg}"))
    };

    // Log in.
    let mut r = agent
        .post(format!("{base}/api/login"))
        .header("X-Hearth", "1")
        .send_json(json!({ "pin": pin.trim() }))
        .map_err(err)?;
    if r.status() != 200 {
        let status = r.status().as_u16();
        return Err(fail(status, r.body_mut().read_to_string().unwrap_or_default()));
    }
    let cookie = r
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(String::from)
        .ok_or_else(|| Error::Other("login gave no session".into()))?;

    // Pull theirs. Their device id is only known from the bundle, so the first sync with a
    // device asks for everything.
    let known_peer = library.lock().get_setting(&format!("sync_peer:{base}"))?;
    let (recv_since, _) = match &known_peer {
        Some(id) => library.lock().sync_cursors(id)?,
        None => (0, 0),
    };
    let mut r =
        agent.get(format!("{base}/api/sync?since={recv_since}")).header("Cookie", &cookie).call().map_err(err)?;
    if r.status() != 200 {
        let status = r.status().as_u16();
        return Err(fail(status, r.body_mut().read_to_string().unwrap_or_default()));
    }
    let theirs: SyncBundle = r
        .body_mut()
        .with_config()
        .limit(MAX_SYNC_BODY)
        .read_json()
        .map_err(|e| Error::Other(format!("bad sync data from {base}: {e}")))?;
    let peer = theirs.device_id.clone();
    let (_, sent_since) = library.lock().sync_cursors(&peer)?;
    let (received, ours) = {
        let mut lib = library.lock();
        let received = lib.import_sync(&theirs)?;
        (received, lib.export_sync(sent_since)?)
    };

    // Push ours.
    let mut r = agent
        .post(format!("{base}/api/sync"))
        .header("X-Hearth", "1")
        .header("Cookie", &cookie)
        .send_json(&ours)
        .map_err(err)?;
    let status = r.status().as_u16();
    let body = r.body_mut().read_to_string().unwrap_or_default();
    if status != 200 {
        return Err(fail(status, body));
    }
    let sent: SyncReport =
        serde_json::from_str(&body).map_err(|e| Error::Other(format!("bad reply from {base}: {e}")))?;

    let lib = library.lock();
    lib.set_sync_cursors(&peer, theirs.plays_through, ours.plays_through)?;
    lib.set_setting(&format!("sync_peer:{base}"), &peer)?;
    Ok(PeerSyncReport { device_name: theirs.device_name, received, sent })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_and_tokens() {
        let p = new_pin().unwrap();
        assert_eq!(p.len(), 6);
        assert!(p.chars().all(|c| c.is_ascii_digit()));
        assert_ne!(new_token().unwrap(), new_token().unwrap());
        assert!(constant_time_eq(b"123456", b"123456"));
        assert!(!constant_time_eq(b"123456", b"123457"));
        assert!(!constant_time_eq(b"12345", b"123456"));
    }

    #[test]
    fn decodes_queries() {
        assert_eq!(percent_decode("daft+punk%20one"), "daft punk one");
        assert_eq!(percent_decode("caf%C3%A9"), "café");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%4"), "%4");
    }
}
