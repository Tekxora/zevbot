//! Ready-made bots, and bots as files. A template or an exported bot is a role, its skills and
//! its routines: how a bot works, never what it knows. Memory, chats, files, logins and keys are
//! not part of it. A bot's own skills are plain files in `bots/<id>/skills/`.
use crate::{ApiError, AppState, Res, bad, db::Bot, not_found, owner_request, runner::App};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use serde_json::{Value, json};

const FORMAT: &str = "zevbot.bot";
const ROLE_MAX: usize = 24_000;
const SKILL_MAX: usize = 60_000;
const SKILLS_MAX: usize = 16;
const ROUTINES_MAX: usize = 20;

pub struct Template {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    pub color: &'static str,
    pub shape: &'static str,
    role: &'static str,
    skills: &'static [&'static str],
    /// What the owner should connect for its full use.
    needs: &'static [&'static str],
    /// (name, cron, instruction); added switched off.
    routines: &'static [(&'static str, &'static str, &'static str)],
    keeps_computer: bool,
}

pub const TEMPLATES: &[Template] = &[
    Template {
        id: "writer",
        name: "Writer",
        about: "Plans topics, researches, writes SEO articles with images, and schedules them on your websites.",
        color: "#10b981",
        shape: "squircle",
        role: include_str!("../../templates/bots/writer.md"),
        skills: &["seo-article-writer", "content-quality", "google-flow", "search-console"],
        needs: &["A website (Settings, Websites)", "Google Search Console, optional"],
        routines: &[("Daily search report", "0 9 * * *", "Check Search Console for every tracked website as the search-console skill says, and send the short report. Reply NO_UPDATE when nothing changed.")],
        keeps_computer: false,
    },
    Template {
        id: "video-editor",
        name: "Video Editor",
        about: "Makes reels, tutorials and ads: script to voice, screen recordings, captions, music and render.",
        color: "#a855f7",
        shape: "gem",
        role: include_str!("../../templates/bots/video-editor.md"),
        skills: &["video-editor", "google-flow"],
        needs: &["ElevenLabs key for voices (Settings, APIs), optional"],
        routines: &[],
        keeps_computer: true,
    },
    Template {
        id: "social-manager",
        name: "Social Manager",
        about: "Reel ideas, captions, posting, comments and weekly numbers for your social accounts.",
        color: "#f59e0b",
        shape: "cloud",
        role: include_str!("../../templates/bots/social-manager.md"),
        skills: &["social-media-manager"],
        needs: &["Your social accounts (Settings, Apps, or signed in inside the browser)"],
        routines: &[("Weekly reel ideas", "0 10 * * 1", "Send ten new reel ideas for the coming week as the social-media-manager skill says, and let the owner pick.")],
        keeps_computer: false,
    },
    Template {
        id: "researcher",
        name: "Researcher",
        about: "Answers questions that need many sources, with links, dates and a clear recommendation.",
        color: "#4f7cff",
        shape: "orb",
        role: include_str!("../../templates/bots/researcher.md"),
        skills: &[],
        needs: &[],
        routines: &[],
        keeps_computer: false,
    },
    Template {
        id: "inbox-assistant",
        name: "Inbox Assistant",
        about: "Watches your Gmail and tells you only what matters. Never sends or deletes on its own.",
        color: "#14b8a6",
        shape: "capsule",
        role: include_str!("../../templates/bots/inbox-assistant.md"),
        skills: &["gmail-triage"],
        needs: &["Gmail (Settings, Apps)"],
        routines: &[("Mail check", "*/30 * * * *", "Check Gmail as the gmail-triage skill says.")],
        keeps_computer: false,
    },
];

