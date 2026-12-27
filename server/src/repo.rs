//! GitHub repositories for the bot without credentials in its sandbox.
//! The broker keeps a bare clone, hands the bot a git bundle and pushes branches the bot
//! returns as bundles. Only bundle files cross the boundary, so no sandbox-controlled git
//! config or hooks ever run with the token.
use crate::{AppState, broker_files};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::path::{Path, PathBuf};
use tokio::process::Command;

pub fn valid_repository(name: &str) -> bool {
    let mut parts = name.split('/');
    let part = |p: Option<&str>| {
        p.is_some_and(|p| {
            !p.is_empty()
                && p.len() <= 100
                && !p.starts_with(['.', '-'])
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    };
    part(parts.next()) && part(parts.next()) && parts.next().is_none()
}

pub fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.contains("..")
        && !name.contains("//")
        && !name.ends_with(".lock")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
}

/// git with only the broker's settings: no user or system config, no prompts, no hooks.
fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["-c", "core.hooksPath=/dev/null"])
        .current_dir(dir);
    c
}

/// Adds the GitHub token as an HTTP header through the environment, never in arguments or files.
fn authorized(data: &Path, mut c: Command) -> Result<Command, String> {
    let token = crate::integrations::github_token(data).ok_or("GitHub is not connected. The owner adds a token in Settings, APIs & Integrations.")?;
    let basic = STANDARD.encode(format!("x-access-token:{token}"));
    c.env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "http.https://github.com/.extraheader")
        .env(
            "GIT_CONFIG_VALUE_0",
            format!("AUTHORIZATION: basic {basic}"),
        );
    Ok(c)
}

async fn run(c: Command, seconds: u64) -> Result<String, String> {
    let output = crate::broker::captured(c, seconds).await?;
    match output.strip_prefix("Exit: 0\n") {
        Some(out) => Ok(out.to_string()),
        None => Err(format!(
            "git failed: {}",
            output.chars().take(600).collect::<String>()
        )),
    }
}

/// The broker-only bare clone, fetched up to date.
async fn mirror(app: &AppState, bot: &str, repository: &str) -> Result<PathBuf, String> {
    let root = app.cfg.data_dir.join("repos").join(bot);
    let bare = root.join(format!("{}.git", repository.replace('/', "__")));
    tokio::fs::create_dir_all(&root)
        .await
        .map_err(|_| "Cannot prepare repository folder")?;
    if !bare.exists() {
        let mut c = authorized(&app.cfg.data_dir, git(&root))?;
        c.args([
            "clone",
            "--bare",
            "--quiet",
            &format!("https://github.com/{repository}.git"),
        ])
        .arg(&bare);
        run(c, 600).await?;
    }
    let mut c = authorized(&app.cfg.data_dir, git(&bare))?;
    c.args([
        "fetch",
        "--quiet",
        "--prune",
        "origin",
        "+refs/heads/*:refs/heads/*",
    ]);
    run(c, 600).await?;
    Ok(bare)
}

async fn default_branch(bare: &Path) -> Result<String, String> {
    let mut c = git(bare);
    c.args(["symbolic-ref", "--short", "HEAD"]);
    Ok(run(c, 30).await?.trim().to_string())
}

