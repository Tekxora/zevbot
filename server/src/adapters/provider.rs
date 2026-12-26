//! OpenAI-compatible model discovery for the server-managed Pi provider.

use super::{AgentEvent, EMPTY_REPLY, ModelError, Sampling};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Duration};

pub const PROVIDER_ID: &str = "zev-custom";
pub const KEY_ENV: &str = "ZEV_CUSTOM_API_KEY";

pub async fn discover(base: &str, key: &str, kind: &str) -> Result<Vec<String>, String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| "Cannot create model client")?;
    let mut ids = Vec::new();
    let mut after = None;
    for _ in 0..20 {
        let mut request = client.get(format!("{}/models", base.trim_end_matches('/')));
        if kind == "anthropic" {
            request = request
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01")
                .query(&[("limit", "100")]);
            if let Some(last) = after.as_deref() {
                request = request.query(&[("after_id", last)]);
            }
        } else {
            request = request.bearer_auth(key);
            if let Some(last) = after.as_deref() {
                request = request.query(&[("after", last)]);
            }
        }
        let mut r = request
            .send()
            .await
            .map_err(|_| "Could not reach the model catalog")?;
        if !r.status().is_success() {
            return Err(format!(
                "Model discovery returned HTTP {}. Check the endpoint and key.",
                r.status().as_u16()
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = r
            .chunk()
            .await
            .map_err(|_| "Model catalog was interrupted")?
        {
            if bytes.len() + chunk.len() > 2_000_000 {
                return Err("Model catalog is too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid model catalog")?;
        let data = v["data"]
            .as_array()
            .ok_or("The endpoint did not return a model catalog")?;
        ids.extend(
            data.iter()
                .filter_map(|m| m["id"].as_str())
                .filter(|s| !s.is_empty() && s.len() <= 200 && !s.contains(char::is_whitespace))
                .map(str::to_string),
        );
        // Both Anthropic and paged OpenAI-style catalogs say `has_more` with the last id.
        if v["has_more"] != true {
            break;
        }
        let next = v["last_id"]
            .as_str()
            .or_else(|| data.last().and_then(|m| m["id"].as_str()));
        match next {
            Some(id) if after.as_deref() != Some(id) => after = Some(id.to_string()),
            _ if kind == "anthropic" => return Err("Invalid model pagination".into()),
            _ => break,
        }
    }
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Err("The provider returned no models".into());
    }
    Ok(ids)
}

fn rejected(status: u16) -> bool {
    matches!(status, 400 | 413 | 415 | 422)
}

/// Claude content blocks for OpenAI-style text and `image_url` data parts.
pub(crate) fn anthropic_blocks(content: &Value) -> Vec<Value> {
    match content {
        Value::String(t) if !t.is_empty() => vec![json!({"type":"text","text":t})],
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match p["image_url"]["url"].as_str() {
                Some(url) => {
                    let (media_type, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
                    Some(json!({"type":"image","source":{"type":"base64","media_type":media_type,"data":data}}))
                }
                None => p["text"].as_str().filter(|t| !t.is_empty()).map(|t| json!({"type":"text","text":t})),
            })
            .collect(),
        _ => vec![],
    }
}

/// Builds the Anthropic `/messages` JSON body with ephemeral `cache_control` breakpoints on
/// the system prompt, the last tool definition, and the latest conversation turn(s) (up to 4
/// breakpoints total) so direct Anthropic API keys get full prompt caching.
pub(crate) fn anthropic_request_body(
    model: &str,
    history: &[Value],
    tools: &[Value],
    sampling: &Sampling,
) -> Result<Value, ModelError> {
    let mut system = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    for m in history {
        let role = m["role"].as_str().unwrap_or("user");
        if role == "system" {
            let text = m["content"].as_str().unwrap_or("");
            if !text.is_empty() {
                system.push(text.to_string());
            }
            continue;
        }
        let (role, mut blocks) = if role == "tool" {
            (
                "user",
                vec![
                    json!({"type":"tool_result","tool_use_id":m["tool_call_id"],"content":m["content"]}),
                ],
            )
        } else {
            let mut blocks = anthropic_blocks(&m["content"]);
            for c in m["tool_calls"].as_array().into_iter().flatten() {
                let input: Value =
                    serde_json::from_str(c["function"]["arguments"].as_str().unwrap_or("{}"))
                        .map_err(|_| "Invalid historical tool arguments")?;
                blocks.push(json!({"type":"tool_use","id":c["id"],"name":c["function"]["name"],"input":input}));
            }
            (
                if role == "assistant" {
                    "assistant"
                } else {
                    "user"
                },
                blocks,
            )
        };
        if blocks.is_empty() {
            continue;
        }
        if let Some(last) = messages.last_mut().filter(|m| m["role"] == role) {
            last["content"].as_array_mut().unwrap().append(&mut blocks);
        } else {
            messages.push(json!({"role":role,"content":blocks}));
        }
    }
    let ephemeral = json!({"type": "ephemeral"});
    let system_text = system.join("\n\n");
    let system_blocks: Value = if system_text.is_empty() {
        json!([])
    } else {
        json!([{"type": "text", "text": system_text, "cache_control": ephemeral}])
    };
    let mut anthropic_tools: Vec<Value> = tools
        .iter()
        .map(|t| json!({"name":t["function"]["name"],"description":t["function"]["description"],"input_schema":t["function"]["parameters"]}))
        .collect();
    if let Some(last_tool) = anthropic_tools.last_mut().and_then(Value::as_object_mut) {
        last_tool.insert("cache_control".into(), ephemeral.clone());
    }
    let mark_last_block = |msg: &mut Value| {
        if let Some(block) = msg["content"]
            .as_array_mut()
            .and_then(|arr| {
                arr.iter_mut()
                    .rev()
                    .find(|b| b["type"].as_str() != Some("text") || !b["text"].as_str().unwrap_or("").is_empty())
            })
            .and_then(Value::as_object_mut)
        {
            block.insert("cache_control".into(), json!({"type": "ephemeral"}));
        }
    };
    let len = messages.len();
    if len >= 2 {
        mark_last_block(&mut messages[len - 2]);
    }
    if let Some(last_msg) = messages.last_mut() {
        mark_last_block(last_msg);
    }
    Ok(json!({
        "model": model,
        "max_tokens": sampling.max_tokens,
        "system": system_blocks,
        "messages": messages,
        "tools": anthropic_tools
    }))
}

pub async fn anthropic_completion(
    base: &str,
    key: &str,
    model: &str,
    history: &[Value],
    tools: &[Value],
    sampling: &Sampling,
    emit: &mut (impl FnMut(AgentEvent) + Send),
) -> Result<Value, ModelError> {
    let body = anthropic_request_body(model, history, tools, sampling)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(1800))
        .build()
        .map_err(|_| "Cannot create Claude API client")?;
    let mut r = client
        .post(format!("{}/messages", base.trim_end_matches('/')))
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .map_err(|_| "Claude API connection failed")?;
    if !r.status().is_success() {
        let status = r.status().as_u16();
        let reset = r
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .map(|s| crate::owner_auth::now() + s.clamp(1, 86400));
        let detail = r.text().await.unwrap_or_default();
        return Err(ModelError {
            message: api_error("Claude API", status, &detail),
            limited: status == 429 || status == 402,
            resets_at: reset,
            rejected: rejected(status),
            ..ModelError::default()
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = r
        .chunk()
        .await
        .map_err(|_| "Claude API response interrupted")?
    {
        if bytes.len() + chunk.len() > 16_000_000 {
            return Err("Claude output is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid Claude API response")?;
    let mut text = String::new();
    let mut calls = Vec::new();
    for block in v["content"]
        .as_array()
        .ok_or("Claude returned no content")?
    {
        match block["type"].as_str(){Some("text")=>text.push_str(block["text"].as_str().unwrap_or("")),Some("tool_use")=>calls.push(json!({"id":block["id"],"type":"function","function":{"name":block["name"],"arguments":block["input"].to_string()}})),_=>{}}
    }
    emit(AgentEvent::Tokens {
        input: v["usage"]["input_tokens"].as_u64().unwrap_or(0),
        output: v["usage"]["output_tokens"].as_u64().unwrap_or(0),
    });
    let mut message = json!({"role":"assistant","content":text,"tool_calls":calls});
    // Claude's own stop reasons, in the chat-completions words the broker checks.
    let finish = match v["stop_reason"].as_str() {
        Some("max_tokens") => "length",
        Some("tool_use") => "tool_calls",
        Some("end_turn") => "stop",
        Some(other) => other,
        None => "",
    };
    if text.is_empty() && calls.is_empty() && !cut_off_finish(finish) {
        return Err("Claude returned no reply or tool calls".into());
    }
    if !finish.is_empty() {
        message["_zev_finish"] = json!(finish);
    }
    Ok(message)
}

pub fn directory(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("pi-provider")
}

fn config(data_dir: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(directory(data_dir).join("models.json")).ok()?).ok()
}

fn catalog_models(provider: &Value) -> Option<Vec<&str>> {
    Some(
        provider["models"]
            .as_array()?
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect(),
    )
}

/// Pi's Custom API catalog from `pi-provider/models.json`, without the env URL check.
pub fn catalog(data_dir: &Path) -> Option<Value> {
    let config = config(data_dir)?;
    let provider = &config["providers"][PROVIDER_ID];
    Some(json!({
        "baseUrl": provider["baseUrl"],
        "api": provider["api"],
        "models": catalog_models(provider)?,
    }))
}

pub fn current(data_dir: &Path) -> Option<Value> {
    let catalog = catalog(data_dir)?;
    if reqwest::Url::parse(catalog["baseUrl"].as_str()?).ok()? != configured_url()? {
        return None;
    }
    Some(json!({
        "baseUrl": catalog["baseUrl"],
        "models": catalog["models"],
    }))
}

/// Write the catalog Pi loads from `PI_CODING_AGENT_DIR` (`models.json` in that folder).
pub fn write_catalog(
    data_dir: &Path,
    base_url: &str,
    kind: &str,
    ids: &[String],
) -> Result<(), &'static str> {
    let api = if kind == "anthropic" {
        "anthropic-messages"
    } else {
        "openai-completions"
    };
    let models = ids.iter().map(|id| json!({ "id": id })).collect::<Vec<_>>();
    let config = json!({ "providers": { (PROVIDER_ID): {
        "baseUrl": base_url, "api": api, "apiKey": format!("${KEY_ENV}"), "models": models
    } } });
    let dir = directory(data_dir);
    std::fs::create_dir_all(&dir).map_err(|_| "Could not create Pi provider directory")?;
    let temp = dir.join(format!("{}.tmp", crate::short_id()));
    std::fs::write(&temp, config.to_string()).map_err(|_| "Could not save provider")?;
    if std::fs::rename(&temp, dir.join("models.json")).is_err() {
        let _ = std::fs::remove_file(temp);
        return Err("Could not save provider");
    }
    Ok(())
}

pub fn clear_catalog(data_dir: &Path) {
    let _ = std::fs::remove_file(directory(data_dir).join("models.json"));
}

fn configured_url() -> Option<reqwest::Url> {
    let value = std::env::var("ZEV_CUSTOM_API_BASE").ok()?;
    reqwest::Url::parse(value.trim().trim_end_matches('/')).ok()
}

pub async fn configure(data_dir: &Path, endpoint: &str) -> Result<Value, &'static str> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(endpoint).map_err(|_| "Enter an HTTPS API base URL")?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Enter an HTTPS API base URL without credentials or query parameters");
    }
    let expected = std::env::var("ZEV_CUSTOM_API_BASE")
        .map_err(|_| "Set ZEV_CUSTOM_API_BASE in the ZevBot server environment first")?;
    let expected = reqwest::Url::parse(expected.trim().trim_end_matches('/'))
        .map_err(|_| "The server's ZEV_CUSTOM_API_BASE is invalid")?;
    if url != expected {
        return Err("This endpoint does not match the server's ZEV_CUSTOM_API_BASE");
    }
    let key = std::env::var(KEY_ENV)
        .ok()
        .filter(|key| !key.trim().is_empty())
        .ok_or("Set ZEV_CUSTOM_API_KEY in the ZevBot server environment first")?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|_| "Could not create API client")?;
    let response = client
        .get(format!("{endpoint}/models"))
        .bearer_auth(key)
        .send()
        .await
        .map_err(|_| "Could not reach the provider model endpoint")?
        .error_for_status()
        .map_err(|_| "The provider rejected model discovery")?;
    let catalog: Value = response.json().await.map_err(|_| "Invalid model catalog")?;
    let mut ids: Vec<_> = catalog["data"]
        .as_array()
        .ok_or("The provider did not return an OpenAI-compatible model catalog")?
        .iter()
        .filter_map(|m| m["id"].as_str())
        .filter(|id| !id.is_empty() && id.len() <= 200 && !id.chars().any(char::is_whitespace))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Err("The provider returned no models");
    }
    let ids: Vec<String> = ids.into_iter().map(str::to_string).collect();
    write_catalog(data_dir, endpoint, "openai", &ids)?;
    Ok(json!({ "baseUrl": endpoint, "models": ids }))
}

/// A separate, tool-free reply uses the same provider credentials as the worker.
pub async fn quick_reply(model: &str, instructions: &str, prompt: &str) -> Option<String> {
    let model = model.strip_prefix("zev-custom/")?;
    let base = configured_url()?;
    let key = std::env::var(KEY_ENV).ok()?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .ok()?;
    let response: Value = client.post(format!("{}/chat/completions", base.as_str().trim_end_matches('/')))
        .bearer_auth(key).json(&json!({
            "model": model,
            "messages": [
                {"role": "system", "content": format!("{instructions} You have no tools in this quick reply. For web research or any action requiring tools, return queue and include the task instruction. Never claim to have searched.")},
                {"role": "user", "content": prompt}
            ],
            "max_tokens": 1200
        })).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
    response["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_owned)
}

/// How long a model may take to start its reply (the first streamed data) before the call is
/// abandoned and retried. `ZEV_FIRST_TOKEN_SECONDS`, default 60; 0 waits as long as the read
/// timeout allows. A healthy start takes 4 s at the median and 9 s at p90 (run 309), so a call
/// silent for a minute is stuck and a fresh request is the fastest way out.
pub fn first_token_wait() -> Option<Duration> {
    parse_first_token_wait(std::env::var("ZEV_FIRST_TOKEN_SECONDS").ok().as_deref())
}
fn parse_first_token_wait(raw: Option<&str>) -> Option<Duration> {
    match raw.map(str::trim).filter(|s| !s.is_empty()).map(str::parse::<u64>) {
        Some(Ok(0)) => None,
        Some(Ok(n)) => Some(Duration::from_secs(n.max(10))),
        _ => Some(Duration::from_secs(180)),
    }
}
/// The error for a model that has not started replying in time; it is retried.
pub const SLOW_START: &str = "Model stream interrupted: no reply started in time";
/// Once a reply streams, this long without a data event means the stream is stuck; reasoning
/// models stream their thinking, so a working reply is never silent this long.
const STREAM_STALL: Duration = if cfg!(test) { Duration::from_millis(400) } else { Duration::from_secs(60) };
pub const STALLED: &str = "Model stream interrupted: no data for 60 seconds";

/// Prompt tokens the provider served from its prefix cache, in the OpenAI or DeepSeek field.
fn cached_tokens(usage: &Value) -> Option<u64> {
    usage["prompt_tokens_details"]["cached_tokens"]
        .as_u64()
        .or(usage["prompt_cache_hit_tokens"].as_u64())
}

/// The chat-completions request: streamed, with usage, and only the sampling fields that are set.
fn request_body(model: &str, history: &[Value], tools: &[Value], sampling: &Sampling) -> Value {
    let mut body = json!({"model":model,"messages":history,"stream":true,"stream_options":{"include_usage":true},"max_tokens":sampling.max_tokens});
    if let Some(t) = sampling.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(effort) = &sampling.reasoning_effort {
        body["reasoning_effort"] = json!(effort);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools);
    }
    body
}

/// A short provider error, with the response detail when the endpoint sent one.
fn api_error(who: &str, status: u16, detail: &str) -> String {
    let detail: String = detail.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
    if detail.is_empty() {
        format!("{who} returned HTTP {status}")
    } else {
        format!("{who} returned HTTP {status}: {detail}")
    }
}

/// The empty-reply error, with the provider's stop reason when it gave one.
fn empty_reply(finish: &str) -> ModelError {
    let mut error: ModelError = if finish.is_empty() {
        EMPTY_REPLY.into()
    } else {
        format!("{EMPTY_REPLY} (finish_reason: {finish})").into()
    };
    error.finish_reason = finish.to_string();
    error
}

fn cut_off_finish(finish: &str) -> bool {
    matches!(finish, "length" | "max_tokens")
}

/// Visible text from a string or from content parts (`[{type:text,text}]`).
fn visible_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.as_str().or_else(|| p["text"].as_str()))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn reasoning_piece(delta: &Value) -> Option<&str> {
    delta["reasoning_content"]
        .as_str()
        .or_else(|| delta["reasoning"].as_str())
        .filter(|s| !s.is_empty())
}

