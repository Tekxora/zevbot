//! After a restart, safe interrupted work goes on by itself. A second mail, payment,
//! publish, upload or deploy is worse than a question, so those still wait for the owner.
//! A crash loop cannot resume the same task forever.

use crate::runner::App;
use serde_json::Value;

/// How many times one task may start again after a restart before the owner is asked.
pub const MAX_AUTO_RESUMES: u32 = 2;

/// Whether repeating this interrupted work could double an outside effect.
pub fn needs_owner(app: &App, bot: &str, since_ms: i64, _request: &str) -> bool {
    log_has_outside(app, bot, since_ms)
}

/// The owner's words ask for a send, a publish, a payment, an upload or a deploy.
pub fn outside_request(text: &str) -> bool {
    let low = text.to_lowercase();
    [
        "send ", "email", "e-mail", "gmail", "whatsapp", "publish", "post to", "tweet",
        "pay ", "payment", "invoice", "deploy", "go live", "upload to", "submit",
    ]
    .iter()
    .any(|w| low.contains(w))
}

fn log_has_outside(app: &App, bot: &str, since_ms: i64) -> bool {
    let dir = app.bot_dir(bot);
    for name in ["actions.jsonl", "actions.previous.jsonl"] {
        let Ok(text) = std::fs::read_to_string(dir.join(name)) else { continue };
        for line in text.lines() {
            let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
            let at = entry["at"].as_u64().unwrap_or(0) as i64;
            // `at` is seconds; task times are milliseconds.
            if at > 0 && at * 1000 + 999 < since_ms {
                continue;
            }
            if entry_is_outside(&entry) {
                return true;
            }
        }
    }
    false
}

fn entry_is_outside(entry: &Value) -> bool {
    let tool = entry["tool"].as_str().unwrap_or("");
    let raw = entry["args"].as_str().unwrap_or("");
    let args: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    let tool = tool.rsplit(':').next().unwrap_or(tool);
    let op = args["operation"].as_str().unwrap_or("").to_lowercase();
    let command = args["command"].as_str().unwrap_or(raw);
    match tool {
        "gmail" => matches!(op.as_str(), "send" | "reply" | "forward") || raw.to_lowercase().contains("\"operation\":\"send\""),
        "youtube" | "tiktok" | "linkedin" | "meta" | "poster" | "planner" => {
            matches!(op.as_str(), "published" | "update_published" | "update_remote" | "upload" | "publish" | "post")
        }
        "content" => matches!(op.as_str(), "upload_image" | "save"),
        "article_planner" => matches!(op.as_str(), "schedule" | "publish_now" | "delete"),
        "github" => {
            let method = args["method"].as_str().unwrap_or("").to_ascii_uppercase();
            !method.is_empty() && method != "GET"
        }
        "repo" => op == "push",
        "ads" => matches!(op.as_str(), "request"),
        "composio" => {
            let slug = args["slug"].as_str().unwrap_or(raw).to_ascii_uppercase();
            !["LIST", "GET", "SEARCH", "READ", "FETCH", "INSPECT"].iter().any(|w| slug.contains(w))
        }
        "database" => {
            let query = args["query"].as_str().unwrap_or(raw);
            !crate::broker::read_only_query(query)
        }
        "server_shell" | "shell" | "job" => host_command_is_outside(command),
        "browser" => op == "upload",
        "report" => op == "post",
        _ => false,
    }
}

/// A local render, build or draft can run again. A deploy, a push, a payment, or
/// a command that changes the live server must wait: repeating it could double
/// the effect. An ordinary script or ffmpeg write is local work, so it resumes.
fn host_command_is_outside(command: &str) -> bool {
    let low = command.to_lowercase();
    if crate::hostjobs::deploys(command)
        || low.contains("git push")
        || low.split_whitespace().any(|w| w == "scp" || w.ends_with("/scp"))
        || ["sendmail", "mail ", "publish", "deploy"].iter().any(|w| low.contains(w))
    {
        return true;
    }
    matches!(
        crate::server_guard::every_time(command),
        Some(
            "it changes or deletes database data"
                | "it can wipe a disk"
                | "it turns the whole server off"
                | "it changes who can get into the server"
                | "it puts a website change live, which waits for your word"
                | "it removes something or sends it away for good"
        )
    )
}

fn count_key(bot: &str, id: i64) -> String {
    format!("auto_resume:{bot}:{id}")
}

pub fn resume_count(app: &App, bot: &str, id: i64) -> u32 {
    app.db.permission(&count_key(bot, id), "0").parse().unwrap_or(0)
}

pub fn bump_resume(app: &App, bot: &str, id: i64) {
    let next = resume_count(app, bot, id) + 1;
    let _ = app.db.set_permission(&count_key(bot, id), &next.to_string());
}

pub fn under_limit(app: &App, bot: &str, id: i64) -> bool {
    resume_count(app, bot, id) < MAX_AUTO_RESUMES
}

