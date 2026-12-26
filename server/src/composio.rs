//! Connected apps through the owner's own Composio account. The project API key is saved in
//! Settings, APIs and stays on the server; ZevBot ships none. Without a key, the server's own
//! `composio login` is used when there is one; without either this is off.
use reqwest::Method;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

const BASE: &str = "https://backend.composio.dev/api/v3.1";
/// Every connection made here belongs to this one user of the owner's Composio project.
const USER: &str = "zevbot";
const OUTPUT_MAX: usize = 128_000;
pub const NO_KEY: &str = "Composio is not set up: the owner adds their own Composio API key in Settings, APIs & Integrations";

pub struct Composio {
    base: String,
    key: String,
    http: reqwest::Client,
    /// Calls go through the signed-in Composio program instead of a project key.
    cli: bool,
}

/// Whether the server's user is signed in to the Composio program.
fn cli_login() -> bool {
    let file = Path::new(&std::env::var_os("HOME").unwrap_or_default()).join(".composio/user_data.json");
    let user: Value = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    user["api_key"].as_str().is_some_and(|k| !k.is_empty()) && crate::screen::on_path("composio")
}

fn cli_command(args: &[&str]) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("composio");
    c.env_clear();
    for name in ["HOME", "PATH"] {
        c.env(name, std::env::var_os(name).unwrap_or_default());
    }
    c.args(args);
    c
}

async fn cli(args: &[&str]) -> Result<(String, String), String> {
    let mut c = cli_command(args);
    c.stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(20), c.output()).await.ok().and_then(Result::ok);
    let out = out.filter(|o| o.status.success()).ok_or("Composio did not answer")?;
    Ok((String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into()))
}

/// The sign-in page among the words the program printed.
fn sign_in_url(text: &str) -> Option<String> {
    text.split_whitespace()
        .filter_map(|part| reqwest::Url::parse(part.trim_matches(['"', '\'', '`', ',', '(', ')'])).ok())
        .find(|url| {
            url.scheme() == "https"
                && url.host_str().is_some_and(|h| {
                    ["composio.dev", "composio.com", "composio.io"].iter().any(|d| h == *d || h.ends_with(&format!(".{d}")))
                })
        })
        .map(Into::into)
}

/// The program's app list and connections, in the shapes of the API.
fn cli_toolkits(list: &Value) -> Vec<Value> {
    let app = |t: &Value| json!({"slug": t["slug"], "name": t["name"], "no_auth": t["is_no_auth"], "meta": {"description": t["description"], "tools_count": t["tools_count"]}});
    list.as_array().into_iter().flatten().map(app).collect()
}

fn cli_accounts(list: &Value) -> Vec<Value> {
    let apps = list.as_object().into_iter().flatten();
    apps.flat_map(|(slug, all)| {
        let active = all.as_array().into_iter().flatten().filter(|a| a["status"] == "ACTIVE");
        active.map(move |a| json!({"id": a["id"], "status": "ACTIVE", "toolkit": {"slug": slug}}))
    })
    .collect()
}

