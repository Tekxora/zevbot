//! Exercise the real HTTP boundary without providers, Google accounts or private data.
use reqwest::{Client, Method, StatusCode, header};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use totp_rs::{Builder, Secret};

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
struct Browser {
    client: Client,
    base: String,
    cookies: HashMap<String, String>,
}
impl Browser {
    async fn call(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.base))
            .header(header::ORIGIN, "https://console.invalid")
            .header(
                header::COOKIE,
                self.cookies
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("; "),
            );
        if let Some(value) = body {
            request = request.json(&value);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        for cookie in response.headers().get_all(header::SET_COOKIE) {
            let text = cookie.to_str().unwrap();
            assert!(text.contains("Secure") && text.contains("HttpOnly"));
            let (key, value) = text.split(';').next().unwrap().split_once('=').unwrap();
            self.cookies.insert(key.into(), value.into());
        }
        (status, response.json().await.unwrap_or(Value::Null))
    }
}
fn code(secret: &str, offset: i64) -> String {
    let step = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 30;
    Builder::new()
        .with_secret(Secret::try_from_base32(secret).unwrap())
        .build()
        .unwrap()
        .generate(((step as i64 + offset) as u64) * 30)
        .to_string()
}
#[tokio::test]
async fn owner_mfa_is_enforced_and_account_changes_revoke_sessions() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let directory =
        std::env::temp_dir().join(format!("zev-login-test-{}-{port}", std::process::id()));
    let child = Command::new(env!("CARGO_BIN_EXE_botd"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .env("AUTH_USERNAME", "owner")
        .env("AUTH_PASSWORD", "Initial test password")
        .env("ZEV_OWNER_LOGIN", "on")
        .env("ZEV_OWNER_ORIGIN", "https://console.invalid")
        .env("DEFAULT_HARNESS", "pi")
        .env("SCREENS", "off")
        .env("DATA_DIR", directory.join("data"))
        .env("WORKSPACE_DIR", directory.join("workspace"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _server = Server {
        child,
        directory: directory.clone(),
    };
    let mut browser = Browser {
        client: Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap(),
        base: format!("http://127.0.0.1:{port}"),
        cookies: HashMap::new(),
    };
    for _ in 0..100 {
        if browser
            .client
            .get(format!("{}/healthz", browser.base))
            .send()
            .await
            .is_ok()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        browser.call(Method::GET, "/api/state", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let basic = browser
        .client
        .get(format!("{}/api/state", browser.base))
        .basic_auth("owner", Some("Initial test password"))
        .send()
        .await
        .unwrap();
    assert_eq!(basic.status(), StatusCode::UNAUTHORIZED);
    let login = json!({"identifier":"owner","password":"Initial test password"});
    assert_eq!(
        browser
            .call(Method::POST, "/api/auth/login", Some(login.clone()))
            .await
            .1["setupRequired"],
        true
    );
    assert_eq!(
        browser.call(Method::GET, "/api/state", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        browser.call(Method::GET, "/api/auth/check", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let setup = browser
        .call(
            Method::POST,
            "/api/auth/setup",
            Some(json!({"password":"Initial test password"})),
        )
        .await
        .1;
    let secret = setup["secret"].as_str().unwrap();
    assert!(
        setup["qr"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    let confirmation = browser
        .call(
            Method::POST,
            "/api/auth/confirm",
            Some(json!({"code":code(secret,-1)})),
        )
        .await;
    assert_eq!(confirmation.0, StatusCode::OK);
    let recovery = confirmation.1["recoveryCodes"][0]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        browser.call(Method::GET, "/api/state", None).await.0,
        StatusCode::OK
    );
    assert_eq!(
        browser.call(Method::GET, "/api/auth/check", None).await.0,
        StatusCode::NO_CONTENT
    );
    let config = json!({"clientId":"example.apps.googleusercontent.com","clientSecret":"synthetic-client-secret","allowSending":false});
    assert_eq!(
        browser
            .call(Method::PUT, "/api/connections/gmail", Some(config))
            .await
            .0,
        StatusCode::OK
    );
    let status = browser
        .call(Method::GET, "/api/connections/gmail", None)
        .await
        .1;
    assert_eq!(status["configured"], true);
    assert_eq!(status["connected"], false);
    assert!(!status.to_string().contains("synthetic-client-secret"));
    let connection = browser
        .call(
            Method::POST,
            "/api/connections/gmail/connect",
            Some(json!({})),
        )
        .await
        .1;
    let url = reqwest::Url::parse(connection["url"].as_str().unwrap()).unwrap();
    let params: HashMap<_, _> = url.query_pairs().collect();
    assert_eq!(url.host_str(), Some("accounts.google.com"));
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(
        params["redirect_uri"],
        "https://console.invalid/oauth/gmail/callback"
    );
    assert!(!params["scope"].contains("gmail.send"));
    let callback = format!(
        "/oauth/gmail/callback?state={}&error=access_denied",
        params["state"]
    );
    assert_eq!(
        browser.call(Method::GET, &callback, None).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        browser.call(Method::GET, &callback, None).await.0,
        StatusCode::BAD_REQUEST
    );
    assert!(
        !std::fs::read_to_string(directory.join("data/gmail.json"))
            .unwrap()
            .contains("synthetic-client-secret")
    );
    browser
        .call(Method::POST, "/api/auth/logout", Some(json!({})))
        .await;
    assert_eq!(
        browser
            .call(Method::POST, "/api/auth/login", Some(login.clone()))
            .await
            .1["secondFactorRequired"],
        true
    );
    assert_eq!(
        browser.call(Method::GET, "/api/state", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        browser
            .call(
                Method::POST,
                "/api/auth/verify",
                Some(json!({"code":code(secret,0)}))
            )
            .await
            .0,
        StatusCode::OK
    );
    let mut other = Browser {
        client: browser.client.clone(),
        base: browser.base.clone(),
        cookies: HashMap::new(),
    };
    other
        .call(Method::POST, "/api/auth/login", Some(login.clone()))
        .await;
    assert_eq!(
        other
            .call(
                Method::POST,
                "/api/auth/verify",
                Some(json!({"code":code(secret,0)}))
            )
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let update = json!({"username":"updated","email":"owner@example.invalid","currentPassword":"Initial test password","password":"Updated test password","code":"wrong"});
    assert_eq!(
        browser
            .call(Method::PATCH, "/api/auth/account", Some(update.clone()))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let mut update = update;
    update["code"] = json!(code(secret, 1));
    assert_eq!(
        browser
            .call(Method::PATCH, "/api/auth/account", Some(update))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        browser.call(Method::GET, "/api/state", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        browser
            .call(Method::POST, "/api/auth/login", Some(login))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let login = json!({"identifier":"owner@example.invalid","password":"Updated test password"});
    browser
        .call(Method::POST, "/api/auth/login", Some(login.clone()))
        .await;
    assert_eq!(
        browser
            .call(
                Method::POST,
                "/api/auth/verify",
                Some(json!({"code":recovery}))
            )
            .await
            .0,
        StatusCode::OK
    );
    browser
        .call(Method::POST, "/api/auth/logout", Some(json!({})))
        .await;
    browser
        .call(Method::POST, "/api/auth/login", Some(login))
        .await;
    assert_eq!(
        browser
            .call(
                Method::POST,
                "/api/auth/verify",
                Some(json!({"code":recovery}))
            )
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert!(
        !std::fs::read_to_string(directory.join("data/owner.json"))
            .unwrap()
            .contains(secret)
    );
}
