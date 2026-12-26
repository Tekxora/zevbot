//! Interactive report pages (ADR 0056). A bot sends a report as data: sections with text, stat
//! tiles, charts and tables. One page (`web/report.*`) draws it the same way in the browser and
//! in the phone app, so a bot never writes HTML and nothing it sends can run as code.
use crate::{AppState, Res, db::{Bot, now}, not_found, runner::App};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_BYTES: usize = 1_500_000;
const MAX_ROWS: usize = 2000;
const MAX_POINTS: usize = 800;
const TONES: [&str; 5] = ["good", "warning", "bad", "accent", "neutral"];

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS reports (
           id TEXT PRIMARY KEY,
           bot_id TEXT NOT NULL,
           title TEXT NOT NULL,
           spec TEXT NOT NULL,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS reports_bot ON reports(bot_id, updated_at DESC);",
    )
}

pub fn tool() -> Value {
    json!({"type":"function","function":{
        "name":"report",
        "description":"Make a full interactive report page for the owner: a card in the chat that opens full screen with stat tiles, charts with hover values, and tables they can filter and search. Use it when they ask for a detailed report, audit or analysis with real data; not when they ask for points in the chat. create posts the card itself, so your reply is then only 1 to 3 short sentences with the main finding. update changes a report (title, intro, or sections by title; send only what changes). post puts a finished report's card in your own chat (e.g. one a teammate made). read, list. Only real, checked numbers; say in a caption where they come from.\n\
sections: [{title, blocks:[...]}]. Blocks:\n\
{type:text, markdown}\n\
{type:stats, items:[{value:\"53 / 61\", label:\"Indexed URLs\", note:\"Dec 19: 32 / 59\", tone:good|warning|bad}]}\n\
{type:line, title?, unit?, x:[\"Nov 26\",...], series:[{name, values:[1,null,3]}], notes:[{x:\"Dec 12\", text:\"redesign\"}], caption} (several charts under tabs: tabs:[{label, x, series, notes, unit}])\n\
{type:bars, title?, unit?, items:[{label, value, note:\"2 clicks\"}], caption} one measure compared\n\
{type:stacked, title?, series:[\"Indexed\",\"Not indexed\"], rows:[{label, values:[15,1], note:\"15 / 16\"}], caption} parts of a whole\n\
{type:table, title?, columns:[\"URL\",\"Section\",\"Status\"], rows:[[...]], search:\"Find a URL\", tabs:\"Status\", filter:\"Section\", caption} tabs and filter name a column (several tables under tabs: tables:[{label, columns, rows}])\n\
{type:steps, items:[{title, detail, tag:\"High\", tone}]} an action plan\n\
{type:callout, tone, text}\n\
{type:columns, blocks:[two or three blocks side by side]}",
        "parameters":{"type":"object","properties":{
            "operation":{"type":"string","enum":["create","update","post","read","list"]},
            "id":{"type":"string"},
            "title":{"type":"string"},
            "intro":{"type":"string","description":"One or two sentences: what was checked, when, and the main finding."},
            "sections":{"type":"array","items":{"type":"object"}},
            "removeSections":{"type":"array","items":{"type":"string"},"description":"Section titles to take out (update)."}
        },"required":["operation"]}
    }})
}

fn words<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("").trim()
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().chars().take(4000).collect()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "Yes" } else { "No" }.into()),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

fn number(v: &Value) -> Result<Value, String> {
    match v {
        Value::Null => Ok(Value::Null),
        Value::Number(_) => Ok(v.clone()),
        Value::String(s) => s.trim().replace(',', "").trim_end_matches('%').parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| json!(n)).ok_or_else(|| format!("\"{s}\" is not a number")),
        _ => Err("values must be numbers or null".into()),
    }
}

fn tone(v: &Value) -> Value {
    v["tone"].as_str().filter(|t| TONES.contains(t)).map_or(Value::Null, |t| json!(t))
}

fn list<'a>(v: &'a Value, key: &str, at: &str) -> Result<&'a Vec<Value>, String> {
    v[key].as_array().filter(|a| !a.is_empty()).ok_or_else(|| format!("{at}: {key} is needed"))
}

