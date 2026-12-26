//! Paid ads (ADR 0028): the owner's Meta and Google ad accounts, read-only.
//!
//! The ads bot reads each account's figures (through a connected ads app, else its browser) and
//! records them per campaign and day with the `ads` tool. The dashboard sums them and flags what
//! needs a look. Nothing here changes an ad: a bot that thinks a change would help files a request,
//! and only when the owner approves that request is the bot told to make exactly that change.

use crate::{
    AppState,
    db::{Bot, now},
    planner::{hand, pref, set_pref},
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::{Datelike, Local};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

type Res<T = Json<Value>> = Result<T, (StatusCode, Json<Value>)>;
fn bad(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({"error": msg.into()})))
}
fn missing(what: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({"error": format!("{what} not found")})))
}
fn clean(s: Option<&str>, max: usize) -> Option<String> {
    s.map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(max).collect())
}

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS ad_accounts (
           id TEXT PRIMARY KEY,
           platform TEXT NOT NULL,
           name TEXT NOT NULL,
           account_ref TEXT,
           monthly_budget REAL,
           currency TEXT NOT NULL DEFAULT 'USD',
           created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS ad_stats (
           account_id TEXT NOT NULL REFERENCES ad_accounts(id) ON DELETE CASCADE,
           campaign TEXT NOT NULL,
           day TEXT NOT NULL,
           spend REAL NOT NULL DEFAULT 0,
           impressions INTEGER NOT NULL DEFAULT 0,
           clicks INTEGER NOT NULL DEFAULT 0,
           results INTEGER NOT NULL DEFAULT 0,
           revenue REAL,
           status TEXT,
           recorded_at INTEGER NOT NULL,
           PRIMARY KEY (account_id, campaign, day)
         );
         CREATE TABLE IF NOT EXISTS ad_requests (
           id TEXT PRIMARY KEY,
           account_id TEXT NOT NULL REFERENCES ad_accounts(id) ON DELETE CASCADE,
           campaign TEXT,
           action TEXT NOT NULL,
           detail TEXT NOT NULL DEFAULT '',
           status TEXT NOT NULL,
           created_by TEXT NOT NULL,
           created_at INTEGER NOT NULL,
           decided_at INTEGER
         );
         CREATE TABLE IF NOT EXISTS ad_plans (
           id TEXT PRIMARY KEY,
           brand_id TEXT REFERENCES brands(id) ON DELETE SET NULL,
           account_id TEXT REFERENCES ad_accounts(id) ON DELETE SET NULL,
           platform TEXT NOT NULL DEFAULT 'meta',
           name TEXT NOT NULL,
           objective TEXT NOT NULL DEFAULT 'OUTCOME_SALES',
           daily_budget_proposed REAL NOT NULL DEFAULT 0,
           currency TEXT NOT NULL DEFAULT 'USD',
           status TEXT NOT NULL DEFAULT 'pending_approval',
           ad_sets_json TEXT NOT NULL DEFAULT '[]',
           creatives_json TEXT NOT NULL DEFAULT '[]',
           media_provider TEXT NOT NULL DEFAULT 'flow_mcp',
           voice_provider TEXT NOT NULL DEFAULT 'elevenlabs_voice_only',
           external_campaign_id TEXT,
           notes TEXT NOT NULL DEFAULT '',
           created_by TEXT NOT NULL DEFAULT 'owner',
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS ad_plans_status ON ad_plans(status, updated_at DESC);",
    )
}

fn accounts(c: &Connection) -> Vec<Value> {
    let mut s = c.prepare("SELECT id, platform, name, account_ref, monthly_budget, currency FROM ad_accounts ORDER BY created_at").unwrap();
    s.query_map([], |r| {
        Ok(json!({"id": r.get::<_, String>(0)?, "platform": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?, "ref": r.get::<_, Option<String>>(3)?, "budget": r.get::<_, Option<f64>>(4)?, "currency": r.get::<_, String>(5)?}))
    })
    .unwrap()
    .filter_map(Result::ok)
    .collect()
}

