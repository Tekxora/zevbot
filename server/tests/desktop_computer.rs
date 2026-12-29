//! The owner's own computer, from the server's side: a desktop agent connects, gets actions and
//! answers them, and only the owner may steer it.
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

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

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

async fn agent(port: u16) -> Socket {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/api/desktop/connect")).await.unwrap();
    let register = json!({
        "type": "register", "node_id": "mac-1", "hostname": "Test Mac", "os": "macos", "arch": "x86_64",
        "agent_version": "0.1.0", "capabilities": [], "policy": {},
    });
    ws.send(Message::Text(register.to_string().into())).await.unwrap();
    ws
}

/// Answers the next action and returns what it was.
async fn answer(ws: &mut Socket, data: Value) -> Value {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.unwrap().unwrap().unwrap();
        let Message::Text(text) = frame else { continue };
        let msg: Value = serde_json::from_str(&text).unwrap();
        if msg["type"] != "execute" {
            continue;
        }
        let reply = json!({ "type": "action_result", "request_id": msg["request_id"], "ok": true, "data": data });
        ws.send(Message::Text(reply.to_string().into())).await.unwrap();
        return msg["action"].clone();
    }
}

#[tokio::test]
async fn a_desktop_connects_and_obeys_only_the_owner() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let directory = std::env::temp_dir().join(format!("zev-desktop-test-{}-{port}", std::process::id()));
    let child = Command::new(env!("CARGO_BIN_EXE_botd"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .env("DEFAULT_HARNESS", "pi")
        .env("SCREENS", "off")
        .env("DATA_DIR", directory.join("data"))
        .env("WORKSPACE_DIR", directory.join("workspace"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _server = Server { child, directory: directory.clone() };
    let http = Client::builder().timeout(Duration::from_secs(15)).build().unwrap();
    let base = format!("http://127.0.0.1:{port}/api/desktop");
    let mut up = false;
    for _ in 0..100 {
        if http.get(format!("{base}/nodes")).send().await.is_ok() {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(up, "the server did not start");
    let count = || async {
        let v: Value = http.get(format!("{base}/nodes")).send().await.unwrap().json().await.unwrap();
        v["nodes"].as_array().map_or(0, Vec::len)
    };

    let first = agent(port).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(count().await, 1);

    // The same computer connects again before its old connection ends: the new one stays.
    let mut second = agent(port).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(first);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(count().await, 1);

    let body = json!({ "action": { "action": "file_list", "path": "/tmp" }, "approved_by_user": true });
    let send = http.post(format!("{base}/execute")).json(&body).send();
    let (reply, action) = tokio::join!(send, answer(&mut second, json!({ "entries": ["a"] })));
    assert_eq!(action["path"], "/tmp");
    let reply: Value = reply.unwrap().json().await.unwrap();
    assert_eq!(reply["data"]["entries"][0], "a");

    // A bot's own token may neither run an action here nor loosen the owner's settings.
    for request in [http.post(format!("{base}/execute")).json(&body), http.put(format!("{base}/policy")).json(&json!({ "always_allow_all": true }))] {
        let status = request.header("Authorization", "Bearer some-bot").send().await.unwrap().status();
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    drop(second);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(count().await, 0);
}