fn line(v: &Value, at: &str) -> Result<Value, String> {
    let x: Vec<String> = list(v, "x", at)?.iter().map(|x| text_of(x).ok_or_else(|| format!("{at}: x must be words"))).collect::<Result<_, _>>()?;
    if x.len() > MAX_POINTS {
        return Err(format!("{at}: at most {MAX_POINTS} points; group them by day or week"));
    }
    let mut series = Vec::new();
    for s in list(v, "series", at)? {
        let values: Vec<Value> = list(s, "values", at)?.iter().map(number).collect::<Result<_, _>>().map_err(|e| format!("{at}: {e}"))?;
        if values.len() != x.len() {
            return Err(format!("{at}: series \"{}\" has {} values for {} x labels", words(s, "name"), values.len(), x.len()));
        }
        series.push(json!({"name": words(s, "name"), "values": values}));
    }
    if series.len() > 8 {
        return Err(format!("{at}: at most 8 series; put the small ones together as Other"));
    }
    let mut notes = Vec::new();
    for n in v["notes"].as_array().into_iter().flatten().take(12) {
        let name = text_of(&n["x"]).unwrap_or_default();
        if !x.contains(&name) {
            return Err(format!("{at}: the note at \"{name}\" matches no x label"));
        }
        notes.push(json!({"x": name, "text": words(n, "text")}));
    }
    Ok(json!({"label": words(v, "label"), "unit": words(v, "unit"), "x": x, "series": series, "notes": notes}))
}

fn table(v: &Value, at: &str) -> Result<Value, String> {
    let columns: Vec<String> = list(v, "columns", at)?.iter().map(|c| c.as_str().or(c["label"].as_str()).map(|s| s.trim().to_string()).ok_or_else(|| format!("{at}: columns must be names"))).collect::<Result<_, _>>()?;
    let rows = v["rows"].as_array().ok_or_else(|| format!("{at}: rows is needed"))?;
    if columns.len() > 14 || rows.len() > MAX_ROWS {
        return Err(format!("{at}: at most 14 columns and {MAX_ROWS} rows"));
    }
    let mut out = Vec::with_capacity(rows.len());
    for (n, row) in rows.iter().enumerate() {
        let cells = row.as_array().ok_or_else(|| format!("{at}: row {} must be a list of cells", n + 1))?;
        if cells.len() != columns.len() {
            return Err(format!("{at}: row {} has {} cells for {} columns", n + 1, cells.len(), columns.len()));
        }
        // {text, tone} colours one cell, e.g. a status.
        out.push(cells.iter().map(|c| if c.is_object() {
            Ok(json!({"text": text_of(&c["text"]).unwrap_or_default(), "tone": tone(c)}))
        } else {
            text_of(c).map(|t| json!(t)).ok_or_else(|| format!("{at}: row {} has a cell that is not text", n + 1))
        }).collect::<Result<Vec<_>, _>>()?);
    }
    let mut result = json!({"label": words(v, "label"), "columns": columns, "rows": out});
    for key in ["tabs", "filter"] {
        if let Some(name) = v[key].as_str() {
            let i = columns.iter().position(|c| c == name).ok_or_else(|| format!("{at}: {key} \"{name}\" is not a column"))?;
            result[key] = json!(i);
        }
    }
    if let Some(label) = v["search"].as_str().filter(|s| !s.trim().is_empty()) {
        result["search"] = json!(label.trim());
    } else if v["search"] == true {
        result["search"] = json!("Search");
    }
    Ok(result)
}