const SKILLS: &[(&str, &str)] = &[
    ("content-quality", include_str!("../../templates/skills/content-quality.md")),
    ("gmail-triage", include_str!("../../templates/skills/gmail-triage.md")),
    ("google-flow", include_str!("../../templates/skills/google-flow.md")),
    ("search-console", include_str!("../../templates/skills/search-console.md")),
    ("seo-article-writer", include_str!("../../templates/skills/seo-article-writer.md")),
    ("social-media-manager", include_str!("../../templates/skills/social-media-manager.md")),
    ("team-routing", include_str!("../../templates/skills/team-routing.md")),
    ("video-editor", include_str!("../../templates/skills/video-editor.md")),
];

/// A skill that ships with the templates.
pub fn shipped_skill(name: &str) -> Option<&'static str> {
    SKILLS.iter().find(|(n, _)| *n == name).map(|(_, text)| *text)
}

/// The bot's own skills, by name.
pub fn own_skills(app: &App, bot: &str) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = std::fs::read_dir(app.bot_dir(bot).join("skills"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.strip_suffix(".md")?.to_string();
            let text = std::fs::read_to_string(e.path()).ok()?;
            crate::broker::valid_knowledge_name(&name).then_some((name, text))
        })
        .collect();
    all.sort();
    all
}

pub fn own_skill(app: &App, bot: &str, name: &str) -> Option<String> {
    if !crate::broker::valid_knowledge_name(name) {
        return None;
    }
    std::fs::read_to_string(app.bot_dir(bot).join("skills").join(format!("{name}.md"))).ok()
}

/// The main bot learns to hand work to the others.
pub fn teach_main_bot(app: &App, bot: &Bot) {
    let _ = write_skills(app, &bot.id, &[("team-routing".to_string(), shipped_skill("team-routing").unwrap_or("").to_string())]);
}

fn write_skills(app: &App, bot: &str, skills: &[(String, String)]) -> std::io::Result<()> {
    let dir = app.bot_dir(bot).join("skills");
    std::fs::create_dir_all(&dir)?;
    skills.iter().try_for_each(|(name, text)| std::fs::write(dir.join(format!("{name}.md")), text))
}

/// A template in the same form as an exported bot, so both take one way in.
fn as_file(t: &Template) -> Value {
    json!({
        "format": FORMAT,
        "version": 1,
        "name": t.name,
        "about": t.about,
        "color": t.color,
        "shape": t.shape,
        "role": t.role,
        "skills": t.skills.iter().map(|n| json!({"name": n, "text": shipped_skill(n)})).collect::<Vec<_>>(),
        "routines": t.routines.iter().map(|(name, cron, instruction)| json!({"name": name, "cron": cron, "instruction": instruction})).collect::<Vec<_>>(),
    })
}

struct Plan {
    role: String,
    skills: Vec<(String, String)>,
    routines: Vec<(String, String, String)>,
}

/// Checks the whole file before anything is made, so a broken one leaves nothing behind.
fn read(v: &Value) -> Result<Plan, String> {
    if v["format"] != FORMAT || v["version"] != 1 {
        return Err("This is not a ZevBot bot file".into());
    }
    let role = v["role"].as_str().unwrap_or("").trim().to_string();
    if role.chars().count() > ROLE_MAX {
        return Err("The role is too long".into());
    }
    let list = |key: &str| v[key].as_array().cloned().unwrap_or_default();
    let (skills, routines) = (list("skills"), list("routines"));
    if skills.len() > SKILLS_MAX || routines.len() > ROUTINES_MAX {
        return Err("The file has too many skills or routines".into());
    }
    let skills = skills
        .iter()
        .map(|s| {
            let (name, text) = (s["name"].as_str().unwrap_or(""), s["text"].as_str().unwrap_or(""));
            if !crate::broker::valid_knowledge_name(name) || text.trim().is_empty() || text.len() > SKILL_MAX {
                return Err(format!("The skill \"{}\" is not valid", name.chars().take(40).collect::<String>()));
            }
            Ok((name.to_string(), text.to_string()))
        })
        .collect::<Result<_, _>>()?;
    let routines = routines
        .iter()
        .map(|r| {
            let field = |k: &str| r[k].as_str().map(str::trim).filter(|s| !s.is_empty() && s.len() <= 8000).map(str::to_string).ok_or("A routine is not complete");
            let (name, cron, instruction) = (field("name")?, field("cron")?, field("instruction")?);
            crate::cron::parse(&cron)?;
            Ok((name, cron, instruction))
        })
        .collect::<Result<_, String>>()?;
    Ok(Plan { role, skills, routines })
}

