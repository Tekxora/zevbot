//! What the owner sees of a bot's message. Bots tell each other where files are with sandbox
//! paths, checksums and shell commands; those mean nothing to the owner. A message that has them
//! goes out with a clean text beside the original, and with the files it names, which the web
//! and the phone show as previews.
//!
//! Only files that a bot's own message names are served, only from the shared workspace and that
//! bot's outputs, and never anything that looks like a secret.
use crate::{AppState, Res, db::Message, files::View, not_found, runner::App};
use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::Response,
};
use serde_json::{Value, json};

const MAX_FILES: usize = 40;
const ROOTS: [&str; 2] = ["/workspace", "/outputs"];
const SHOWABLE: [&str; 33] = [
    "png", "jpg", "jpeg", "gif", "webp", "mp4", "m4v", "webm", "mov", "mp3", "m4a", "wav", "ogg", "oga", "pdf", "md", "markdown", "txt",
    "csv", "tsv", "json", "srt", "vtt", "html", "docx", "doc", "xlsx", "xls", "pptx", "zip", "yaml", "yml", "xml",
];
const SECRET: [&str; 9] = ["secret", "credential", "password", "passwd", "token", "private", "apikey", "api-key", "api_key"];
const COMMANDS: [&str; 22] = [
    "mkdir", "cat", "cp", "mv", "ls", "cd", "rm", "sha256sum", "md5sum", "ffmpeg", "ffprobe", "tar", "unzip", "zip", "curl", "wget", "python",
    "python3", "node", "bash", "sh", "rsync",
];

/// A path in the text: where it starts, where it ends, and the path itself.
fn paths(text: &str) -> Vec<(usize, usize, &str)> {
    let mut out: Vec<(usize, usize, &str)> = Vec::new();
    for root in ROOTS {
        for (at, _) in text.match_indices(root) {
            let before = text[..at].chars().next_back();
            // `https://site.com/outputs` and `my/workspace` are not sandbox paths.
            if before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '~')) {
                continue;
            }
            let rest = &text[at + root.len()..];
            if rest.chars().next().is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_')) {
                continue;
            }
            let end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '→' | '—'))
                .unwrap_or(rest.len());
            let path = text[at..at + root.len() + end].trim_end_matches(['.', ':', '!', '?', '*']);
            out.push((at, at + path.len(), path));
        }
    }
    out.sort_unstable();
    out
}

/// The files a text names, in order, each once.
fn named(text: &str) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for (_, _, path) in paths(text) {
        let name = path.rsplit('/').next().unwrap_or("");
        let showable = name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && SHOWABLE.contains(&ext.to_ascii_lowercase().as_str()));
        let lower = path.to_ascii_lowercase();
        let hidden = path.split('/').any(|part| part.starts_with('.')) || SECRET.iter().any(|s| lower.contains(s));
        if showable && !hidden && !out.contains(&path) {
            out.push(path);
        }
    }
    out.truncate(MAX_FILES);
    out
}

/// The path without folders; a folder keeps its own name.
fn label(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("workspace")
}

fn is_hex(s: &str, least: usize) -> bool {
    s.len() >= least && s.bytes().all(|b| b.is_ascii_hexdigit()) && s.bytes().any(|b| b.is_ascii_digit())
}

/// Takes checksums out of a line, with the words that only introduce them.
fn without_checksum(line: &str) -> String {
    let mut out = line.to_string();
    // ASCII case only, so byte positions stay the same.
    while let Some(at) = ["sha256", "sha-256", "md5"].iter().filter_map(|w| out.to_ascii_lowercase().find(w)).min() {
        let after = &out[at..];
        let mut end = None;
        let mut pos = 0;
        for word in after.split_inclusive(|c: char| c.is_whitespace()) {
            let bare = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if pos > 60 {
                break;
            }
            if pos > 0 && is_hex(bare, 8) {
                end = Some(pos + word.find(bare).unwrap_or(0) + bare.len());
                break;
            }
            pos += word.len();
        }
        // "Full sha256 must be:" with the sum on the next line.
        let end = match end {
            Some(end) => at + end,
            None if after.trim_end().len() <= 24 => out.trim_end().len(),
            None => break,
        };
        let mut start = out[..at].trim_end_matches([' ', '(', ',', '`', '—', '–', '-', '*']).len();
        if out[..start].to_ascii_lowercase().ends_with("full") {
            start = out[..start - 4].trim_end_matches([' ', ',', '(']).len();
        }
        let tail = out[end..].trim_start_matches(['`', ')', '*']).to_string();
        out.truncate(start);
        out.push_str(&tail);
    }
    out.split(' ').filter(|w| !is_hex(w.trim_matches(|c: char| !c.is_ascii_alphanumeric()), 40)).collect::<Vec<_>>().join(" ")
}

