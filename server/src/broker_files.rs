//! Captured, approval-mediated project changes; command scratch space is separate.
use crate::{AppState, db::Bot, runner::Action};
use cap_std::fs::{Dir, OpenOptions};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Component, Path},
};
const MAX: u64 = 8 * 1024 * 1024;
fn path(s: &str) -> Result<&Path, String> {
    let p = Path::new(s);
    if s.is_empty() || s.len() > 512 || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err("Use a relative project file path".into());
    }
    Ok(p)
}
fn no_links(dir: &Dir, p: &Path) -> Result<(), String> {
    let mut prefix = std::path::PathBuf::new();
    for component in p.components() {
        prefix.push(component);
        if dir.symlink_metadata(&prefix).is_ok_and(|m| m.is_symlink()) {
            return Err("Symlink paths are not accessible to model file tools".into());
        }
    }
    Ok(())
}
fn read(dir: &Dir, p: &Path) -> Result<Option<Vec<u8>>, String> {
    no_links(dir, p)?;
    let metadata = match dir.symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Cannot inspect project file".into()),
    };
    if !metadata.is_file() || metadata.len() > MAX {
        return Err("Choose a regular file up to 8 MiB; symlinks are not editable".into());
    }
    let mut bytes = Vec::new();
    dir.open(p)
        .map_err(|_| "Cannot open file")?
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read file")?;
    if bytes.len() as u64 > MAX {
        return Err("File is too large".into());
    }
    Ok(Some(bytes))
}
/// Files the owner sent in chat (`.zev-files/<bot>/sent/...`) are readable; the rest of the Library is not.
fn owner_only(p: &Path, read: bool) -> bool {
    p.starts_with(".zev-files")
        && (!read
            || p.components()
                .nth(2)
                .is_none_or(|x| x.as_os_str() != "sent"))
}
fn scratch_dir(app: &crate::runner::App, bot: &str) -> std::path::PathBuf {
    app.cfg.data_dir.join("outputs").join(bot)
}
/// Host path to a bot's /outputs scratch directory.
pub fn scratch_root(app: &AppState, bot: &str) -> std::path::PathBuf {
    scratch_dir(app, bot)
}
/// Resolves a relative workspace or /outputs path safely without following symlinks.
pub fn resolve_named(app: &crate::runner::App, bot: &str, name: &str, scratch: bool) -> Result<std::path::PathBuf, String> {
    let p = path(name)?;
    let base = if scratch {
        scratch_dir(app, bot)
    } else if owner_only(p, true) {
        return Err("Received Library files are private to the owner".into());
    } else {
        app.cfg.workspace.clone()
    };
    if base.exists() {
        let dir = Dir::open_ambient_dir(&base, cap_std::ambient_authority())
            .map_err(|_| "Folder not found")?;
        no_links(&dir, p)?;
    }
    Ok(base.join(p))
}
/// Reads a file the model names: a relative workspace path, or with `scratch` a relative /outputs path.
pub fn read_named(app: &AppState, bot: &str, name: &str, scratch: bool) -> Result<Vec<u8>, String> {
    let p = path(name)?;
    let base = if scratch {
        scratch_dir(app, bot)
    } else if owner_only(p, true) {
        return Err("Received Library files are private to the owner".into());
    } else {
        app.cfg.workspace.clone()
    };
    let dir = Dir::open_ambient_dir(base, cap_std::ambient_authority())
        .map_err(|_| "Folder not found")?;
    read(&dir, p)?.ok_or_else(|| "File not found".into())
}
/// Reads an image file safely from host /tmp (canonicalized under /tmp, regular file <= 25 MB,
/// rejecting any path traversal or symlink escape).
pub fn read_tmp_image(rel: &str) -> Result<Vec<u8>, String> {
    let p = path(rel)?;
    let tmp_root = std::fs::canonicalize("/tmp").map_err(|_| "Host /tmp is unavailable".to_string())?;
    let candidate = tmp_root.join(p);
    let canon = std::fs::canonicalize(&candidate).map_err(|_| {
        format!(
            "/tmp/{rel} was not found on host /tmp (your shell's /tmp is an isolated tmpfs). Save images under /outputs/ (e.g. /outputs/screenshots/{}) and pass source: \"screenshots/{}\".",
            p.file_name().and_then(|n| n.to_str()).unwrap_or("image.jpg"),
            p.file_name().and_then(|n| n.to_str()).unwrap_or("image.jpg"),
        )
    })?;
    if !canon.starts_with(&tmp_root) {
        return Err("Refused: path escapes /tmp".into());
    }
    let meta = std::fs::metadata(&canon).map_err(|_| "Cannot read file metadata".to_string())?;
    if !meta.is_file() {
        return Err("Not a regular file".into());
    }
    if meta.len() > 25 * 1024 * 1024 {
        return Err("Image file exceeds 25 MB limit".into());
    }
    std::fs::read(&canon).map_err(|_| "Cannot read image file".into())
}