/// Gives a new bot its role, skills and routines. Routines wait switched off for the owner.
fn furnish(app: &App, bot: &Bot, plan: &Plan) -> Result<(), String> {
    let dir = app.bot_dir(&bot.id);
    std::fs::create_dir_all(&dir).map_err(|_| "Cannot create the bot's folder")?;
    if !plan.role.is_empty() {
        std::fs::write(dir.join("ROLE.md"), &plan.role).map_err(|_| "Cannot save the role")?;
        let first = plan.role.lines().find(|l| !l.trim().is_empty() && !l.starts_with('#')).unwrap_or("See your role.");
        let memory = std::fs::read_to_string(app.memory_file(&bot.id)).unwrap_or_default();
        let _ = std::fs::write(app.memory_file(&bot.id), memory.replacen(crate::team::NO_JOB, first, 1));
    }
    write_skills(app, &bot.id, &plan.skills).map_err(|_| "Cannot save the skills")?;
    for (name, cron, instruction) in &plan.routines {
        let routine = app.db.add_routine(&bot.id, name, cron, instruction);
        app.db.update_routine(&routine.id, None, None, None, Some(false));
    }
    Ok(())
}

/// The template a "new bot" request names, checked and ready.
pub fn chosen(v: &Value) -> Result<Option<&'static Template>, String> {
    match v["template"].as_str().filter(|t| !t.is_empty()) {
        None => Ok(None),
        Some(id) => TEMPLATES.iter().find(|t| t.id == id).map(Some).ok_or_else(|| "Unknown bot template".to_string()),
    }
}

pub fn apply(app: &App, bot: &Bot, t: &Template) -> Result<(), String> {
    furnish(app, bot, &read(&as_file(t))?)?;
    if t.keeps_computer {
        crate::install::keep_computer(&app.cfg.data_dir, &bot.id)?;
    }
    Ok(())
}

pub async fn list() -> Res {
    Ok(Json(json!({"templates": TEMPLATES.iter().map(|t| json!({
        "id": t.id, "name": t.name, "about": t.about, "color": t.color, "shape": t.shape,
        "skills": t.skills, "needs": t.needs, "routines": t.routines.iter().map(|r| r.0).collect::<Vec<_>>(),
    })).collect::<Vec<_>>()})))
}

/// The bot as a file to share: role, skills and routines only.
pub async fn export(State(app): State<AppState>, headers: HeaderMap, Path(id): Path<String>) -> Res {
    owner_request(&headers)?;
    let bot = app.db.bot(&id).ok_or_else(|| not_found("Bot"))?;
    let mut skills = own_skills(&app, &id);
    for name in crate::team::of(&app).skills_of(&id) {
        if !skills.iter().any(|(n, _)| n == name)
            && let Some(text) = crate::team::team_skill(name)
        {
            skills.push((name.clone(), text));
        }
    }
    let routines: Vec<Value> = app.db.routines(Some(&id)).iter().map(|r| json!({"name": r.name, "cron": r.cron, "instruction": r.instruction})).collect();
    Ok(Json(json!({
        "format": FORMAT,
        "version": 1,
        "name": bot.name,
        "color": bot.color,
        "shape": bot.shape,
        "role": crate::team::role(&app, &id),
        "skills": skills.iter().map(|(name, text)| json!({"name": name, "text": text})).collect::<Vec<_>>(),
        "routines": routines,
    })))
}