/// The text without sandbox details. Between bots, commands and checksums go too; words to the
/// owner only lose the folders, since they may have asked for the rest.
fn clean(text: &str, between_bots: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            out.push(line.into());
            continue;
        }
        if fenced {
            out.push(line.into());
            continue;
        }
        let bare = line.trim().trim_start_matches(['-', '*', '$', '`', ' ', '•']);
        let found = paths(line);
        if between_bots && !found.is_empty() && bare.split_whitespace().next().is_some_and(|w| COMMANDS.contains(&w)) {
            continue;
        }
        let mut next = String::with_capacity(line.len());
        let mut at = 0;
        for (start, end, path) in found {
            if start < at {
                continue;
            }
            next.push_str(&line[at..start]);
            next.push_str(label(path));
            at = end;
        }
        next.push_str(&line[at..]);
        if between_bots {
            next = without_checksum(&next);
        }
        let empty = !next.chars().any(char::is_alphanumeric);
        if empty && line.chars().any(char::is_alphanumeric) {
            continue;
        }
        if empty && next.trim().is_empty() && out.last().is_some_and(|l| l.trim().is_empty()) {
            continue;
        }
        out.push(next.trim_end().into());
    }
    out.join("\n").trim().to_string()
}

/// The bot whose sandbox a message's paths belong to; None for the owner's own words.
fn author(m: &Message) -> Option<&str> {
    match m.role.as_str() {
        "bot" | "peer_reply" | "agent" => Some(&m.bot_id),
        "peer" | "reply" => Some(m.from_bot.as_deref().unwrap_or(&m.bot_id)),
        _ => None,
    }
}

fn split(path: &str) -> (&str, bool) {
    match path.strip_prefix("/outputs/") {
        Some(rel) => (rel, true),
        None => (path.strip_prefix("/workspace/").unwrap_or(path), false),
    }
}

/// Adds the owner's view (`shown`) to a message that has sandbox details.
pub fn dress(app: &App, mut m: Message) -> Message {
    let Some(author) = author(&m).map(str::to_string) else { return m };
    if let Some(report) = crate::reports::card(app, &m.text) {
        m.shown = Some(json!({"text": "", "files": [], "report": report}));
        return m;
    }
    if !ROOTS.iter().any(|r| m.text.contains(r)) {
        return m;
    }
    let between_bots = m.role != "bot";
    let words = clean(&m.text, between_bots);
    // A file the bot also sent as its own message already has its preview in the chat.
    let sent = if between_bots { Vec::new() } else { app.db.messages(&m.bot_id, 60) };
    let files: Vec<Value> = named(&m.text)
        .into_iter()
        .enumerate()
        .filter_map(|(n, path)| {
            let name = label(path);
            let (rel, scratch) = split(path);
            let full = crate::broker_files::resolve_named(app, &author, rel, scratch).ok()?;
            let bytes = if let Some(meta) = std::fs::symlink_metadata(&full).ok().filter(|f| f.is_file()) {
                meta.len()
            } else if scratch {
                crate::storage::get_object(&app.db.conn(), &crate::storage::output_key(&author, rel))?.size_bytes
            } else {
                return None;
            };
            if sent.iter().any(|x| x.id != m.id && x.text.contains(crate::files::ATTACHED) && x.text.contains(&format!("/{name}\""))) {
                return None;
            }
            Some(json!({"name": name, "bytes": bytes, "url": format!("/api/messages/{}/files/{n}", m.id)}))
        })
        .collect();
    if words != m.text || !files.is_empty() {
        m.shown = Some(json!({"text": words, "files": files}));
    }
    m
}

