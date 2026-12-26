//! Durable jobs: work that must survive a restart (renders, syncs, scheduled publishing) waits in
//! the SQLite `jobs` table. One worker claims the oldest due job, runs it, and records the result.
//! A failed job is retried with backoff until `max_attempts`; jobs left `running` by a crash or
//! restart go back to the queue on startup (see ADR 0031).
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;

use crate::db::now;
use crate::AppState;

/// A running job whose lock is older than this is treated as abandoned.
pub const STALE_MS: i64 = 15 * 60 * 1000;
/// Retry delay after the first failure; it doubles with every further attempt (capped).
const BACKOFF_MS: i64 = 30_000;
const BACKOFF_MAX_MS: i64 = 60 * 60 * 1000;

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub payload: Value,
    pub attempts: i64,
    pub max_attempts: i64,
    pub run_after: i64,
    pub locked_at: Option<i64>,
    pub last_error: Option<String>,
    pub result: Option<Value>,
    pub created_at: i64,
    pub updated_at: i64,
}

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS jobs (
          id TEXT PRIMARY KEY,
          kind TEXT NOT NULL,
          status TEXT NOT NULL DEFAULT 'queued',
          payload_json TEXT NOT NULL DEFAULT '{}',
          attempts INTEGER NOT NULL DEFAULT 0,
          max_attempts INTEGER NOT NULL DEFAULT 3,
          run_after INTEGER NOT NULL,
          locked_at INTEGER,
          last_error TEXT,
          result_json TEXT,
          created_at INTEGER NOT NULL,
          updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS jobs_due ON jobs(status, run_after);",
    )
}

