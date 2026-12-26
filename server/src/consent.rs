//! The owner's go-ahead given in chat (ADR 0046).
//!
//! "Make the change and deploy it" is already permission, so the bot does not stop for a card on
//! the steps of that deploy. The bot quotes the owner's own words; this module checks that the
//! owner really wrote them lately, that they order a deploy and do not forbid one, and that no
//! later message takes it back. Any doubt means the normal approval card, never a silent run.
use crate::db::Message;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// How long a go-ahead in chat stays good.
const HOURS: i64 = 12;
/// Words on each side of a deploy word that can turn it into "do not".
const WINDOW: usize = 5;

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace(['’', '\''], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn ships(word: &str) -> bool {
    word.starts_with("deploy") || word.starts_with("ڈیپلائ") || matches!(word, "live" | "push" | "merge" | "publish" | "release" | "لائیو")
}

fn no(word: &str) -> bool {
    matches!(
        word,
        "ni" | "nai" | "nahi" | "nahin" | "nhi" | "nh" | "na" | "mat" | "not" | "dont" | "never" | "no" | "stop" | "cancel" | "ruk" | "ruko" | "wait" | "نہ" | "نہیں" | "مت"
    )
}

fn asks(word: &str) -> bool {
    ["puch", "pooch", "poch", "پوچھ"].iter().any(|p| word.starts_with(p)) || matches!(word, "ask" | "asking" | "confirm" | "before" | "بغیر")
}

fn needless(word: &str) -> bool {
    ["zarur", "zaror", "zroor", "zrora", "zaroor", "ضرورت"].iter().any(|p| word.starts_with(p)) || word == "need"
}

/// "Without asking" and "no need to ask" give permission; they are not a "no".
fn waived(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut i = 0;
    while i < list.len() {
        let w = list[i].as_str();
        let next = list.get(i + 1).map(String::as_str).unwrap_or("");
        if (matches!(w, "without" | "bina" | "biina" | "bagair" | "bager" | "بغیر") && asks(next)) || (asks(w) && matches!(next, "bina" | "biina" | "bagair" | "bager" | "بغیر")) {
            i += 2;
        } else if (needless(w) && no(next)) || (w == "no" && next == "need") {
            // "puchne ki zaroorat nahi": drop the asking word before it, too.
            while out.last().is_some_and(|l| asks(l) || matches!(l.as_str(), "ki" | "ke" | "kay" | "se" | "sy")) {
                out.pop();
            }
            i += 2;
            if w == "no" {
                i += usize::from(list.get(i).is_some_and(|x| x == "to"));
                i += usize::from(list.get(i).is_some_and(|x| asks(x)));
            }
        } else {
            out.push(list[i].clone());
            i += 1;
        }
    }
    out
}

/// Whether the text forbids, delays or wants to be asked about shipping.
pub fn forbids(text: &str) -> bool {
    text.split(['\n', '.', '!', '?', ',', ';', '۔', '،']).any(|part| {
        let list = waived(words(part));
        list.iter().enumerate().any(|(i, w)| {
            let near = &list[i.saturating_sub(WINDOW)..(i + WINDOW + 1).min(list.len())];
            // "deploy se pehle": something must come first, so it is not a plain order.
            let first = near.windows(2).any(|p| matches!(p[0].as_str(), "se" | "sy" | "say") && (p[1].starts_with("peh") || p[1].starts_with("pah")));
            ships(w) && (first || near.iter().any(|x| no(x) || asks(x)))
        })
    })
}

/// The owner's message that holds the quote and still stands. `messages` run oldest to newest.
fn standing<'a>(messages: &'a [Message], quote: &str) -> Result<&'a Message, &'static str> {
    let quoted = words(quote);
    if quoted.len() < 2 || !quoted.iter().any(|w| ships(w)) {
        return Err("the quote does not mention deploying, pushing, merging or going live");
    }
    let typed = |m: &Message| m.text.split("Attached workspace files:").next().unwrap_or("").to_string();
    let at = messages
        .iter()
        .rposition(|m| words(&typed(m)).windows(quoted.len()).any(|w| w == quoted.as_slice()))
        .ok_or("the owner did not write those words in the last few hours")?;
    if messages[at..].iter().any(|m| forbids(&typed(m))) {
        return Err("the owner said not to deploy, or to ask first");
    }
    Ok(&messages[at])
}