/// Note added to a resumed worker's brief.
pub fn resume_brief(brief: &str) -> String {
    format!(
        "{brief}\n\nA server restart interrupted this work. Continue from the first unfinished step. Check what is already on disk before you redo a step. Do not send, publish, pay, upload or deploy again if that already happened."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn outside_requests_are_recognised() {
        assert!(outside_request("Send this email to the client"));
        assert!(outside_request("Please deploy the site"));
        assert!(outside_request("Publish the reel on Instagram"));
        assert!(!outside_request("Render the product video and check the frames"));
        assert!(!outside_request("Inspect the mp4 and write the script"));
    }

    #[test]
    fn a_render_log_is_safe_and_a_send_is_not() {
        let dir = std::env::temp_dir().join(format!("zev-resume-log-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Editor", "#abcdef", "waddle", "pi", None, false);
        std::fs::create_dir_all(app.bot_dir(&bot.id)).unwrap();
        let path = app.bot_dir(&bot.id).join("actions.jsonl");
        std::fs::write(&path, format!("{}\n", json!({"tool":"video_inspect","args":"{\"path\":\"/outputs/a.mp4\"}","at": crate::owner_auth::now()}))).unwrap();
        assert!(!needs_owner(&app, &bot.id, 0, "Check the video"));
        std::fs::write(&path, format!("{}\n", json!({"tool":"shell","args":"{\"command\":\"ffmpeg -i /outputs/a.mov /outputs/a.mp4\"}","at": crate::owner_auth::now()}))).unwrap();
        assert!(!needs_owner(&app, &bot.id, 0, "Render the video"));
        std::fs::write(&path, format!("{}\n", json!({"tool":"gmail","args":"{\"operation\":\"send\"}","at": crate::owner_auth::now()}))).unwrap();
        assert!(needs_owner(&app, &bot.id, 0, "Send the mail"));
        std::fs::write(&path, format!("{}\n", json!({"tool":"server_shell","args":"{\"command\":\"sudo site-deploy\"}","at": crate::owner_auth::now()}))).unwrap();
        assert!(needs_owner(&app, &bot.id, 0, "Deploy the site"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn auto_resume_stops_after_two_tries() {
        let dir = std::env::temp_dir().join(format!("zev-resume-limit-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        assert!(under_limit(&app, "b1", 9));
        bump_resume(&app, "b1", 9);
        assert!(under_limit(&app, "b1", 9));
        bump_resume(&app, "b1", 9);
        assert!(!under_limit(&app, "b1", 9));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_safe_interrupted_run_starts_again() {
        let dir = std::env::temp_dir().join(format!("zev-resume-safe-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Editor", "#abcdef", "waddle", "pi", None, false);
        let m = app.db.add_message(&bot.id, "user", "Render the video and check the frames", None, false, Some("running"));
        app.recover();
        let texts: Vec<String> = app.db.messages(&bot.id, 20).into_iter().filter(|m| m.role == "bot").map(|m| m.text).collect();
        assert!(texts.iter().any(|t| t.contains("Continuing") || t.contains("aage chal")), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("jari rakho") || t.contains("write \"continue\"")), "{texts:?}");
        let status = app.db.message(m.id).unwrap().status;
        assert!(matches!(status.as_deref(), Some("queued" | "running" | "done")), "{status:?}");
        app.stop(&bot.id);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_send_already_in_the_log_still_asks() {
        let dir = std::env::temp_dir().join(format!("zev-resume-send-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Inbox", "#abcdef", "waddle", "pi", None, false);
        std::fs::create_dir_all(app.bot_dir(&bot.id)).unwrap();
        std::fs::write(
            app.bot_dir(&bot.id).join("actions.jsonl"),
            format!("{}\n", json!({"tool":"gmail","args":"{\"operation\":\"send\"}","at": crate::owner_auth::now()})),
        )
        .unwrap();
        app.db.add_message(&bot.id, "user", "Send the mail", None, false, Some("running"));
        app.recover();
        let last = app.db.messages(&bot.id, 10).into_iter().rev().find(|m| m.role == "bot").unwrap();
        assert!(last.text.contains("jari rakho") || last.text.contains("continue"), "{}", last.text);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_crash_loop_asks_after_two_resumes() {
        let dir = std::env::temp_dir().join(format!("zev-resume-loop-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Editor", "#abcdef", "waddle", "pi", None, false);
        let m = app.db.add_message(&bot.id, "user", "Render the video", None, false, Some("running"));
        bump_resume(&app, &bot.id, m.id);
        bump_resume(&app, &bot.id, m.id);
        app.recover();
        let last = app.db.messages(&bot.id, 10).into_iter().rev().find(|m| m.role == "bot").unwrap();
        assert!(last.text.contains("jari rakho") || last.text.contains("continue"), "{}", last.text);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_cut_worker_with_its_message_starts_again() {
        let dir = std::env::temp_dir().join(format!("zev-resume-worker-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Editor", "#abcdef", "waddle", "pi", None, false);
        let m = app.db.add_message(&bot.id, "user", "Check the video", None, false, Some("done"));
        crate::agents::add_row(&app, "cut", &bot.id, "Reel check", "test: hang", m.id);
        app.recover();
        let texts: Vec<String> = app.db.messages(&bot.id, 20).into_iter().filter(|m| m.role == "bot").map(|m| m.text).collect();
        assert!(texts.iter().any(|t| t.contains("Reel check")), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("jari rakho") || t.contains("write \"continue\"")), "{texts:?}");
        app.stop(&bot.id);
        let _ = std::fs::remove_dir_all(dir);
    }
}
