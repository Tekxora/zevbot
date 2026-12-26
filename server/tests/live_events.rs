//! The live event stream that the website and the phone app follow.
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Server {
    child: Child,
    directory: PathBuf,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn start() -> (Server, String) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let directory =
        std::env::temp_dir().join(format!("zev-events-test-{}-{port}", std::process::id()));
    let child = Command::new(env!("CARGO_BIN_EXE_botd"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .env("AUTH_PASSWORD", "test password")
        .env("DEFAULT_HARNESS", "pi")
        .env("SCREENS", "off")
        .env("ZEV_EVENTS_PING_SECONDS", "1")
        .env("DATA_DIR", directory.join("data"))
        .env("WORKSPACE_DIR", directory.join("workspace"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    (Server { child, directory }, format!("http://127.0.0.1:{port}"))
}

#[tokio::test]
async fn a_quiet_stream_sends_pings_the_page_can_see() {
    let (_server, base) = start();
    let client = reqwest::Client::new();
    for _ in 0..100 {
        if client.get(format!("{base}/healthz")).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut response = client
        .get(format!("{base}/api/events"))
        .basic_auth("owner", Some("test password"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["x-accel-buffering"], "no");
    let started = Instant::now();
    let mut seen = String::new();
    while started.elapsed() < Duration::from_secs(5) {
        let chunk = tokio::time::timeout(Duration::from_secs(5), response.chunk())
            .await
            .expect("the stream stays quiet for more than 5 seconds")
            .unwrap()
            .expect("the stream ended");
        seen.push_str(&String::from_utf8_lossy(&chunk));
        if seen.matches("event: ping").count() >= 2 {
            break;
        }
    }
    assert!(seen.matches("event: ping").count() >= 2, "{seen}");
    // An event without data is never dispatched by a browser.
    assert!(seen.contains("event: ping\ndata: 1\n"), "{seen}");
    assert!(!seen.contains("\n:\n"), "a comment keep-alive is invisible to the page: {seen}");
}
