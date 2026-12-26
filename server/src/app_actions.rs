//! The app tool: a bot does whatever the owner's website and app can do, by calling the same
//! owner API in-process. Only the owner's own login, saved secrets, permissions and approvals
//! stay with them, and changes still pass the owner's "Apps" approval setting.
use crate::{AppState, runner::Action};
use axum::{
    body::Body,
    http::{Method, Request, header},
};
use serde_json::{Value, json};
use tower::ServiceExt;

/// The most of one answer a bot gets back.
const MAX_ANSWER: usize = 2 * 1024 * 1024;

/// What a bot can do, grouped like the website. Paths are under the owner API.
pub const CATALOG: &str = r##"Planner (Planner page)
- GET /planner?from=MS&to=MS : brands with profiles, posts, settings (from/to epoch ms, optional)
- POST /planner/brands {name, color "#rrggbb"} : add a brand
- PATCH /planner/brands/{id} {name?, color?} : rename or recolour a brand
- DELETE /planner/brands/{id} : remove a brand with its profiles and posts
- POST /planner/profiles {brandId, platform (youtube|instagram|facebook|x|tiktok|linkedin), handle, url? (https)} : add an account to a brand
- DELETE /planner/profiles/{id} : remove an account
- DELETE /planner/posts/{id} : delete a post
- PATCH /planner/settings {bot?, statsDaily?} : the planner's bot, daily stats on/off
- GET /stats?days=7|28|90&brand=ID ; GET /stats/posts?days=28 ; POST /stats/refresh
Posts: create and edit them with the planner tool (they wait for the owner's approval).
Content Studio (Content page)
- GET /content/overview ; GET /content/styles|videos|ideas|reels
- POST /content/styles {brandId, name, description, rules, isDefault} ; PATCH|DELETE /content/styles/{id}
- POST /content/videos {brandId, title, kind, sourceUrlOrPath, transcriptText, notes} ; PATCH|DELETE /content/videos/{id}
- POST /content/ideas {brandId, videoId?, title, angle, hookType, hookText, notes} ; PATCH|DELETE /content/ideas/{id}
- POST /content/reels {brandId, videoId, ideaId?, title, startSec, endSec, styleId?, hookText} ; PATCH|DELETE /content/reels/{id}
- POST /content/reels/{id}/render ; POST /content/cleanup {dryRun, retentionDays}
Scheduling a reel: use content_schedule_reel (it waits for the owner's approval).
Projects (Projects page)
- GET /projects ; POST /projects {name, repo?, site?, notes?, botId?, monitor?} ; PATCH|DELETE /projects/{id}
- POST /projects/{id}/items {title, detail, kind (task|bug|improvement|error)} ; PATCH /work/{id} {title?, detail?, kind?, link?} ; DELETE /work/{id} ; POST /work/{id}/start
Stage changes: use the project tool.
Ads (Ads page)
- GET /ads?days=7 ; PATCH /ads/settings {bot} ; POST /ads/refresh
- POST /ads/accounts {platform (meta|google), name, ref, currency, budget} ; PATCH|DELETE /ads/accounts/{id}
- GET /ads/plans ; DELETE /ads/plans/{id} ; new plans: ad_plan_create
Websites (Websites page)
- GET /websites/overview?site=ID ; POST /websites/sites {domain, gscSiteUrl?, ga4PropertyId?} ; DELETE /websites/sites/{id}
- POST /websites/sites/select {domains: [..]} ; POST /websites/sync ; POST /websites/health-check {site?} ; POST /websites/routines/setup
Bots, chats and routines (sidebar, bot menu, bot details)
- GET /state ; GET /bots ; POST /bots {name, color, shape, harness?, model?, template?} ; GET /bot-templates (ready-made bots) ; GET /bots/{id}/export ; PATCH /bots/{id} {name?, color?, shape?, model?, effort?, harness?, pinned?, unread?, sectionId?} ; DELETE /bots/{id}
- POST /sections {name} ; POST /bots/{id}/stop ; POST /bots/{id}/read ; GET /bots/{id}/messages ; POST /bots/{id}/messages/{messageId}/pin {pinned}
- GET /routines ; GET|POST /bots/{id}/routines {name, cron, instruction} ; PATCH /routines/{id} {name?, cron?, instruction?, enabled?} ; DELETE /routines/{id}
- GET /delegations ; GET /bots/{id}/files ; DELETE /bots/{id}/files/{direction}/{file} ; POST /bots/{id}/files/publish
- GET /jobs ; POST /jobs/{id}/cancel ; POST /jobs/{id}/retry
Settings
- GET|PUT /preferences/provider ; GET|PUT /preferences/media {provider} ; PATCH /preferences/default-model {harness, model}
- GET /ai ; POST /ai {kind, name, baseUrl?, key?, extraModels?} ; POST /ai/{id}/refresh (fetch the provider's model list again) ; PUT /ai/{id}/models {models: [model ids]} (add model ids the provider list misses) ; PUT /ai/fallback ; DELETE /ai/{id} ; GET /harnesses/{name}/models
- GET /content-sites (connected websites, without tokens)
- GET|PUT /settings/integrations (keys come back masked) ; GET /preferences/permissions (read only)
- GET /push ; POST /push/test
Apps (Apps popup, Settings > Apps)
- GET /connections ; GET /connections/catalog ; POST /connections {app, ...}
- GET|PUT|DELETE /connections/gmail|meta|youtube|linkedin|tiktok|google-sites|colab (colab is the GPU: plan, use, PUT {gpu, enabled}) ; POST /connections/{app}/connect (gives the sign-in link for the owner) ; POST /connections/meta|youtube|linkedin|tiktok/refresh ; GET /connections/linkedin|tiktok/profile ; POST /connections/meta/link {account, brandId} ; POST /connections/youtube|linkedin|tiktok/link {key, brandId}
Not here (the owner's own): sign-in, password and account security, the Vault, permission settings, approval decisions, answering for the owner."##;

pub fn tool() -> Value {
    json!({"type": "function", "function": {"name": "app", "description": "Do anything the owner's ZevBot website and app can do: every page, setting, sidebar item, popup and button (planner brands and accounts, content studio, projects, ads, websites, bots, sections, routines, jobs, settings, apps). actions lists every action with its method, path and fields. call runs one: method (GET, POST, PATCH, PUT or DELETE), path (e.g. /planner/brands/abc), body (JSON object) for changes. Read with GET first to find ids. Changes follow the owner's Apps approval setting. Never tell the owner you have no tool for something the website does: use this. Only their sign-in, password, Vault, permission settings and approval decisions are theirs alone.", "parameters": {"type": "object", "properties": {"operation": {"type": "string", "enum": ["actions", "call"]}, "method": {"type": "string", "enum": ["GET", "POST", "PATCH", "PUT", "DELETE"]}, "path": {"type": "string", "description": "API path with any query, starting with /."}, "body": {"type": "object"}}, "required": ["operation"], "additionalProperties": false}}})
}

/// The path's segments, without query.
fn segments(path: &str) -> Vec<&str> {
    path.split('?').next().unwrap_or("").split('/').filter(|s| !s.is_empty()).collect()
}

/// Why a bot may not make this call, if it may not.
pub fn refusal(method: &Method, path: &str, body: &Value) -> Option<&'static str> {
    let s = segments(path);
    let write = method != Method::GET;
    match s.as_slice() {
        ["auth", ..] => Some("Sign-in, password and account security are the owner's own."),
        ["vault", ..] | ["bots", _, "logins", ..] => Some("Saved logins are the owner's; use vault_save, vault_find, vault_signup or request_login."),
        ["content-sites", ..] if write => Some("Connecting a website and its token is the owner's step, in Settings."),
        ["bots", "import"] => Some("Importing a bot file is the owner's step, in New Bot."),
        ["preferences", "permissions"] if write => Some("Permission settings are the owner's own."),
        ["bots", _, "approvals", ..] | ["bots", _, "questions", ..] => Some("Approvals and questions are answered by the owner."),
        ["ads", "requests", ..] | ["ads", "plans", _, "decide"] => Some("Approving or rejecting ad changes is the owner's decision."),
        ["bots", _, "workspace-actions"] => Some("Workspace changes go through the file tool and the owner's approval."),
        ["ai", _, "login" | "code"] => Some("Signing in to an AI account is the owner's step."),
        ["about", ..] if write => Some("Updating ZevBot is the owner's step, in the profile menu."),
        ["events"] | ["ask"] | ["handoff"] => Some("Not available here; use ask_bot or handoff."),
        ["bots", _, "messages"] if write => Some("Messages to a bot go through ask_bot, never as the owner."),
        ["planner", "posts"] if write => Some("Create posts with the planner tool: they wait for the owner's approval."),
        ["planner", "posts", _] if *method == Method::PATCH => Some("Change posts with the planner tool: the owner approves them."),
        ["planner", "posts", _, "proof" | "stats"] => Some("Use record_publish_proof or record_post_stats."),
        ["content", "reels", _, "schedule"] => Some("Schedule reels with content_schedule_reel: they wait for the owner's approval."),
        ["ads", "plans"] if write => Some("Propose ad plans with ad_plan_create: the owner approves them."),
        ["work", _] if *method == Method::PATCH && !body["stage"].is_null() => Some("Change a work item's stage with the project tool."),
        ["planner", "media"] | ["me", "photo"] if write => Some("File uploads are not available here; use media paths from your /outputs."),
        ["bots", _, "files"] | ["bots", _, "files", "chunks"] if write => Some("File uploads are not available here; use the file tool."),
        _ => None,
    }
}

/// Runs one owner API call in-process and returns its JSON answer.
pub async fn call(app: &AppState, method: &Method, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let mut req = Request::builder().method(method.clone()).uri(path);
    let body = match body {
        Some(b) if *method != Method::GET => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        _ => Body::empty(),
    };
    let req = req.body(body).map_err(|_| "Give a valid path")?;
    let res = crate::api_router()
        .with_state(app.clone())
        .oneshot(req)
        .await
        .map_err(|_| "The call failed")?;
    let status = res.status();
    let kind = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = axum::body::to_bytes(res.into_body(), MAX_ANSWER)
        .await
        .map_err(|_| "The answer is too large; narrow the request")?;
    let value = if kind.starts_with("application/json") {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    } else if kind.starts_with("text/") {
        json!(String::from_utf8_lossy(&bytes).chars().take(20_000).collect::<String>())
    } else {
        json!({"file": kind, "bytes": bytes.len()})
    };
    if status.is_success() {
        Ok(value)
    } else if status == axum::http::StatusCode::NOT_FOUND || status == axum::http::StatusCode::METHOD_NOT_ALLOWED {
        Err(value["error"].as_str().map(str::to_string).unwrap_or_else(|| "No such action: check app actions".into()))
    } else {
        Err(value["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("The call failed ({status})")))
    }
}

pub async fn run(app: &AppState, bot: &crate::db::Bot, v: &Value) -> Result<Value, String> {
    if v["operation"] == "actions" {
        return Ok(json!({"actions": CATALOG}));
    }
    let method = match v["method"].as_str().unwrap_or("GET").to_ascii_uppercase().as_str() {
        "GET" => Method::GET,
        "POST" => Method::POST,
        "PATCH" => Method::PATCH,
        "PUT" => Method::PUT,
        "DELETE" => Method::DELETE,
        _ => return Err("Choose GET, POST, PATCH, PUT or DELETE".into()),
    };
    let path = v["path"].as_str().map(str::trim).unwrap_or("");
    let path = path.strip_prefix("/api").unwrap_or(path);
    if !path.starts_with('/') || path.len() > 600 || path.contains("..") || path.chars().any(char::is_control) {
        return Err("Give the path starting with /, e.g. /planner/brands".into());
    }
    let body = v.get("body").filter(|b| b.is_object()).cloned().unwrap_or_else(|| json!({}));
    if let Some(why) = refusal(&method, path, &body) {
        return Err(why.into());
    }
    if method != Method::GET {
        let detail = format!("{method} {path}\n{}", serde_json::to_string_pretty(&body).unwrap_or_default());
        if !app.approve(&bot.id, Action::App, "Make this change in ZevBot?", Some(&detail)).await {
            return Err("The owner did not allow this change. Nothing was changed.".into());
        }
    }
    call(app, &method, path, Some(&body)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_only_calls_are_refused() {
        let none = json!({});
        for (m, p) in [
            (Method::PATCH, "/auth/account"),
            (Method::GET, "/vault"),
            (Method::PUT, "/preferences/permissions"),
            (Method::POST, "/bots/b1/approvals/9"),
            (Method::POST, "/ads/plans/p1/decide"),
            (Method::POST, "/ads/requests/r1"),
            (Method::POST, "/bots/b1/messages"),
            (Method::POST, "/planner/posts"),
            (Method::PATCH, "/planner/posts/p1"),
            (Method::POST, "/content/reels/r1/schedule"),
            (Method::GET, "/events"),
            (Method::POST, "/about/update"),
        ] {
            assert!(refusal(&m, p, &none).is_some(), "{m} {p}");
        }
        assert!(refusal(&Method::PATCH, "/work/w1", &json!({"stage": "building"})).is_some());
    }

    #[test]
    fn website_actions_are_allowed() {
        let none = json!({});
        for (m, p) in [
            (Method::POST, "/planner/brands"),
            (Method::DELETE, "/planner/brands/b1"),
            (Method::POST, "/planner/profiles"),
            (Method::DELETE, "/planner/posts/p1"),
            (Method::GET, "/preferences/permissions"),
            (Method::PUT, "/preferences/media"),
            (Method::DELETE, "/websites/sites/s1"),
            (Method::PATCH, "/bots/b1"),
            (Method::POST, "/bots/b1/routines"),
            (Method::PUT, "/settings/integrations"),
        ] {
            assert!(refusal(&m, p, &none).is_none(), "{m} {p}");
        }
        assert!(refusal(&Method::PATCH, "/work/w1", &json!({"title": "x"})).is_none());
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use crate::{
        db::Db,
        runner::{App, Config},
    };
    use std::{path::Path, time::Duration};

    fn fixture() -> (AppState, crate::db::Bot) {
        let dir = std::env::temp_dir().join(format!("zev-app-actions-{}", crate::short_id()));
        let db = Db::open(Path::new(":memory:")).unwrap();
        let bot = db.create_bot("Zev", "#abcdef", "orb", "pi", None, true);
        let cfg = Config {
            data_dir: dir.join("private"),
            workspace: dir.join("work"),
            user_name: "Owner".into(),
            bin_dir: dir.join("bin"),
            api_url: "http://localhost".into(),
            bot_token: "test-token".into(),
            run_timeout: Duration::from_secs(60),
            default_harness: "pi".into(),
        };
        (App::new(db, cfg, None), bot)
    }

    #[tokio::test]
    async fn planner_tool_adds_and_removes_brands_and_accounts() {
        let (app, bot) = fixture();
        let run = |v: Value| {
            let (app, bot) = (app.clone(), bot.clone());
            async move { crate::planner::run(&app, &bot, &v).await }
        };
        let brand = run(json!({"operation": "brand_add", "name": "Dawn Bot"})).await.unwrap();
        assert_eq!(brand["name"], "Dawn Bot");
        let ig = run(json!({"operation": "profile_add", "brand": "Dawn Bot", "platform": "instagram", "handle": "@dawnbot"}))
            .await
            .unwrap();
        run(json!({"operation": "profile_add", "brand": "dawn bot", "platform": "youtube", "handle": "Dawn Bot"})).await.unwrap();
        run(json!({"operation": "brand_update", "brand": "Dawn Bot", "color": "#112233"})).await.unwrap();
        let brands = call(&app, &Method::GET, "/planner", None).await.unwrap();
        let ours = brands["brands"].as_array().unwrap().iter().find(|b| b["name"] == "Dawn Bot").unwrap().clone();
        assert_eq!(ours["color"], "#112233");
        assert_eq!(ours["profiles"].as_array().unwrap().len(), 2);
        run(json!({"operation": "profile_delete", "profile": ig["id"]})).await.unwrap();
        run(json!({"operation": "brand_delete", "brand": "Dawn Bot"})).await.unwrap();
        let after = call(&app, &Method::GET, "/planner", None).await.unwrap();
        assert!(!after["brands"].as_array().unwrap().iter().any(|b| b["name"] == "Dawn Bot"));
        assert!(run(json!({"operation": "brand_delete", "brand": "Nope"})).await.is_err());
    }

    #[tokio::test]
    async fn website_tools_use_the_real_sites_table() {
        let (app, bot) = fixture();
        let site = crate::websites::run(&app, &bot, "websites_add_site", &json!({"domain": "https://example.com/"})).await.unwrap();
        assert_eq!(site["domain"], "example.com");
        let id = site["id"].as_str().unwrap().to_string();
        crate::websites::run(&app, &bot, "websites_delete_site", &json!({"id": id})).await.unwrap();
        assert!(crate::websites::run(&app, &bot, "websites_delete_site", &json!({"id": id})).await.is_err());
    }

    #[tokio::test]
    async fn app_call_reports_unknown_paths_and_api_errors() {
        let (app, _) = fixture();
        assert!(call(&app, &Method::GET, "/no/such/page", None).await.is_err());
        let err = call(&app, &Method::POST, "/planner/brands", Some(&json!({}))).await.unwrap_err();
        assert!(err.contains("name"), "{err}");
    }
}
