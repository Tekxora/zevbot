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
    if v["find"].is_string() || v["parts"].is_array() {
        let text = tokio::fs::read_to_string(ordinary(app, &bot.id)?).await.unwrap_or_default();
        return Ok(look_up(&text, v));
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

/// Memory up to this size is in the prompt whole.
const WHOLE: usize = 14_000;
/// Of a longer one: this much of the newest, and this much of the rules before it.
const NEWEST: usize = 5_000;
const RULES: usize = 7_000;
const OPENING: usize = 130;

/// The memory's parts: paragraphs, each heading with what follows it.
fn parts(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut heading = false;
    for p in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        match out.last_mut() {
            Some(last) if heading => {
                last.push_str("\n\n");
                last.push_str(p);
            }
            _ => out.push(p.to_string()),
        }
        heading = p.starts_with('#') && !p.contains('\n');
    }
    out
}

/// How likely a part says how work must be done, rather than what happened on a day.
fn is_rule(part: &str) -> bool {
    const WORDS: &[&str] = &["rule", "always", "never", "from now on", "standing", "standard", "non-negotiable", "correction", "applies to", "hidayat", "hamesha", "kabhi", "hukm", "faisla", "current"];
    let head = part.lines().find(|l| l.trim_matches(['#', ' ']).len() > 3).unwrap_or("").chars().take(200).collect::<String>().to_lowercase();
    WORDS.iter().any(|w| head.contains(w))
}

/// What of the memory goes into every prompt. A short one goes in whole. Of a long one: the
/// newest parts and the rules in full, and the opening of every other part with its number, which
/// the memory tool opens. The file itself is never shortened (ADR 0055, ADR 0066).
pub fn for_prompt(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= WHOLE {
        return text.to_string();
    }
    let parts = parts(text);
    let size = |i: usize| parts[i].chars().count();
    let mut whole = vec![false; parts.len()];
    let mut left = NEWEST;
    for i in (0..parts.len()).rev() {
        if size(i) > left {
            break;
        }
        left -= size(i);
        whole[i] = true;
    }
    let mut left = left.min(NEWEST) + RULES;
    for i in (0..parts.len()).rev() {
        let must = parts[i].lines().any(|l| l.trim_start().starts_with("Email rule:"));
        if !whole[i] && (must || is_rule(&parts[i]) && size(i) <= left) {
            left = left.saturating_sub(size(i));
            whole[i] = true;
        }
    }
    let mut out = String::from("[Your memory is long, so this is its index: the rules and the newest parts are whole; of the others you see only the opening, ending in …. Before work that such a part is about, open it with the memory tool: parts with the numbers, or find with a word. Never answer or act from an opening alone.]");
    for (i, p) in parts.iter().enumerate() {
        if whole[i] {
            out.push_str(&format!("\n\n[{}] {p}", i + 1));
        } else {
            let flat = p.split_whitespace().collect::<Vec<_>>().join(" ");
            let opening: String = flat.chars().take(OPENING).collect();
            out.push_str(&format!("\n[{}] {opening}…", i + 1));
        }
    }
    out
}

/// The numbered parts asked for, or those that hold every word of `find`.
fn look_up(text: &str, v: &Value) -> Value {
    const ROOM: usize = 24_000;
    let parts = parts(text.trim());
    let wanted: Vec<usize> = v["parts"].as_array().into_iter().flatten().filter_map(|n| n.as_u64()).map(|n| n as usize).collect();
    let words: Vec<String> = v["find"].as_str().unwrap_or("").to_lowercase().split_whitespace().map(str::to_string).collect();
    let (mut found, mut room, mut more) = (vec![], ROOM, vec![]);
    for (i, p) in parts.iter().enumerate().rev() {
        let low = p.to_lowercase();
        if !(wanted.contains(&(i + 1)) || !words.is_empty() && words.iter().all(|w| low.contains(w))) {
            continue;
        }
        let size = p.chars().count();
        if size > room && !found.is_empty() {
            more.push(i + 1);
            continue;
        }
        room = room.saturating_sub(size);
        found.push(json!({"part":i + 1,"text":p}));
    }
    found.reverse();
    json!({"parts":found,"of":parts.len(),"more_parts_that_match":more})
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
    fn a_long_memory_gives_every_prompt_its_rules_and_an_index() {
        assert_eq!(for_prompt("# Writer\n- short\n"), "# Writer\n- short");
        let mut text = String::from("## Rules\n- Rule: never post twice\n\nEmail rule: Bizmail goes to the shop owner only\n");
        for i in 0..60 {
            text.push_str(&format!("\n## 2026-10-{i:02} log\n- opening{i} {} tailword{i}\n", "work ".repeat(100)));
        }
        let shown = for_prompt(&text);
        assert!(shown.chars().count() < text.chars().count() / 2, "{}", shown.len());
        for needed in ["never post twice", "Email rule: Bizmail goes to the shop owner only", "opening0", "opening59", "tailword59"] {
            assert!(shown.contains(needed), "{needed}");
        }
        assert!(!shown.contains("tailword3 ") && !shown.contains("tailword3\n"));
        // The part that is only an opening is found by word and by number, whole.
        let hit = look_up(&text, &json!({"find":"TAILWORD3 log"}));
        let part = hit["parts"].as_array().unwrap().iter().find(|p| p["text"].as_str().unwrap().contains("opening3 ")).unwrap().clone();
        let again = look_up(&text, &json!({"parts":[part["part"]]}));
        assert_eq!(again["parts"][0]["text"], part["text"]);
        assert!(shown.contains(&format!("[{}] ", part["part"])));
    }

    #[test]
    fn a_shortened_line_counts_as_lost() {
        let old = "# A\n- one\n- one\n\n- two";
        assert_eq!(lost_line(old, "# A\n- one\n- one\n- two\n- three"), None);
        assert_eq!(lost_line(old, "# A\n- one\n- two"), Some("- one"));
        assert_eq!(lost_line(old, "# A\n- one\n- one\n- tw"), Some("- two"));
    }
}
