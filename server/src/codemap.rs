//! Code maps: what a bot learned about a repository (layout, entry points, commands, past bug
//! locations), kept in its data folder between tasks so a new task starts from the map instead
//! of exploring the repository again.
use crate::AppState;
use std::path::PathBuf;

/// Longest map kept; a map is a summary, not a copy of the code.
pub const MAX_MAP: usize = 16_000;
const HEADER: &str = "<!-- zev-code-map commit=";

#[derive(Debug, PartialEq)]
pub struct Map {
    /// The commit the map describes, when the bot gave one.
    pub commit: Option<String>,
    pub text: String,
}

fn file(app: &AppState, bot: &str, repository: &str) -> PathBuf {
    app.bot_dir(bot)
        .join("code-maps")
        .join(format!("{}.md", repository.replace('/', "__")))
}

/// A commit id as git prints it: 7 to 40 hex digits.
pub fn valid_commit(commit: &str) -> bool {
    (7..=40).contains(&commit.len()) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse(raw: &str) -> Map {
    if let Some(rest) = raw.strip_prefix(HEADER)
        && let Some((commit, text)) = rest.split_once(" -->\n")
    {
        return Map {
            commit: valid_commit(commit).then(|| commit.to_string()),
            text: text.to_string(),
        };
    }
    Map { commit: None, text: raw.to_string() }
}

pub fn read(app: &AppState, bot: &str, repository: &str) -> Option<Map> {
    std::fs::read_to_string(file(app, bot, repository))
        .ok()
        .map(|raw| parse(&raw))
}

/// Replaces the map, written atomically.
pub fn write(
    app: &AppState,
    bot: &str,
    repository: &str,
    text: &str,
    commit: Option<&str>,
) -> Result<usize, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Give the map as content".into());
    }
    if text.chars().count() > MAX_MAP {
        return Err(format!("Keep the map under {MAX_MAP} characters: summarise, do not copy code"));
    }
    if commit.is_some_and(|c| !valid_commit(c)) {
        return Err("commit must be the hex id from git rev-parse HEAD".into());
    }
    let path = file(app, bot, repository);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|_| "Cannot save the code map")?;
    let body = match commit {
        Some(c) => format!("{HEADER}{c} -->\n{text}\n"),
        None => format!("{text}\n"),
    };
    let temporary = path.with_extension("md.tmp");
    std::fs::write(&temporary, body).map_err(|_| "Cannot save the code map")?;
    std::fs::rename(&temporary, &path).map_err(|_| "Cannot save the code map")?;
    Ok(text.chars().count())
}

/// Repositories with a map whose name the owner's message mentions, such as "Acme".
pub fn mentioned(app: &AppState, bot: &str, message: &str) -> Vec<(String, Map)> {
    let words: Vec<String> = message
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .map(str::to_string)
        .collect();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(app.bot_dir(bot).join("code-maps")).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(repository) = name.strip_suffix(".md").map(|n| n.replacen("__", "/", 1)) else {
            continue;
        };
        let short = repository.rsplit('/').next().unwrap_or(&repository).to_lowercase();
        if words.contains(&short)
            && let Some(map) = read(app, bot, &repository)
        {
            found.push((repository, map));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// How a map enters the model's context at the start of a task.
/// The map's past-bugs section (`## Past bugs`, or the older `## Known bug locations`).
pub fn past_bugs(text: &str) -> Option<&str> {
    let start = ["## Past bugs", "## Known bug locations"]
        .iter()
        .find_map(|h| text.find(h))?;
    let body = &text[start..];
    let end = body[3..].find("\n## ").map_or(body.len(), |i| i + 3);
    Some(body[..end].trim())
}

pub fn context_note(repository: &str, map: &Map) -> String {
    let bugs = past_bugs(&map.text)
        .map(|b| format!("\n[Past bugs in {repository}: if the owner's symptom looks like one of these (same screen, same kind of failure), check those file:line locations first, before any other reading, live data or server access.]\n{b}\n"))
        .unwrap_or_default();
    let preview = crate::preview::map_note(repository).map(|n| format!("\n\n{n}")).unwrap_or_default();
    format!(
        "[Code map you saved for {repository}{}. Start from it instead of exploring the repository again; check the exact lines before you change them, and update the map with code_map write before your final report.]{bugs}\n{}{preview}",
        map.commit.as_deref().map(|c| format!(" at commit {c}")).unwrap_or_default(),
        map.text
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_are_kept_per_repository_and_found_by_name() {
        let dir = std::env::temp_dir().join(format!("zev-map-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        assert_eq!(read(&app, "b1", "acme-inc/Acme"), None);
        assert!(write(&app, "b1", "acme-inc/Acme", " ", None).is_err());
        assert!(write(&app, "b1", "acme-inc/Acme", "x", Some("not-a-sha")).is_err());
        assert!(write(&app, "b1", "acme-inc/Acme", &"x".repeat(MAX_MAP + 1), None).is_err());
        write(&app, "b1", "acme-inc/Acme", "# Acme\n- dashboard/src/components/zev", Some("abc1234")).unwrap();
        let map = read(&app, "b1", "acme-inc/Acme").unwrap();
        assert_eq!(map.commit.as_deref(), Some("abc1234"));
        assert_eq!(map.text, "# Acme\n- dashboard/src/components/zev\n");
        let found = mentioned(&app, "b1", "Acme ke sidebar mein themes theek karo");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "acme-inc/Acme");
        assert!(mentioned(&app, "b1", "beacon ka kaam").is_empty());
        assert!(mentioned(&app, "b2", "Acme").is_empty(), "maps belong to one bot");
        assert!(context_note("acme-inc/Acme", &map).contains("at commit abc1234"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn past_bugs_lead_the_context() {
        let text = "# Map\n## Layout\n- api/\n## Past bugs\n- Cards never show -> status done vs complete (Zev.tsx:838)\n## Conventions\n- npm";
        assert_eq!(past_bugs(text), Some("## Past bugs\n- Cards never show -> status done vs complete (Zev.tsx:838)"));
        let note = context_note("o/app", &Map { text: text.into(), commit: None });
        assert!(note.find("check those file:line locations first").unwrap() < note.find("# Map").unwrap());
        assert_eq!(past_bugs("# Map\n## Layout"), None);
    }
}