/// Streams the nth file a bot's message names.
pub async fn file(State(app): State<AppState>, Path((id, n)): Path<(i64, usize)>, Query(view): Query<View>, headers: HeaderMap) -> Res<Response> {
    let m = app.db.message(id).ok_or_else(|| not_found("File"))?;
    let author = author(&m).ok_or_else(|| not_found("File"))?;
    let path = *named(&m.text).get(n).ok_or_else(|| not_found("File"))?;
    let (rel, scratch) = split(path);
    if let Ok((file, len)) = crate::broker_files::open_named(&app, author, rel, scratch) {
        if scratch {
            crate::storage::touch_accessed(&app.db.conn(), &crate::storage::output_key(author, rel));
        }
        if view.poster {
            let full = crate::broker_files::resolve_named(&app, author, rel, scratch).map_err(|_| not_found("File"))?;
            return crate::poster::serve(&app, &full, headers).await;
        }
        return crate::files::serve_file(tokio::fs::File::from_std(file), label(path).to_string(), len, view.inline, headers).await;
    }
    let remote_obj = if scratch {
        crate::storage::get_object(&app.db.conn(), &crate::storage::output_key(author, rel))
    } else {
        None
    };
    if let Some(obj) = remote_obj {
        if view.poster {
            let restored = crate::storage::ensure_local(&app, &obj.local_key).await.map_err(|_| not_found("File"))?;
            return crate::poster::serve(&app, &restored, headers).await;
        }
        return crate::storage::serve_remote(&app, &obj, label(path), view.inline, headers).await;
    }
    Err(not_found("File"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const JOB: &str = "FILES (all in /workspace)\n- Video, 44 parts: /workspace/work/watch/parts/p00 to p43. Join into your own /outputs:\n  mkdir -p /outputs/work/watch && cat /workspace/work/watch/parts/p* > /outputs/work/watch/v6.mp4\n  Size 345528749 bytes, 326.5 s. Full sha256 must be:\n  bf61b28e1dcea648c857eafe1c0f75172cec04df57b7863820756871cc1f6491\n  If it differs, stop and tell me.\n- Thumbnail (number 2): /workspace/work/thumb/2-try-v2.jpg, sha256 starts de787fe9812e. Use the -v2 file, not 2-try.jpg.\n- Description: /workspace/work/watch/description.txt\n- Title: Claude Opus 5.6 Built a 3D Watch";

    #[test]
    fn the_owner_reads_names_not_paths_and_checksums() {
        let shown = clean(JOB, true);
        for gone in ["/workspace/", "/outputs", "sha256", "bf61b28e", "de787fe", "mkdir"] {
            assert!(!shown.contains(gone), "{gone} in:\n{shown}");
        }
        for kept in ["2-try-v2.jpg", "Use the -v2 file", "description.txt", "Title: Claude Opus 5.6 Built a 3D Watch", "Size 345528749 bytes", "If it differs"] {
            assert!(shown.contains(kept), "{kept} not in:\n{shown}");
        }
        let reply = clean("- Thumbnail: /workspace/a/2.jpg (sha256 de787fe9812e8a0d6826426e2f14bbc238a63c5003e4ef9544f81da58a3061ba), uploaded before publishing.", true);
        assert_eq!(reply, "- Thumbnail: 2.jpg, uploaded before publishing.");
        // Words to the owner keep what they may have asked for, and code stays code.
        let words = clean("**File:** `/outputs/reels/tour-1080p.mp4` (sha256 abcdef0123456789)\n```\ncat /workspace/a.txt\n```", false);
        assert_eq!(words, "**File:** `tour-1080p.mp4` (sha256 abcdef0123456789)\n```\ncat /workspace/a.txt\n```");
        let plain = "Visit https://site.com/outputs/x.png and read the sha256 page. Theek hai — ۱۲۳";
        assert_eq!(clean(plain, true), plain);
    }

    #[test]
    fn only_harmless_files_a_message_names_are_offered() {
        assert_eq!(named(JOB), ["/outputs/work/watch/v6.mp4", "/workspace/work/thumb/2-try-v2.jpg", "/workspace/work/watch/description.txt"]);
        let bad = "/workspace/.env /workspace/.zev-files/a/received/x/a.png /workspace/keys/api_key.txt /outputs/run.sh /workspace/id.pem /outputs/client-secret.json https://a.com/workspace/a.png";
        assert!(named(bad).is_empty(), "{:?}", named(bad));
    }
}