fn slug(s: &str) -> bool {
    !s.is_empty() && s.len() <= 160 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// How an app without a Composio-made sign-in can still be connected: its own key, typed by the
/// owner on Composio's page.
fn own_key_scheme(toolkit: &Value) -> Option<&str> {
    toolkit["auth_config_details"]
        .as_array()?
        .iter()
        .filter_map(|d| d["mode"].as_str())
        .find(|m| ["API_KEY", "BEARER_TOKEN", "BASIC"].contains(m))
}

impl Composio {
    pub fn new(data: &Path) -> Result<Self, String> {
        match crate::integrations::composio_api_key(data) {
            Some(key) => Self::at(BASE, &key),
            None if cli_login() => Ok(Self { cli: true, ..Self::at(BASE, "")? }),
            None => Err(NO_KEY.into()),
        }
    }

    fn at(base: &str, key: &str) -> Result<Self, String> {
        // No redirects: the key goes to Composio and nowhere else.
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "HTTP client unavailable")?;
        Ok(Self { base: base.into(), key: key.into(), http, cli: false })
    }

    async fn call(&self, method: Method, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<Value, String> {
        let mut request = self.http.request(method, format!("{}{path}", self.base)).header("x-api-key", &self.key).query(query);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|_| "Composio did not answer")?;
        let status = response.status();
        let v: Value = response.json().await.unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(v);
        }
        if status.as_u16() == 401 {
            return Err("Composio refused the API key. Check it in Settings, APIs & Integrations".into());
        }
        let why: String = v["error"]["message"].as_str().unwrap_or("no reason given").chars().take(300).collect();
        Err(format!("Composio error {}: {why}", status.as_u16()))
    }

    /// Follows `next_cursor` and gives every item.
    async fn all(&self, path: &str, query: &[(&str, &str)], pages: usize) -> Result<Vec<Value>, String> {
        let (mut items, mut cursor) = (Vec::new(), String::new());
        for _ in 0..pages {
            let mut q = query.to_vec();
            if !cursor.is_empty() {
                q.push(("cursor", &cursor));
            }
            let v = self.call(Method::GET, path, &q, None).await?;
            items.extend(v["items"].as_array().cloned().unwrap_or_default());
            match v["next_cursor"].as_str().filter(|c| !c.is_empty()) {
                Some(next) => cursor = next.to_string(),
                None => break,
            }
        }
        Ok(items)
    }

    pub async fn toolkits(&self, search: &str) -> Result<Vec<Value>, String> {
        if self.cli {
            let mut args = vec!["dev", "toolkits", "list", "--limit", "1000"];
            if !search.is_empty() {
                args.extend(["--query", search]);
            }
            let list = serde_json::from_str(&cli(&args).await?.0).map_err(|_| "Composio did not return its apps")?;
            return Ok(cli_toolkits(&list));
        }
        let mut query = vec![("limit", "1000")];
        if !search.is_empty() {
            query.push(("search", search));
        }
        self.all("/toolkits", &query, 3).await
    }

    /// The connected accounts, newest first.
    pub async fn accounts(&self) -> Result<Vec<Value>, String> {
        if self.cli {
            let list = serde_json::from_str(&cli(&["connections", "list"]).await?.0).map_err(|_| "Composio did not return its connections")?;
            return Ok(cli_accounts(&list));
        }
        let query = [("user_ids", USER), ("statuses", "ACTIVE"), ("limit", "100"), ("order_by", "created_at"), ("order_direction", "desc")];
        self.all("/connected_accounts", &query, 5).await
    }

    /// Where the owner signs in to an app.
    pub async fn link(&self, toolkit: &str) -> Result<String, String> {
        if !slug(toolkit) {
            return Err("Enter a valid Composio toolkit slug".into());
        }
        if self.cli {
            let (out, err) = cli(&["link", toolkit, "--no-wait", "--no-browser"]).await?;
            return sign_in_url(&format!("{out} {err}")).ok_or_else(|| "Composio did not return an authorization URL".into());
        }
        let known = self.all("/auth_configs", &[("toolkit_slug", toolkit), ("limit", "50")], 1).await?;
        let ready = known.iter().find(|c| c["status"] != "DISABLED").and_then(|c| c["id"].as_str()).map(str::to_string);
        let config = match ready {
            Some(id) => id,
            None => self.auth_config(toolkit).await?,
        };
        let v = self.call(Method::POST, "/connected_accounts/link", &[], Some(json!({"auth_config_id": config, "user_id": USER}))).await?;
        v["redirect_url"].as_str().filter(|u| u.starts_with("https://")).map(str::to_string).ok_or_else(|| "Composio did not return an authorization URL".into())
    }

    async fn auth_config(&self, toolkit: &str) -> Result<String, String> {
        let about = self.call(Method::GET, &format!("/toolkits/{toolkit}"), &[], None).await?;
        let auth = if about["composio_managed_auth_schemes"].as_array().is_some_and(|s| !s.is_empty()) {
            json!({"type": "use_composio_managed_auth"})
        } else if let Some(scheme) = own_key_scheme(&about) {
            json!({"type": "use_custom_auth", "authScheme": scheme, "credentials": {}})
        } else {
            return Err("This app needs your own OAuth app. Add an auth config for it in your Composio dashboard, then connect it here".into());
        };
        let v = self.call(Method::POST, "/auth_configs", &[], Some(json!({"toolkit": {"slug": toolkit}, "auth_config": auth}))).await?;
        v["auth_config"]["id"].as_str().map(str::to_string).ok_or_else(|| "Composio did not make a sign-in for this app".into())
    }

    /// The inputs a tool takes.
    pub async fn schema(&self, tool: &str) -> Result<String, String> {
        if !slug(tool) {
            return Err("Invalid Composio tool slug".into());
        }
        if self.cli {
            return crate::broker::captured(cli_command(&["execute", tool, "--get-schema"]), 120).await;
        }
        let v = self.call(Method::GET, &format!("/tools/{tool}"), &[("version", "latest")], None).await?;
        Ok(short(&json!({"slug": v["slug"], "description": v["description"], "input": v["input_parameters"]})))
    }

    pub async fn execute(&self, tool: &str, arguments: Value) -> Result<String, String> {
        if !slug(tool) {
            return Err("Invalid Composio tool slug".into());
        }
        if self.cli {
            return crate::broker::captured(cli_command(&["execute", tool, "-d", &arguments.to_string()]), 120).await;
        }
        let v = self.call(Method::POST, &format!("/tools/execute/{tool}"), &[], Some(json!({"user_id": USER, "version": "latest", "arguments": arguments}))).await?;
        Ok(short(&json!({"successful": v["successful"], "error": v["error"], "data": v["data"]})))
    }
}