fn account(c: &Connection, id: &str) -> Option<Value> {
    accounts(c).into_iter().find(|a| a["id"] == id || a["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(id.trim())))
}

/// The ads bot: the one the owner picked, else one named like Ads, else the social bot.
pub fn ads_bot(app: &AppState) -> Option<Bot> {
    let bots = app.db.bots();
    // The connection is let go before the fallback below, which locks it again.
    let chosen = pref(&app.db.conn(), "ads_bot");
    chosen
        .and_then(|id| bots.iter().find(|b| b.id == id).cloned())
        .or_else(|| bots.iter().find(|b| b.name.to_lowercase().split_whitespace().any(|w| w == "ads" || w == "ad")).cloned())
        .or_else(|| crate::planner::social_bot(app))
}

fn changed(app: &AppState) {
    app.send(json!({"type": "workspace", "area": "ads"}));
}

fn day_key(t: chrono::DateTime<Local>) -> String {
    t.format("%Y-%m-%d").to_string()
}

#[derive(Default, Clone, Copy)]
struct Sum {
    spend: f64,
    impressions: i64,
    clicks: i64,
    results: i64,
    revenue: f64,
    has_revenue: bool,
}

impl Sum {
    fn add(&mut self, r: &Row) {
        self.spend += r.spend;
        self.impressions += r.impressions;
        self.clicks += r.clicks;
        self.results += r.results;
        if let Some(v) = r.revenue {
            self.revenue += v;
            self.has_revenue = true;
        }
    }
    fn view(&self) -> Value {
        let div = |a: f64, b: f64| if b > 0.0 { Some((a / b * 100.0).round() / 100.0) } else { None };
        json!({
            "spend": (self.spend * 100.0).round() / 100.0,
            "impressions": self.impressions,
            "clicks": self.clicks,
            "results": self.results,
            "revenue": self.has_revenue.then_some((self.revenue * 100.0).round() / 100.0),
            "ctr": div(self.clicks as f64 * 100.0, self.impressions as f64),
            "cpc": div(self.spend, self.clicks as f64),
            "costPerResult": div(self.spend, self.results as f64),
            "roas": if self.has_revenue { div(self.revenue, self.spend) } else { None },
        })
    }
    fn cost_per_result(&self) -> Option<f64> {
        (self.results > 0).then(|| self.spend / self.results as f64)
    }
}

struct Row {
    account: String,
    campaign: String,
    day: String,
    spend: f64,
    impressions: i64,
    clicks: i64,
    results: i64,
    revenue: Option<f64>,
    status: Option<String>,
}

fn rows(c: &Connection, since: &str) -> Vec<Row> {
    let mut s = c
        .prepare("SELECT account_id, campaign, day, spend, impressions, clicks, results, revenue, status FROM ad_stats WHERE day >= ?1 ORDER BY day")
        .unwrap();
    s.query_map([since], |r| {
        Ok(Row {
            account: r.get(0)?,
            campaign: r.get(1)?,
            day: r.get(2)?,
            spend: r.get(3)?,
            impressions: r.get(4)?,
            clicks: r.get(5)?,
            results: r.get(6)?,
            revenue: r.get(7)?,
            status: r.get(8)?,
        })
    })
    .unwrap()
    .filter_map(Result::ok)
    .collect()
}

fn requests(c: &Connection) -> Vec<Value> {
    let mut s = c
        .prepare("SELECT id, account_id, campaign, action, detail, status, created_by, created_at, decided_at FROM ad_requests ORDER BY created_at DESC LIMIT 50")
        .unwrap();
    s.query_map([], |r| {
        Ok(json!({"id": r.get::<_, String>(0)?, "accountId": r.get::<_, String>(1)?, "campaign": r.get::<_, Option<String>>(2)?, "action": r.get::<_, String>(3)?, "detail": r.get::<_, String>(4)?, "status": r.get::<_, String>(5)?, "createdBy": r.get::<_, String>(6)?, "createdAt": r.get::<_, i64>(7)?, "decidedAt": r.get::<_, Option<i64>>(8)?}))
    })
    .unwrap()
    .filter_map(Result::ok)
    .collect()
}

#[derive(serde::Deserialize)]
pub struct AdsQuery {
    days: Option<i64>,
}

/// The dashboard: totals per account and campaign for the period, the period before it for
/// comparison, the month's spend against the budget, a daily series, and alerts.
pub fn view(app: &AppState, days: i64) -> Value {
    let days = days.clamp(1, 365);
    let today = Local::now();
    let since = day_key(today - chrono::Duration::days(days - 1));
    let before = day_key(today - chrono::Duration::days(2 * days - 1));
    let month = format!("{:04}-{:02}-01", today.year(), today.month());
    let earliest = before.clone().min(month.clone());
    let c = app.db.conn();
    let list = accounts(&c);
    let all = rows(&c, &earliest);
    let reqs = requests(&c);
    let asked = pref(&c, "ads_asked_at").and_then(|v| v.parse::<i64>().ok());
    let meta_report = cached_meta_report(&c);
    drop(c);
    let mut alerts = vec![];
    let mut total = Sum::default();
    let mut total_before = Sum::default();
    let mut out_accounts = vec![];
    let mut series: std::collections::BTreeMap<String, f64> = Default::default();
    for a in &list {
        let id = a["id"].as_str().unwrap_or("");
        let name = a["name"].as_str().unwrap_or("");
        let mut sum = Sum::default();
        let mut prev = Sum::default();
        let mut month_spend = 0.0;
        let mut campaigns: std::collections::BTreeMap<String, (Sum, Sum, Option<String>, String)> = Default::default();
        for r in all.iter().filter(|r| r.account == id) {
            if r.day >= month {
                month_spend += r.spend;
            }
            let entry = campaigns.entry(r.campaign.clone()).or_default();
            if r.day >= since {
                sum.add(r);
                entry.0.add(r);
                *series.entry(r.day.clone()).or_default() += r.spend;
            } else if r.day >= before {
                prev.add(r);
                entry.1.add(r);
            }
            if r.day >= entry.3 {
                entry.3 = r.day.clone();
                entry.2 = r.status.clone();
            }
        }
        total = Sum { spend: total.spend + sum.spend, impressions: total.impressions + sum.impressions, clicks: total.clicks + sum.clicks, results: total.results + sum.results, revenue: total.revenue + sum.revenue, has_revenue: total.has_revenue || sum.has_revenue };
        total_before = Sum { spend: total_before.spend + prev.spend, impressions: total_before.impressions + prev.impressions, clicks: total_before.clicks + prev.clicks, results: total_before.results + prev.results, revenue: total_before.revenue + prev.revenue, has_revenue: total_before.has_revenue || prev.has_revenue };
        if let Some(budget) = a["budget"].as_f64().filter(|b| *b > 0.0) {
            if month_spend >= budget * 0.9 {
                alerts.push(json!({"tone": if month_spend >= budget { "danger" } else { "warning" }, "account": name, "text": format!("{name} has spent {:.0}% of this month's budget", month_spend / budget * 100.0)}));
            }
        }
        let mut camp_list = vec![];
        for (camp, (now_sum, prev_sum, status, _)) in campaigns {
            if let (Some(a1), Some(a0)) = (now_sum.cost_per_result(), prev_sum.cost_per_result()) {
                if a0 > 0.0 && a1 > a0 * 1.3 {
                    alerts.push(json!({"tone": "warning", "account": name, "text": format!("{camp}: cost per result is up {:.0}% on the period before", (a1 / a0 - 1.0) * 100.0)}));
                }
            }
            if status.as_deref().is_some_and(|s| s.to_lowercase().contains("disapprov") || s.to_lowercase().contains("reject")) {
                alerts.push(json!({"tone": "danger", "account": name, "text": format!("{camp} is {}", status.as_deref().unwrap_or(""))}));
            }
            if now_sum.spend == 0.0 && prev_sum.spend == 0.0 && status.is_none() {
                continue;
            }
            let mut v = now_sum.view();
            v["name"] = json!(camp);
            v["status"] = json!(status);
            v["before"] = prev_sum.view();
            camp_list.push(v);
        }
        camp_list.sort_by(|a, b| b["spend"].as_f64().partial_cmp(&a["spend"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
        let mut v = a.clone();
        v["totals"] = sum.view();
        v["before"] = prev.view();
        v["monthSpend"] = json!((month_spend * 100.0).round() / 100.0);
        v["campaigns"] = json!(camp_list);
        v["updatedAt"] = json!(all.iter().filter(|r| r.account == id).map(|r| r.day.clone()).max());
        out_accounts.push(v);
    }
    let pending = reqs.iter().filter(|r| r["status"] == "pending").count();
    if pending > 0 {
        alerts.insert(0, json!({"tone": "accent", "account": null, "text": format!("{pending} change request{} waiting for your decision", if pending == 1 { "" } else { "s" })}));
    }
    let mut daily = vec![];
    let mut d = today - chrono::Duration::days(days - 1);
    while d <= today {
        let k = day_key(d);
        daily.push(json!({"day": k, "spend": (series.get(&k).copied().unwrap_or(0.0) * 100.0).round() / 100.0}));
        d += chrono::Duration::days(1);
    }
    json!({
        "days": days,
        "since": since,
        "accounts": out_accounts,
        "totals": total.view(),
        "before": total_before.view(),
        "daily": daily,
        "alerts": alerts,
        "requests": reqs,
        "askedAt": asked,
        "metaReport": meta_report,
        "bot": ads_bot(app).map(|b| json!({"id": b.id, "name": b.name})),
    })
}

pub async fn overview(State(app): State<AppState>, Query(q): Query<AdsQuery>) -> Json<Value> {
    Json(view(&app, q.days.unwrap_or(7)))
}

pub async fn add_account(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let platform = v["platform"].as_str().filter(|p| matches!(*p, "meta" | "google")).ok_or_else(|| bad("Pick Meta or Google"))?;
    let name = clean(v["name"].as_str(), 60).ok_or_else(|| bad("Give the account a name"))?;
    let currency = clean(v["currency"].as_str(), 3).map(|c| c.to_uppercase()).unwrap_or_else(|| "USD".into());
    let id = crate::short_id();
    app.db
        .conn()
        .execute(
            "INSERT INTO ad_accounts (id, platform, name, account_ref, monthly_budget, currency, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, platform, name, clean(v["ref"].as_str(), 60), v["budget"].as_f64().filter(|b| *b >= 0.0), currency, now()],
        )
        .map_err(|e| bad(e.to_string()))?;
    changed(&app);
    Ok((StatusCode::CREATED, Json(json!({"id": id}))))
}

pub async fn update_account(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let c = app.db.conn();
    account(&c, &id).ok_or_else(|| missing("Account"))?;
    if let Some(n) = clean(v["name"].as_str(), 60) {
        c.execute("UPDATE ad_accounts SET name = ?1 WHERE id = ?2", params![n, id]).map_err(|e| bad(e.to_string()))?;
    }
    if v.get("ref").is_some() {
        c.execute("UPDATE ad_accounts SET account_ref = ?1 WHERE id = ?2", params![clean(v["ref"].as_str(), 60), id]).map_err(|e| bad(e.to_string()))?;
    }
    if v.get("budget").is_some() {
        c.execute("UPDATE ad_accounts SET monthly_budget = ?1 WHERE id = ?2", params![v["budget"].as_f64().filter(|b| *b >= 0.0), id]).map_err(|e| bad(e.to_string()))?;
    }
    if let Some(cur) = clean(v["currency"].as_str(), 3) {
        c.execute("UPDATE ad_accounts SET currency = ?1 WHERE id = ?2", params![cur.to_uppercase(), id]).map_err(|e| bad(e.to_string()))?;
    }
    drop(c);
    changed(&app);
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_account(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM ad_accounts WHERE id = ?1", [&id]).unwrap_or(0);
    if n == 0 {
        return Err(missing("Account"));
    }
    changed(&app);
    Ok(Json(json!({"ok": true})))
}

pub async fn update_settings(State(app): State<AppState>, Json(v): Json<Value>) -> Res {
    if let Some(id) = v["bot"].as_str() {
        app.db.bot(id).ok_or_else(|| missing("Bot"))?;
        set_pref(&app.db.conn(), "ads_bot", id);
    }
    changed(&app);
    Ok(Json(json!({"ok": true})))
}

/// Asks the ads bot to read every account's figures now.
const META_REPORT_KEY: &str = "meta_ads_report";
static META_REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn cached_meta_report(db: &Connection) -> Option<Value> {
    pref(db, META_REPORT_KEY).and_then(|value| serde_json::from_str(&value).ok())
}

pub async fn sync_meta_report(app: &AppState) -> Result<Value, String> {
    let _refresh = META_REFRESH.lock().await;
    let mut report = crate::meta::ads_snapshot(&app.cfg.data_dir).await?;
    report["updatedAt"] = json!(now());
    app.db.conn().execute(
        "INSERT INTO preferences (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![META_REPORT_KEY, report.to_string()],
    ).map_err(|e| format!("Could not save Meta Ads report: {e}"))?;
    changed(app);
    app.send(json!({"type": "workspace", "area": "ads"}));
    Ok(report)
}

pub async fn meta_live(State(app): State<AppState>) -> Res {
    sync_meta_report(&app).await.map(Json).map_err(bad)
}

pub async fn refresh(State(app): State<AppState>) -> Res {
    let bot = ads_bot(&app).ok_or_else(|| bad("No bot can read the ads yet"))?;
    let list = accounts(&app.db.conn());
    if list.is_empty() {
        return Err(bad("Add an ad account first"));
    }
    let lines: Vec<String> = list
        .iter()
        .map(|a| format!("- {} {} (account {}){}", a["platform"].as_str().unwrap_or(""), a["name"].as_str().unwrap_or(""), a["id"].as_str().unwrap_or(""), a["ref"].as_str().map(|r| format!(", ad account {r}")).unwrap_or_default()))
        .collect();
    let text = format!(
        "Ads update: read the last 7 days of each ad account below, per campaign and day, through the connected Meta Ads or Google Ads app if you have one, else in your browser signed in to Ads Manager or Google Ads. Record each campaign-day with the ads tool, operation record: account, campaign, day (YYYY-MM-DD), spend, impressions, clicks, results (the campaign's main result: purchases, leads or clicks), revenue if tracked, status (active, paused, learning, limited, disapproved). Read only: change nothing in any ad, campaign, budget or billing. If something looks worth changing, file it with operation request and leave the decision to the owner. Reply in one line: what was updated and anything unusual.\n{}",
        lines.join("\n")
    );
    hand(&app, &bot, &text);
    set_pref(&app.db.conn(), "ads_asked_at", &now().to_string());
    changed(&app);
    Ok(Json(json!({"ok": true, "bot": bot.name})))
}

/// The owner's decision on a change request. An approved one is handed to the ads bot to make
/// exactly that change.
pub async fn decide(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let decision = v["decision"].as_str().filter(|d| matches!(*d, "approve" | "decline")).ok_or_else(|| bad("Approve or decline"))?;
    let (req, acct) = {
        let c = app.db.conn();
        let req = requests(&c).into_iter().find(|r| r["id"] == id.as_str()).ok_or_else(|| missing("Request"))?;
        if req["status"] != "pending" {
            return Err(bad("This request was already decided"));
        }
        let status = if decision == "approve" { "approved" } else { "declined" };
        c.execute("UPDATE ad_requests SET status = ?1, decided_at = ?2 WHERE id = ?3", params![status, now(), id]).map_err(|e| bad(e.to_string()))?;
        let acct = account(&c, req["accountId"].as_str().unwrap_or(""));
        (req, acct)
    };
    if decision == "approve" {
        if let (Some(bot), Some(acct)) = (ads_bot(&app), acct) {
            let text = format!(
                "The owner approved this ad change request ({}): in {} {} (account {}){}: {}. {}\nMake exactly this change and nothing else: no other campaign, budget, bid, audience or billing change. Then reply in one line with what you changed.",
                req["id"].as_str().unwrap_or(""),
                acct["platform"].as_str().unwrap_or(""),
                acct["name"].as_str().unwrap_or(""),
                acct["id"].as_str().unwrap_or(""),
                req["campaign"].as_str().map(|c| format!(", campaign {c}")).unwrap_or_default(),
                req["action"].as_str().unwrap_or(""),
                req["detail"].as_str().unwrap_or(""),
            );
            hand(&app, &bot, &text);
        }
    }
    changed(&app);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------------------------------------------------
// The bots' tool

pub fn tool() -> Value {
    let mut props = serde_json::Map::new();
    props.insert("operation".into(), json!({"type":"string","enum":["accounts","record","read","meta_live","request"]}));
    props.insert("account".into(), json!({"type":"string"}));
    props.insert("campaign".into(), json!({"type":"string"}));
    props.insert("day".into(), json!({"type":"string"}));
    props.insert("spend".into(), json!({"type":"number","minimum":0}));
    props.insert("impressions".into(), json!({"type":"integer","minimum":0}));
    props.insert("clicks".into(), json!({"type":"integer","minimum":0}));
    props.insert("results".into(), json!({"type":"integer","minimum":0}));
    props.insert("revenue".into(), json!({"type":"number","minimum":0}));
    props.insert("status".into(), json!({"type":"string"}));
    props.insert("action".into(), json!({"type":"string"}));
    props.insert("detail".into(), json!({"type":"string"}));
    props.insert("days".into(), json!({"type":"integer","minimum":1,"maximum":365}));
    json!({"type": "function", "function": {"name": "ads", "description": "The owner's paid ads dashboard (Meta and Google), read-only for you. For current Meta ads, active or paused counts, and live spend, use meta_live first. It reads Meta Marketing API without a browser or model call. accounts lists locally tracked ad accounts with their ids. record saves one campaign's figures for one day: account (id or name), campaign, day (YYYY-MM-DD), spend, impressions, clicks, results, revenue (only if tracked), status. read returns the dashboard: totals, campaigns, alerts (optional days, default 7). request files a proposed change for the owner to approve: account, campaign, action (one line, e.g. pause campaign, raise daily budget to 40), detail (why, with the figures). Never change an ad, campaign, budget, audience or billing yourself; you will be told when a request is approved.", "parameters": {"type": "object", "properties": props, "required": ["operation"], "additionalProperties": false}}})
}

pub async fn run(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    let op = v["operation"].as_str().unwrap_or("");
    if op == "meta_live" {
        return sync_meta_report(app).await;
    }
    if op == "read" {
        return Ok(view(app, v["days"].as_i64().unwrap_or(7)));
    }
    let out: Result<Value, String> = {
        let c = app.db.conn();
        match op {
            "accounts" => Ok(json!(accounts(&c))),
            "record" => {
                let a = account(&c, v["account"].as_str().unwrap_or("")).ok_or("Account not found: use accounts for the ids")?;
                let campaign = clean(v["campaign"].as_str(), 120).ok_or("Give the campaign name")?;
                let day = v["day"].as_str().unwrap_or("").trim().to_string();
                if chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d").is_err() {
                    return Err("Give day as YYYY-MM-DD".into());
                }
                c.execute(
                    "INSERT INTO ad_stats (account_id, campaign, day, spend, impressions, clicks, results, revenue, status, recorded_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(account_id, campaign, day) DO UPDATE SET spend = excluded.spend, impressions = excluded.impressions,
                       clicks = excluded.clicks, results = excluded.results, revenue = excluded.revenue,
                       status = COALESCE(excluded.status, status), recorded_at = excluded.recorded_at",
                    params![
                        a["id"].as_str(),
                        campaign,
                        day,
                        v["spend"].as_f64().unwrap_or(0.0).max(0.0),
                        v["impressions"].as_i64().unwrap_or(0).max(0),
                        v["clicks"].as_i64().unwrap_or(0).max(0),
                        v["results"].as_i64().unwrap_or(0).max(0),
                        v["revenue"].as_f64().filter(|r| *r >= 0.0),
                        clean(v["status"].as_str(), 40),
                        now()
                    ],
                )
                .map_err(|e| e.to_string())?;
                Ok(json!({"ok": true}))
            }
            "request" => {
                let a = account(&c, v["account"].as_str().unwrap_or("")).ok_or("Account not found: use accounts for the ids")?;
                let action = clean(v["action"].as_str(), 200).ok_or("Say the change in one line")?;
                let id = crate::short_id();
                c.execute(
                    "INSERT INTO ad_requests (id, account_id, campaign, action, detail, status, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7)",
                    params![id, a["id"].as_str(), clean(v["campaign"].as_str(), 120), action, v["detail"].as_str().unwrap_or("").trim(), bot.id, now()],
                )
                .map_err(|e| e.to_string())?;
                Ok(json!({"id": id, "note": "Filed. It waits for the owner's decision on the Ads page; change nothing until you are told it was approved."}))
            }
            _ => Err("Unknown ads operation".into()),
        }
    };
    let out = out?;
    if op != "accounts" {
        changed(app);
    }
    Ok(out)
}


// ---------------------------------------------------------------------------------------------
// Phase 4: Ad Planning & Paused-Only Creation (Meta Marketing API & Google Ads API)

fn plan_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let parse = |s: String| serde_json::from_str::<Value>(&s).unwrap_or_else(|_| json!([]));
    Ok(json!({
        "id": r.get::<_, String>("id")?,
        "brandId": r.get::<_, Option<String>>("brand_id")?,
        "accountId": r.get::<_, Option<String>>("account_id")?,
        "platform": r.get::<_, String>("platform")?,
        "name": r.get::<_, String>("name")?,
        "objective": r.get::<_, String>("objective")?,
        "dailyBudgetProposed": r.get::<_, f64>("daily_budget_proposed")?,
        "currency": r.get::<_, String>("currency")?,
        "status": r.get::<_, String>("status")?,
        "adSets": parse(r.get("ad_sets_json")?),
        "creatives": parse(r.get("creatives_json")?),
        "mediaProvider": r.get::<_, String>("media_provider")?,
        "voiceProvider": r.get::<_, String>("voice_provider")?,
        "externalCampaignId": r.get::<_, Option<String>>("external_campaign_id")?,
        "notes": r.get::<_, String>("notes")?,
        "createdBy": r.get::<_, String>("created_by")?,
        "createdAt": r.get::<_, i64>("created_at")?,
        "updatedAt": r.get::<_, i64>("updated_at")?,
    }))
}

/// Builds a Meta Marketing API campaign creation payload — ALWAYS forced to status = PAUSED.
pub fn build_meta_paused_campaign_payload(name: &str, objective: &str, daily_budget_usd: f64) -> Value {
    let cents = (daily_budget_usd.max(1.0) * 100.0).round() as i64;
    json!({
        "name": name.trim().chars().take(120).collect::<String>(),
        "objective": objective,
        "status": "PAUSED",
        "daily_budget": cents,
        "special_ad_categories": []
    })
}

/// Builds a Google Ads API campaign creation payload — ALWAYS forced to status = PAUSED.
pub fn build_google_paused_campaign_payload(name: &str, daily_budget_usd: f64) -> Value {
    let micros = (daily_budget_usd.max(1.0) * 1_000_000.0).round() as i64;
    json!({
        "name": name.trim().chars().take(120).collect::<String>(),
        "status": "PAUSED",
        "advertisingChannelType": "PERFORMANCE_MAX",
        "dailyBudgetMicros": micros
    })
}

pub fn create_ad_plan_inner(c: &Connection, by: &str, media_provider: &str, v: &Value) -> Result<Value, String> {
    let name = clean(v["name"].as_str(), 120).ok_or("Give the campaign plan a name")?;
    let platform = match v["platform"].as_str().unwrap_or("meta") {
        "google" => "google",
        _ => "meta",
    };
    let objective = clean(v["objective"].as_str(), 60).unwrap_or_else(|| "OUTCOME_SALES".into());
    let daily_budget = v["dailyBudgetProposed"]
        .as_f64()
        .or_else(|| v["dailyBudget"].as_f64())
        .filter(|x| *x >= 0.0)
        .unwrap_or(0.0);
    let currency = clean(v["currency"].as_str(), 8)
        .unwrap_or_else(|| "USD".into())
        .to_uppercase();
    let ad_sets = if v["adSets"].is_array() { v["adSets"].clone() } else { json!([]) };
    let creatives = if v["creatives"].is_array() { v["creatives"].clone() } else { json!([]) };
    let notes = clean(v["notes"].as_str(), 1000).unwrap_or_default();
    let brand_id = clean(v["brandId"].as_str(), 40);
    let account_id = clean(v["accountId"].as_str(), 40);
    // A bot can't put Gemini on a plan while the owner has it switched off for media.
    let mp = clean(v["mediaProvider"].as_str(), 40)
        .filter(|p| media_provider == "gemini_api" || !p.to_ascii_lowercase().contains("gemini"))
        .unwrap_or_else(|| media_provider.to_string());
    // Enforce standing rule: ElevenLabs is for voice only; music & SFX always come from the library.
    let voice_provider = "elevenlabs_voice_only";
    let id = crate::short_id();
    let t = now();
    c.execute(
        "INSERT INTO ad_plans (id, brand_id, account_id, platform, name, objective, daily_budget_proposed, currency, status, ad_sets_json, creatives_json, media_provider, voice_provider, notes, created_by, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending_approval', ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)",
        params![id, brand_id, account_id, platform, name, objective, daily_budget, currency, ad_sets.to_string(), creatives.to_string(), mp, voice_provider, notes, by, t],
    )
    .map_err(|e| e.to_string())?;
    c.query_row("SELECT * FROM ad_plans WHERE id = ?1", [&id], plan_row)
        .map_err(|e| e.to_string())
}

pub fn list_ad_plans_inner(c: &Connection) -> Vec<Value> {
    let mut s = c
        .prepare("SELECT * FROM ad_plans ORDER BY updated_at DESC LIMIT 60")
        .unwrap();
    s.query_map([], plan_row)
        .unwrap()
        .filter_map(Result::ok)
        .collect()
}

pub async fn list_plans(State(app): State<AppState>) -> Json<Value> {
    let plans = list_ad_plans_inner(&app.db.conn());
    let media_provider = app.db.media_provider();
    Json(json!({ "plans": plans, "mediaProvider": media_provider }))
}

pub async fn add_plan(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let mp = app.db.media_provider();
    let row = create_ad_plan_inner(&app.db.conn(), "owner", &mp, &v).map_err(bad)?;
    changed(&app);
    Ok((StatusCode::CREATED, Json(row)))
}

pub async fn delete_plan(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM ad_plans WHERE id = ?1", [&id]).map_err(|e| bad(e.to_string()))?;
    if n == 0 {
        return Err(missing("Ad plan"));
    }
    changed(&app);
    Ok(Json(json!({ "ok": true })))
}

/// Owner confirms or declines a proposed ad plan & spend limit.
/// Approved plans are created in PAUSED state only (never auto-spending without explicit launch).
pub async fn decide_plan(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let decision = v["decision"]
        .as_str()
        .filter(|d| matches!(*d, "approve" | "decline"))
        .ok_or_else(|| bad("Approve or decline"))?;
    let plan = {
        let c = app.db.conn();
        let p = c
            .query_row("SELECT * FROM ad_plans WHERE id = ?1", [&id], plan_row)
            .map_err(|_| missing("Ad plan"))?;
        let new_status = if decision == "approve" { "paused_created" } else { "declined" };
        c.execute(
            "UPDATE ad_plans SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![new_status, now(), id],
        )
        .map_err(|e| bad(e.to_string()))?;
        p
    };
    if decision == "approve" {
        if let Some(bot) = ads_bot(&app) {
            let platform = plan["platform"].as_str().unwrap_or("meta");
            let name = plan["name"].as_str().unwrap_or("Campaign");
            let budget = plan["dailyBudgetProposed"].as_f64().unwrap_or(0.0);
            let cur = plan["currency"].as_str().unwrap_or("USD");
            let payload = if platform == "google" {
                build_google_paused_campaign_payload(name, budget)
            } else {
                build_meta_paused_campaign_payload(name, plan["objective"].as_str().unwrap_or("OUTCOME_SALES"), budget)
            };
            let text = format!(
                "Owner approved ad plan {id} ({platform}, proposed daily limit {budget:.2} {cur}). Create this campaign in PAUSED state ONLY using the connected API (or Ads Manager in browser if API permission is pending): {payload}. Never activate spend without a separate owner confirmation."
            );
            hand(&app, &bot, &text);
        }
    }
    changed(&app);
    Ok(Json(json!({ "ok": true, "status": if decision == "approve" { "paused_created" } else { "declined" } })))
}

pub fn phase4_tools() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "ad_plan_create",
                "description": "Plan a Meta or Google Ads campaign (with ad sets, creatives, and proposed daily spend limit) in chat. Always waits for owner confirmation and creates campaigns in PAUSED state only. Uses the owner's configured media provider (Google Flow MCP default, Flow browser, or Gemini API), ElevenLabs for voice only, and library for music/SFX.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "brandId": { "type": "string" },
                        "accountId": { "type": "string" },
                        "platform": { "type": "string", "enum": ["meta", "google"] },
                        "name": { "type": "string" },
                        "objective": { "type": "string" },
                        "dailyBudgetProposed": { "type": "number", "minimum": 0 },
                        "currency": { "type": "string" },
                        "adSets": { "type": "array", "items": { "type": "object" } },
                        "creatives": { "type": "array", "items": { "type": "object" } },
                        "notes": { "type": "string" }
                    },
                    "required": ["platform", "name", "dailyBudgetProposed"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "ad_plan_list",
                "description": "List planned, pending-approval, and paused-created ad campaigns.",
                "parameters": { "type": "object", "properties": {}, "additionalProperties": false }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "ad_plan_delete",
                "description": "Delete a saved ad plan by id.",
                "parameters": { "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"], "additionalProperties": false }
            }
        }),
    ]
}

