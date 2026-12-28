//! Connected models and quota-only failover. Tools stay in the trusted broker.
use crate::{
    AppState, Res,
    adapters::{self, AgentEvent, ModelError, ModelOption, Sampling},
    bad, owner_request, vault,
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path as FilePath, PathBuf},
};
static CONFIG: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
#[derive(Clone, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub base_url: String,
    pub key: String,
    pub models: Vec<String>,
}
pub fn directory(data: &FilePath) -> PathBuf {
    data.join("ai")
}
fn load(data: &FilePath) -> Result<Vec<Connection>, String> {
    let path = directory(data).join("providers.json");
    if !path.exists() {
        return Ok(vec![]);
    }
    let sealed =
        serde_json::from_slice(&std::fs::read(path).map_err(|_| "Cannot load AI connections")?)
            .map_err(|_| "Invalid AI configuration")?;
    serde_json::from_slice(&vault::unseal(data, "ai-providers", &sealed)?)
        .map_err(|_| "Invalid AI connections".into())
}
pub(crate) fn save(data: &FilePath, connections: &[Connection]) -> Result<(), String> {
    std::fs::create_dir_all(directory(data)).map_err(|_| "Cannot create AI settings")?;
    let value = vault::seal(
        data,
        "ai-providers",
        &serde_json::to_vec(connections).map_err(|_| "Invalid AI configuration")?,
    )?;
    vault::private_write(
        &directory(data).join("providers.json"),
        &serde_json::to_vec(&value).map_err(|_| "Invalid AI configuration")?,
    )?;
    sync_pi_provider(data)
}
fn legacy(data: &FilePath) -> Option<Connection> {
    let p = adapters::provider::current(data)?;
    Some(Connection {
        id: "zev-custom".into(),
        name: "Custom API".into(),
        kind: "openai".into(),
        base_url: p["baseUrl"].as_str()?.into(),
        key: std::env::var(adapters::provider::KEY_ENV).ok()?,
        models: p["models"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
    })
}
pub fn providers(data: &FilePath) -> Result<Vec<Connection>, String> {
    if directory(data).join("providers.json").exists() {
        load(data)
    } else {
        Ok(legacy(data).into_iter().collect())
    }
}
/// Accounts connected through their own command line program.
const ACCOUNTS: [&str; 3] = ["codex", "claude", adapters::antigravity::ID];
pub fn models(data: &FilePath) -> Vec<ModelOption> {
    let mut result = Vec::new();
    let extra = extra_models(data);
    for c in providers(data).unwrap_or_default() {
        let mut ids = c.models.clone();
        for id in extra.get(&c.id).into_iter().flatten() {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        result.extend(ids.iter().map(|id| ModelOption {
            id: format!("{}/{id}", c.id),
            label: format!("{id} · {}", c.name),
            efforts: vec![],
            aliases: vec![],
        }));
    }
    for kind in ACCOUNTS {
        let provider = match kind { "codex" => "Codex", "claude" => "Claude", _ => "Antigravity" };
        result.extend(
            adapters::cli_model::cached_models(data, kind)
                .into_iter()
                .map(|mut m| {
                    m.id = format!("{kind}/{}", m.id);
                    m.aliases = m.aliases.into_iter().map(|a| format!("{kind}/{a}")).collect();
                    if !m.label.to_ascii_lowercase().contains(&provider.to_ascii_lowercase()) {
                        m.label = format!("{} · {}", m.label, provider);
                    }
                    m
                }),
        );
    }
    result
}
/// Model ids the owner typed in for a connection. The provider's catalog can lag behind new
/// models, so these stay offered across catalog refreshes. Not secret: ids only, never keys.
fn extra_path(data: &FilePath) -> PathBuf {
    directory(data).join("extra-models.json")
}
pub fn extra_models(data: &FilePath) -> BTreeMap<String, Vec<String>> {
    std::fs::read(extra_path(data))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
fn save_extra_models(data: &FilePath, all: &BTreeMap<String, Vec<String>>) -> Result<(), String> {
    std::fs::create_dir_all(directory(data)).map_err(|_| "Cannot create AI settings")?;
    std::fs::write(
        extra_path(data),
        serde_json::to_vec(all).map_err(|_| "Invalid model list")?,
    )
    .map_err(|_| "Cannot save the model list")?;
    sync_pi_provider(data)
}
fn offered_ids(data: &FilePath, connection: &Connection) -> Vec<String> {
    let mut ids = connection.models.clone();
    for id in extra_models(data).get(&connection.id).into_iter().flatten() {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids
}
/// Pi reads Custom API models from `pi-provider/models.json` (`PI_CODING_AGENT_DIR`).
/// The Settings catalog lives in `ai/providers.json`. Keep the Pi file in step whenever
/// that catalog changes, including after a refresh that found a new model.
pub fn sync_pi_provider(data: &FilePath) -> Result<(), String> {
    if !directory(data).join("providers.json").exists() {
        return Ok(());
    }
    let list = providers(data)?;
    if let Some(connection) = list
        .iter()
        .find(|c| c.id == adapters::provider::PROVIDER_ID)
    {
        adapters::provider::write_catalog(
            data,
            &connection.base_url,
            &connection.kind,
            &offered_ids(data, connection),
        )
        .map_err(str::to_string)?;
    } else {
        adapters::provider::clear_catalog(data);
    }
    Ok(())
}
/// A Pi bot can use this Custom API model when it is in the live Settings catalog.
/// Also refreshes Pi's `models.json` so a run started after a model refresh sees it.
pub fn pi_custom_model_ready(data: &FilePath, model: &str) -> bool {
    let _ = sync_pi_provider(data);
    model.starts_with("zev-custom/") && models(data).iter().any(|m| m.id == model)
}
/// After the legacy Custom API form rewrites `pi-provider/models.json`, copy that catalog
/// into `ai/providers.json` when the connected-AI list already exists.
pub async fn adopt_legacy_catalog(data: &FilePath) -> Result<(), String> {
    if !directory(data).join("providers.json").exists() {
        return Ok(());
    }
    let Some(legacy) = legacy(data) else {
        return Ok(());
    };
    let _guard = CONFIG.lock().await;
    let mut list = providers(data)?;
    if let Some(connection) = list
        .iter_mut()
        .find(|c| c.id == adapters::provider::PROVIDER_ID)
    {
        connection.base_url = legacy.base_url;
        connection.models = legacy.models;
        if connection.key.is_empty() {
            connection.key = legacy.key;
        }
        save(data, &list)?;
    }
    Ok(())
}
/// Typed model ids from a list or a comma/space separated string.
pub(crate) fn parse_model_ids(v: &Value) -> Result<Vec<String>, String> {
    let raw: Vec<String> = match v {
        Value::Null => return Ok(vec![]),
        Value::String(s) => s
            .split(|c: char| c == ',' || c.is_whitespace())
            .map(str::to_string)
            .collect(),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => return Err("Model IDs must be text".into()),
    };
    let mut ids: Vec<String> = Vec::new();
    for id in raw.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if id.len() > 200 || id.chars().any(|c| c.is_control()) {
            return Err(format!("Model ID is not valid: {id}"));
        }
        if !ids.iter().any(|x| x == id) {
            ids.push(id.to_string());
        }
    }
    if ids.len() > 50 {
        return Err("Add at most fifty model IDs".into());
    }
    Ok(ids)
}
/// Fetches a connection's model catalog again, so models the provider added later show up.
pub async fn refresh_connection(data: &FilePath, id: &str) -> Result<usize, String> {
    let (base, key, kind) = {
        let list = providers(data)?;
        let c = list
            .iter()
            .find(|c| c.id == id)
            .ok_or("AI connection not found")?;
        (c.base_url.clone(), c.key.clone(), c.kind.clone())
    };
    let ids = adapters::provider::discover(&base, &key, &kind).await?;
    let _guard = CONFIG.lock().await;
    let mut list = providers(data)?;
    let Some(c) = list.iter_mut().find(|c| c.id == id) else {
        return Err("AI connection not found".into());
    };
    if c.base_url != base || c.key != key {
        return Ok(c.models.len());
    }
    c.models = ids;
    let count = c.models.len();
    save(data, &list)?;
    Ok(count)
}
/// Every API connection, now and then: a new model appears without the owner reconnecting.
pub fn start_refresh(app: AppState) {
    if let Err(e) = sync_pi_provider(&app.cfg.data_dir) {
        eprintln!("Custom API Pi catalog sync: {e}");
    }
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(90)).await;
        loop {
            let ids: Vec<String> = providers(&app.cfg.data_dir)
                .unwrap_or_default()
                .into_iter()
                .map(|c| c.id)
                .collect();
            for id in ids {
                if let Err(e) = refresh_connection(&app.cfg.data_dir, &id).await {
                    eprintln!("AI catalog refresh for {id}: {e}");
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
        }
    });
}
/// Refresh models: accounts by their CLI, API connections by their catalog.
pub async fn refresh(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Res {
    if ACCOUNTS.contains(&id.as_str()) {
        return adapters::cli_model::refresh_models(State(app), headers, Path(id)).await;
    }
    owner_request(&headers)?;
    refresh_connection(&app.cfg.data_dir, &id)
        .await
        .map_err(bad)?;
    Ok(Json(json!({"models":models(&app.cfg.data_dir)})))
}
/// Adds or replaces the model ids the owner typed in for one API connection.
pub async fn set_extra_models(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(v): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    if !providers(&app.cfg.data_dir).map_err(bad)?.iter().any(|c| c.id == id) {
        return Err(bad("AI connection not found"));
    }
    let ids = parse_model_ids(&v["models"]).map_err(bad)?;
    let _guard = CONFIG.lock().await;
    let mut all = extra_models(&app.cfg.data_dir);
    if ids.is_empty() {
        all.remove(&id);
    } else {
        all.insert(id, ids);
    }
    save_extra_models(&app.cfg.data_dir, &all).map_err(bad)?;
    Ok(Json(json!({"models":models(&app.cfg.data_dir)})))
}
pub async fn list(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let extra = extra_models(&app.cfg.data_dir);
    let mut rows=providers(&app.cfg.data_dir).map_err(bad)?.iter().map(|c|{let typed=extra.get(&c.id).cloned().unwrap_or_default();let count=c.models.len()+typed.iter().filter(|m|!c.models.contains(m)).count();json!({"id":c.id,"name":c.name,"kind":c.kind,"baseUrl":c.base_url,"connected":true,"modelCount":count,"extraModels":typed})}).collect::<Vec<_>>();
    for kind in ACCOUNTS {
        rows.push(adapters::cli_model::status(&app.cfg.data_dir, kind).await);
    }
    Ok(Json(
        json!({"connections":rows,"models":models(&app.cfg.data_dir),"fallback":fallback(&app),"cooldowns":cooldowns(&app),"tokens":serde_json::from_str::<Value>(&app.db.permission("ai_token_usage","{}")).unwrap_or(json!({}))}),
    ))
}
pub async fn configure(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(v): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    let _guard = CONFIG.lock().await;
    let mut list = providers(&app.cfg.data_dir).map_err(bad)?;
    let id = v["id"]
        .as_str()
        .filter(|id| list.iter().any(|c| c.id == *id))
        .map(str::to_string)
        .unwrap_or_else(|| format!("api-{}", crate::short_id()));
    let previous = list.iter().find(|c| c.id == id);
    let name = v["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 60)
        .ok_or_else(|| bad("Enter an AI connection name"))?;
    let kind = v["kind"]
        .as_str()
        .filter(|k| matches!(*k, "openai" | "anthropic"))
        .ok_or_else(|| bad("Choose an API protocol"))?;
    let base = v["baseUrl"]
        .as_str()
        .unwrap_or("")
        .trim()
        .trim_end_matches('/');
    let url = reqwest::Url::parse(base).map_err(|_| bad("Enter an HTTPS API base URL"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(bad(
            "Use an HTTPS API base without credentials or query parameters",
        ));
    }
    let key = v["key"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| previous.map(|c| c.key.clone()))
        .filter(|s| s.len() <= 8192)
        .ok_or_else(|| bad("Enter an API key"))?;
    if previous.is_some_and(|c| c.base_url != base || c.kind != kind)
        && v["key"].as_str().is_none_or(str::is_empty)
    {
        return Err(bad(
            "Enter the API key again when changing its endpoint or protocol",
        ));
    }
    let typed = if v.get("extraModels").is_some() {
        Some(parse_model_ids(&v["extraModels"]).map_err(bad)?)
    } else {
        None
    };
    let ids = adapters::provider::discover(base, &key, kind)
        .await
        .map_err(bad)?;
    let c = Connection {
        id: id.clone(),
        name: name.into(),
        kind: kind.into(),
        base_url: base.into(),
        key,
        models: ids,
    };
    list.retain(|c| c.id != id);
    if list.len() >= 16 {
        return Err(bad("At most sixteen API connections are supported"));
    }
    list.push(c);
    save(&app.cfg.data_dir, &list).map_err(bad)?;
    if let Some(typed) = typed {
        let mut all = extra_models(&app.cfg.data_dir);
        if typed.is_empty() {
            all.remove(&id);
        } else {
            all.insert(id.clone(), typed);
        }
        save_extra_models(&app.cfg.data_dir, &all).map_err(bad)?;
    }
    Ok(Json(json!({"id":id,"models":models(&app.cfg.data_dir)})))
}
pub async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Res {
    owner_request(&headers)?;
    let _guard = CONFIG.lock().await;
    let prefix = format!("{id}/");
    if app
        .db
        .bots()
        .iter()
        .any(|b| b.model.as_ref().is_some_and(|m| m.starts_with(&prefix)))
        || app
            .db
            .default_model()
            .and_then(|(_, m)| m)
            .is_some_and(|m| m.starts_with(&prefix))
        || fallback(&app).models.iter().any(|m| m.starts_with(&prefix))
    {
        return Err(bad(
            "Select other models in bots, defaults and fallback before disconnecting this AI",
        ));
    }
    if ACCOUNTS.contains(&id.as_str()) {
        adapters::cli_model::disconnect(&app.cfg.data_dir, &id)
            .await
            .map_err(bad)?;
    } else {
        let mut list = providers(&app.cfg.data_dir).map_err(bad)?;
        if !list.iter().any(|c| c.id == id) {
            return Err(bad("AI connection not found"));
        }
        list.retain(|c| c.id != id);
        save(&app.cfg.data_dir, &list).map_err(bad)?;
        let mut all = extra_models(&app.cfg.data_dir);
        if all.remove(&id).is_some() {
            save_extra_models(&app.cfg.data_dir, &all).map_err(bad)?;
        }
    }
    Ok(Json(json!({"ok":true})))
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Fallback {
    pub enabled: bool,
    pub models: Vec<String>,
}
pub fn fallback(app: &crate::runner::App) -> Fallback {
    serde_json::from_str(&app.db.permission("ai_fallback", "{}")).unwrap_or_default()
}
pub async fn set_fallback(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(mut v): Json<Fallback>,
) -> Res {
    owner_request(&headers)?;
    if v.models.len() > 12 {
        return Err(bad("Use at most twelve fallback models"));
    }
    let available = models(&app.cfg.data_dir);
    let mut seen = std::collections::HashSet::new();
    v.models.retain(|m| seen.insert(m.clone()));
    if v.enabled && v.models.is_empty() {
        return Err(bad("Add a fallback model first"));
    }
    if v.models
        .iter()
        .any(|id| !available.iter().any(|m| &m.id == id))
    {
        return Err(bad("Choose models from connected AIs"));
    }
    app.db
        .set_permission("ai_fallback", &serde_json::to_string(&v).unwrap())
        .map_err(|_| bad("Could not save fallback order"))?;
    Ok(Json(json!(v)))
}
fn scope(model: &str) -> &str {
    if model.starts_with("codex/") {
        "codex"
    } else if model.starts_with("claude/") {
        "claude"
    } else {
        // Antigravity too: its groups of models have separate limits, so another one may answer.
        model
    }
}
fn cooldowns(app: &crate::runner::App) -> BTreeMap<String, u64> {
    serde_json::from_str(&app.db.permission("ai_cooldowns", "{}")).unwrap_or_default()
}
/// Waits before asking again after an empty reply or a dropped connection.
const RETRY_BACKOFF: [std::time::Duration; 2] = [
    std::time::Duration::from_secs(2),
    std::time::Duration::from_secs(5),
];
/// Added to the last retry after empty replies.
const REPLY_NOW: &str = "Your previous reply was empty. Reply now: call the next tool, or give a short answer.";
pub struct Route {
    preferred: String,
    active: String,
    failed: Vec<String>,
}
impl Route {
    /// The model answering now.
    pub fn active(&self) -> &str {
        &self.active
    }
    pub fn new(model: String) -> Self {
        Self {
            preferred: model.clone(),
            active: model,
            failed: vec![],
        }
    }
    #[cfg(test)]
    pub async fn complete(
        &mut self,
        app: &crate::runner::App,
        history: &[Value],
        tools: &[Value],
        effort: Option<&str>,
        emit: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<Value, ModelError> {
        self.complete_with(app, history, tools, effort, &Sampling::default(), emit)
            .await
    }
    /// Like `complete`, but an empty reply or a dropped connection is asked again, up to
    /// `RETRY_BACKOFF.len()` times after a short wait. The last retry reminds the model to answer.
    /// Returns the reply and how many retries it took.
    pub async fn complete_retrying(
        &mut self,
        app: &crate::runner::App,
        history: &[Value],
        tools: &[Value],
        effort: Option<&str>,
        sampling: &Sampling,
        emit: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<(Value, usize), ModelError> {
        self.retrying(app, history, tools, effort, sampling, &RETRY_BACKOFF, emit)
            .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn retrying(
        &mut self,
        app: &crate::runner::App,
        history: &[Value],
        tools: &[Value],
        effort: Option<&str>,
        sampling: &Sampling,
        backoff: &[std::time::Duration],
        emit: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<(Value, usize), ModelError> {
        let mut retries = 0;
        loop {
            let reminded;
            let request: &[Value] = if retries > 0 && retries == backoff.len() {
                reminded = [history, &[json!({"role":"user","content":REPLY_NOW})]].concat();
                &reminded
            } else {
                history
            };
            match self
                .complete_with(app, request, tools, effort, sampling, emit)
                .await
            {
                Err(e) if e.transient() && retries < backoff.len() => {
                    tokio::time::sleep(backoff[retries]).await;
                    retries += 1;
                }
                result => {
                    return match result {
                        Ok(reply) => Ok((reply, retries)),
                        Err(mut e) => {
                            e.retries = retries;
                            Err(e)
                        }
                    };
                }
            }
        }
    }
    pub async fn complete_with(
        &mut self,
        app: &crate::runner::App,
        history: &[Value],
        tools: &[Value],
        effort: Option<&str>,
        sampling: &Sampling,
        emit: &mut (impl FnMut(AgentEvent) + Send),
    ) -> Result<Value, ModelError> {
        let config = fallback(app);
        let mut candidates = vec![self.active.clone()];
        if config.enabled {
            candidates.extend(config.models.iter().filter(|m| *m != &self.active).cloned());
        }
        let mut last: ModelError = "No available model in the fallback order".into();
        for id in candidates {
            if self.failed.contains(&id) {
                continue;
            }
            if config.enabled
                && cooldowns(app)
                    .get(scope(&id))
                    .is_some_and(|t| *t > crate::owner_auth::now())
            {
                continue;
            }
            emit(AgentEvent::ActiveModel(id.clone()));
            let mut input = 0u64;
            let mut output = 0u64;
            let response = complete(
                &app.cfg.data_dir,
                &id,
                history,
                tools,
                effort,
                sampling,
                &mut |event| {
                    if let AgentEvent::Tokens {
                        input: i,
                        output: o,
                    } = &event
                    {
                        input = input.saturating_add(*i);
                        output = output.saturating_add(*o);
                    }
                    emit(event);
                },
            )
            .await;
            if input > 0 || output > 0 {
                let _guard = CONFIG.lock().await;
                let mut usage: Value =
                    serde_json::from_str(&app.db.permission("ai_token_usage", "{}"))
                        .unwrap_or(json!({}));
                let row = &mut usage[&id];
                let i = row["input"].as_u64().unwrap_or(0).saturating_add(input);
                let o = row["output"].as_u64().unwrap_or(0).saturating_add(output);
                *row = json!({"input":i,"output":o});
                let _ = app.db.set_permission("ai_token_usage", &usage.to_string());
            }
            match response {
                Ok(mut message) => {
                    let repaired = crate::dsml::repair(&mut message);
                    if repaired > 0 {
                        message["_zev_repaired"] = json!(repaired);
                    }
                    message["_zev_source"] = json!(id);
                    self.active = id;
                    return Ok(message);
                }
                Err(e) if e.limited && config.enabled => {
                    emit(AgentEvent::ResetDraft);
                    self.failed.push(id.clone());
                    let _guard = CONFIG.lock().await;
                    let mut c = cooldowns(app);
                    c.retain(|_, t| *t > crate::owner_auth::now());
                    c.insert(
                        scope(&id).into(),
                        e.resets_at
                            .unwrap_or_else(|| crate::owner_auth::now() + 60)
                            .clamp(
                                crate::owner_auth::now() + 1,
                                crate::owner_auth::now() + 604800,
                            ),
                    );
                    let _ = app
                        .db
                        .set_permission("ai_cooldowns", &serde_json::to_string(&c).unwrap());
                    last = e;
                }
                Err(e) => return Err(e),
            }
        }
        last.message = format!(
            "{} All configured fallback models are unavailable. Your preferred model remains {}.",
            last.message, self.preferred
        );
        Err(last)
    }
}
async fn complete(
    data: &FilePath,
    id: &str,
    history: &[Value],
    tools: &[Value],
    effort: Option<&str>,
    sampling: &Sampling,
    emit: &mut (impl FnMut(AgentEvent) + Send),
) -> Result<Value, ModelError> {
    let mut history: Vec<Value> = history
        .iter()
        .map(|m| {
            let mut m = m.clone();
            let own = m["_zev_source"] == id;
            if let Some(o) = m.as_object_mut() {
                o.remove("_zev_source");
                o.remove("_zev_finish");
                o.remove("_zev_first_ms");
                o.remove("_zev_cached");
                o.remove("_zev_repaired");
                o.remove("_zev_more");
                if !own {
                    o.remove("reasoning_content");
                }
            }
            m
        })
        .collect();
    let (connection, model) = id.split_once('/').ok_or("Choose a connected model")?;
    // A Claude session takes images; the one-shot structured CLI calls do not.
    let claude_session = connection == "claude" && !tools.is_empty() && adapters::claude_session::enabled();
    if !crate::vision::enabled_for(id) || matches!(connection, "codex" | adapters::antigravity::ID) || (connection == "claude" && !claude_session) {
        crate::vision::strip(&mut history);
    }
    match send(data, connection, model, &history, tools, effort, sampling, emit).await {
        Err(e) if e.rejected && crate::vision::has_images(&history) => {
            // Providers without image support reject the request; continue in text. Vision is
            // turned off only for this specific provider/model when the text-only request succeeds.
            crate::vision::strip(&mut history);
            let result = send(data, connection, model, &history, tools, effort, sampling, emit).await;
            if result.is_ok() {
                crate::vision::disable_for(id);
            }
            result
        }
        result => result,
    }
}
#[allow(clippy::too_many_arguments)]
async fn send(
    data: &FilePath,
    connection: &str,
    model: &str,
    history: &[Value],
    tools: &[Value],
    effort: Option<&str>,
    sampling: &Sampling,
    emit: &mut (impl FnMut(AgentEvent) + Send),
) -> Result<Value, ModelError> {
    if ACCOUNTS.contains(&connection) {
        return adapters::cli_model::completion(
            data, connection, model, history, tools, effort, emit,
        )
        .await;
    }
    let c = providers(data)?
        .into_iter()
        .find(|c| c.id == connection && offered_ids(data, c).iter().any(|m| m == model))
        .ok_or("The selected AI model is no longer connected")?;
    if c.kind == "anthropic" {
        adapters::provider::anthropic_completion(
            &c.base_url,
            &c.key,
            model,
            history,
            tools,
            sampling,
            emit,
        )
        .await
    } else {
        adapters::provider::completion_at(&c.base_url, &c.key, model, history, tools, sampling, emit)
            .await
    }
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    pub(crate) fn app(dir: &FilePath) -> AppState {
        std::fs::create_dir_all(dir).unwrap();
        crate::runner::App::new(
            crate::db::Db::open(FilePath::new(":memory:")).unwrap(),
            crate::runner::Config {
                data_dir: dir.into(),
                workspace: dir.join("workspace"),
                user_name: "Owner".into(),
                bin_dir: dir.join("bin"),
                api_url: "http://localhost".into(),
                bot_token: "test".into(),
                run_timeout: std::time::Duration::from_secs(60),
                default_harness: "pi".into(),
            },
            None,
        )
    }
    #[tokio::test]
    async fn quota_fallback_preserves_history_and_never_replays_tools() {
        let hits = Arc::new(AtomicUsize::new(0));
        let copy = hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router=axum::Router::new().route("/chat/completions",axum::routing::post(move |Json(v):Json<Value>|{let hits=copy.clone();async move{
            hits.fetch_add(1,Ordering::SeqCst);
            assert_eq!(v["messages"][2]["content"],"verified action already completed");
            if v["model"]=="quota"{return (axum::http::StatusCode::TOO_MANY_REQUESTS,Json(json!({"error":"quota"})));}
            if v["model"]=="denied"{return (axum::http::StatusCode::UNAUTHORIZED,Json(json!({"error":"auth"})));}
            (axum::http::StatusCode::OK,Json(json!({"choices":[{"message":{"role":"assistant","content":"Continuing from the verified result."}}]})))
        }}));
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let dir = std::env::temp_dir().join(format!("zev-ai-test-{}", crate::short_id()));
        let app = app(&dir);
        save(
            &dir,
            &[Connection {
                id: "test".into(),
                name: "Test".into(),
                kind: "openai".into(),
                base_url: base,
                key: "test-key".into(),
                models: vec!["quota".into(), "ready".into(), "denied".into()],
            }],
        )
        .unwrap();
        app.db
            .set_permission(
                "ai_fallback",
                &json!({"enabled":true,"models":["test/ready"]}).to_string(),
            )
            .unwrap();
        let history = vec![
            json!({"role":"user","content":"Original task"}),
            json!({"role":"assistant","content":"","tool_calls":[{"id":"done","type":"function","function":{"name":"shell","arguments":"{}"}}]}),
            json!({"role":"tool","tool_call_id":"done","content":"verified action already completed"}),
        ];
        let mut route = Route::new("test/quota".into());
        let mut events = vec![];
        let reply = route
            .complete(&app, &history, &[], None, &mut |e| events.push(e))
            .await
            .unwrap();
        assert_eq!(reply["content"], "Continuing from the verified result.");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert!(events.iter().any(|e| matches!(e, AgentEvent::ResetDraft)));
        assert_eq!(route.preferred, "test/quota");
        let mut fresh = Route::new("test/quota".into());
        fresh
            .complete(&app, &history, &[], None, &mut |_| {})
            .await
            .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        let mut denied = Route::new("test/denied".into());
        assert!(
            !denied
                .complete(&app, &history, &[], None, &mut |_| {})
                .await
                .unwrap_err()
                .limited
        );
        assert_eq!(hits.load(Ordering::SeqCst), 4);
        app.db.set_permission("ai_cooldowns", "{}").unwrap();
        let mut reset = Route::new("test/quota".into());
        reset
            .complete(&app, &history, &[], None, &mut |_| {})
            .await
            .unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 6);
        task.abort();
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test]
    async fn empty_replies_are_asked_again_and_the_last_try_is_reminded() {
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (copy, log) = (hits.clone(), seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new().route(
            "/chat/completions",
            axum::routing::post(move |Json(v): Json<Value>| {
                let (hits, log) = (copy.clone(), log.clone());
                async move {
                    let n = hits.fetch_add(1, Ordering::SeqCst);
                    let last = v["messages"].as_array().unwrap().last().unwrap().clone();
                    log.lock().unwrap().push((v["max_tokens"].clone(), last["content"] == REPLY_NOW));
                    let content = if n < 2 { "" } else { "Done." };
                    Json(json!({"choices":[{"message":{"role":"assistant","content":content},"finish_reason":"stop"}]}))
                }
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let dir = std::env::temp_dir().join(format!("zev-ai-test-{}", crate::short_id()));
        let app = app(&dir);
        save(
            &dir,
            &[Connection {
                id: "test".into(),
                name: "Test".into(),
                kind: "openai".into(),
                base_url: base,
                key: "test-key".into(),
                models: vec!["flaky".into()],
            }],
        )
        .unwrap();
        let history = [json!({"role":"user","content":"Review this"})];
        let sampling = Sampling {
            max_tokens: 6000,
            ..Sampling::default()
        };
        let fast = [std::time::Duration::from_millis(1); 2];
        let (reply, retries) = Route::new("test/flaky".into())
            .retrying(&app, &history, &[], None, &sampling, &fast, &mut |_| {})
            .await
            .unwrap();
        assert_eq!((reply["content"].as_str(), retries), (Some("Done."), 2));
        assert_eq!(reply["_zev_finish"], "stop");
        assert_eq!(
            *seen.lock().unwrap(),
            [(json!(6000), false), (json!(6000), false), (json!(6000), true)],
            "only the last retry is reminded"
        );
        hits.store(0, Ordering::SeqCst);
        let err = Route::new("test/flaky".into())
            .retrying(&app, &history, &[], None, &sampling, &fast[..1], &mut |_| {})
            .await
            .unwrap_err();
        assert!(err.message.contains("finish_reason: stop"), "{}", err.message);
        assert_eq!(err.retries, 1, "the failed call keeps its retry count");
        assert_eq!(err.finish_reason, "stop");
        assert_eq!(hits.load(Ordering::SeqCst), 2, "one retry, then the error");
        task.abort();
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test]
    async fn images_rejected_by_the_provider_are_retried_as_text() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new().route(
            "/chat/completions",
            axum::routing::post(|Json(v): Json<Value>| async move {
                if v["messages"].to_string().contains("image_url") {
                    return (
                        axum::http::StatusCode::BAD_REQUEST,
                        Json(json!({"error":"no images"})),
                    );
                }
                let seen = v["messages"][0]["content"].clone();
                (
                    axum::http::StatusCode::OK,
                    Json(json!({"choices":[{"message":{"role":"assistant","content":seen}}]})),
                )
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let dir = std::env::temp_dir().join(format!("zev-ai-test-{}", crate::short_id()));
        let app = app(&dir);
        save(
            &dir,
            &[Connection {
                id: "test".into(),
                name: "Test".into(),
                kind: "openai".into(),
                base_url: base,
                key: "test-key".into(),
                models: vec!["text-only".into()],
            }],
        )
        .unwrap();
        let image = crate::vision::part("image/png", b"png").unwrap();
        let history = [crate::vision::message("What is this?", vec![image])];
        let reply = Route::new("test/text-only".into())
            .complete(&app, &history, &[], None, &mut |_| {})
            .await
            .unwrap();
        let text = reply["content"].as_str().unwrap();
        assert!(
            text.starts_with("What is this?\n[image not shown"),
            "{text}"
        );
        assert!(!crate::vision::enabled_for("test/text-only"));
        assert!(crate::vision::enabled_for("test/other-vision-model"));
        task.abort();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn refresh_finds_new_and_paged_models_and_keeps_typed_ids() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new().route(
            "/models",
            axum::routing::get(
                |axum::extract::Query(q): axum::extract::Query<BTreeMap<String, String>>| async move {
                    if q.get("after").map(String::as_str) == Some("old-model") {
                        Json(json!({"data":[{"id":"deepseek-ai/deepseek-v4.1-flash-1214"}],"has_more":false}))
                    } else {
                        Json(json!({"data":[{"id":"old-model"}],"has_more":true}))
                    }
                },
            ),
        );
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let dir = std::env::temp_dir().join(format!("zev-ai-test-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        save(
            &dir,
            &[Connection {
                id: "deploy".into(),
                name: "Deploy".into(),
                kind: "openai".into(),
                base_url: base,
                key: "test-key".into(),
                models: vec!["old-model".into()],
            }],
        )
        .unwrap();
        assert_eq!(refresh_connection(&dir, "deploy").await.unwrap(), 2);
        let ids: Vec<String> = models(&dir).into_iter().map(|m| m.id).collect();
        assert!(ids.contains(&"deploy/deepseek-ai/deepseek-v4.1-flash-1214".to_string()));
        let mut typed = BTreeMap::new();
        typed.insert("deploy".to_string(), parse_model_ids(&json!("brand-new-model, old-model")).unwrap());
        save_extra_models(&dir, &typed).unwrap();
        let ids: Vec<String> = models(&dir).into_iter().map(|m| m.id).collect();
        assert_eq!(ids.iter().filter(|m| m.starts_with("deploy/")).count(), 3);
        assert!(ids.contains(&"deploy/brand-new-model".to_string()));
        assert!(parse_model_ids(&json!("bad\u{7}id")).is_err());
        assert!(refresh_connection(&dir, "missing").await.is_err());
        task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn catalog_ids(dir: &FilePath) -> Vec<String> {
        adapters::provider::catalog(dir)
            .and_then(|c| {
                c["models"].as_array().map(|models| {
                    models
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn refresh_writes_new_custom_api_models_into_the_pi_catalog() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = axum::Router::new().route(
            "/models",
            axum::routing::get(|| async {
                Json(json!({"data":[
                    {"id":"old-model"},
                    {"id":"deepseek-ai/deepseek-v4.1-flash-1214"}
                ]}))
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let dir = std::env::temp_dir().join(format!("zev-ai-pi-sync-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        save(
            &dir,
            &[Connection {
                id: "zev-custom".into(),
                name: "Custom API".into(),
                kind: "openai".into(),
                base_url: base.clone(),
                key: "test-key".into(),
                models: vec!["old-model".into()],
            }],
        )
        .unwrap();
        adapters::provider::write_catalog(&dir, &base, "openai", &["old-model".into()]).unwrap();
        assert_eq!(catalog_ids(&dir), vec!["old-model".to_string()]);
        assert!(!pi_custom_model_ready(
            &dir,
            "zev-custom/deepseek-ai/deepseek-v4.1-flash-1214"
        ));
        assert_eq!(refresh_connection(&dir, "zev-custom").await.unwrap(), 2);
        let ids: Vec<String> = models(&dir).into_iter().map(|m| m.id).collect();
        assert!(ids.contains(&"zev-custom/deepseek-ai/deepseek-v4.1-flash-1214".to_string()));
        assert!(catalog_ids(&dir).contains(&"deepseek-ai/deepseek-v4.1-flash-1214".to_string()));
        assert!(pi_custom_model_ready(
            &dir,
            "zev-custom/deepseek-ai/deepseek-v4.1-flash-1214"
        ));
        assert_eq!(adapters::provider::catalog(&dir).unwrap()["baseUrl"], base);
        task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_pi_catalog_is_healed_from_saved_custom_api_models() {
        let dir = std::env::temp_dir().join(format!("zev-ai-pi-heal-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        save(
            &dir,
            &[Connection {
                id: "zev-custom".into(),
                name: "Custom API".into(),
                kind: "openai".into(),
                base_url: "https://api.example.com/v1".into(),
                key: "test-key".into(),
                models: vec![
                    "old-model".into(),
                    "deepseek-ai/deepseek-v4.1-flash-1214".into(),
                ],
            }],
        )
        .unwrap();
        adapters::provider::write_catalog(
            &dir,
            "https://api.example.com/v1",
            "openai",
            &["old-model".into()],
        )
        .unwrap();
        assert!(!catalog_ids(&dir).contains(&"deepseek-ai/deepseek-v4.1-flash-1214".to_string()));
        assert!(pi_custom_model_ready(
            &dir,
            "zev-custom/deepseek-ai/deepseek-v4.1-flash-1214"
        ));
        assert!(catalog_ids(&dir).contains(&"deepseek-ai/deepseek-v4.1-flash-1214".to_string()));
        let mut typed = BTreeMap::new();
        typed.insert(
            "zev-custom".into(),
            parse_model_ids(&json!("typed-only-model")).unwrap(),
        );
        save_extra_models(&dir, &typed).unwrap();
        assert!(catalog_ids(&dir).contains(&"typed-only-model".to_string()));
        assert!(pi_custom_model_ready(&dir, "zev-custom/typed-only-model"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_pi_catalog_is_left_alone_until_providers_json_exists() {
        let dir = std::env::temp_dir().join(format!("zev-ai-pi-legacy-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        adapters::provider::write_catalog(
            &dir,
            "https://api.example.com/v1",
            "openai",
            &["legacy-model".into()],
        )
        .unwrap();
        sync_pi_provider(&dir).unwrap();
        assert_eq!(catalog_ids(&dir), vec!["legacy-model".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn retry_backoff_caps_empty_reply_retries_at_two() {
        assert_eq!(RETRY_BACKOFF.len(), 2);
    }
}