fn block(v: &Value, at: &str, nested: bool) -> Result<Value, String> {
    let kind = words(v, "type");
    let at = format!("{at}, {kind} block");
    let mut out = match kind {
        "text" => {
            let markdown = v["markdown"].as_str().or(v["text"].as_str()).unwrap_or("").trim();
            if markdown.is_empty() {
                return Err(format!("{at}: markdown is needed"));
            }
            json!({"markdown": markdown})
        }
        "stats" => {
            let items = list(v, "items", &at)?;
            if items.len() > 16 {
                return Err(format!("{at}: at most 16 numbers"));
            }
            json!({"items": items.iter().map(|i| json!({"value": text_of(&i["value"]).unwrap_or_default(), "label": words(i, "label"), "note": words(i, "note"), "tone": tone(i)})).collect::<Vec<_>>()})
        }
        "line" => match v["tabs"].as_array() {
            Some(tabs) if !tabs.is_empty() => json!({"tabs": tabs.iter().map(|t| line(t, &at)).collect::<Result<Vec<_>, _>>()?}),
            _ => json!({"tabs": [line(v, &at)?]}),
        },
        "bars" => {
            let mut items = Vec::new();
            for i in list(v, "items", &at)? {
                let value = number(&i["value"]).map_err(|e| format!("{at}: {e}"))?;
                if value.as_f64().is_some_and(|n| n < 0.0) {
                    return Err(format!("{at}: bars show amounts from 0 up; put negative values in a table"));
                }
                items.push(json!({"label": words(i, "label"), "value": value, "note": words(i, "note")}));
            }
            if items.len() > 40 {
                return Err(format!("{at}: at most 40 bars; use a table for more"));
            }
            json!({"items": items, "unit": words(v, "unit")})
        }
        "stacked" => {
            let series: Vec<&str> = list(v, "series", &at)?.iter().filter_map(Value::as_str).collect();
            if series.len() > 8 {
                return Err(format!("{at}: at most 8 parts"));
            }
            let mut rows = Vec::new();
            for r in list(v, "rows", &at)?.iter().take(40) {
                let values: Vec<Value> = list(r, "values", &at)?.iter().map(number).collect::<Result<_, _>>().map_err(|e| format!("{at}: {e}"))?;
                if values.len() != series.len() {
                    return Err(format!("{at}: \"{}\" has {} values for {} series", words(r, "label"), values.len(), series.len()));
                }
                rows.push(json!({"label": words(r, "label"), "values": values, "note": words(r, "note")}));
            }
            json!({"series": series, "rows": rows})
        }
        "table" => match v["tables"].as_array() {
            Some(tables) if !tables.is_empty() => json!({"tables": tables.iter().map(|t| table(t, &at)).collect::<Result<Vec<_>, _>>()?}),
            _ => json!({"tables": [table(v, &at)?]}),
        },
        "steps" => json!({"items": list(v, "items", &at)?.iter().map(|i| json!({"title": words(i, "title"), "detail": words(i, "detail"), "tag": words(i, "tag"), "tone": tone(i)})).collect::<Vec<_>>()}),
        "callout" => json!({"text": words(v, "text"), "tone": tone(v)}),
        "columns" if !nested => {
            let blocks = list(v, "blocks", &at)?;
            if blocks.len() > 3 {
                return Err(format!("{at}: at most 3 blocks side by side"));
            }
            json!({"blocks": blocks.iter().map(|b| block(b, &at, true)).collect::<Result<Vec<_>, _>>()?})
        }
        "" => return Err(format!("{at}: type is needed")),
        other => return Err(format!("{at}: unknown block type \"{other}\"")),
    };
    out["type"] = json!(kind);
    for key in ["title", "caption"] {
        if !words(v, key).is_empty() {
            out[key] = json!(words(v, key));
        }
    }
    Ok(out)
}

fn sections(v: &Value) -> Result<Vec<Value>, String> {
    let list = v["sections"].as_array().ok_or("sections is needed")?;
    if list.len() > 30 {
        return Err("At most 30 sections".into());
    }
    let mut out: Vec<Value> = Vec::new();
    for (n, s) in list.iter().enumerate() {
        let title = words(s, "title");
        if title.is_empty() {
            return Err(format!("Section {} needs a title", n + 1));
        }
        if out.iter().any(|x| x["title"] == title) {
            return Err(format!("Two sections are called \"{title}\""));
        }
        let blocks = self::list(s, "blocks", &format!("Section \"{title}\""))?;
        out.push(json!({"title": title, "blocks": blocks.iter().map(|b| block(b, &format!("Section \"{title}\""), false)).collect::<Result<Vec<_>, _>>()?}));
    }
    Ok(out)
}

struct Report {
    id: String,
    bot: String,
    title: String,
    spec: Value,
    created: i64,
    updated: i64,
}

fn load(app: &App, id: &str) -> Option<Report> {
    app.db
        .conn()
        .query_row("SELECT id, bot_id, title, spec, created_at, updated_at FROM reports WHERE id = ?", [id], |r| {
            Ok(Report { id: r.get(0)?, bot: r.get(1)?, title: r.get(2)?, spec: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(), created: r.get(4)?, updated: r.get(5)? })
        })
        .optional()
        .ok()
        .flatten()
}

/// The chat message of a report. It reads well everywhere, also where no card is drawn.
fn message(r: &Report) -> String {
    let intro = words(&r.spec, "intro");
    format!("**{}**\n\n{}[Open the report](/report/{})", r.title, if intro.is_empty() { String::new() } else { format!("{intro}\n\n") }, r.id)
}