/// Stream and body caps large enough for a full reasoning reply, not a short chat turn.
const STREAM_BYTES: usize = 64_000_000;
const STREAM_BUFFER: usize = 8_000_000;
const STREAM_CONTENT: usize = 8_000_000;
const RESPONSE_BYTES: usize = 16_000_000;

pub async fn completion_at(
    base: &str,
    key: &str,
    model: &str,
    history: &[Value],
    available_tools: &[Value],
    sampling: &Sampling,
    emit: &mut (impl FnMut(AgentEvent) + Send),
) -> Result<Value, ModelError> {
    completion_within(base, key, model, history, available_tools, sampling, first_token_wait(), emit).await
}

#[allow(clippy::too_many_arguments)]
async fn completion_within(
    base: &str,
    key: &str,
    model: &str,
    history: &[Value],
    available_tools: &[Value],
    sampling: &Sampling,
    wait: Option<Duration>,
    emit: &mut (impl FnMut(AgentEvent) + Send),
) -> Result<Value, ModelError> {
    // A long streamed reply can take minutes. Bound silence between chunks, not the whole reply.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(180))
        .timeout(Duration::from_secs(3600))
        .build()
        .map_err(|_| "Cannot create model client")?;
    let body = request_body(model, history, available_tools, sampling);
    let started = std::time::Instant::now();
    // Time left before the reply must have started; None once it has, or with no limit.
    let left = |started_reply: bool| -> Option<Duration> {
        if started_reply {
            return None;
        }
        wait.map(|w| w.saturating_sub(started.elapsed()))
    };
    let send = client
        .post(format!("{}/chat/completions", base.trim_end_matches('/')))
        .bearer_auth(key)
        .json(&body)
        .send();
    let mut response = match left(false) {
        Some(limit) => tokio::time::timeout(limit, send).await.map_err(|_| SLOW_START)?,
        None => send.await,
    }
    .map_err(|_| "Model API connection failed")?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let retry = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        let detail = response.text().await.unwrap_or_default();
        return Err(ModelError {
            message: api_error("Model API", status, &detail),
            limited: status == 429 || status == 402,
            resets_at: retry.map(|s| crate::owner_auth::now() + s.clamp(1, 86400)),
            rejected: rejected(status),
            ..ModelError::default()
        });
    }
    if !response
        .headers()
        .get("content-type")
        .is_some_and(|v| v.to_str().unwrap_or("").contains("text/event-stream"))
    {
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "Model response interrupted")?
        {
            if bytes.len() + chunk.len() > RESPONSE_BYTES {
                return Err("Model response exceeded its limit".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid model response")?;
        if let (Some(input), Some(output)) = (
            v["usage"]["prompt_tokens"].as_u64(),
            v["usage"]["completion_tokens"].as_u64(),
        ) {
            emit(AgentEvent::Tokens { input, output });
        }
        let finish = v["choices"][0]["finish_reason"].as_str().unwrap_or("");
        let mut message = v["choices"][0]["message"].clone();
        let content = visible_text(&message["content"]);
        let calls_empty = message["tool_calls"].as_array().is_none_or(Vec::is_empty);
        if !message.is_object() || (content.trim().is_empty() && calls_empty && !cut_off_finish(finish)) {
            return Err(empty_reply(finish));
        }
        if !message.is_object() {
            return Err(empty_reply(finish));
        }
        message["role"] = json!("assistant");
        message["content"] = json!(content);
        if !finish.is_empty() {
            message["_zev_finish"] = json!(finish);
        }
        return Ok(message);
    }
    let mut buffer = Vec::new();
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut received = 0usize;
    let mut calls: BTreeMap<u64, Value> = BTreeMap::new();
    let mut finish = String::new();
    let mut first_data: Option<u128> = None;
    let mut last_data = std::time::Instant::now();
    let mut cached: Option<u64> = None;
    loop {
        let next = response.chunk();
        let chunk = if first_data.is_some() {
            tokio::time::timeout(STREAM_STALL.saturating_sub(last_data.elapsed()), next).await.map_err(|_| STALLED)?
        } else {
            match left(false) {
                Some(limit) => tokio::time::timeout(limit, next).await.map_err(|_| SLOW_START)?,
                None => next.await,
            }
        }
        .map_err(|_| "Model stream interrupted")?;
        let Some(chunk) = chunk else { break };
        received = received.saturating_add(chunk.len());
        if received > STREAM_BYTES {
            return Err("Model stream exceeded its limit".into());
        }
        buffer.extend_from_slice(&chunk);
        if buffer.len() > STREAM_BUFFER || content.len() > STREAM_CONTENT {
            return Err("Model output exceeded its limit".into());
        }
        while let Some(n) = buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<_> = buffer.drain(..=n).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if data == "[DONE]" {
                continue;
            }
            first_data.get_or_insert_with(|| started.elapsed().as_millis());
            last_data = std::time::Instant::now();
            let v: Value = serde_json::from_str(data).map_err(|_| "Invalid model stream event")?;
            if let Some(hit) = cached_tokens(&v["usage"]) {
                cached = Some(hit);
            }
            if let (Some(input), Some(output)) = (
                v["usage"]["prompt_tokens"].as_u64(),
                v["usage"]["completion_tokens"].as_u64(),
            ) {
                emit(AgentEvent::Tokens { input, output });
            }
            if let Some(error) = v.get("error") {
                let code = error["code"]
                    .as_str()
                    .or(error["type"].as_str())
                    .unwrap_or("");
                return Err(ModelError {
                    message: super::STOPPED.into(),
                    limited: matches!(
                        code,
                        "rate_limit_exceeded"
                            | "rate_limit_error"
                            | "insufficient_quota"
                            | "usage_limit_exceeded"
                    ),
                    resets_at: error["resets_at"].as_u64(),
                    rejected: false,
                    ..ModelError::default()
                });
            }
            if let Some(reason) = v["choices"][0]["finish_reason"].as_str() {
                finish = reason.to_string();
            }
            let d = &v["choices"][0]["delta"];
            let piece = visible_text(&d["content"]);
            if !piece.is_empty() {
                content.push_str(&piece);
                emit(AgentEvent::TextDelta(piece));
            }
            if let Some(s) = reasoning_piece(d) {
                reasoning.push_str(s);
            }
            // Some streams put the finished message on the last chunk instead of deltas.
            if content.is_empty() {
                let whole = visible_text(&v["choices"][0]["message"]["content"]);
                if !whole.is_empty() {
                    content.push_str(&whole);
                    emit(AgentEvent::TextDelta(whole));
                }
            }
            if reasoning.is_empty()
                && let Some(s) = reasoning_piece(&v["choices"][0]["message"])
            {
                reasoning.push_str(s);
            }
            for t in d["tool_calls"].as_array().into_iter().flatten() {
                if calls.is_empty() {
                    emit(AgentEvent::ToolCallStarted(t["function"]["name"].as_str().unwrap_or("").to_string()));
                }
                let entry = calls
                    .entry(t["index"].as_u64().ok_or("Invalid tool index")?)
                    .or_insert_with(
                        || json!({"id":"","type":"function","function":{"name":"","arguments":""}}),
                    );
                for (src, target) in [(t.get("id"), &mut entry["id"])] {
                    if let Some(s) = src.and_then(Value::as_str) {
                        *target = json!(format!("{}{}", target.as_str().unwrap_or(""), s));
                    }
                }
                for field in ["name", "arguments"] {
                    if let Some(s) = t["function"][field].as_str() {
                        entry["function"][field] = json!(format!(
                            "{}{}",
                            entry["function"][field].as_str().unwrap_or(""),
                            s
                        ));
                    }
                }
            }
        }
    }
    let mut message = json!({"role":"assistant","content":content});
    // Reasoning can spend the whole budget and leave content empty: that is a cut-off, not a
    // failed call. The broker raises the cap and asks again.
    if content.trim().is_empty() && calls.is_empty() && !cut_off_finish(&finish) {
        return Err(empty_reply(&finish));
    }
    if !finish.is_empty() {
        message["_zev_finish"] = json!(finish);
    }
    if let Some(ms) = first_data {
        message["_zev_first_ms"] = json!(ms as u64);
    }
    if let Some(hit) = cached {
        message["_zev_cached"] = json!(hit);
    }
    if !reasoning.is_empty() {
        message["reasoning_content"] = json!(reasoning);
    }
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls.into_values().collect::<Vec<_>>());
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_set_sampling_fields_are_sent() {
        let plain = request_body("m", &[], &[], &Sampling::default());
        assert_eq!(plain["max_tokens"], 65_536);
        assert!(plain.get("temperature").is_none() && plain.get("reasoning_effort").is_none());
        assert!(plain.get("tools").is_none());
        let tuned = Sampling {
            max_tokens: 8192,
            temperature: Some(0.2),
            reasoning_effort: Some("low".into()),
        };
        let body = request_body("m", &[], &[json!({"type":"function"})], &tuned);
        assert_eq!(body["max_tokens"], 8192);
        assert!((body["temperature"].as_f64().unwrap() - 0.2).abs() < 1e-6);
        assert_eq!(body["reasoning_effort"], "low");
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn first_token_wait_defaults_to_three_minutes() {
        assert_eq!(parse_first_token_wait(None), Some(Duration::from_secs(180)));
        assert_eq!(parse_first_token_wait(Some("0")), None);
        assert_eq!(parse_first_token_wait(Some("3")), Some(Duration::from_secs(10)));
        assert_eq!(parse_first_token_wait(Some("300")), Some(Duration::from_secs(300)));
        assert!(ModelError::from(SLOW_START).transient(), "a slow start is retried");
    }

    #[tokio::test]
    async fn a_reply_that_does_not_start_in_time_is_abandoned() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            for delay in [3000u64, 0] {
                let (mut socket, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let _ = socket.read(&mut buf).await;
                let _ = socket
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n: waiting\n\n")
                    .await;
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let _ = socket
                    .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
                    .await;
                });
            }
        });
        let mut ignore = |_e: AgentEvent| {};
        let wait = Some(Duration::from_millis(500));
        let slow = completion_within(&base, "k", "m", &[], &[], &Sampling::default(), wait, &mut ignore).await;
        assert_eq!(slow.unwrap_err().message, SLOW_START, "a comment is not the start of a reply");
        let fast = completion_within(&base, "k", "m", &[], &[], &Sampling::default(), wait, &mut ignore)
            .await
            .unwrap();
        assert_eq!(fast["content"], "ok");
        assert!(fast["_zev_first_ms"].as_u64().is_some());
    }

    #[tokio::test]
    async fn a_reply_that_stops_streaming_is_abandoned_even_with_keepalives() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 65536];
            let _ = socket.read(&mut buf).await;
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking\"}}]}\n\n")
                .await;
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let _ = socket.write_all(b": keepalive\n\n").await;
            }
        });
        let mut ignore = |_e: AgentEvent| {};
        let started = std::time::Instant::now();
        let stuck = completion_within(&base, "k", "m", &[], &[], &Sampling::default(), Some(Duration::from_secs(5)), &mut ignore).await;
        let error = stuck.unwrap_err();
        assert_eq!(error.message, STALLED);
        assert!(error.transient(), "a stalled stream is retried at once");
        assert!(started.elapsed() < Duration::from_millis(1500), "gave up after the stall limit, not the read timeout");
    }

    #[test]
    fn empty_replies_name_the_stop_reason_and_are_transient() {
        let cut = empty_reply("length");
        assert_eq!(cut.message, format!("{EMPTY_REPLY} (finish_reason: length)"));
        assert_eq!(cut.finish_reason, "length");
        assert!(cut.cut_off());
        assert!(!cut.transient(), "a length cut-off is not retried at the same cap");
        assert!(empty_reply("stop").transient());
        assert!(empty_reply("").transient());
        let refused = ModelError {
            message: "Model API returned HTTP 400".into(),
            limited: false,
            resets_at: None,
            rejected: true,
            ..ModelError::default()
        };
        assert!(!refused.transient());
        assert!(ModelError::from("Model API returned HTTP 502").transient());
    }

    #[test]
    fn content_parts_and_reasoning_aliases_are_read() {
        assert_eq!(visible_text(&json!("hello")), "hello");
        assert_eq!(visible_text(&json!([{"type":"text","text":"hel"},{"type":"text","text":"lo"}])), "hello");
        assert_eq!(reasoning_piece(&json!({"reasoning_content":"think"})), Some("think"));
        assert_eq!(reasoning_piece(&json!({"reasoning":"plan"})), Some("plan"));
        assert!(cut_off_finish("length") && cut_off_finish("max_tokens") && !cut_off_finish("stop"));
        assert_eq!(api_error("Model API", 400, ""), "Model API returned HTTP 400");
        assert!(api_error("Model API", 400, "max_tokens is too large\nfor this model").contains("max_tokens is too large for this model"));
    }

    #[test]
    fn claude_receives_text_and_image_blocks() {
        let content = json!([{"type":"text","text":"look"},{"type":"image_url","image_url":{"url":"data:image/png;base64,cG5n"}}]);
        assert_eq!(
            anthropic_blocks(&content),
            vec![
                json!({"type":"text","text":"look"}),
                json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"cG5n"}}),
            ]
        );
        assert!(anthropic_blocks(&json!("")).is_empty());
    }

    #[tokio::test]
    async fn reasoning_that_hits_the_output_cap_is_a_cut_off_not_an_empty_error() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 65536];
            let _ = socket.read(&mut buf).await;
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking through the clip\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":40,\"completion_tokens\":8192}}\n\ndata: [DONE]\n\n")
                .await;
        });
        let mut tokens = (0u64, 0u64);
        let reply = completion_within(&base, "k", "m", &[], &[], &Sampling::default(), Some(Duration::from_secs(5)), &mut |e| {
            if let AgentEvent::Tokens { input, output } = e {
                tokens = (input, output);
            }
        })
        .await
        .expect("empty length is a cut-off reply, not an error");
        assert_eq!(reply["_zev_finish"], "length");
        assert_eq!(reply["content"], "");
        assert_eq!(reply["reasoning_content"], "thinking through the clip");
        assert_eq!(tokens, (40, 8192));
        assert!(reply["_zev_first_ms"].as_u64().is_some());
    }

    #[test]
    fn anthropic_request_body_attaches_ephemeral_cache_control() {
        let history = vec![
            json!({"role":"system","content":"You are Zev."}),
            json!({"role":"user","content":"hi"}),
            json!({"role":"assistant","content":"hello"}),
            json!({"role":"user","content":"check this"}),
        ];
        let tools = vec![
            json!({"type":"function","function":{"name":"a","description":"A","parameters":{"type":"object"}}}),
            json!({"type":"function","function":{"name":"b","description":"B","parameters":{"type":"object"}}}),
        ];
        let body = anthropic_request_body("claude-opus-5-6", &history, &tools, &Sampling::default()).unwrap();
        assert_eq!(body["system"][0]["type"], "text");
        assert_eq!(body["system"][0]["text"], "You are Zev.");
        assert_eq!(body["system"][0]["cache_control"], json!({"type":"ephemeral"}));
        assert!(body["tools"][0].get("cache_control").is_none());
        assert_eq!(body["tools"][1]["cache_control"], json!({"type":"ephemeral"}));
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(msgs[msgs.len() - 2]["content"].as_array().unwrap().last().unwrap()["cache_control"], json!({"type":"ephemeral"}));
        assert_eq!(msgs[msgs.len() - 1]["content"].as_array().unwrap().last().unwrap()["cache_control"], json!({"type":"ephemeral"}));
    }

    #[test]
    fn anthropic_request_body_skips_empty_text_parts_for_cache_control() {
        let history = vec![
            json!({"role":"system","content":"You are Zev."}),
            json!({"role":"user","content":[{"type":"text","text":"real prompt"},{"type":"text","text":""}]}),
        ];
        let body = anthropic_request_body("claude-opus-5-6", &history, &[], &Sampling::default()).unwrap();
        let blocks = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0]["text"], "real prompt");
        assert_eq!(blocks[0]["cache_control"], json!({"type":"ephemeral"}));
    }
}
