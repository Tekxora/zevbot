//! Work one team bot hands to another, usually ZevBot to a teammate (ADR 0027).
//!
//! Each hand-off gets one row in the `delegations` table and one live card in the asker's
//! chat (a message with role "task"). The card moves from queued to running to done, failed
//! or stopped in place, so the owner sees the result the moment the teammate finishes,
//! without waiting for the asker's next model run. Work the owner gives a bot in its own
//! chat is never a delegation and is never reported to ZevBot.
use crate::{
    db::{Bot, Delegation, Message},
    runner::App,
};
use serde_json::{Value, json};
use std::sync::Arc;

/// How much of the task the card and the list show.
const TASK_CHARS: usize = 160;
/// How much of the teammate's reply the card shows.
const SUMMARY_CHARS: usize = 280;

/// A new hand-off: the ledger row and its card in the asker's chat.
pub fn start(app: &Arc<App>, from: &Bot, to: &Bot, peer: &Message) -> Delegation {
    let task = short(&peer.text, TASK_CHARS);
    let d = app.db.add_delegation(&from.id, &to.id, peer.id, &task);
    let card = app.db.add_message_from(
        &from.id,
        "task",
        &card_text(&d, &to.name),
        Some(&card(&d)),
        false,
        None,
        Some(&to.id),
    );
    app.db.set_delegation_card(d.id, card.id);
    app.show_message(&card);
    let d = app.db.delegation(d.id).unwrap_or(d);
    push(app, &d);
    d
}

/// The teammate started on the task.
pub fn running(app: &Arc<App>, peer: &Message) {
    if peer.role != "peer" {
        return;
    }
    let Some(d) = app.db.delegation_for(peer.id) else {
        return;
    };
    let begins_again = d.summary.as_deref() == Some(WAITS);
    if app.db.set_delegation_status(d.id, "running", begins_again.then_some("")) {
        update_card(app, d.id, false);
    }
}

/// The teammate's AI limit is used up: the work waits and goes on by itself.
pub fn waits(app: &Arc<App>, peer: &Message) {
    if let Some(d) = app.db.delegation_for(peer.id)
        && app.db.set_delegation_status(d.id, "queued", Some(WAITS))
    {
        update_card(app, d.id, false);
    }
}
const WAITS: &str = "Not finished: waiting for the AI limit, then it goes on by itself.";

/// Work that waits for the limit is still queued, and is shown as paused: never as done.
fn shown_status(d: &Delegation) -> &str {
    if d.status == "queued" && d.summary.as_deref() == Some(WAITS) { "paused" } else { &d.status }
}

/// The teammate finished: the card shows the outcome at once. `notify` is false when the
/// asker tells the owner in its own words.
pub fn finish(app: &Arc<App>, peer: &Message, replies: &[Message], notify: bool) {
    let Some(d) = app.db.delegation_for(peer.id) else {
        return;
    };
    let (status, summary) = outcome(replies);
    if app.db.set_delegation_status(d.id, status, Some(&summary)) {
        update_card(app, d.id, notify);
    }
}

/// After a restart: ends delegations whose task message a restart cut off (or that is gone).
pub fn settle(app: &Arc<App>) {
    for d in app.db.open_delegations() {
        let ended = app
            .db
            .message(d.peer_msg)
            .is_none_or(|m| m.status.as_deref() == Some("done"));
        if ended
            && app
                .db
                .set_delegation_status(d.id, "stopped", Some("Stopped before it finished."))
        {
            update_card(app, d.id, true);
        }
    }
}

/// Queued task messages the owner's Stop dropped from a teammate's queue.
pub fn dropped(app: &Arc<App>, messages: &[Message]) {
    for m in messages.iter().filter(|m| m.role == "peer") {
        if let Some(d) = app.db.delegation_for(m.id)
            && app
                .db
                .set_delegation_status(d.id, "stopped", Some("Stopped before it started."))
        {
            update_card(app, d.id, true);
        }
    }
}

/// What the web and the phone app show for a delegation: the row plus the teammate's live state.
pub fn view(app: &App, d: &Delegation) -> Value {
    let mut v = serde_json::to_value(d).unwrap_or(Value::Null);
    v["status"] = json!(shown_status(d));
    let to = app.db.bot(&d.to_bot);
    let from = app.db.bot(&d.from_bot);
    v["toName"] = json!(
        to.as_ref()
            .map(|b| b.name.clone())
            .unwrap_or_else(|| "A teammate".into())
    );
    v["fromName"] = json!(
        from.as_ref()
            .map(|b| b.name.clone())
            .unwrap_or_else(|| "A bot".into())
    );
    if matches!(d.status.as_str(), "queued" | "running") {
        let live = app.live_snapshot(&d.to_bot);
        let own = app
            .db
            .running_message(&d.to_bot)
            .is_some_and(|m| m.id == d.peer_msg);
        if own {
            let stage = live["stage"]
                .as_str()
                .filter(|s| crate::status::is_short_label(s));
            v["activity"] = json!(stage.unwrap_or("Working"));
            v["waitingForOwner"] = live["waitingForOwner"]["title"].clone();
        }
    }
    v
}