/// Opens a file the model names for sharing, at any size, without following links.
/// The caller copies it in pieces; nothing is read into memory here.
pub fn open_named(app: &AppState, bot: &str, name: &str, scratch: bool) -> Result<(std::fs::File, u64), String> {
    let p = path(name)?;
    let base = if scratch {
        scratch_dir(app, bot)
    } else if owner_only(p, true) {
        return Err("Received Library files are private to the owner".into());
    } else {
        app.cfg.workspace.clone()
    };
    let dir = Dir::open_ambient_dir(base, cap_std::ambient_authority())
        .map_err(|_| "Folder not found")?;
    no_links(&dir, p)?;
    let metadata = match dir.symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("File not found".into()),
        Err(_) => return Err("Cannot inspect project file".into()),
    };
    if !metadata.is_file() {
        return Err("Choose a regular file; symlinks are not shared".into());
    }
    let file = dir.open(p).map_err(|_| "Cannot open file")?;
    Ok((file.into_std(), metadata.len()))
}
/// Stores a new file in the bot's /outputs scratch space without following links planted there.
pub fn save_scratch(app: &AppState, bot: &str, name: &str, bytes: &[u8]) -> Result<(), String> {
    let p = path(name)?;
    let base = scratch_dir(app, bot);
    std::fs::create_dir_all(&base).map_err(|_| "Cannot open scratch folder")?;
    let dir = Dir::open_ambient_dir(base, cap_std::ambient_authority())
        .map_err(|_| "Cannot open scratch folder")?;
    if let Some(parent) = p.parent().filter(|p| !p.as_os_str().is_empty()) {
        dir.create_dir_all(parent)
            .map_err(|_| "Cannot create scratch folder")?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    dir.open_with(p, &options)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|_| "Cannot save scratch file".into())
}
/// Adds a piece to a scratch file this server is still writing, without following links.
pub fn append_scratch(app: &AppState, bot: &str, name: &str, bytes: &[u8]) -> Result<(), String> {
    let p = path(name)?;
    let dir = Dir::open_ambient_dir(scratch_dir(app, bot), cap_std::ambient_authority()).map_err(|_| "Cannot open scratch folder")?;
    no_links(&dir, p)?;
    let mut options = OpenOptions::new();
    options.append(true);
    dir.open_with(p, &options)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|_| "Cannot save scratch file".into())
}
/// Copies a large host file (a screen recording) into the bot's /outputs scratch space in pieces,
/// without following links planted there.
pub fn copy_into_scratch(app: &AppState, bot: &str, name: &str, from: &std::path::Path) -> Result<(), String> {
    let p = path(name)?;
    let base = scratch_dir(app, bot);
    std::fs::create_dir_all(&base).map_err(|_| "Cannot open scratch folder")?;
    let dir = Dir::open_ambient_dir(base, cap_std::ambient_authority())
        .map_err(|_| "Cannot open scratch folder")?;
    if let Some(parent) = p.parent().filter(|p| !p.as_os_str().is_empty()) {
        dir.create_dir_all(parent)
            .map_err(|_| "Cannot create scratch folder")?;
    }
    let mut source = std::fs::File::open(from).map_err(|_| "Cannot read recording")?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut target = dir.open_with(p, &options).map_err(|_| "Cannot save scratch file")?;
    std::io::copy(&mut source, &mut target).map_err(|_| "Cannot save scratch file")?;
    Ok(())
}
/// Writes a scratch file that may already exist, such as a repository bundle refreshed on every
/// checkout: written to a new temporary name, then renamed over the old file, so a reader never
/// sees half a file and a symlink at the name is replaced rather than followed.
pub fn replace_scratch(app: &AppState, bot: &str, name: &str, bytes: &[u8]) -> Result<(), String> {
    let p = path(name)?;
    let file = p.file_name().and_then(|f| f.to_str()).ok_or("Invalid scratch name")?;
    let temporary = p.with_file_name(format!(".{file}.{}.tmp", crate::short_id()));
    let temporary_name = temporary.to_str().ok_or("Invalid scratch name")?.to_string();
    save_scratch(app, bot, &temporary_name, bytes)?;
    let dir = Dir::open_ambient_dir(scratch_dir(app, bot), cap_std::ambient_authority())
        .map_err(|_| "Cannot open scratch folder")?;
    dir.rename(&temporary, &dir, p).map_err(|_| {
        let _ = dir.remove_file(&temporary);
        "Cannot replace scratch file".to_string()
    })
}
fn text(bytes: Vec<u8>) -> Result<Value, String> {
    let text = String::from_utf8(bytes)
        .map_err(|_| "This is a binary file; use shell inspection or share it with the owner")?;
    Ok(json!({"text":text}))
}
pub async fn apply(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    if let (Some("read"), Some(source)) = (v["operation"].as_str(), v["source"].as_str()) {
        let _ = crate::storage::ensure_output_local(app, &bot.id, source).await;
        return text(read_named(app, &bot.id, source, true)?);
    }
    let p = path(v["path"].as_str().ok_or("Missing file path")?)?;
    if owner_only(p, v["operation"] == "read") {
        return Err("Received Library files are private to the owner".into());
    }
    let root = Dir::open_ambient_dir(&app.cfg.workspace, cap_std::ambient_authority())
        .map_err(|_| "Workspace unavailable")?;
    let mut before = read(&root, p)?;
    if before.is_none()
        && v["operation"] == "read"
        && let Some(raw_path) = v["path"].as_str()
        && crate::storage::ensure_named_local(app, &bot.id, raw_path, false).await.ok().flatten().is_some()
    {
        before = read(&root, p)?;
    }
    let permissions = root.symlink_metadata(p).ok().map(|m| m.permissions());
    let operation = v["operation"].as_str().ok_or("Missing file operation")?;
    if operation == "read" {
        return text(before.ok_or("File not found")?);
    }
    let replacement = match operation {
        "write" => {
            if v.get("content").is_some() && v.get("source").is_some() {
                return Err("Choose content or a scratch source, not both".into());
            }
            let bytes = if let Some(content) = v["content"].as_str() {
                content.as_bytes().to_vec()
            } else {
                let scratch = Dir::open_ambient_dir(
                    scratch_dir(app, &bot.id),
                    cap_std::ambient_authority(),
                )
                .map_err(|_| "Scratch folder not found")?;
                read(
                    &scratch,
                    path(
                        v["source"]
                            .as_str()
                            .ok_or("Missing content or scratch source")?,
                    )?,
                )?
                .ok_or("Scratch source not found")?
            };
            if bytes.len() as u64 > MAX {
                return Err("File is too large".into());
            }
            Some(bytes)
        }
        "delete" => {
            if before.is_none() {
                return Err("File not found".into());
            }
            None
        }
        _ => return Err("Choose read, write or delete".into()),
    };
    let detail = match &replacement {
        Some(bytes) => format!(
            "{} bytes → {} bytes. Captured replacement:\n{}",
            before.as_ref().map_or(0, Vec::len),
            bytes.len(),
            if bytes.len() <= 32000 {
                String::from_utf8_lossy(bytes).into_owned()
            } else {
                format!(
                    "Binary or large artifact from {} ({} bytes)",
                    v["source"].as_str().unwrap_or("captured content"),
                    bytes.len()
                )
            }
        ),
        None => format!("Delete this {}-byte file.", before.as_ref().unwrap().len()),
    };
    if !app
        .approve(
            &bot.id,
            if replacement.is_some() {
                Action::Replace
            } else {
                Action::Delete
            },
            &format!("{operation} {}?", p.display()),
            Some(&detail),
        )
        .await
    {
        return Err("File change denied. No project file was changed.".into());
    }
    let _lock = app.workspace_changes.lock().unwrap();
    if read(&root, p)? != before {
        return Err(
            "The project file changed while approval was pending; request approval again".into(),
        );
    }
    let parent = p.parent().filter(|p| !p.as_os_str().is_empty());
    if replacement.is_some()
        && let Some(parent) = parent
    {
        root.create_dir_all(parent)
            .map_err(|_| "Cannot create project directory")?;
    }
    let dir = match parent {
        Some(p) => root.open_dir(p),
        None => root.try_clone(),
    }
    .map_err(|_| "Cannot open project directory")?;
    let name = Path::new(p.file_name().ok_or("Invalid filename")?);
    if let Some(bytes) = replacement {
        let temporary = format!(".zev-write-{}", crate::short_id());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let mut f = dir
            .open_with(&temporary, &options)
            .map_err(|_| "Cannot stage project file")?;
        let written = f
            .write_all(&bytes)
            .and_then(|_| match permissions {
                Some(p) => f.set_permissions(p),
                None => Ok(()),
            })
            .and_then(|_| f.sync_all());
        drop(f);
        if written
            .and_then(|_| dir.rename(&temporary, &dir, name))
            .is_err()
        {
            let _ = dir.remove_file(&temporary);
            return Err("Cannot commit project file".into());
        }
    } else {
        dir.remove_file(name)
            .map_err(|_| "Cannot delete project file")?;
    }
    Ok(json!({"ok":true,"path":p}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::Db,
        runner::{App, Config},
    };
    fn fixture() -> (AppState, Bot, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("zev-files-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(Path::new(":memory:")).unwrap();
        let bot = db.create_bot("Test", "#abcdef", "waddle", "pi", None, false);
        let app = App::new(
            db,
            Config {
                data_dir: dir.join("private"),
                workspace: dir.join("work"),
                user_name: "Owner".into(),
                bin_dir: dir.join("bin"),
                api_url: "http://localhost".into(),
                bot_token: "test-token".into(),
                run_timeout: std::time::Duration::from_secs(60),
                default_harness: "pi".into(),
            },
            None,
        );
        std::fs::create_dir_all(&app.cfg.workspace).unwrap();
        app.activate_for_test(&bot.id);
        (app, bot, dir)
    }
    async fn approval(app: &AppState, bot: &str) -> i64 {
        for _ in 0..50 {
            if let Some(m) = app
                .db
                .messages(bot, 50)
                .iter()
                .find(|m| m.question.as_ref().is_some_and(|q| q["state"] == "pending"))
            {
                return m.id;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("approval was not requested")
    }
    #[tokio::test]
    async fn denial_is_one_shot_and_does_not_remember_allow() {
        let (app, bot, dir) = fixture();
        let a = app.clone();
        let b = bot.clone();
        let task = tokio::spawn(async move {
            apply(
                &a,
                &b,
                &json!({"operation":"write","path":"test.txt","content":"approved only"}),
            )
            .await
        });
        let id = approval(&app, &bot.id).await;
        assert!(!app.cfg.workspace.join("test.txt").exists());
        assert!(app.decide_approval(&bot.id, id, false, true).unwrap());
        assert!(task.await.unwrap().is_err());
        assert_eq!(app.db.permission(Action::Replace.key(), "ask"), "ask");
        assert!(!app.decide_approval(&bot.id, id, true, false).unwrap());
        assert!(!app.cfg.workspace.join("test.txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test]
    async fn command_allow_does_not_grant_file_writes_and_stale_edits_fail() {
        let (app, bot, dir) = fixture();
        app.db
            .set_permission(Action::Command.key(), "allow")
            .unwrap();
        std::fs::write(app.cfg.workspace.join("test.txt"), "original").unwrap();
        let a = app.clone();
        let b = bot.clone();
        let task = tokio::spawn(async move {
            apply(
                &a,
                &b,
                &json!({"operation":"write","path":"test.txt","content":"replacement"}),
            )
            .await
        });
        let id = approval(&app, &bot.id).await;
        std::fs::write(app.cfg.workspace.join("test.txt"), "owner edit").unwrap();
        assert!(app.decide_approval(&bot.id, id, true, false).unwrap());
        assert!(
            task.await
                .unwrap()
                .unwrap_err()
                .contains("changed while approval")
        );
        assert_eq!(
            std::fs::read_to_string(app.cfg.workspace.join("test.txt")).unwrap(),
            "owner edit"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn outputs_files_are_readable_without_following_links() {
        let (app, bot, dir) = fixture();
        save_scratch(&app, &bot.id, "checkouts/app/src/main.ts", b"export {}").unwrap();
        let read = |source: &str| json!({"operation":"read","source":source});
        let text = apply(&app, &bot, &read("checkouts/app/src/main.ts")).await;
        assert_eq!(text.unwrap()["text"], "export {}");
        std::fs::write(dir.join("secret"), "private").unwrap();
        std::os::unix::fs::symlink(&dir, scratch_dir(&app, &bot.id).join("escape")).unwrap();
        for bad in ["../secret", "/tmp/app/src/main.ts", "escape/secret"] {
            assert!(apply(&app, &bot, &read(bad)).await.is_err(), "{bad}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn library_and_symlink_escapes_are_denied() {
        let (app, bot, dir) = fixture();
        std::fs::write(dir.join("secret"), "private").unwrap();
        std::os::unix::fs::symlink(&dir, app.cfg.workspace.join("escape")).unwrap();
        for p in [
            "../secret",
            "/etc/passwd",
            "escape/secret",
            ".zev-files/bot/received/file",
        ] {
            assert!(
                apply(&app, &bot, &json!({"operation":"read","path":p}))
                    .await
                    .is_err(),
                "{p}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn named_reads_and_scratch_saves_stay_inside() {
        let (app, bot, dir) = fixture();
        std::fs::create_dir_all(app.cfg.workspace.join(".zev-files/b/sent/1")).unwrap();
        std::fs::write(
            app.cfg.workspace.join(".zev-files/b/sent/1/shot.png"),
            "png",
        )
        .unwrap();
        assert_eq!(
            read_named(&app, &bot.id, ".zev-files/b/sent/1/shot.png", false).unwrap(),
            b"png"
        );
        assert!(read_named(&app, &bot.id, ".zev-files/b/received/1/x.png", false).is_err());
        assert!(read_named(&app, &bot.id, "../secret", true).is_err());
        save_scratch(&app, &bot.id, "shots/a.png", b"one").unwrap();
        assert_eq!(
            read_named(&app, &bot.id, "shots/a.png", true).unwrap(),
            b"one"
        );
        assert!(save_scratch(&app, &bot.id, "shots/a.png", b"two").is_err());
        let target = dir.join("host-file");
        std::os::unix::fs::symlink(&target, scratch_dir(&app, &bot.id).join("planted")).unwrap();
        assert!(save_scratch(&app, &bot.id, "planted", b"x").is_err());
        assert!(!target.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