fn short(v: &Value) -> String {
    let text = v.to_string();
    if text.len() <= OUTPUT_MAX {
        return text;
    }
    let cut: String = text.chars().take(OUTPUT_MAX / 2).collect();
    format!("{cut}\n[cut here: the answer is too long; ask for less]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, http::{HeaderMap, StatusCode}, routing::{get, post}};

    async fn server() -> String {
        let router = Router::new()
            .route("/toolkits", get(|headers: HeaderMap| async move {
                if headers.get("x-api-key").is_none_or(|k| k != "ak_good") {
                    return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": "Invalid API key"}})));
                }
                (StatusCode::OK, Json(json!({"items": [{"slug": "slack"}], "next_cursor": null})))
            }))
            .route("/toolkits/{slug}", get(|axum::extract::Path(slug): axum::extract::Path<String>| async move {
                Json(match slug.as_str() {
                    "slack" => json!({"composio_managed_auth_schemes": ["OAUTH2"]}),
                    "elevenlabs" => json!({"composio_managed_auth_schemes": [], "auth_config_details": [{"mode": "API_KEY"}]}),
                    _ => json!({"composio_managed_auth_schemes": [], "auth_config_details": [{"mode": "OAUTH2"}]}),
                })
            }))
            .route("/auth_configs", get(|| async { Json(json!({"items": []})) }).post(|Json(v): Json<Value>| async move {
                Json(json!({"auth_config": {"id": format!("ac_{}", v["auth_config"]["type"].as_str().unwrap())}}))
            }))
            .route("/connected_accounts/link", post(|Json(v): Json<Value>| async move {
                Json(json!({"redirect_url": format!("https://connect.example/{}/{}", v["auth_config_id"].as_str().unwrap(), v["user_id"].as_str().unwrap())}))
            }))
            .route("/tools/execute/{tool}", post(|Json(v): Json<Value>| async move { Json(json!({"successful": true, "error": null, "data": v["arguments"]})) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        address
    }

    #[tokio::test]
    async fn the_owners_key_lists_connects_and_runs_apps() {
        let base = server().await;
        let c = Composio::at(&base, "ak_good").unwrap();
        assert_eq!(c.toolkits("").await.unwrap()[0]["slug"], "slack");
        assert_eq!(c.link("slack").await.unwrap(), "https://connect.example/ac_use_composio_managed_auth/zevbot");
        assert_eq!(c.link("elevenlabs").await.unwrap(), "https://connect.example/ac_use_custom_auth/zevbot");
        assert!(c.link("ownoauth").await.unwrap_err().contains("Composio dashboard"));
        assert!(c.link("../x").await.is_err());
        assert!(c.execute("SLACK_SEND", json!({"text": "hi"})).await.unwrap().contains("\"text\":\"hi\""));
        assert!(c.execute("a/b", json!({})).await.is_err());
        assert!(Composio::at(&base, "ak_bad").unwrap().toolkits("").await.unwrap_err().contains("refused the API key"));
    }

    #[test]
    fn the_signed_in_program_answers_in_the_shapes_of_the_api() {
        let apps = cli_toolkits(&json!([{"slug": "elevenlabs", "name": "ElevenLabs", "description": "Voices", "tools_count": 3, "is_no_auth": false}]));
        assert_eq!(apps[0]["meta"]["tools_count"], 3);
        assert_eq!(apps[0]["no_auth"], false);
        let on = cli_accounts(&json!({"elevenlabs": [{"id": "ca_1", "status": "ACTIVE"}, {"id": "ca_2", "status": "EXPIRED"}], "slack": []}));
        assert_eq!(on, vec![json!({"id": "ca_1", "status": "ACTIVE", "toolkit": {"slug": "elevenlabs"}})]);
        assert_eq!(sign_in_url("Open: \"https://connect.composio.dev/link/x\"").as_deref(), Some("https://connect.composio.dev/link/x"));
        assert_eq!(sign_in_url("https://composio.dev.example.com/x http://composio.dev/x"), None);
    }

    #[test]
    fn without_a_key_nothing_is_connected() {
        let dir = std::env::temp_dir().join(format!("zev-composio-{}", crate::short_id()));
        if cli_login() {
            return;
        }
        assert_eq!(Composio::new(&dir).err().as_deref(), Some(NO_KEY));
    }
}