fn row(r: &Row) -> rusqlite::Result<Job> {
    let payload: String = r.get("payload_json")?;
    let result: Option<String> = r.get("result_json")?;
    Ok(Job {
        id: r.get("id")?,
        kind: r.get("kind")?,
        status: r.get("status")?,
        payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
        attempts: r.get("attempts")?,
        max_attempts: r.get("max_attempts")?,
        run_after: r.get("run_after")?,
        locked_at: r.get("locked_at")?,
        last_error: r.get("last_error")?,
        result: result.and_then(|s| serde_json::from_str(&s).ok()),
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

const COLUMNS: &str = "id, kind, status, payload_json, attempts, max_attempts, run_after, locked_at, last_error, result_json, created_at, updated_at";

/// Adds a job that may run from `run_after` (ms) on. Returns the new job.
pub fn enqueue(c: &Connection, kind: &str, payload: &Value, max_attempts: i64, run_after: Option<i64>) -> rusqlite::Result<Job> {
    let t = now();
    let id = crate::short_id();
    c.execute(
        "INSERT INTO jobs (id, kind, status, payload_json, attempts, max_attempts, run_after, created_at, updated_at)
         VALUES (?, ?, 'queued', ?, 0, ?, ?, ?, ?)",
        params![id, kind, payload.to_string(), max_attempts.clamp(1, 20), run_after.unwrap_or(t), t, t],
    )?;
    get(c, &id).map(|j| j.expect("job just inserted"))
}

pub fn get(c: &Connection, id: &str) -> rusqlite::Result<Option<Job>> {
    c.query_row(&format!("SELECT {COLUMNS} FROM jobs WHERE id = ?"), [id], row).optional()
}

/// The newest jobs, optionally only one status.
pub fn list(c: &Connection, status: Option<&str>, limit: i64) -> rusqlite::Result<Vec<Job>> {
    let limit = limit.clamp(1, 200);
    let mut s = c.prepare(&format!(
        "SELECT {COLUMNS} FROM jobs WHERE (?1 IS NULL OR status = ?1) ORDER BY created_at DESC LIMIT ?2"
    ))?;
    s.query_map(params![status, limit], row)?.collect()
}

/// Atomically takes the oldest due queued job and marks it running.
pub fn claim(c: &Connection, at: i64) -> rusqlite::Result<Option<Job>> {
    c.query_row(
        &format!(
            "UPDATE jobs SET status = 'running', locked_at = ?1, attempts = attempts + 1, updated_at = ?1
             WHERE id = (SELECT id FROM jobs WHERE status = 'queued' AND run_after <= ?1
                         ORDER BY run_after, created_at LIMIT 1)
             RETURNING {COLUMNS}"
        ),
        [at],
        row,
    )
    .optional()
}

pub fn complete(c: &Connection, id: &str, result: &Value) -> rusqlite::Result<()> {
    c.execute(
        "UPDATE jobs SET status = 'done', locked_at = NULL, last_error = NULL, result_json = ?, updated_at = ? WHERE id = ?",
        params![result.to_string(), now(), id],
    )?;
    Ok(())
}

/// Error prefix returned by a job handler when the failure is permanent and must not be retried.
pub const PERMANENT_PREFIX: &str = "PERMANENT: ";

fn backoff_for(kind: &str, attempts: i64) -> i64 {
    if kind == "publish_post" {
        // Capped backoff for scheduled social post publishing: 2 min -> 5 min (never infinite).
        return match attempts {
            ..=1 => 2 * 60 * 1000,
            _ => 5 * 60 * 1000,
        };
    }
    let shift = (attempts.max(1) - 1).min(16) as u32;
    (BACKOFF_MS << shift).min(BACKOFF_MAX_MS)
}

/// Records a failure: back to the queue with backoff, or `failed` after the last attempt
/// (or immediately when the error is marked permanent with `PERMANENT_PREFIX`).
pub fn fail(c: &Connection, id: &str, error: &str, at: i64) -> rusqlite::Result<Option<Job>> {
    let Some(job) = get(c, id)? else { return Ok(None) };
    let permanent = error.starts_with(PERMANENT_PREFIX);
    let clean = error.strip_prefix(PERMANENT_PREFIX).unwrap_or(error);
    let error: String = clean.chars().take(2000).collect();
    if permanent || job.attempts >= job.max_attempts {
        c.execute(
            "UPDATE jobs SET status = 'failed', locked_at = NULL, last_error = ?, updated_at = ? WHERE id = ?",
            params![error, at, id],
        )?;
    } else {
        c.execute(
            "UPDATE jobs SET status = 'queued', locked_at = NULL, last_error = ?, run_after = ?, updated_at = ? WHERE id = ?",
            params![error, at + backoff_for(&job.kind, job.attempts), at, id],
        )?;
    }
    get(c, id)
}

/// Cancels a job that has not finished. Returns false when it is already done, failed or cancelled.
pub fn cancel(c: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(c.execute(
        "UPDATE jobs SET status = 'cancelled', locked_at = NULL, updated_at = ? WHERE id = ? AND status IN ('queued', 'running')",
        params![now(), id],
    )? > 0)
}

/// Queues a failed or cancelled job again with a fresh attempt budget.
pub fn retry(c: &Connection, id: &str) -> rusqlite::Result<bool> {
    let t = now();
    Ok(c.execute(
        "UPDATE jobs SET status = 'queued', attempts = 0, run_after = ?, locked_at = NULL, updated_at = ? WHERE id = ? AND status IN ('failed', 'cancelled')",
        params![t, t, id],
    )? > 0)
}

/// Running jobs locked before `before` go back to the queue (or fail when out of attempts).
/// On startup `before` is now: nothing can still be running after a restart.
pub fn recover(c: &Connection, before: i64) -> rusqlite::Result<usize> {
    let t = now();
    let failed = c.execute(
        "UPDATE jobs SET status = 'failed', locked_at = NULL, last_error = COALESCE(last_error, 'Interrupted by a restart'), updated_at = ?1
         WHERE status = 'running' AND (locked_at IS NULL OR locked_at < ?2) AND attempts >= max_attempts",
        params![t, before],
    )?;
    let queued = c.execute(
        "UPDATE jobs SET status = 'queued', locked_at = NULL, run_after = ?1, updated_at = ?1
         WHERE status = 'running' AND (locked_at IS NULL OR locked_at < ?2)",
        params![t, before],
    )?;
    Ok(failed + queued)
}

/// Job kinds the owner may queue through the API.
pub const OWNER_KINDS: [&str; 1] = ["noop"];

/// Runs one job. New kinds (render, publish, sync) add their arm here.
async fn execute(app: &AppState, job: &Job) -> Result<Value, String> {
    match job.kind.as_str() {
        // A no-op used by health checks and tests of the queue itself.
        "noop" => Ok(json!({ "ok": true, "echo": job.payload })),
        "render_reel" => crate::render::execute_render_reel(app, job).await,
        "publish_post" => crate::planner::execute_publish_job(app, job).await,
        other => Err(format!("No handler for job kind {other}")),
    }
}

/// Recovers abandoned jobs, then runs due jobs one at a time for as long as the server runs.
pub fn start(app: AppState) {
    match recover(&app.db.conn(), now()) {
        Ok(n) if n > 0 => println!("Jobs: {n} interrupted job(s) recovered."),
        Ok(_) => {}
        Err(e) => eprintln!("Jobs: recovery failed: {e}"),
    }
    tokio::spawn(async move {
        let mut sweep = 0u32;
        loop {
            sweep = sweep.wrapping_add(1);
            if sweep % 60 == 0 {
                let _ = recover(&app.db.conn(), now() - STALE_MS);
            }
            let job = claim(&app.db.conn(), now());
            match job {
                Ok(Some(job)) => {
                    let outcome = execute(&app, &job).await;
                    let c = app.db.conn();
                    // A job cancelled while it ran keeps its cancelled state.
                    let still_running = get(&c, &job.id).ok().flatten().is_some_and(|j| j.status == "running");
                    if still_running {
                        let saved = match &outcome {
                            Ok(v) => complete(&c, &job.id, v).map(|_| ()),
                            Err(e) => fail(&c, &job.id, e, now()).map(|_| ()),
                        };
                        if let Err(e) = saved {
                            eprintln!("Jobs: cannot save job {}: {e}", job.id);
                        }
                    }
                    drop(c);
                    app.send(json!({ "type": "workspace", "area": "jobs" }));
                }
                Ok(None) => tokio::time::sleep(Duration::from_secs(2)).await,
                Err(e) => {
                    eprintln!("Jobs: claim failed: {e}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        c
    }

    #[test]
    fn claims_oldest_due_job_once() {
        let c = db();
        let t = now();
        let later = enqueue(&c, "noop", &json!({"n": 2}), 3, Some(t + 60_000)).unwrap();
        let first = enqueue(&c, "noop", &json!({"n": 1}), 3, Some(t - 10)).unwrap();
        let got = claim(&c, t).unwrap().unwrap();
        assert_eq!(got.id, first.id);
        assert_eq!(got.status, "running");
        assert_eq!(got.attempts, 1);
        assert!(claim(&c, t).unwrap().is_none(), "the later job is not due yet");
        assert_eq!(claim(&c, t + 61_000).unwrap().unwrap().id, later.id);
    }

    #[test]
    fn failure_backs_off_then_fails_for_good() {
        let c = db();
        let t = now();
        let j = enqueue(&c, "noop", &json!({}), 2, Some(t)).unwrap();
        claim(&c, t).unwrap().unwrap();
        let after = fail(&c, &j.id, "boom", t).unwrap().unwrap();
        assert_eq!(after.status, "queued");
        assert_eq!(after.run_after, t + BACKOFF_MS);
        assert_eq!(after.last_error.as_deref(), Some("boom"));
        assert!(claim(&c, t + 1).unwrap().is_none());
        claim(&c, t + BACKOFF_MS).unwrap().unwrap();
        assert_eq!(fail(&c, &j.id, "again", t).unwrap().unwrap().status, "failed");
        assert!(retry(&c, &j.id).unwrap());
        assert_eq!(get(&c, &j.id).unwrap().unwrap().attempts, 0);
    }

    #[test]
    fn complete_and_cancel() {
        let c = db();
        let j = enqueue(&c, "noop", &json!({"a": 1}), 3, None).unwrap();
        let running = claim(&c, now()).unwrap().unwrap();
        complete(&c, &running.id, &json!({"ok": true})).unwrap();
        let done = get(&c, &j.id).unwrap().unwrap();
        assert_eq!(done.status, "done");
        assert_eq!(done.result, Some(json!({"ok": true})));
        assert!(!cancel(&c, &j.id).unwrap(), "a finished job cannot be cancelled");
        let k = enqueue(&c, "noop", &json!({}), 3, None).unwrap();
        assert!(cancel(&c, &k.id).unwrap());
        assert_eq!(list(&c, Some("cancelled"), 10).unwrap().len(), 1);
    }

    #[test]
    fn recovery_requeues_stale_running_jobs() {
        let c = db();
        let t = now();
        let a = enqueue(&c, "noop", &json!({}), 3, Some(t - 5)).unwrap();
        let b = enqueue(&c, "noop", &json!({}), 1, Some(t - 4)).unwrap();
        claim(&c, t - 3).unwrap().unwrap();
        claim(&c, t - 2).unwrap().unwrap();
        assert_eq!(recover(&c, t).unwrap(), 2);
        assert_eq!(get(&c, &a.id).unwrap().unwrap().status, "queued");
        let b = get(&c, &b.id).unwrap().unwrap();
        assert_eq!(b.status, "failed", "a job with no attempts left fails instead of looping");
        assert!(b.last_error.is_some());
    }

    #[test]
    fn backoff_doubles_and_caps() {
        assert_eq!(backoff_for("noop", 1), BACKOFF_MS);
        assert_eq!(backoff_for("noop", 2), BACKOFF_MS * 2);
        assert_eq!(backoff_for("noop", 40), BACKOFF_MAX_MS);
        assert_eq!(backoff_for("publish_post", 1), 2 * 60 * 1000);
        assert_eq!(backoff_for("publish_post", 2), 5 * 60 * 1000);
        assert_eq!(backoff_for("publish_post", 5), 5 * 60 * 1000);
    }

    #[test]
    fn permanent_error_stops_retrying_immediately() {
        let c = db();
        let t = 1_700_000_000_000;
        let job = enqueue(&c, "publish_post", &json!({"postId": "p1"}), 3, Some(t)).unwrap();
        let running = claim(&c, t).unwrap().unwrap();
        assert_eq!(running.attempts, 1);
        let failed = fail(&c, &job.id, &format!("{PERMANENT_PREFIX}401 Unauthorized: token expired"), t + 10)
            .unwrap()
            .unwrap();
        assert_eq!(failed.status, "failed", "permanent errors must not retry");
        assert_eq!(failed.last_error.as_deref(), Some("401 Unauthorized: token expired"));
    }

    #[test]
    fn transient_publish_error_retries_with_capped_backoff() {
        let c = db();
        let t = 1_700_000_000_000;
        let job = enqueue(&c, "publish_post", &json!({"postId": "p2"}), 3, Some(t)).unwrap();
        // Attempt 1 -> requeued after 2 minutes
        let r1 = claim(&c, t).unwrap().unwrap();
        assert_eq!(r1.attempts, 1);
        let q1 = fail(&c, &job.id, "503 Service Unavailable", t + 10).unwrap().unwrap();
        assert_eq!(q1.status, "queued");
        assert_eq!(q1.run_after, t + 10 + 2 * 60 * 1000);
        // Attempt 2 -> requeued after 5 minutes
        let r2 = claim(&c, q1.run_after).unwrap().unwrap();
        assert_eq!(r2.attempts, 2);
        let q2 = fail(&c, &job.id, "network timeout", q1.run_after + 10).unwrap().unwrap();
        assert_eq!(q2.status, "queued");
        assert_eq!(q2.run_after, q1.run_after + 10 + 5 * 60 * 1000);
        // Attempt 3 -> fails permanently
        let r3 = claim(&c, q2.run_after).unwrap().unwrap();
        assert_eq!(r3.attempts, 3);
        let f3 = fail(&c, &job.id, "502 Bad Gateway", q2.run_after + 10).unwrap().unwrap();
        assert_eq!(f3.status, "failed");
    }
}