/// Makes a new bot from a file. It never changes a bot that exists.
pub async fn import(State(app): State<AppState>, headers: HeaderMap, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    owner_request(&headers)?;
    let plan = read(&v).map_err(bad)?;
    let bot = crate::new_bot(&app, &v)?;
    if let Err(e) = furnish(&app, &bot, &plan) {
        app.db.delete_bot(&bot.id);
        return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, e));
    }
    app.push_bot(&bot.id);
    Ok((StatusCode::CREATED, Json(app.bot_view(&bot))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> AppState {
        let dir = std::env::temp_dir().join(format!("zev-templates-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::ai::tests::app(&dir)
    }

    #[test]
    fn every_template_is_complete_and_names_nobody() {
        for t in TEMPLATES {
            let plan = read(&as_file(t)).unwrap_or_else(|e| panic!("{}: {e}", t.id));
            assert!(plan.role.len() > 400 && plan.skills.len() == t.skills.len(), "{}", t.id);
            assert!(crate::SHAPES.contains(&t.shape) && t.color.len() == 7);
        }
        for (name, text) in SKILLS {
            assert!(text.starts_with("# ") && crate::skills::summary(text).len() > 80, "{name}");
        }
        // Taste belongs to each owner: no fixed voice, voice speed or language is shipped.
        for text in SKILLS.iter().map(|s| s.1).chain(TEMPLATES.iter().map(|t| t.role)) {
            let text = text.to_lowercase();
            for taste in ["1.1x", "1.1 x", "atempo", "roman urdu", "hinglish"] {
                assert!(!text.contains(taste), "{taste}");
            }
        }
    }

    #[tokio::test]
    async fn a_bot_travels_as_a_file_without_its_memory() {
        let app = app();
        let made = crate::new_bot(&app, &json!({"name": "My Writer"})).unwrap();
        apply(&app, &made, chosen(&json!({"template": "writer"})).unwrap().unwrap()).unwrap();
        assert!(crate::team::prompt(&app, &made).contains("### seo-article-writer"), "its own skills are in its prompt");
        assert!(app.db.routines(Some(&made.id)).iter().all(|r| !r.enabled), "routines wait for the owner");
        let memory = std::fs::read_to_string(app.memory_file(&made.id)).unwrap();
        assert!(memory.contains("You write articles") && !memory.contains(crate::team::NO_JOB), "it knows its job: {memory}");
        std::fs::write(app.memory_file(&made.id), "PRIVATE-FACT").unwrap();
        let file = export(State(app.clone()), HeaderMap::new(), Path(made.id.clone())).await.unwrap().0;
        assert!(!file.to_string().contains("PRIVATE-FACT"));
        let (_, copy) = import(State(app.clone()), HeaderMap::new(), Json(file)).await.unwrap();
        let copy = copy.0["id"].as_str().unwrap().to_string();
        assert_ne!(copy, made.id);
        assert_eq!(crate::team::role(&app, &copy), crate::team::role(&app, &made.id));
        assert_eq!(own_skills(&app, &copy).len(), 4);
    }

    #[tokio::test]
    async fn a_broken_file_makes_no_bot() {
        let app = app();
        let before = app.db.bots().len();
        for file in [
            json!({"name": "x"}),
            json!({"format": FORMAT, "version": 1, "name": "x", "skills": [{"name": "../../etc", "text": "a"}]}),
            json!({"format": FORMAT, "version": 1, "name": "x", "routines": [{"name": "a", "cron": "bad", "instruction": "b"}]}),
        ] {
            assert!(import(State(app.clone()), HeaderMap::new(), Json(file)).await.is_err());
        }
        assert_eq!(app.db.bots().len(), before);
        let mut bearer = HeaderMap::new();
        bearer.insert("authorization", "Bearer x".parse().unwrap());
        assert!(import(State(app), bearer, Json(json!({}))).await.is_err(), "a bot cannot import bots");
    }
}
