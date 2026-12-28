//! The web app, compiled into the program, and the stream that keeps open pages current. With
//! WEB_DIR set, its pages come from that folder instead, so a change shows without a build.

use crate::{AppState, env, owner_auth};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const SCRIPT: &str = "text/javascript; charset=utf-8";

macro_rules! files {
    ($($name:literal: $kind:expr),+ $(,)?) => {
        [$(($name, $kind, include_bytes!(concat!("../../web/", $name)).as_slice())),+]
    };
}

type File = (&'static str, &'static str, &'static [u8]);

/// The app itself. A page keeps these until the build changes.
const APP: [File; 8] = files! {
    "index.html": HTML, "styles.css": CSS,
    "boot.js": SCRIPT, "app.js": SCRIPT, "workspace.js": SCRIPT, "avatars.js": SCRIPT,
    "about.js": SCRIPT, "live-call.js": SCRIPT,
};
/// What a browser asks for by itself, for installing the app and for notifications.
const AROUND: [File; 5] = files! {
    "sw.js": SCRIPT, "manifest.webmanifest": "application/manifest+json",
    "icon.svg": "image/svg+xml", "icon-192.png": "image/png", "icon-512.png": "image/png",
};
const LOGIN: [File; 3] = files! { "entry.html": HTML, "entry.css": CSS, "entry.js": SCRIPT };
const REPORT: [File; 3] = files! { "report.html": HTML, "report.css": CSS, "report.js": SCRIPT };

static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();

pub fn serve_from(folder: Option<PathBuf>) {
    let _ = FOLDER.set(folder);
}

fn find(files: &[File], name: &str) -> Option<File> {
    files.iter().copied().find(|(file, ..)| *file == name)
}

/// Any address that is not an API: a file of the web app, or nothing.
pub async fn file(headers: HeaderMap, address: Uri) -> Response {
    let mut name = address.path().trim_start_matches('/');
    if owner_auth::enabled() {
        if name.is_empty() {
            if owner_auth::authorized(&headers, false) {
                return Redirect::to("/app").into_response();
            }
            name = "entry.html";
        }
        if let Some((_, kind, body)) = find(&LOGIN, name) {
            return ([(header::CONTENT_TYPE, kind)], body).into_response();
        }
    }
    if let Some((_, kind, body)) = find(&AROUND, name) {
        return ([(header::CONTENT_TYPE, kind)], body).into_response();
    }
    if matches!(name, "" | "app") {
        name = "index.html";
    }
    let Some((name, kind, built_in)) = find(&APP, name) else {
        return (StatusCode::NOT_FOUND, "There is no such page.").into_response();
    };
    let body = match FOLDER.get().and_then(Option::as_ref) {
        Some(folder) => tokio::fs::read(folder.join(name)).await.unwrap_or_default(),
        // Each file's address carries this build, so a browser can keep it until the next one.
        None if name == "index.html" => {
            String::from_utf8_lossy(built_in).replace("?v=dev", &format!("?v={}", build())).into_bytes()
        }
        None => built_in.to_vec(),
    };
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

/// A fingerprint of the web app compiled into this binary; it changes whenever the page does.
pub fn build() -> &'static str {
    static BUILD: OnceLock<String> = OnceLock::new();
    BUILD.get_or_init(|| {
        use sha2::{Digest, Sha256};
        let mut all = Sha256::new();
        for (_, _, body) in APP.iter().chain(&AROUND[..1]).chain(&REPORT) {
            all.update(body);
        }
        format!("{:x}", all.finalize())[..16].to_owned()
    })
}

/// The live stream of an open page. It carries every change on the server as it happens.
pub async fn events(State(app): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    // The first event says which web app this server serves, so a page left open across a deploy
    // reloads into the new code instead of running the old one forever. It also puts bytes on
    // the wire at once, so the page can tell a working stream from one that never delivers.
    let hello = Event::default().event("hello").data(json!({ "build": build() }).to_string());
    let session = owner_auth::session_id(&headers);
    let signed_in = move || !owner_auth::enabled() || session.as_deref().is_some_and(|id| owner_auth::authorized_id(id, true));
    let changes = BroadcastStream::new(app.tx.subscribe()).take_while(move |_| signed_in()).map(|change| {
        // A page too slow to keep up has missed changes: it is told to load everything again.
        Event::default().data(change.unwrap_or_else(|_missed| json!({"type": "resync"}).to_string()))
    });
    let stream = tokio_stream::once(hello).chain(changes).map(Ok::<_, Infallible>);
    let passed_on_at_once = [("cache-control", "no-cache, no-store, no-transform"), ("x-accel-buffering", "no")];
    (passed_on_at_once, Sse::new(stream).keep_alive(ping()))
}

/// A named `ping` event on a quiet stream. Comment keep-alives never reach the page, so it could
/// not tell a quiet stream from a dead one (a phone app resumed from the background, a network
/// change); with real events it reconnects after missing a few pings.
fn ping() -> KeepAlive {
    let seconds = env("ZEV_EVENTS_PING_SECONDS", "").parse().unwrap_or(15).max(1);
    // Browsers drop events without data, so the ping carries some.
    KeepAlive::new().interval(Duration::from_secs(seconds)).event(Event::default().event("ping").data("1"))
}
