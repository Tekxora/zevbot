//! Keeps one bot's heavy work from taking the server's memory (ADR 0066).
//!
//! When systemd hands ZevBot its own control group (`Delegate=yes`), the server itself moves into
//! `main` and every bot computer gets a group of its own with a memory limit. A render that grows
//! past it ends alone; the server, the browser and the other bots go on. Without a delegated
//! group nothing changes, except that a bot computer is still the first to go when memory ends.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();

/// The folder of the group this process runs in, on a system with one group tree.
fn own_group(cgroup: &str) -> Option<&str> {
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    path.ends_with(".service").then_some(path)
}

/// Called once at the start, before anything else runs beside the server.
pub fn start() {
    ROOT.get_or_init(|| {
        let own = std::fs::read_to_string("/proc/self/cgroup").ok()?;
        let root = Path::new("/sys/fs/cgroup").join(own_group(&own)?.trim_start_matches('/'));
        let main = root.join("main");
        // Not delegated: the folder is not ours.
        std::fs::create_dir(&main).ok()?;
        let ready = std::fs::read_to_string(root.join("cgroup.procs")).is_ok_and(|all| {
            // A group that gives limits to its parts may hold no process itself.
            all.lines().for_each(|pid| drop(std::fs::write(main.join("cgroup.procs"), pid)));
            std::fs::write(root.join("cgroup.subtree_control"), "+memory").is_ok()
        });
        if !ready {
            eprintln!("bot computers get no memory limit of their own: the service's control group cannot be divided");
            return None;
        }
        Some(root)
    });
}

/// The memory one bot computer may use: ZEV_COMPUTER_MEMORY_MB, or five eighths of the service's.
fn limit(service: Option<u64>, set: Option<&str>) -> Option<u64> {
    let set = set.and_then(|v| v.trim().parse::<u64>().ok()).filter(|mb| *mb >= 256).map(|mb| mb << 20);
    set.or(service.map(|all| all / 8 * 5))
}

/// Where the next process of this bot's computer puts itself.
fn group(bot: &str) -> Option<PathBuf> {
    let root = ROOT.get()?.as_ref()?;
    let name: String = bot.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let dir = root.join(format!("computer-{name}"));
    if !dir.is_dir() {
        std::fs::create_dir(&dir).ok()?;
    }
    let service = std::fs::read_to_string(root.join("memory.max")).ok().and_then(|v| v.trim().parse().ok());
    if let Some(bytes) = limit(service, std::env::var("ZEV_COMPUTER_MEMORY_MB").ok().as_deref()) {
        let _ = std::fs::write(dir.join("memory.max"), bytes.to_string());
    }
    Some(dir)
}

/// The command, and all it starts, runs in the bot's own group and is the first to end when
/// memory runs out.
pub fn confine(command: &mut tokio::process::Command, bot: &str) {
    #[cfg(target_os = "linux")]
    {
        use std::io::Write;
        let write = |path: PathBuf| std::fs::OpenOptions::new().write(true).open(path).ok();
        let procs = group(bot).and_then(|dir| write(dir.join("cgroup.procs")));
        // SAFETY: between fork and exec only open and write system calls are made.
        unsafe {
            command.pre_exec(move || {
                if let Some(mut procs) = procs.as_ref() {
                    let _ = procs.write(b"0");
                }
                if let Ok(mut first) = std::fs::OpenOptions::new().write(true).open("/proc/self/oom_score_adj") {
                    let _ = first.write(b"500");
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (command, group(bot));
}

/// How often the kernel ended a process of this bot's computer because of its memory limit.
pub fn kills(bot: &str) -> u64 {
    let events = group(bot).and_then(|dir| std::fs::read_to_string(dir.join("memory.events")).ok()).unwrap_or_default();
    events.lines().find_map(|l| l.strip_prefix("oom_kill ")).and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_service_of_its_own_is_divided() {
        assert_eq!(own_group("0::/system.slice/zevbot.service\n"), Some("/system.slice/zevbot.service"));
        assert_eq!(own_group("0::/system.slice/zevbot.service/main\n"), None);
        assert_eq!(own_group("0::/user.slice/user-1000.slice/session-3.scope\n"), None);
        assert_eq!(own_group("5:memory:/x.service\n"), None);
        assert_eq!(limit(Some(8 << 30), None), Some(5 << 30));
        assert_eq!(limit(Some(8 << 30), Some("3000")), Some(3000 << 20));
        assert_eq!((limit(None, None), limit(None, Some("12"))), (None, None));
    }
}
