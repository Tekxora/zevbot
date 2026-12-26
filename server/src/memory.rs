//! A bot's durable memory: one Markdown file in its private folder, part of every prompt.
//! Each change keeps the version before it, and a teammate can never have old memory removed:
//! that is the owner's decision (ADR 0055).
use crate::{db::Bot, runner::App, vault};
use serde_json::{Value, json};
use std::path::Path;

/// Far more than any bot has used, and still small beside the model's context.
pub const LIMIT: usize = 100_000;
/// Earlier versions kept in `memory-history`.
const VERSIONS: usize = 40;
pub const HISTORY: &str = "memory-history";

/// Two sub-agents of one bot never save over each other.
static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn ordinary(app: &App, bot: &str) -> Result<std::path::PathBuf, String> {
    let path = app.memory_file(bot);
    if std::fs::symlink_metadata(app.bot_dir(bot)).is_ok_and(|m| m.is_symlink()) || std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return Err("Memory must be an ordinary file in this bot's private directory".into());
    }
    Ok(path)
}

pub async fn run(app: &App, bot: &Bot, v: &Value) -> Result<Value, String> {
    let given = |k: &str| v[k].as_str();
    if let Some(mate) = given("bot").filter(|b| !b.trim().is_empty()) {
        let mate = crate::team::mate(app, bot, mate)?;
        if ["text", "add", "old", "new"].iter().any(|k| v[*k].is_string()) {
            return Err(format!("Only {} can change that memory. Send them the fact with ask_bot.", mate.name));
        }
        let text = tokio::fs::read_to_string(ordinary(app, &mate.id)?).await.unwrap_or_default();
        return Ok(json!({"bot":mate.name,"memory":vault::redact(&app.cfg.data_dir, text)?}));
    }
    let _one = SAVING.lock().await;
    let path = ordinary(app, &bot.id)?;
    let before = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Err("Cannot read the memory now; nothing was changed".into()),
    };
    let after = match (given("text"), given("add"), given("old"), given("new")) {
        (None, None, None, None) => return Ok(json!({"memory":before})),
        (Some(text), None, None, None) => text.to_string(),
        (None, Some(add), None, None) if !add.trim().is_empty() => format!("{}\n\n{}\n", before.trim_end(), add.trim()).trim_start().to_string(),
        (None, None, Some(old), Some(new)) if !old.is_empty() => match before.matches(old).count() {
            1 => before.replacen(old, new, 1),
            n => return Err(format!("old stands in the memory {n} times; give a passage that stands there exactly once")),
        },
        _ => return Err("Give add (new lines for the end), or old and new (one passage), or text (the whole memory), or nothing to read it".into()),
    };
    if after.len() > LIMIT {
        return Err(format!("Memory would be {} bytes; the limit is {LIMIT}. Nothing was changed. Do not shorten old memory yourself: tell the owner and let them decide.", after.len()));
    }
    if app.is_answering_peer(&bot.id) && let Some(lost) = lost_line(&before, &after) {
        return Err(format!("Nothing was changed. A teammate asked for this, and it would remove or reword old memory (\"{}\"). Only the owner decides that. Use add for new lines and leave the old ones word for word.", lost.chars().take(120).collect::<String>()));
    }
    // Saved Vault passwords never go into memory, even if the model copies one.
    let after = vault::redact(&app.cfg.data_dir, after)?;
    if after != before {
        keep(&app.bot_dir(&bot.id).join(HISTORY), &before)?;
        let new = path.with_extension("new");
        tokio::fs::write(&new, &after).await.map_err(|_| "Cannot save memory")?;
        tokio::fs::rename(&new, &path).await.map_err(|_| "Cannot save memory")?;
    }
    Ok(json!({"saved":true,"bytes":after.len(),"limit":LIMIT,"note":"The version before this one is kept by the runtime."}))
}

/// The first line of the old memory that the new one no longer has.
fn lost_line<'a>(before: &'a str, after: &str) -> Option<&'a str> {
    let mut left = std::collections::HashMap::<&str, usize>::new();
    for l in after.lines() {
        *left.entry(l.trim_end()).or_default() += 1;
    }
    before.lines().filter(|l| !l.trim().is_empty()).find(|l| match left.get_mut(l.trim_end()) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    })
}

/// Keeps a version before it is replaced; the oldest ones go.
fn keep(dir: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    if text.trim().is_empty() {
        return Ok(());
    }
    let failed = |_| "The old memory could not be kept first, so nothing was changed".to_string();
    std::fs::create_dir_all(dir).map_err(failed)?;
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let name = format!("{:013}-{}.md", crate::db::now(), crate::short_id());
    options.open(dir.join(name)).and_then(|mut f| f.write_all(text.as_bytes())).map_err(failed)?;
    let mut all: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "md")).collect();
    all.sort();
    for old in all.iter().take(all.len().saturating_sub(VERSIONS)) {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_grows_by_small_changes_and_every_version_is_kept() {
        let dir = std::env::temp_dir().join(format!("zev-memory-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Writer", "#abcdef", "waddle", "pi", None, false);
        app.init_bot_files(&bot);
        let old = format!("# Writer\n- Rule one\n{}", "- a line of training\n".repeat(760));
        assert!(old.len() > 15_900);
        run(&app, &bot, &json!({"text":old})).await.unwrap();
        run(&app, &bot, &json!({"add":"## SEO\n- New rule"})).await.unwrap();
        run(&app, &bot, &json!({"old":"- Rule one","new":"- Rule 1"})).await.unwrap();
        let now = run(&app, &bot, &json!({})).await.unwrap()["memory"].as_str().unwrap().to_string();
        assert_eq!(now, format!("{}\n\n## SEO\n- New rule\n", old.trim_end().replace("Rule one", "Rule 1")));
        assert!(run(&app, &bot, &json!({"old":"- a line of training","new":""})).await.unwrap_err().contains("760 times"));
        assert!(run(&app, &bot, &json!({"text":"x".repeat(LIMIT + 1)})).await.unwrap_err().contains("Do not shorten"));
        assert_eq!(std::fs::read_to_string(app.memory_file(&bot.id)).unwrap(), now);
        let kept = std::fs::read_dir(app.bot_dir(&bot.id).join(HISTORY)).unwrap().count();
        assert_eq!(kept, 3, "the first file, the long one and the one with the new rule");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_shortened_line_counts_as_lost() {
        let old = "# A\n- one\n- one\n\n- two";
        assert_eq!(lost_line(old, "# A\n- one\n- one\n- two\n- three"), None);
        assert_eq!(lost_line(old, "# A\n- one\n- two"), Some("- one"));
        assert_eq!(lost_line(old, "# A\n- one\n- one\n- tw"), Some("- two"));
    }
}