/// Files changed on the default branch since `commit`, from the broker's own mirror, so a saved
/// code map can be refreshed instead of rebuilt. None when the commit is unknown here.
pub async fn changed_since(
    app: &AppState,
    bot: &str,
    repository: &str,
    commit: &str,
) -> Option<String> {
    if !crate::codemap::valid_commit(commit) {
        return None;
    }
    let bare = app
        .cfg
        .data_dir
        .join("repos")
        .join(bot)
        .join(format!("{}.git", repository.replace('/', "__")));
    let branch = default_branch(&bare).await.ok()?;
    let mut c = git(&bare);
    c.args(["diff", "--name-status", "--no-renames"])
        .arg(commit)
        .arg(&branch)
        .arg("--");
    let out = run(c, 60).await.ok()?;
    let lines: Vec<&str> = out.lines().collect();
    Some(if lines.len() > 200 {
        format!("{}
... and {} more files", lines[..200].join("\n"), lines.len() - 200)
    } else {
        lines.join("\n")
    })
}

/// The shell command that brings the bot's lasting working copy of a repository up to date
/// from the bundle: cloned once, then fetched; installed dependencies and build caches stay.
fn update_command(bundle: &str, folder: &str, branch: &str) -> String {
    let short = folder.rsplit('/').next().unwrap_or(folder);
    format!(
        "if [ -d {folder}/.git ]; then git -C {folder} fetch -q {bundle} '+refs/heads/*:refs/remotes/origin/*' && git -C {folder} status --short --branch | head -20; else git clone -q -b {branch} {bundle} {folder} && git -C {folder} status --short --branch; fi && {}",
        deps_command(folder, short, &deps_log(short), TSBUILD)
    )
}

/// Where the background dependency install of a working copy logs; it ends with DEPS_DONE.
fn deps_log(short: &str) -> String {
    format!("/outputs/{WORK}/.deps-{short}.log")
}
const TSBUILD: &str = "/outputs/work/.tsbuildinfo";

/// The shell command that installs a working copy's dependencies in the background, once per
/// lockfile version: each tracked package-lock.json or pnpm-lock.yaml whose hash has no stamp in
/// its node_modules is installed with the lockfile from the local cache first, so a rerun
/// after an unchanged fetch costs nothing and the copy is always ready for a typecheck or test.
fn deps_command(folder: &str, short: &str, log: &str, tsbuild: &str) -> String {
    let script = format!(
        "cd {folder} || exit 0; mkdir /tmp/zev-deps-{short}.lock 2>/dev/null || {{ echo already installing; exit 0; }}; trap \"rmdir /tmp/zev-deps-{short}.lock\" EXIT; for lock in $(git ls-files package-lock.json \"*/package-lock.json\" pnpm-lock.yaml \"*/pnpm-lock.yaml\" 2>/dev/null); do d=$(dirname $lock); h=$(sha256sum $lock | cut -c1-16); [ -f $d/node_modules/.zev-lock-$h ] && {{ echo \"$d ready\"; continue; }}; echo \"== installing $d\"; case $lock in *pnpm-lock.yaml) cmd=\"pnpm install --frozen-lockfile --prefer-offline\";; *) cmd=\"npm ci --prefer-offline --no-audit --no-fund --loglevel=error\";; esac; (cd $d && $cmd && touch node_modules/.zev-lock-$h) || echo \"FAILED $d\"; done; echo DEPS_DONE"
    );
    format!("{{ mkdir -p {tsbuild}/{short} 2>/dev/null; nohup sh -c '{script}' > {log} 2>&1 & }}")
}

/// Saves a bundle of the repository under /outputs/repos and returns how to update the bot's
/// lasting working copy from it.
pub async fn checkout(
    app: &AppState,
    bot: &str,
    repository: &str,
) -> Result<serde_json::Value, String> {
    let bare = mirror(app, bot, repository).await?;
    let branch = default_branch(&bare).await?;
    let file = bare.join("checkout.bundle");
    let mut c = git(&bare);
    c.args(["bundle", "create", "--quiet"])
        .arg(&file)
        .arg("--branches");
    run(c, 600).await?;
    let bytes = tokio::fs::read(&file)
        .await
        .map_err(|_| "Cannot read bundle")?;
    let _ = tokio::fs::remove_file(&file).await;
    let short = repository.split('/').nth(1).unwrap_or(repository);
    // One bundle per repository, replaced on every checkout: nothing piles up in /outputs.
    let name = format!("repos/{short}.bundle");
    broker_files::replace_scratch(app, bot, &name, &bytes)?;
    let folder = format!("/outputs/{WORK}/{short}");
    let deps_log = deps_log(short);
    let deps_wait = format!("until grep -q DEPS_DONE {deps_log} 2>/dev/null; do sleep 3; done; tail -5 {deps_log}");
    let earlier: Vec<String> = working_copies(&app.cfg.data_dir.join("outputs").join(bot), short)
        .into_iter()
        .filter(|w| *w != folder)
        .collect();
    Ok(serde_json::json!({
        "bundle": format!("/outputs/{name}"),
        "defaultBranch": branch,
        "workingCopy": folder,
        "next": update_command(&format!("/outputs/{name}"), &folder, &branch),
        "earlierWorkingCopies": earlier,
        "dependencies": {"log": deps_log, "wait": deps_wait},
        "note": format!("Run next in shell: it clones the repository into {folder} the first time and afterwards only fetches, so installed dependencies and build caches stay (install with the lockfile, e.g. npm install or pnpm install --frozen-lockfile, not a clean install). If status shows unfinished work, commit or stash it on its own branch first. Then start the task on a new branch from the latest default branch: git -C {folder} switch -c <branch> origin/{branch}; if that branch already exists (an earlier attempt), git -C {folder} switch <branch> and keep its commits. Never use switch -C or checkout -B: they silently reset a branch. Dependencies install in the background after the update (log {deps_log}); before a typecheck or test, wait for it with: {deps_wait}. Typecheck with the command in your code map (Commands section), e.g. npx tsc --noEmit --incremental --tsBuildInfoFile /outputs/{WORK}/.tsbuildinfo/{short}/<package>.json -p <package>. Other folders under /outputs/work are older copies; use one only when it holds your unfinished work for this task."),
    }))
}

/// Where the bot keeps its working copies, inside its /outputs scratch space.
const WORK: &str = "work";

/// Earlier working copies of a repository, newest first. Only folder names are read: the broker
/// never runs git in a folder the bot controls.
fn working_copies(scratch: &Path, short: &str) -> Vec<String> {
    let prefix = format!("{short}-");
    let mut found: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(scratch.join(WORK))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let meta = entry.metadata().ok()?;
            if !name.starts_with(&prefix) || !meta.is_dir() {
                return None;
            }
            Some((meta.modified().ok()?, format!("/outputs/{WORK}/{name}")))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().take(5).map(|(_, path)| path).collect()
}

/// Imports a branch from a bundle the bot made and describes its commits for approval.
/// Returns the broker clone and the summary; the push itself is `push`.
pub async fn prepare_push(
    app: &AppState,
    bot: &str,
    repository: &str,
    branch: &str,
    bundle: &str,
) -> Result<(PathBuf, String), String> {
    let bare = mirror(app, bot, repository).await?;
    let base = default_branch(&bare).await?;
    if branch == base || ["main", "master"].contains(&branch) {
        return Err(format!(
            "Pushing to {branch} is not allowed; push a feature branch and open a pull request"
        ));
    }
    let bytes = broker_files::read_named(app, bot, bundle, true)?;
    let file = bare.join("incoming.bundle");
    tokio::fs::write(&file, bytes)
        .await
        .map_err(|_| "Cannot stage bundle")?;
    let mut c = git(&bare);
    c.arg("fetch")
        .arg("--quiet")
        .arg(&file)
        .arg(format!("+refs/heads/{branch}:refs/zev/{branch}"));
    let fetched = run(c, 120).await;
    let _ = tokio::fs::remove_file(&file).await;
    fetched?;
    let mut c = git(&bare);
    c.args(["log", "--stat", "--format=%h %s (%an)", "-n", "50"])
        .arg(format!("refs/heads/{base}..refs/zev/{branch}"));
    let summary = run(c, 60).await?;
    if summary.trim().is_empty() {
        return Err(format!(
            "Branch {branch} has no commits that are not on {base}"
        ));
    }
    Ok((bare, summary.chars().take(30_000).collect()))
}

pub async fn push(data: &Path, bare: &Path, branch: &str) -> Result<String, String> {
    let mut c = authorized(data, git(bare))?;
    c.args(["push", "--quiet", "origin"])
        .arg(format!("refs/zev/{branch}:refs/heads/{branch}"));
    run(c, 300).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_inject_options_or_refs() {
        assert!(valid_repository("acme-inc/Acme"));
        for bad in ["acme-inc", "a/b/c", "../x", "a/.git", "-x/y", "a/b c"] {
            assert!(!valid_repository(bad), "{bad}");
        }
        assert!(valid_branch("fix/sidebar-cards"));
        for bad in [
            "", "-f", "a..b", "x.lock", "a//b", "/a", "a/", "a b", "a:b", "@{1}",
        ] {
            assert!(!valid_branch(bad), "{bad}");
        }
    }

    #[test]
    fn earlier_working_copies_are_listed_newest_first() {
        let scratch = std::env::temp_dir().join(format!("zev-work-test-{}", crate::short_id()));
        for name in ["Acme-old", "Acme-new", "Other-x"] {
            std::fs::create_dir_all(scratch.join(WORK).join(name)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::write(scratch.join(WORK).join("Acme-file"), "").unwrap();
        assert_eq!(
            working_copies(&scratch, "Acme"),
            ["/outputs/work/Acme-new", "/outputs/work/Acme-old"]
        );
        assert!(working_copies(&scratch.join("missing"), "Acme").is_empty());
        std::fs::remove_dir_all(scratch).unwrap();
    }

    #[test]
    fn the_working_copy_is_cloned_once_then_fetched() {
        let root = std::env::temp_dir().join(format!("zev-update-test-{}", crate::short_id()));
        let origin = root.join("origin");
        std::fs::create_dir_all(&origin).unwrap();
        let sh = |cmd: &str| {
            let out = std::process::Command::new("sh").arg("-c").arg(cmd).current_dir(&root).output().unwrap();
            assert!(out.status.success(), "{cmd}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        sh("cd origin && git init -q -b main && git -c user.email=t@t -c user.name=t commit -q --allow-empty -m one && git bundle create -q ../r.bundle --branches");
        let bundle = root.join("r.bundle").display().to_string();
        let folder = root.join("work").display().to_string();
        sh(&update_command(&bundle, &folder, "main"));
        sh(&format!("touch {folder}/node_modules_marker"));
        sh("cd origin && git -c user.email=t@t -c user.name=t commit -q --allow-empty -m two && git bundle create -q ../r.bundle --branches");
        sh(&update_command(&bundle, &folder, "main"));
        assert!(sh(&format!("git -C {folder} log --oneline origin/main")).contains("two"));
        assert!(std::path::Path::new(&format!("{folder}/node_modules_marker")).exists(), "kept between tasks");
        // git may still be tidying up in the background, so a leftover folder is no failure.
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dependencies_install_once_per_lockfile_version() {
        let root = std::env::temp_dir().join(format!("zev-deps-test-{}", crate::short_id()));
        let repo = root.join("Repo");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/npm"), "#!/bin/sh\necho \"npm $*\" >> ../npm-calls; mkdir -p node_modules\n").unwrap();
        let sh = |cmd: &str| {
            let path = format!("{}:{}", root.join("bin").display(), std::env::var("PATH").unwrap());
            let out = std::process::Command::new("sh").arg("-c").arg(cmd).env("PATH", path).current_dir(&root).output().unwrap();
            assert!(out.status.success(), "{cmd}: {}", String::from_utf8_lossy(&out.stderr));
        };
        sh("chmod +x bin/npm && mkdir Repo && cd Repo && git init -q -b main && echo 1 > package-lock.json && git add . && git -c user.email=t@t -c user.name=t commit -q -m one");
        let log = root.join("deps.log").display().to_string();
        let tsbuild = root.join("ts").display().to_string();
        let install = deps_command(&repo.display().to_string(), "Repo", &log, &tsbuild);
        let wait = format!("until grep -q DEPS_DONE {log} 2>/dev/null; do sleep 0.2; done");
        sh(&format!("{install}; {wait}"));
        sh(&format!("rm {log}; {install}; {wait}"));
        let calls = std::fs::read_to_string(root.join("npm-calls")).unwrap();
        assert_eq!(calls.lines().count(), 1, "unchanged lockfile: no second install: {calls}");
        assert!(calls.contains("ci --prefer-offline"), "{calls}");
        sh("cd Repo && echo 2 > package-lock.json");
        sh(&format!("rm {log}; {install}; {wait}"));
        assert_eq!(std::fs::read_to_string(root.join("npm-calls")).unwrap().lines().count(), 2, "new lockfile: installed again");
        assert!(std::path::Path::new(&tsbuild).join("Repo").is_dir());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn branches_travel_as_bundles() {
        let dir = std::env::temp_dir().join(format!("zev-repo-test-{}", crate::short_id()));
        let sh = |script: &str| {
            let out = std::process::Command::new("sh")
                .args(["-c", script])
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        std::fs::create_dir_all(&dir).unwrap();
        sh(
            "git init -q -b main origin && cd origin && git -c user.name=t -c user.email=t@t commit -q --allow-empty -m base \
            && git clone -q --bare . ../mirror.git \
            && git checkout -q -b fix && git -c user.name=t -c user.email=t@t commit -q --allow-empty -m change \
            && git bundle create -q ../fix.bundle fix ^main",
        );
        let bare = dir.join("mirror.git");
        let mut c = git(&bare);
        c.arg("fetch")
            .arg(dir.join("fix.bundle"))
            .arg("+refs/heads/fix:refs/zev/fix");
        run(c, 30).await.unwrap();
        let mut c = git(&bare);
        c.args(["log", "--format=%s", "refs/heads/main..refs/zev/fix"]);
        assert_eq!(run(c, 30).await.unwrap().trim(), "change");
        assert_eq!(default_branch(&bare).await.unwrap(), "main");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
