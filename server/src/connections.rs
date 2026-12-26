//! Owner-facing connection status, and signing in to apps through the owner's own Composio key.

use crate::{Res, bad, owner_request};
use axum::{Json, http::HeaderMap};
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::process::Command;

async fn command(bin: &str, args: &[&str]) -> Option<std::process::Output> {
    tokio::time::timeout(
        Duration::from_secs(20),
        Command::new(bin)
            .args(args)
            .env_remove(crate::adapters::provider::KEY_ENV)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()
}

pub async fn list(axum::extract::State(app): axum::extract::State<crate::AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let composio = crate::composio::Composio::new(&app.cfg.data_dir);
    let (accounts, github) = tokio::join!(
        async {
            match &composio {
                Ok(c) => c.accounts().await.ok(),
                Err(_) => None,
            }
        },
        command("gh", &["api", "user", "--silent"]),
    );
    let apps = accounts.map(|all| {
        let mut active = std::collections::BTreeMap::<String, usize>::new();
        for toolkit in all.iter().filter_map(|a| a["toolkit"]["slug"].as_str()) {
            *active.entry(toolkit.to_string()).or_default() += 1;
        }
        active.into_iter().map(|(toolkit, active)| json!({ "toolkit": toolkit, "active": active })).collect::<Vec<_>>()
    });
    Ok(Json(json!({
        "composio": apps,
        "composioKey": composio.is_ok(),
        "github": github.map(|out| out.status.success()),
        "gmail": crate::gmail::connected(&app.cfg.data_dir),
        "meta": crate::meta::connected(&app.cfg.data_dir),
        "youtube": crate::youtube::connected(&app.cfg.data_dir),
        "google_colab": crate::colab::connected(&app.cfg.data_dir),
        "linkedin": crate::linkedin::connected(&app.cfg.data_dir),
        "tiktok": crate::tiktok::connected(&app.cfg.data_dir),
        "google_sites": crate::websites::connected(&app.cfg.data_dir),
    })))
}

#[derive(serde::Deserialize)]
pub struct CatalogQuery {
    #[serde(default)]
    q: String,
}

pub async fn catalog(
    axum::extract::State(app): axum::extract::State<crate::AppState>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<CatalogQuery>,
) -> Res {
    owner_request(&headers)?;
    let q = query.q.trim();
    if q.len() > 120 {
        return Err(bad("Search is too long"));
    }
    let toolkits = crate::composio::Composio::new(&app.cfg.data_dir).map_err(bad)?.toolkits(q).await.map_err(bad)?;
    let apps: Vec<_> = toolkits
        .iter()
        .filter_map(|app| {
            let id = app["slug"].as_str()?;
            if !valid_slug(id) || matches!(id, "github" | "gmail") {
                return None;
            }
            Some(json!({
                "id": id,
                "name": app["name"].as_str()?,
                "description": app["meta"]["description"].as_str().unwrap_or(""),
                "noAuth": app["no_auth"] == true,
                "tools": app["meta"]["tools_count"].as_u64(),
            }))
        })
        .collect();
    Ok(Json(json!(apps)))
}

fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 64
        && slug
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

pub async fn link(
    axum::extract::State(app): axum::extract::State<crate::AppState>,
    headers: HeaderMap,
    Json(value): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    let toolkit = value["toolkit"]
        .as_str()
        .map(str::trim)
        .filter(|s| valid_slug(s))
        .ok_or_else(|| bad("Enter a valid Composio toolkit slug"))?;
    if matches!(toolkit, "gmail" | "github") {
        return Err(bad("Gmail and GitHub use direct connections"));
    }
    let url = crate::composio::Composio::new(&app.cfg.data_dir).map_err(bad)?.link(toolkit).await.map_err(bad)?;
    Ok(Json(json!({ "url": url })))
}

pub async fn gmail(
    axum::extract::State(app): axum::extract::State<crate::AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Res {
    use axum::http::{StatusCode, header};
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "));
    if !token.is_some_and(|token| crate::same(token.as_bytes(), app.cfg.bot_token.as_bytes())) {
        return Err(crate::ApiError(
            StatusCode::FORBIDDEN,
            "Use botctl from a bot run".into(),
        ));
    }
    let response = crate::gmail::execute(&app.cfg.data_dir, &body).await.map_err(bad)?;
    Ok(Json(response))
}
