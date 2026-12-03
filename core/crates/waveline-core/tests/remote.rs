//! LAN remote over real HTTP: login, the security rules, and controlling playback.

#![cfg(feature = "remote")]

mod common;

use std::time::Duration;

use common::{have_ffmpeg, tone};
use waveline_core::decode::AudioFormat;
use waveline_core::engine::{Backend, PlaybackState};
use waveline_core::library::ScanOptions;
use waveline_core::Core;

struct Client {
    base: String,
    agent: ureq::Agent,
    cookie: Option<String>,
}

impl Client {
    fn new(port: u16) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        Self { base: format!("http://127.0.0.1:{port}"), agent, cookie: None }
    }

    fn get(&self, path: &str) -> (u16, String) {
        let mut req = self.agent.get(format!("{}{path}", self.base));
        if let Some(c) = &self.cookie {
            req = req.header("Cookie", c);
        }
        let mut r = req.call().unwrap();
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap_or_default())
    }

    fn post(&mut self, path: &str, body: serde_json::Value, with_header: bool) -> (u16, String) {
        let mut req = self.agent.post(format!("{}{path}", self.base)).header("Content-Type", "application/json");
        if with_header {
            req = req.header("X-Waveline", "1");
        }
        if let Some(c) = &self.cookie {
            req = req.header("Cookie", c);
        }
        let mut r = req.send(body.to_string()).unwrap();
        if let Some(sc) = r.headers().get("set-cookie") {
            self.cookie = Some(sc.to_str().unwrap().split(';').next().unwrap().to_string());
        }
        (r.status().as_u16(), r.body_mut().read_to_string().unwrap_or_default())
    }
}

#[test]
fn remote_login_security_and_control() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("waveline-remote-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let music = dir.join("music");
    std::fs::create_dir_all(&music).unwrap();
    for (i, f) in [440, 550, 660].iter().enumerate() {
        std::fs::copy(tone(*f, 3.0, "flac"), music.join(format!("{i}.flac"))).unwrap();
    }
    let core = Core::open_with(
        dir.join("data"),
        Some(Backend::Null { format: AudioFormat { sample_rate: 44_100, channels: 2 }, realtime: true }),
    )
    .unwrap();
    let mut opts = ScanOptions::new(vec![music.clone()]);
    opts.min_duration_secs = 0.0;
    core.set_scan_options(&opts).unwrap();
    core.scan().unwrap();

    let info = core.start_remote(0).unwrap();
    assert_eq!(info.pin.len(), 6);
    assert!(info.urls.iter().any(|u| u.ends_with(&format!(":{}", info.port))));
    let mut c = Client::new(info.port);

    // The page loads without login and carries a strict CSP; the API doesn't.
    let (status, page) = c.get("/");
    assert_eq!(status, 200);
    assert!(page.contains("Waveline remote"));
    assert_eq!(c.get("/api/status").0, 401);

    // Cross-site style POST (no custom header) is refused before anything else.
    assert_eq!(c.post("/api/login", serde_json::json!({"pin": info.pin}), false).0, 403);

    // Wrong PINs lock logins for a minute, even with the right PIN afterwards.
    let wrong = if info.pin == "000000" { "111111" } else { "000000" };
    for _ in 0..4 {
        assert_eq!(c.post("/api/login", serde_json::json!({"pin": wrong}), true).0, 401);
    }
    assert_eq!(c.post("/api/login", serde_json::json!({"pin": wrong}), true).0, 401);
    assert_eq!(c.post("/api/login", serde_json::json!({"pin": info.pin}), true).0, 429);
    assert!(c.cookie.is_none());

    // A restart gives a new PIN and clears the lockout.
    let info = core.start_remote(0).unwrap();
    let mut c = Client::new(info.port);
    let (s, _) = c.post("/api/login", serde_json::json!({"pin": info.pin}), true);
    assert_eq!(s, 200);
    assert!(c.cookie.as_deref().unwrap().starts_with("wl="));

    // DNS rebinding: a request naming another host is refused even with a valid cookie.
    let r = c
        .agent
        .get(format!("{}/api/status", c.base))
        .header("Host", "evil.example:1234")
        .header("Cookie", c.cookie.as_deref().unwrap())
        .call()
        .unwrap();
    assert_eq!(r.status().as_u16(), 403);

    // Search, play, skip, volume.
    let (s, body) = c.get("/api/search?q=");
    assert_eq!(s, 200, "{body}");
    let ids: Vec<i64> = core
        .with_library(|l| l.track_query(waveline_core::library::db::TRACK_SELECT_PUB, []))
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(c.post("/api/command", serde_json::json!({"cmd": "play_tracks", "ids": ids}), true).0, 200);
    std::thread::sleep(Duration::from_millis(400));
    let (_, st) = c.get("/api/status");
    let st: serde_json::Value = serde_json::from_str(&st).unwrap();
    assert_eq!(st["state"], "playing");
    assert_eq!(st["queue_len"], 3);
    assert_eq!(c.post("/api/command", serde_json::json!({"cmd": "next"}), true).0, 200);
    assert_eq!(c.post("/api/command", serde_json::json!({"cmd": "volume", "value": 0.4}), true).0, 200);
    std::thread::sleep(Duration::from_millis(400));
    let s = core.status();
    assert_eq!(s.queue_index, Some(1));
    assert!((s.settings.volume - 0.4).abs() < 1e-6);
    assert_eq!(c.post("/api/command", serde_json::json!({"cmd": "pause"}), true).0, 200);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(core.status().state, PlaybackState::Paused);
    let (s, q) = c.get("/api/queue");
    assert_eq!(s, 200);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&q).unwrap().as_array().unwrap().len(), 3);
    assert_eq!(c.post("/api/command", serde_json::json!({"cmd": "format_disk"}), true).0, 400);

    // Stopping closes the port.
    core.stop_remote();
    assert!(core.remote_info().is_none());
    assert!(std::net::TcpStream::connect(("127.0.0.1", info.port)).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