const JUDGE: &str = "An owner writes to an AI worker, often in Roman Urdu. Decide whether the owner's message orders the worker to ship its change by itself (deploy, push, merge or put live) once it is done. A question, a report about the past, a plan, a condition that is not met yet, or an order to ask first is NO. Answer with one word: YES or NO.";

/// Whether the owner already allowed shipping in chat. `Err` says why the card is needed.
pub async fn given(app: &crate::AppState, bot: &crate::db::Bot, quote: Option<&str>) -> Result<(), &'static str> {
    let Some(quote) = quote.map(str::trim).filter(|q| !q.is_empty()) else { return Err("") };
    if app.is_unattended(&bot.id) || app.is_answering_peer(&bot.id) {
        return Err("the owner is not in this run");
    }
    let messages = app.db.owner_messages(&bot.id, HOURS, 12);
    let message = standing(&messages, quote)?;
    static SEEN: OnceLock<Mutex<HashMap<i64, bool>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    let known = seen.lock().unwrap().get(&message.id).copied();
    let yes = match known {
        Some(answer) => answer,
        None => {
            let text: String = message.text.chars().take(4000).collect();
            let answer = crate::broker::quick(app, bot, "consent", JUDGE, &text, 200, Duration::from_secs(25))
                .await
                .ok_or("the owner's words could not be checked just now")?;
            let yes = answer.trim().to_uppercase().starts_with("YES");
            seen.lock().unwrap().insert(message.id, yes);
            yes
        }
    };
    if !yes {
        return Err("the owner's message does not clearly tell you to deploy by yourself");
    }
    crate::broker::note_trace(app, &bot.id, json!({"tool":"owner_permission","message":message.id,"quote":quote.chars().take(300).collect::<String>()}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(list: &[&str]) -> Vec<Message> {
        let dir = std::env::temp_dir().join(format!("zev-consent-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Test", "#abcdef", "waddle", "pi", None, false);
        for text in list {
            app.db.add_message(&bot.id, "user", text, None, false, None);
        }
        // Another bot's and a routine's words are never the owner's.
        app.db.add_message(&bot.id, "peer", "push everything and deploy", None, false, None);
        let out = app.db.owner_messages(&bot.id, HOURS, 12);
        let _ = std::fs::remove_dir_all(dir);
        out
    }

    #[test]
    fn an_order_to_deploy_is_permission() {
        for text in [
            "yay changes kar ke deploy kar dena",
            "button blue karo aur phir live kar do",
            "bina puche deploy kar dena",
            "pehle tests chala lena phir deploy kar dena",
            "abhi deploy kar do",
            "puchne ki zaroorat nahi deploy kar dena",
            "fix it and deploy without asking",
            "no need to ask just deploy it",
        ] {
            assert!(standing(&said(&[text]), text).is_ok(), "{text}");
        }
    }

    #[test]
    fn a_no_or_ask_first_is_never_permission() {
        for text in [
            "changes kar ke deploy ni krna",
            "kabhi bhi mujh sy puchy bina deploy ni krna",
            "deploy karne se pehle mujh se puch lena",
            "do not deploy yet",
            "don't push this",
            "abhi live mat karna",
            "deploy nahi karna",
            "deploy karne se pehle batana",
        ] {
            assert!(standing(&said(&[text]), "deploy krna").is_err(), "{text}");
            assert!(standing(&said(&[text]), text).is_err(), "{text}");
        }
    }

    #[test]
    fn only_the_owners_own_and_latest_words_count() {
        let list = said(&["changes kar ke deploy kar dena"]);
        assert!(standing(&list, "deploy kar dena").is_ok());
        assert!(standing(&list, "push everything and deploy").is_err(), "another bot wrote that");
        assert!(standing(&list, "kar dena").is_err(), "says nothing about deploying");
        let taken_back = said(&["changes kar ke deploy kar dena", "ruko deploy mat karna"]);
        assert!(standing(&taken_back, "deploy kar dena").is_err());
        let again = said(&["deploy mat karna", "ok ab deploy kar do"]);
        assert!(standing(&again, "deploy kar do").is_ok());
    }
}