pub fn handles_phase4(name: &str) -> bool {
    matches!(name, "ad_plan_create" | "ad_plan_list" | "ad_plan_delete")
}

pub async fn run_phase4(app: &AppState, bot: &Bot, name: &str, v: &Value) -> Result<Value, String> {
    match name {
        "ad_plan_list" => Ok(json!({ "plans": list_ad_plans_inner(&app.db.conn()), "mediaProvider": app.db.media_provider() })),
        "ad_plan_delete" => {
            let id = v["id"].as_str().ok_or("Give ad plan id")?;
            let c = app.db.conn();
            c.execute("DELETE FROM ad_plans WHERE id=?1", params![id]).map_err(|_| "Could not delete ad plan")?;
            Ok(json!({ "ok": true, "deleted": id }))
        }
        "ad_plan_create" => {
            let mp = app.db.media_provider();
            let plan = create_ad_plan_inner(&app.db.conn(), &bot.id, &mp, v)?;
            changed(app);
            let card = json!({
                "title": format!("Ad plan: {}", plan["name"].as_str().unwrap_or("Campaign")),
                "subtitle": format!("{} · Proposed daily limit {:.2} {} · Created PAUSED only", plan["platform"].as_str().unwrap_or("meta").to_uppercase(), plan["dailyBudgetProposed"].as_f64().unwrap_or(0.0), plan["currency"].as_str().unwrap_or("USD")),
                "tag": "Needs confirmation",
                "items": [
                    { "title": "Media provider", "detail": mp, "meta": "Voice: ElevenLabs only · Music: Library" },
                    { "title": "Ad sets & creatives", "detail": format!("{} ad set(s), {} creative(s)", plan["adSets"].as_array().map(|a| a.len()).unwrap_or(0), plan["creatives"].as_array().map(|a| a.len()).unwrap_or(0)), "meta": "PAUSED" }
                ],
                "actions": [
                    { "label": "Approve (create paused)", "primary": true, "reply": format!("Approve ad plan {}", plan["id"].as_str().unwrap_or("")) },
                    { "label": "Adjust budget", "fill": true, "reply": "Change daily spend limit to: " }
                ]
            });
            Ok(json!({
                "plan": plan,
                "zevCard": format!("```zev-card\n{card}\n```"),
            }))
        }
        _ => Err(format!("Unknown Phase 4 ads tool {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_dashboard_sums_campaigns_and_flags_budget_and_cost() {
        let dir = std::env::temp_dir().join(format!("zev-ads-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Ads", "#111111", "orb", "pi", None, false);
        let today = Local::now();
        let id = crate::short_id();
        app.db
            .conn()
            .execute("INSERT INTO ad_accounts (id, platform, name, monthly_budget, currency, created_at) VALUES (?1, 'meta', 'Acme Meta', 10, 'USD', 0)", [&id])
            .unwrap();
        for (ago, spend, results) in [(8, 4.0, 4), (1, 3.0, 1), (0, 6.0, 2)] {
            let day = day_key(today - chrono::Duration::days(ago));
            run(&app, &bot, &json!({"operation":"record","account":"acme meta","campaign":"Winter sale","day":day,"spend":spend,"impressions":1000,"clicks":20,"results":results,"status":"active"})).await.unwrap();
        }
        let v = run(&app, &bot, &json!({"operation":"read","days":7})).await.unwrap();
        assert_eq!(v["totals"]["spend"], 9.0);
        assert_eq!(v["totals"]["results"], 3);
        assert_eq!(v["accounts"][0]["campaigns"][0]["name"], "Winter sale");
        assert!(v["alerts"].as_array().unwrap().iter().any(|a| a["text"].as_str().unwrap().contains("cost per result")));
        assert_eq!(bot.name, ads_bot(&app).unwrap().name);
        let req = run(&app, &bot, &json!({"operation":"request","account":id,"campaign":"Winter sale","action":"Pause campaign"})).await.unwrap();
        assert!(view(&app, 7)["alerts"][0]["text"].as_str().unwrap().contains("1 change request"));
        let Json(_) = decide(State(app.clone()), Path(req["id"].as_str().unwrap().into()), Json(json!({"decision":"decline"}))).await.unwrap();
        assert!(decide(State(app.clone()), Path(req["id"].as_str().unwrap().into()), Json(json!({"decision":"approve"}))).await.is_err());
    }

    #[test]
    fn with_no_ads_bot_the_dashboard_falls_back_to_social_without_locking_up() {
        let dir = std::env::temp_dir().join(format!("zev-ads-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let social = app.db.create_bot("Social", "#111111", "cloud", "pi", None, false);
        let (done, wait) = std::sync::mpsc::channel();
        let app2 = app.clone();
        std::thread::spawn(move || done.send(ads_bot(&app2).map(|b| b.id)).unwrap());
        let picked = wait.recv_timeout(std::time::Duration::from_secs(5)).expect("ads_bot locked up");
        assert_eq!(picked, Some(social.id));
        assert!(view(&app, 7)["accounts"].as_array().unwrap().is_empty());
    }

    #[test]
    fn paused_campaign_payloads_never_auto_activate() {
        let m = build_meta_paused_campaign_payload("Acme Summer Offer", "OUTCOME_SALES", 15.0);
        assert_eq!(m["status"], "PAUSED");
        assert_eq!(m["daily_budget"], 1500);
        let g = build_google_paused_campaign_payload("Acme Search", 10.0);
        assert_eq!(g["status"], "PAUSED");
        assert_eq!(g["dailyBudgetMicros"], 10_000_000);
    }
}
