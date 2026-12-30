//! Leftovers of finished work are removed by themselves (ADR 0066): long runs of numbered
//! pictures a render was made from, and downloaded packages that `npm install` brings back.
//! Only inside a bot's `work` folder, only when nothing in them was touched for a week, and never
//! in a project the bot's memory names. Films, sources and everything else stay.
use crate::runner::App;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// Fewer numbered pictures than this may be something made to keep.
const RUN: usize = 100;
/// A folder named like this holds material, not leftovers.
const KEEP: &[&str] = &["ref", "style", "kit", "asset", "source", "src", "original", "final", "deliver", "public"];

fn days() -> u64 {
    crate::env("ZEV_TIDY_DAYS", "7").parse().unwrap_or(7)
}

pub fn start(app: Arc<App>) {
    if days() == 0 {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
            for bot in app.db.bots().into_iter().filter(|b| !app.works(&b.id) && !app.has_work(&b.id)) {
                let work = app.cfg.data_dir.join("outputs").join(&bot.id).join("work");
                let memory = std::fs::read_to_string(app.memory_file(&bot.id)).unwrap_or_default();
                let old = SystemTime::now() - Duration::from_secs(days() * 86_400);
                let done = tokio::task::spawn_blocking(move || tidy(&work, &memory, old)).await.unwrap_or_default();
                if done.0 > 0 {
                    println!("bot {}: removed {} leftover folders or picture runs, {} MB", bot.id, done.0, done.1 >> 20);
                }
            }
        }
    });
}

/// Tidies every project below `work`. Returns how many places were cleared and their size.
fn tidy(work: &Path, memory: &str, old: SystemTime) -> (usize, u64) {
    let mut sum = (0, 0);
    for project in folders(work) {
        let name = project.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if name.is_empty() || memory.contains(&name) {
            continue;
        }
        visit(&project, old, 0, &mut sum);
    }
    sum
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}

fn visit(dir: &Path, old: SystemTime, depth: usize, sum: &mut (usize, u64)) {
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    if depth > 8 || name.starts_with('.') || KEEP.iter().any(|k| name.contains(k)) {
        return;
    }
    let mut pictures = vec![];
    let mut size = 0;
    let mut fresh = false;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())) {
        if !crate::storage::is_frame_sequence_image(&format!("work/{}", e.file_name().to_string_lossy())) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        fresh |= meta.modified().map_or(true, |t| t > old);
        size += meta.len();
        pictures.push(e.path());
    }
    if !fresh && pictures.len() >= RUN && pictures.iter().filter(|p| std::fs::remove_file(p).is_ok()).count() > 0 {
        *sum = (sum.0 + 1, sum.1 + size);
    }
    for sub in folders(dir) {
        if sub.file_name().is_some_and(|n| n == "node_modules") {
            // npm brings them back only when the project says what they are.
            let (newest, size) = newest(&sub, 0);
            if ["package-lock.json", "pnpm-lock.yaml", "yarn.lock"].iter().any(|f| dir.join(f).is_file()) && newest.is_some_and(|t| t < old) && std::fs::remove_dir_all(&sub).is_ok() {
                *sum = (sum.0 + 1, sum.1 + size);
            }
            continue;
        }
        visit(&sub, old, depth + 1, sum);
    }
}

/// The newest change in a folder and its size.
fn newest(dir: &Path, depth: usize) -> (Option<SystemTime>, u64) {
    let mut out = (std::fs::metadata(dir).and_then(|m| m.modified()).ok(), 0);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() && depth < 12 {
            let (at, size) = newest(&e.path(), depth + 1);
            out = (out.0.max(at), out.1 + size);
        } else {
            out.1 += meta.len();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_leftovers_go() {
        let root = std::env::temp_dir().join(format!("zev-tidy-{}", crate::short_id()));
        let run = |dir: &str, n: usize| {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            for i in 0..n {
                std::fs::write(root.join(dir).join(format!("frame_{i:04}.png")), "x").unwrap();
            }
        };
        run("film/frames", 120);
        run("film/few", 20);
        run("film/style-ref", 120);
        run("loved/frames", 120);
        std::fs::write(root.join("film/frames/film.mp4"), "x").unwrap();
        for app in ["film/app", "film/nolock"] {
            std::fs::create_dir_all(root.join(app).join("node_modules/a")).unwrap();
        }
        std::fs::write(root.join("film/app/package-lock.json"), "{}").unwrap();
        let there = |p: &str| root.join(p).exists();

        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        assert_eq!(tidy(&root, "", long_ago), (0, 0), "all of it is new");
        let later = SystemTime::now() + Duration::from_secs(60);
        assert_eq!(tidy(&root, "The look I keep is in work/loved", later).0, 2);
        assert!(!there("film/frames/frame_0001.png") && there("film/frames/film.mp4"));
        assert!(there("film/few/frame_0001.png") && there("film/style-ref/frame_0001.png") && there("loved/frames/frame_0001.png"));
        assert!(!there("film/app/node_modules") && there("film/nolock/node_modules"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
