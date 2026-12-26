//! Approval-mediated changes to ordinary files under the ZevBot workspace.

use crate::{ApiError, AppState, Res, bad, need_bot, runner::Action, same};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Component, Path as FsPath, PathBuf},
};

const MAX_FILE: u64 = 8 * 1024 * 1024;

fn relative(value: &Value) -> Result<&FsPath, ApiError> {
    let path = value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
        .map(FsPath::new)
        .filter(|path| {
            path.components().all(|part| match part {
                Component::Normal(name) => !name.to_string_lossy().starts_with('.'),
                _ => false,
            })
        });
    path.ok_or_else(|| bad("Choose an ordinary file using a relative workspace path"))
}

fn read(dir: &Dir, path: &FsPath) -> Result<Vec<u8>, ApiError> {
    let metadata = dir
        .symlink_metadata(path)
        .map_err(|_| bad("File not found"))?;
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return Err(bad("Choose a regular file up to 8 MiB"));
    }
    let mut bytes = Vec::new();
    dir.open(path)
        .map_err(|_| bad("Could not open workspace file"))?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| bad("Could not read workspace file"))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(bad("File is too large"));
    }
    Ok(bytes)
}

pub async fn apply(
    State(app): State<AppState>,
    Path(bot): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Res {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if !token.is_some_and(|token| same(token.as_bytes(), app.cfg.bot_token.as_bytes())) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Use botctl from an active bot run".into(),
        ));
    }
    need_bot(&app, &bot)?;
    if !app.works(&bot) {
        return Err(bad("Only an active bot run can request file changes"));
    }
    let target = relative(&body["path"])?;
    let root = Dir::open_ambient_dir(&app.cfg.workspace, ambient_authority())
        .map_err(|_| bad("Could not open the workspace"))?;
    let parent = target.parent().filter(|p| !p.as_os_str().is_empty());
    let open_target = || {
        match parent {
            Some(parent) => root.open_dir(parent),
            None => root.try_clone(),
        }
        .map_err(|_| bad("Could not open the target directory"))
    };
    let filename = FsPath::new(target.file_name().ok_or_else(|| bad("Choose a file"))?);
    let old = read(&open_target()?, filename)?;
    let (action, title, replacement, detail) = match body["operation"].as_str() {
        Some("replace") => {
            let draft = relative(&body["draft"])?;
            let bytes = read(&root, draft)?;
            let detail = format!(
                "Replace {} bytes with {} bytes from {}.",
                old.len(),
                bytes.len(),
                draft.display()
            );
            (
                Action::Replace,
                format!("Replace {}?", target.display()),
                Some(bytes),
                detail,
            )
        }
        Some("delete") => (
            Action::Delete,
            format!("Delete {}?", target.display()),
            None,
            format!("Remove this {}-byte file from the workspace.", old.len()),
        ),
        _ => return Err(bad("Choose replace or delete")),
    };
    if !app.approve(&bot, action, &title, Some(&detail)).await {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "The file change was denied or expired".into(),
        ));
    }
    let _mutation = app.workspace_changes.lock().unwrap();
    let target_dir = open_target()?;
    if read(&target_dir, filename)? != old {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "The target changed while approval was pending".into(),
        ));
    }
    match replacement {
        Some(bytes) => replace(&target_dir, filename, &bytes)?,
        None => target_dir
            .remove_file(filename)
            .map_err(|_| bad("Could not delete workspace file"))?,
    }
    Ok(Json(json!({"ok": true})))
}

fn replace(dir: &Dir, target: &FsPath, bytes: &[u8]) -> Result<(), ApiError> {
    let temp = PathBuf::from(format!(".zev-replace-{}", crate::short_id()));
    let permissions = dir
        .symlink_metadata(target)
        .map_err(|_| bad("File not found"))?
        .permissions();
    let mut file = dir
        .open_with(&temp, OpenOptions::new().write(true).create_new(true))
        .map_err(|_| bad("Could not create replacement file"))?;
    let written = file
        .write_all(bytes)
        .and_then(|_| file.set_permissions(permissions))
        .and_then(|_| file.sync_all());
    drop(file);
    if written
        .and_then(|_| dir.rename(&temp, dir, target))
        .is_err()
    {
        let _ = dir.remove_file(&temp);
        return Err(bad("Could not replace workspace file"));
    }
    Ok(())
}
