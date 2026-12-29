//! The API for bots: the list, one bot's settings, its chat, and what a bot itself asks for
//! through `botctl` (a teammate's answer, the owner's hands).

use crate::db::{Bot, BotPatch, Message};
use crate::http::{ApiError, Res, bad, done, not_found, text};
use crate::{AppState, SHAPES, adapters, sandbox, screen, team};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde_json::{Value, json};
use std::time::Duration;

/// How long `botctl` waits for somebody: harnesses give a command ten minutes at most.
const PATIENCE: Duration = Duration::from_secs(9 * 60);

pub fn need_bot(app: &crate::App, id: &str) -> Res<Bot> {
    app.db.bot(id).ok_or_else(|| not_found("Bot"))
}

/// A field that can be emptied. The outer None: not mentioned, so leave it. The inner None: empty it.
fn setting(body: &Value, key: &str) -> Option<Option<String>> {
    match body.get(key)? {
        Value::Null => Some(None),
        Value::String(_) => Some(text(body, key).map(str::to_owned)),
        _ => None,
    }
}

fn is_color(value: &str) -> bool {
    value.strip_prefix('#').is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The changes a request asks for. A name, color or shape that makes no sense is left out; a wrong
/// harness or effort is refused, since the bot could not run with it.
pub fn bot_patch(body: &Value) -> Res<BotPatch> {
    let harness = match body.get("harness") {
        None => None,
        Some(name) => match name.as_str().filter(|name| adapters::NAMES.contains(name)) {
            Some(name) => Some(name.to_owned()),
            None => return Err(bad(format!("Harness must be one of: {}", adapters::NAMES.join(", ")))),
        },
    };
    let effort = setting(body, "effort");
    if let Some(Some(word)) = &effort
        && (word.len() > 20 || !word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    {
        return Err(bad("Invalid effort"));
    }
    Ok(BotPatch {
        name: text(body, "name").map(|name| name.chars().take(60).collect()),
        color: text(body, "color").filter(|color| is_color(color)).map(str::to_owned),
        shape: text(body, "shape").filter(|shape| SHAPES.contains(shape)).map(str::to_owned),
        model: setting(body, "model"),
        harness,
        effort,
        ..BotPatch::default()
    })
}

pub async fn list_bots(State(app): State<AppState>) -> Json<Value> {
    let views: Vec<Value> = app.db.bots().iter().map(|bot| app.bot_view(bot)).collect();
    Json(views.into())
}

pub async fn update_bot(State(app): State<AppState>, Path(id): Path<String>, Json(body): Json<Value>) -> Res {
    let before = need_bot(&app, &id)?;
    let mut patch = bot_patch(&body)?;
    patch.pinned = body["pinned"].as_bool();
    patch.unread = body["unread"].as_bool();
    patch.section_id = setting(&body, "sectionId");
    if let Some(Some(section)) = &patch.section_id
        && !app.db.has_section(section)
    {
        return Err(bad("Choose an existing section"));
    }
    let moves = patch.harness.as_ref().is_some_and(|new| *new != before.harness);
    if moves || patch.model.as_ref().is_some_and(|new| *new != before.model) {
        // The next run starts a new session, which is given the conversation so far.
        patch.session_id = Some(None);
    }
    app.db.update_bot(&id, patch);
    app.push_bot(&id);
    need_bot(&app, &id).map(|bot| Json(app.bot_view(&bot)))
}

pub async fn delete_bot(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    if need_bot(&app, &id)?.primary {
        return Err(bad("The main bot leads the team and cannot be deleted"));
    }
    app.stop(&id);
    if let Some(screens) = app.screens.as_ref() {
        screens.remove(&id).await;
    }
    crate::storage::delete_bot_objects(&app, &id).await;
    app.db.delete_bot(&id);
    app.send(json!({"type": "botDeleted", "botId": id}));
    Ok(done())
}

pub async fn mark_read(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    need_bot(&app, &id)?;
    app.db.update_bot(&id, BotPatch { unread: Some(false), ..BotPatch::default() });
    app.push_bot(&id);
    Ok(done())
}

pub async fn stop_bot(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    need_bot(&app, &id)?;
    app.stop_and_say(&id);
    Ok(done())
}

/// The question a message of the owner answers. A card's button names it. Plain text answers the
/// last message when that is an ordinary question, but never gives consent or ends a handoff.
fn asked(app: &AppState, bot: &str, named: Option<i64>) -> Option<Message> {
    let message = match named {
        Some(id) => app.db.message(id)?,
        None => {
            let spoken = |m: &Message| m.question.is_some() || matches!(m.role.as_str(), "user" | "assistant" | "bot");
            app.db.messages(bot, 24).into_iter().rfind(spoken)?
        }
    };
    let card = message.question.as_ref()?;
    let open = ["type", "picked", "state"].iter().all(|key| card[*key].is_null());
    let meant = named.is_some() || card["handoff"] != true;
    (message.bot_id == bot && open && meant && card["options"].is_array()).then_some(message)
}

pub async fn send_message(State(app): State<AppState>, Path(id): Path<String>, Json(body): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    need_bot(&app, &id)?;
    let words: String = text(&body, "text").ok_or_else(|| bad("Text is required"))?.chars().take(100_000).collect();
    let taken = |message: Message| Ok((StatusCode::ACCEPTED, Json(json!(message))));

    let named = body["answer"]["messageId"].as_i64();
    let question = asked(&app, &id, named);
    if named.is_some() && question.is_none() {
        return Err(bad("This question is no longer open"));
    }
    if let Some(question) = question {
        let mut card = question.question.unwrap_or_default();
        let seen = card.to_string();
        match body["answer"]["option"].as_u64() {
            Some(option) if card["options"][option as usize] == words.as_str() => card["picked"] = json!(option),
            Some(_) => return Err(bad("Invalid choice")),
            None => card["state"] = json!("answered"),
        }
        if !app.db.answer_choice(question.id, &seen, &card) {
            return Err(bad("Already answered"));
        }
        if let Some(answered) = app.db.message(question.id) {
            app.push_message(&answered);
        }
        // A bot that waits at its screen takes the answer straight from here.
        if let Some(waiting) = app.take_handoff(question.id) {
            let message = app.db.add_message(&id, "user", &words, None, false, Some("done"));
            app.push_message(&message);
            let _ = waiting.send(words);
            return taken(message);
        }
    }
    taken(match named {
        Some(_) => app.submit_answer(&id, &words),
        None => app.submit_prompt(&id, &words).await,
    })
}

/// The bot that runs `botctl`.
fn caller(app: &AppState, body: &Value) -> Res<Bot> {
    let bot = body["from"].as_str().and_then(|id| app.db.bot(id));
    bot.ok_or_else(|| bad("This is not a bot I know (BOT_ID)"))
}

/// `botctl ask`: a teammate's answer, as plain text.
pub async fn ask(State(app): State<AppState>, Json(body): Json<Value>) -> Result<String, ApiError> {
    let from = caller(&app, &body)?;
    let wanted = text(&body, "to").unwrap_or_default();
    let team = app.db.bots();
    let by_id = team.iter().find(|bot| bot.id == wanted);
    let teammate = by_id.or_else(|| team.iter().find(|bot| bot.name.eq_ignore_ascii_case(wanted)));
    let Some(teammate) = teammate else {
        return Err(bad(format!("There is no bot called \"{wanted}\". `botctl bots` shows the team.")));
    };
    if teammate.id == from.id {
        return Err(bad("That is you: ask somebody else"));
    }
    let question = text(&body, "text").ok_or_else(|| bad("Say what you want to ask"))?;
    let answer = app.ask(&from, teammate, question, PATIENCE).await;
    Ok(answer.unwrap_or_else(|| format!("{} needs more time. The answer will come to you as a new message.", teammate.name)))
}

/// `botctl handoff`: the owner does a step on the bot's screen, such as signing in.
pub async fn handoff(State(app): State<AppState>, Json(body): Json<Value>) -> Result<String, ApiError> {
    let bot = caller(&app, &body)?;
    let need: String = text(&body, "text").ok_or_else(|| bad("Say what the owner should do"))?.chars().take(300).collect();
    if body["wait"] == false {
        app.notify_handoff(&bot, &need);
        return Ok("The owner knows. Go on with whatever you can do without them.".into());
    }
    Ok(match app.handoff(&bot, &need, PATIENCE).await {
        Some(answer) => format!("The owner answered: {answer}"),
        None => "No answer yet. Tell the owner in one line what you need and stop here; their answer will come to you as a new message.".into(),
    })
}

/// Where to watch a bot's screen. Looking at it switches it on.
pub async fn screen_info(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    need_bot(&app, &id)?;
    let Some(screens) = app.screens.as_ref().filter(|_| screen::on_path("voxl")) else {
        return Err(ApiError(StatusCode::NOT_FOUND, "This server has no screens. They need Xvfb, openbox and voxl.".into()));
    };
    sandbox::touch(&app, &id).await;
    // Team bots share one browser screen: the owner sees (and signs in on) that one.
    let owner = team::browser_owner(&app, &id);
    match screens.ensure(&owner, |bot| team::screen_busy(&app, bot)).await {
        // The web server in front sends /screen/<port>/ on to the stream at that port.
        Some(desk) => Ok(Json(json!({"url": format!("/screen/{}/?token={}", desk.port, desk.token), "size": screens.size()}))),
        None => Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "Every screen is in use. Try again when a bot has finished.".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_tells_missing_empty_and_wrong_apart() {
        let patch = bot_patch(&json!({"name": "  Ann ", "color": "#12aB9f", "shape": "orb", "model": null, "effort": ""})).unwrap();
        assert_eq!((patch.name.as_deref(), patch.color.as_deref(), patch.shape.as_deref()), (Some("Ann"), Some("#12aB9f"), Some("orb")));
        assert_eq!((patch.model, patch.effort, patch.harness), (Some(None), Some(None), None));
        let patch = bot_patch(&json!({"name": " ", "color": "red", "shape": "star", "model": " m ", "effort": "xhigh", "harness": "pi"})).unwrap();
        assert!(patch.name.is_none() && patch.color.is_none() && patch.shape.is_none());
        assert_eq!((patch.model, patch.effort, patch.harness.as_deref()), (Some(Some("m".into())), Some(Some("xhigh".into())), Some("pi")));
        assert!(bot_patch(&json!({})).unwrap().model.is_none());
        for wrong in [json!({"harness": "vim"}), json!({"harness": null}), json!({"effort": "a b"}), json!({"effort": "x".repeat(21)})] {
            assert!(bot_patch(&wrong).is_err(), "{wrong}");
        }
    }
}