/// The newest delegations for the work panel, newest first.
pub fn list(app: &App, from: Option<&str>, limit: i64) -> Vec<Value> {
    app.db
        .delegations(from, limit)
        .iter()
        .map(|d| view(app, d))
        .collect()
}

/// The asker's own hand-offs for its system prompt, so it never tells the owner a teammate is
/// still busy with something that already finished.
pub fn prompt_lines(app: &App, from: &str) -> String {
    let since = crate::db::now() - 24 * 3_600_000;
    let lines: Vec<String> = app
        .db
        .delegations(Some(from), 8)
        .into_iter()
        .filter(|d| d.created_at > since || matches!(d.status.as_str(), "queued" | "running"))
        .map(|d| {
            let name = app
                .db
                .bot(&d.to_bot)
                .map(|b| b.name)
                .unwrap_or_else(|| "A teammate".into());
            let result = d
                .summary
                .as_deref()
                .map(|s| format!(": {s}"))
                .unwrap_or_default();
            format!("- To {name}: {} [{}{result}]", d.task, shown_status(&d))
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "\n\n## Work you handed out (live, last 24 hours)\nThe owner sees each of these as a small card in your chat; they get no notification from it. When a reply comes back, you tell them the result in your own words.\n{}",
        lines.join("\n")
    )
}

/// The history line the model reads for a card: what was handed to whom and how it ended.
pub fn history_text(m: &Message) -> String {
    let q = m.question.as_ref();
    let status = q.and_then(|q| q["status"].as_str()).unwrap_or("queued");
    let summary = q
        .and_then(|q| q["summary"].as_str())
        .map(|s| format!(" Result: {s}"))
        .unwrap_or_default();
    format!("({} Status: {status}.{summary})", m.text)
}

fn update_card(app: &Arc<App>, id: i64, notify: bool) {
    let Some(d) = app.db.delegation(id) else {
        return;
    };
    if let Some(card_id) = d.card_msg {
        let name = app
            .db
            .bot(&d.to_bot)
            .map(|b| b.name)
            .unwrap_or_else(|| "A teammate".into());
        let finished = matches!(d.status.as_str(), "done" | "failed" | "stopped");
        let mut shown = card(&d);
        if finished && !notify {
            // The bot itself tells the owner; phones leave the card out of the notifications.
            shown["quiet"] = json!(true);
        }
        app.db.set_question(card_id, &shown);
        app.db.set_text(card_id, &card_text(&d, &name));
        if let Some(m) = app.db.message(card_id) {
            if finished && notify {
                app.db.update_bot(
                    &d.from_bot,
                    crate::db::BotPatch {
                        unread: Some(true),
                        ..Default::default()
                    },
                );
            }
            if finished && notify {
                app.push_message(&m);
            } else {
                app.show_message(&m);
            }
        }
    }
    push(app, &d);
}

fn push(app: &App, d: &Delegation) {
    app.send(json!({"type": "delegation", "delegation": view(app, d)}));
}

fn card(d: &Delegation) -> Value {
    json!({
        "type": "delegation",
        "delegation": d.id,
        "to": d.to_bot,
        "task": d.task,
        "status": shown_status(d),
        "summary": d.summary,
        "startedAt": d.created_at,
        "finishedAt": d.finished_at,
    })
}

fn card_text(d: &Delegation, to: &str) -> String {
    match d.status.as_str() {
        "done" => format!("{to} finished: {}", d.summary.as_deref().unwrap_or(&d.task)),
        "failed" => format!(
            "{to} could not finish: {}",
            d.summary.as_deref().unwrap_or(&d.task)
        ),
        "stopped" => format!("{to} stopped: {}", d.task),
        _ => format!("Handed to {to}: {}", d.task),
    }
}

/// How the teammate's run ended, and its reply's first lines for the card.
fn outcome(replies: &[Message]) -> (&'static str, String) {
    if replies.is_empty() {
        return ("stopped", "Stopped before it replied.".into());
    }
    let failed = replies.last().is_some_and(|m| m.error);
    let text = replies
        .iter()
        .rev()
        .find(|m| !m.text.trim().is_empty())
        .map(|m| m.text.as_str())
        .unwrap_or("");
    let summary = short(&plain(&crate::runner::hide_file_paths(text)), SUMMARY_CHARS);
    let summary = if summary.is_empty() {
        "Finished with no text reply.".into()
    } else {
        summary
    };
    (if failed { "failed" } else { "done" }, summary)
}

/// Markdown marks and file links out, whitespace folded.
fn plain(text: &str) -> String {
    let no_links = regex_free_links(text);
    no_links
        .chars()
        .filter(|c| !"#*`>".contains(*c))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `[label](target)` becomes `label`.
fn regex_free_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after
            .find("](")
            .and_then(|mid| after[mid + 2..].find(')').map(|end| (mid, mid + 2 + end)))
        {
            Some((mid, end)) if !after[..mid].contains('\n') => {
                out.push_str(&after[..mid]);
                rest = &after[end + 1..];
            }
            _ => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The first sentences up to `limit` characters, cut at a word.
fn short(text: &str, limit: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    let cut: String = text.chars().take(limit).collect();
    let end = cut
        .rfind(". ")
        .map(|i| i + 1)
        .filter(|&i| i > limit / 2)
        .or_else(|| cut.rfind(' '))
        .unwrap_or(cut.len());
    format!("{}…", cut[..end].trim_end_matches([',', ';', ':', ' ']))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(text: &str, error: bool) -> Message {
        Message {
            id: 1,
            bot_id: "w".into(),
            role: "bot".into(),
            text: text.into(),
            question: None,
            error,
            status: None,
            from_bot: None,
            created_at: 0,
            reaction: None,
            shown: None,
            pinned: false,
        }
    }

    #[test]
    fn the_card_shows_the_reply_in_plain_words() {
        let (status, summary) = outcome(&[msg(
            "**Reel tayyar hai.** File [reel.mp4](/outputs/reel.mp4) mein hai.",
            false,
        )]);
        assert_eq!(status, "done");
        assert_eq!(summary, "Reel tayyar hai. File reel.mp4 mein hai.");
        let (_, cut) = outcome(&[msg(
            "The model returned no reply or tool call (finish_reason: length)",
            true,
        )]);
        assert_eq!(
            cut,
            "The model returned no reply or tool call (finish_reason: length)"
        );
        assert_eq!(outcome(&[msg("Upload fail ho gaya", true)]).0, "failed");
        assert_eq!(outcome(&[]).0, "stopped");
        let long = "word ".repeat(200);
        assert!(short(&long, 50).chars().count() <= 51 && short(&long, 50).ends_with('…'));
        assert_eq!(regex_free_links("a [b](c) [d e"), "a b [d e");
    }

    #[tokio::test]
    async fn a_handoff_card_follows_the_task_to_its_end() {
        let dir = std::env::temp_dir().join(format!("zev-delegation-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let zev = app
            .db
            .create_bot("Zev", "#111111", "waddle", "pi", None, true);
        let writer = app
            .db
            .create_bot("Writer", "#222222", "waddle", "pi", None, false);
        let peer = app.db.add_message_from(
            &writer.id,
            "peer",
            "Write the launch post",
            None,
            false,
            Some("queued"),
            Some(&zev.id),
        );
        let d = start(&app, &zev, &writer, &peer);
        let card = app.db.message(d.card_msg.unwrap()).unwrap();
        assert_eq!(
            (card.role.as_str(), card.bot_id.as_str()),
            ("task", zev.id.as_str())
        );
        assert_eq!(card.question.as_ref().unwrap()["status"], "queued");
        running(&app, &peer);
        assert_eq!(app.db.delegation(d.id).unwrap().status, "running");
        finish(
            &app,
            &peer,
            &[msg("Post likh di, Drafts mein hai.", false)],
            true,
        );
        let done = app.db.delegation(d.id).unwrap();
        assert_eq!(done.status, "done");
        assert!(done.finished_at.is_some());
        let card = app.db.message(card.id).unwrap();
        assert_eq!(card.text, "Writer finished: Post likh di, Drafts mein hai.");
        assert_eq!(card.question.as_ref().unwrap()["status"], "done");
        // A finished delegation never moves again.
        finish(&app, &peer, &[msg("late", true)], true);
        assert_eq!(app.db.delegation(d.id).unwrap().status, "done");
        assert!(prompt_lines(&app, &zev.id).contains("[done: Post likh di"));
        assert!(history_text(&card).contains("Status: done"));
        assert_eq!(list(&app, None, 10)[0]["toName"], "Writer");
        // A task Stop dropped from the queue ends as stopped.
        let peer2 = app.db.add_message_from(
            &writer.id,
            "peer",
            "Second task",
            None,
            false,
            Some("queued"),
            Some(&zev.id),
        );
        let d2 = start(&app, &zev, &writer, &peer2);
        dropped(&app, &[peer2.clone()]);
        assert_eq!(app.db.delegation(d2.id).unwrap().status, "stopped");
        // One cut off by a restart is settled the same way.
        let peer3 = app.db.add_message_from(
            &writer.id,
            "peer",
            "Third task",
            None,
            false,
            Some("running"),
            Some(&zev.id),
        );
        let d3 = start(&app, &zev, &writer, &peer3);
        app.db.set_status(peer3.id, "done");
        settle(&app);
        assert_eq!(app.db.delegation(d3.id).unwrap().status, "stopped");
        let _ = std::fs::remove_dir_all(dir);
    }
}
