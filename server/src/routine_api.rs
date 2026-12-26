//! The API for routines: the work bots do on a schedule.

use crate::http::{Res, bad, done, not_found, text};
use crate::{AppState, cron, need_bot};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde_json::{Value, json};

fn need_routine(app: &AppState, id: &str) -> Res<crate::db::Routine> {
    app.db.routine(id).ok_or_else(|| not_found("Routine"))
}

/// Every bot's routines, for the Routines view.
pub async fn all_routines(State(app): State<AppState>) -> Res {
    Ok(Json(json!(app.db.routines(None))))
}

pub async fn list_routines(State(app): State<AppState>, Path(bot): Path<String>) -> Res {
    let bot = need_bot(&app, &bot)?;
    Ok(Json(json!(app.db.routines(Some(&bot.id)))))
}

pub async fn create_routine(State(app): State<AppState>, Path(bot): Path<String>, Json(body): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let bot = need_bot(&app, &bot)?;
    let need = |key: &str| text(&body, key).ok_or_else(|| bad(format!("A routine needs a name, a cron line and an instruction; \"{key}\" is missing")));
    let (name, when, task) = (need("name")?, need("cron")?, need("instruction")?);
    cron::parse(when).map_err(bad)?;
    let routine = app.db.add_routine(&bot.id, name, when, task);
    Ok((StatusCode::CREATED, Json(json!(routine))))
}

pub async fn update_routine(State(app): State<AppState>, Path(id): Path<String>, Json(body): Json<Value>) -> Res {
    need_routine(&app, &id)?;
    let when = body["cron"].as_str();
    when.map(cron::parse).transpose().map_err(bad)?;
    app.db.update_routine(&id, body["name"].as_str(), when, body["instruction"].as_str(), body["enabled"].as_bool());
    need_routine(&app, &id).map(|routine| Json(json!(routine)))
}

pub async fn delete_routine(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let routine = need_routine(&app, &id)?;
    app.db.delete_routine(&routine.id);
    Ok(done())
}