/// The report a message is the card of.
fn id_in(text: &str) -> Option<&str> {
    let (_, rest) = text.rsplit_once("\n\n[Open the report](/report/")?;
    rest.strip_suffix(')').filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// What the chat's card shows.
pub fn card(app: &App, text: &str) -> Option<Value> {
    let r = load(app, id_in(text)?)?;
    let titles: Vec<&str> = r.spec["sections"].as_array().into_iter().flatten().map(|s| words(s, "title")).collect();
    Some(json!({"id": r.id, "title": r.title, "intro": words(&r.spec, "intro"), "contents": titles, "createdAt": r.created, "updatedAt": r.updated}))
}

/// A bot reads its own reports and those of its team.
fn may_read(app: &AppState, bot: &str, r: &Report) -> bool {
    let team = crate::team::of(app);
    r.bot == bot || (team.is_member(bot) && team.is_member(&r.bot))
}

pub fn run(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    let find = || {
        let id = v["id"].as_str().ok_or("id is needed (see list)")?;
        load(app, id.trim_start_matches("/report/")).filter(|r| may_read(app, &bot.id, r)).ok_or("No report with this id")
    };
    match v["operation"].as_str() {
        Some("create") => {
            let title: String = words(v, "title").chars().take(160).collect();
            if title.is_empty() {
                return Err("title is needed".into());
            }
            let spec = json!({"intro": words(v, "intro"), "sections": sections(v)?});
            if spec["sections"].as_array().is_some_and(Vec::is_empty) {
                return Err("sections is needed".into());
            }
            let at = now();
            let id = crate::files::new_id();
            let r = Report { id, bot: bot.id.clone(), title, spec, created: at, updated: at };
            save(app, &r)?;
            app.post_file(&bot.id, &message(&r));
            Ok(json!({"ok": true, "id": r.id, "note": "The card is in the chat. Reply with the main finding only."}))
        }
        Some("update") => {
            let mut r = find()?;
            if r.bot != bot.id {
                return Err("Only the bot that made a report changes it".into());
            }
            if !words(v, "title").is_empty() {
                r.title = words(v, "title").chars().take(160).collect();
            }
            if v["intro"].is_string() {
                r.spec["intro"] = json!(words(v, "intro"));
            }
            let mut all = r.spec["sections"].as_array().cloned().unwrap_or_default();
            if let Some(gone) = v["removeSections"].as_array() {
                all.retain(|s| !gone.contains(&s["title"]));
            }
            if v["sections"].is_array() {
                for s in sections(v)? {
                    match all.iter_mut().find(|x| x["title"] == s["title"]) {
                        Some(old) => *old = s,
                        None => all.push(s),
                    }
                }
            }
            r.spec["sections"] = json!(all);
            r.updated = now();
            save(app, &r)?;
            app.send(json!({"type": "report", "id": r.id, "botId": r.bot}));
            Ok(json!({"ok": true, "id": r.id, "sections": all.iter().map(|s| s["title"].clone()).collect::<Vec<_>>()}))
        }
        Some("post") => {
            app.post_file(&bot.id, &message(&find()?));
            Ok(json!({"ok": true}))
        }
        Some("read") => {
            let r = find()?;
            Ok(json!({"id": r.id, "title": r.title, "intro": r.spec["intro"], "sections": r.spec["sections"]}))
        }
        Some("list") => {
            let c = app.db.conn();
            let mut s = c.prepare("SELECT id, title, updated_at FROM reports WHERE bot_id = ? ORDER BY updated_at DESC LIMIT 50").map_err(|e| e.to_string())?;
            let rows = s.query_map([&bot.id], |r| Ok(json!({"id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "updatedAt": r.get::<_, i64>(2)?}))).map_err(|e| e.to_string())?;
            Ok(json!(rows.filter_map(Result::ok).collect::<Vec<_>>()))
        }
        _ => Err("operation must be create, update, post, read or list".into()),
    }
}

fn save(app: &App, r: &Report) -> Result<(), String> {
    let spec = r.spec.to_string();
    if spec.len() > MAX_BYTES {
        return Err("The report is too big; leave out rows the owner does not need".into());
    }
    let spec = crate::vault::redact(&app.cfg.data_dir, spec).map_err(|_| "Could not check the report for saved passwords")?;
    app.db
        .conn()
        .execute(
            "INSERT INTO reports (id, bot_id, title, spec, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET title = ?3, spec = ?4, updated_at = ?6",
            params![r.id, r.bot, r.title, spec, r.created, r.updated],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn data(r: &Report) -> Value {
    json!({"id": r.id, "botId": r.bot, "title": r.title, "intro": r.spec["intro"], "sections": r.spec["sections"], "createdAt": r.created, "updatedAt": r.updated})
}

pub async fn get(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    Ok(Json(data(&load(&app, &id).ok_or_else(|| not_found("Report"))?)))
}

#[derive(Deserialize)]
pub struct Page {
    #[serde(default)]
    theme: String,
    /// One file with everything in it: for the phone app and for sending to someone.
    #[serde(default)]
    whole: bool,
    #[serde(default)]
    download: bool,
}

const HTML: &str = include_str!("../../web/report.html");
const CSS: &str = include_str!("../../web/report.css");
const JS: &str = include_str!("../../web/report.js");

/// A report's own words can not leave the data element they sit in.
fn inert(v: &Value) -> String {
    v.to_string().replace('<', "\\u003c").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn draw(r: &Report, theme: &str, whole: bool) -> String {
    let theme = if matches!(theme, "light" | "dark") { theme } else { "" };
    let (style, script) = if whole {
        (format!("<style>{CSS}</style>"), format!("<script>{JS}</script>"))
    } else {
        ("<link rel=\"stylesheet\" href=\"/report.css\">".to_string(), "<script src=\"/report.js\"></script>".to_string())
    };
    // The data goes in last, so nothing in it is taken for a placeholder.
    HTML.replace("{theme}", theme).replace("{style}", &style).replace("{script}", &script).replace("{title}", &escape(&r.title)).replacen("{data}", &inert(&data(r)), 1)
}

pub async fn page(State(app): State<AppState>, Path(id): Path<String>, Query(q): Query<Page>, _headers: HeaderMap) -> Res<Response> {
    let r = load(&app, &id).ok_or_else(|| not_found("Report"))?;
    let html = draw(&r, &q.theme, q.whole || q.download);
    let mut response = ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response();
    if q.download {
        let name: String = r.title.chars().map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') { c } else { ' ' }).collect();
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Ok(value) = format!("attachment; filename*=UTF-8''{}.html", crate::files::encode_name(&name)).parse() {
            response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
        }
    }
    Ok(response)
}

pub async fn style() -> Response {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], CSS).into_response()
}

pub async fn script() -> Response {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], JS).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Value {
        json!({"sections":[
            {"title":"Summary","blocks":[{"type":"stats","items":[{"value":53,"label":"Indexed","tone":"good"},{"value":"8","label":"Left","tone":"pink"}]},{"type":"text","markdown":"Fine </script><b>x"}]},
            {"title":"Trend","blocks":[{"type":"line","x":["a","b"],"series":[{"name":"All","values":["1,200",null]}],"notes":[{"x":"b","text":"redesign"}]}]},
            {"title":"URLs","blocks":[{"type":"table","columns":["URL","Status"],"rows":[["/",{"text":"Indexed","tone":"good"}],["/a",3]],"tabs":"Status","search":"Find a URL"}]}
        ]})
    }

    #[test]
    fn a_report_is_checked_and_put_in_one_shape() {
        let s = sections(&spec()).unwrap();
        assert_eq!(s[0]["blocks"][0]["items"][0]["value"], "53");
        assert!(s[0]["blocks"][0]["items"][1]["tone"].is_null(), "unknown tones are dropped");
        assert_eq!(s[1]["blocks"][0]["tabs"][0]["series"][0]["values"], json!([1200.0, null]));
        assert_eq!(s[2]["blocks"][0]["tables"][0]["tabs"], 1);
        for (bad, says) in [
            (json!({"sections":[{"title":"A","blocks":[{"type":"line","x":["a"],"series":[{"name":"n","values":[1,2]}]}]}]}), "2 values for 1"),
            (json!({"sections":[{"title":"A","blocks":[{"type":"table","columns":["x"],"rows":[["1","2"]]}]}]}), "2 cells for 1"),
            (json!({"sections":[{"title":"A","blocks":[{"type":"pie"}]}]}), "unknown block type"),
            (json!({"sections":[{"title":"A","blocks":[{"type":"bars","items":[{"label":"x","value":"many"}]}]}]}), "not a number"),
        ] {
            let e = sections(&bad).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
    }

    #[test]
    fn a_reports_words_stay_words_on_the_page() {
        let r = Report { id: "ab".repeat(16), bot: "b".into(), title: "A <b>{data}</b>".into(), spec: json!({"intro":"Hi {theme}","sections":sections(&spec()).unwrap()}), created: 1, updated: 1 };
        for whole in [true, false] {
            let html = draw(&r, "x\"><script>", whole);
            assert!(!html.contains("</script><b>x") && !html.contains("x\"><script>"), "nothing breaks out");
            assert_eq!(html.contains("src=\"/report.js\""), !whole);
        }
        assert_eq!(id_in(&message(&r)), Some(r.id.as_str()));
        assert_eq!(id_in("**A**\n\n[Open the report](/report/../../etc)"), None);
    }
}
