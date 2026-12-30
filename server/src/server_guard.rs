//! Owner guard for host (root) commands. Shared by botd and zev-rootd.
//!
//! A host command runs without asking only when every part of it is a known
//! read-only inspection, including a few scripts and substitutions we can prove
//! only read (ADR 0064, ADR 0065). Anything else, including anything this module
//! cannot prove read-only, needs the owner's approval: a card for that exact
//! command, or "always allow" for server changes in the owner's permissions
//! (ADR 0053). What could not be undone or would open a secret file shows a card
//! every time. A search pattern may name a token; opening the file still asks.

/// What a host command may touch and why it needs approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub read_only: bool,
    /// Protected parts of the server the command mentions.
    pub affects: Vec<&'static str>,
    /// Plain-language risks found in the command.
    pub risks: Vec<&'static str>,
}

/// The server's own deploy command (ZEV_DEPLOY_COMMAND) and blue-green switch
/// (ZEV_SWITCH_COMMAND), by name. botd and zev-rootd must be given the same values.
pub fn deploy_command() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| command_name("ZEV_DEPLOY_COMMAND", "site-deploy"))
}
pub fn switch_command() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| command_name("ZEV_SWITCH_COMMAND", "site-switch"))
}
fn command_name(key: &str, default: &str) -> String {
    let set = std::env::var(key).unwrap_or_default().trim().to_lowercase();
    let valid = set.len() >= 4 && set.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'));
    if valid { set } else { default.into() }
}

/// Websites named on the approval card, from ZEV_PROTECTED ("shop=My Shop,blog=Blog").
fn own_sites() -> &'static [(String, String)] {
    static OWN: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    OWN.get_or_init(|| {
        let set = if cfg!(test) { "acme=Acme".to_string() } else { std::env::var("ZEV_PROTECTED").unwrap_or_default() };
        set.split(',')
            .filter_map(|one| {
                let (needle, name) = one.split_once('=').unwrap_or((one, one));
                (!needle.trim().is_empty()).then(|| (needle.trim().to_lowercase(), name.trim().to_string()))
            })
            .collect()
    })
}

/// Whether the text (lower case, padded with spaces) deploys or switches a live website.
fn goes_live(spaced: &str) -> bool {
    let (deploy, switch) = (deploy_command(), switch_command());
    spaced.contains(&format!(" {deploy}"))
        || spaced.contains(&format!("/{deploy}"))
        || ["blue", "green", "rollback", "boot"].iter().any(|to| spaced.contains(&format!("{switch} {to}")))
}

const PROTECTED: &[(&str, &str)] = &[
    ("/home/", "site and user home folders"),
    ("mysql", "MySQL databases"),
    ("mariadb", "MySQL databases"),
    ("/var/lib/mysql", "MySQL databases"),
    ("nginx", "nginx (all websites)"),
    ("/etc/nginx", "nginx (all websites)"),
    ("clpctl", "CloudPanel"),
    ("cloudpanel", "CloudPanel"),
    ("/home/clp", "CloudPanel"),
    ("zev", "ZevBot itself"),
    ("/etc/zev", "ZevBot itself"),
    ("/etc/", "system configuration"),
    ("systemctl", "system services"),
    ("docker", "Docker containers"),
    ("pm2", "PM2 apps"),
    ("ssh", "SSH access"),
    ("sudoers", "administrator access"),
    ("ufw", "firewall"),
    ("iptables", "firewall"),
    ("crontab", "scheduled jobs"),
    ("certbot", "SSL certificates"),
    ("letsencrypt", "SSL certificates"),
];

const RISKS: &[(&[&str], &str)] = &[
    (&[" rm ", " rmdir ", " unlink ", " shred ", " -delete", " trash "], "deletes files"),
    (&[" drop ", " truncate ", " delete from "], "deletes database data"),
    (&[" update ", " insert ", " alter ", " rename table ", " grant ", " revoke ", " create user "], "changes database data or users"),
    (&[" systemctl stop", " systemctl restart", " systemctl disable", " systemctl mask", " systemctl kill", " systemctl reload", " service ", " kill ", " pkill ", " killall ", " pm2 stop", " pm2 restart", " pm2 delete", " docker stop", " docker rm", " docker kill"], "stops, restarts or removes services"),
    (&[" reboot", " shutdown", " poweroff", " halt ", " init 0", " init 6"], "restarts or powers off the server"),
    (&[" mkfs", " dd ", " fdisk ", " parted ", " wipefs ", " lvremove ", " resize2fs "], "can wipe or resize disks"),
    (&[" chmod ", " chown ", " chattr ", " setfacl "], "changes permissions or ownership"),
    (&[" userdel ", " deluser ", " usermod ", " passwd ", " groupdel "], "changes user accounts"),
    (&[" apt ", " apt-get ", " dpkg -r", " dpkg -p", " dpkg --purge", " snap remove", " pip uninstall", " pip install", " npm uninstall", " npm install"], "installs or removes software"),
    (&[">", " tee ", " sed -i", " --in-place", " mv ", " cp ", " ln "], "creates or overwrites files"),
    (&[" git reset", " git clean", " git push", " git checkout", " git rebase", " git pull"], "rewrites code checkouts"),
    (&[" eval ", " base64 ", " sh ", " bash ", " python", " perl ", " node ", " php ", " xargs "], "runs a script whose effect cannot be checked in advance"),
];

/// Guard revision shared by botd and zev-rootd. A mismatch means one binary is old.
pub const GUARD: &str = "2026-12-30-loops";

/// File names and folders whose contents are secrets. A search pattern may name
/// them; opening the file still asks.
const SECRET_NAMES: &[&str] = &[
    "id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", "my.cnf", "database.cnf", "debian.cnf",
    "wp-config.php", "wp-config", "auth.json", ".netrc", ".git-credentials", "htpasswd",
    "token.json", "credentials", "credentials.json", "shadow", "gshadow",
];

const ALWAYS_READ_ONLY: &[&str] = &[
    "ls", "cat", "head", "tail", "grep", "egrep", "fgrep", "zgrep", "zcat", "rg", "du", "df", "free",
    "uptime", "ps", "pgrep", "pstree", "ss", "netstat", "lsblk", "lsof", "stat", "file", "wc",
    "sort", "uniq", "cut", "tr", "column", "jq", "diff", "cmp", "md5sum", "sha1sum", "sha256sum",
    "id", "whoami", "hostname", "date", "uname", "which", "whereis", "echo", "printf", "true",
    "false", "test", "[", "nproc", "lscpu", "lsmem", "vmstat", "iostat", "mpstat", "readlink",
    "realpath", "basename", "dirname", "tree", "findmnt", "dig", "host", "nslookup", "getent",
    "last", "w", "who", "cd", "pwd", "nl", "rev", "tac", "strings", "sleep", "systemd-analyze",
    "apt-cache", "openssl", "ping", "ffprobe", "seq", "pidof", "comm", "paste", "fold", "numfmt", "sar",
    "break", "continue", ":",
];

/// On the card of a command that "always allow" does not cover.
pub const EVERY_TIME: &str = "Asked every time";

/// Why a command shows a card even when server changes are always allowed; None when it follows
/// the setting. Text the guard cannot read, such as an encoded script, counts as the worst.
#[cfg_attr(not(test), allow(dead_code))]
pub fn every_time(command: &str) -> Option<&'static str> {
    // A command we can prove only reads follows the setting, even when it uses
    // python, xargs or $( ) to do that reading.
    if review(command).read_only {
        return None;
    }
    let low = command.to_lowercase();
    let spaced = format!(" {} ", low.replace([';', '|', '&', '(', ')', '\'', '"', '\n', '\t', '`', '\\', '{', '}'], " ").split_whitespace().map(|t| if ["/bin/", "/sbin/", "/usr/bin/", "/usr/sbin/", "/usr/local/bin/", "/usr/local/sbin/"].iter().any(|d| t.starts_with(d)) { t.rsplit('/').next().filter(|w| COMMANDS.contains(w)).unwrap_or(t) } else { t }).collect::<Vec<_>>().join(" "));
    let any = |list: &[&str]| list.iter().any(|n| spaced.contains(n));
    if reads_secrets(command) {
        return Some("it may show or change passwords or keys");
    }
    if any(&[" drop ", " truncate ", " delete from ", " dropdb ", " mysqladmin ", " mongosh ", " redis-cli "]) || (any(&[" mysql ", " mariadb "]) && any(&[" update ", " alter ", " replace ", " grant ", " revoke ", " source ", " < "])) {
        return Some("it changes or deletes database data");
    }
    if any(&[" mkfs", " dd ", " fdisk ", " parted ", " wipefs ", " lvremove ", " vgremove ", " resize2fs ", " shred ", " mkswap ", " umount "]) || low.contains("/dev/sd") || low.contains("/dev/nvme") || low.contains("/dev/vd") {
        return Some("it can wipe a disk");
    }
    if any(&[" reboot", " shutdown", " poweroff", " halt ", " init 0", " init 6"]) {
        return Some("it turns the whole server off");
    }
    if any(&[" userdel ", " deluser ", " usermod ", " passwd ", " visudo ", " ufw ", " iptables ", " nft ", " sshd ", " ssh ", " crontab "]) || low.contains("sshd_config") || low.contains("sudoers") {
        return Some("it changes who can get into the server");
    }
    if any(&[" eval ", " base64 ", " sh ", " bash ", " zsh ", " dash ", " python", " perl ", " node ", " php ", " ruby ", " xargs ", " source ", " exec ", " clpctl ", " docker run ", " docker exec ", " docker volume "]) || low.contains("-exec") || low.contains("<<") {
        return Some("it runs a script whose effect cannot be checked in advance");
    }
    if goes_live(&spaced) {
        return Some("it puts a website change live, which waits for your word");
    }
    if any(&[" --volumes ", " down -v ", " purge ", " remove ", " autoremove ", " pm2 delete ", " pm2 kill ", " git push ", " git reset ", " git clean ", " scp "]) {
        return Some("it removes something or sends it away for good");
    }
    let relative = |t: &str| !t.starts_with(['/', '-', '>', '<']) && !t.starts_with("2>") && !t.is_empty();
    for segment in segments(&low) {
        // The command itself, behind sudo, a priority, a limit or an assignment.
        let mut words = segment.split_whitespace().skip_while(|t| {
            matches!(*t, "sudo" | "nice" | "ionice" | "timeout" | "nohup" | "env" | "time" | "command" | "do" | "then" | "else" | "if" | "!" | "(" | "{")
                || t.starts_with('-')
                || t.chars().all(|c| c.is_ascii_digit() || c == 's' || c == 'm')
                || t.split_once('=').is_some_and(|(k, _)| k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        });
        let Some(first) = words.next() else { continue };
        if first.contains(['\'', '"', '\\', '$', '`']) {
            return Some("the command's name is hidden");
        }
        if first.contains('/') && !["/bin/", "/sbin/", "/usr/bin/", "/usr/sbin/"].iter().any(|d| first.starts_with(d)) {
            return Some("it runs a script whose effect cannot be checked in advance");
        }
        // A name without its folder is safe only when the step into that folder succeeded.
        if matches!(first.rsplit('/').next(), Some("rm" | "rmdir" | "unlink" | "mv" | "find")) && words.any(relative) && !segment_read_only(segment.trim()) {
            let start = low.split("&&").next().unwrap_or("").trim();
            if !(start.starts_with("cd /") && !start.contains([';', '\n', '|']) && !low.contains(';') && !low.contains('\n') && !low.contains("||")) {
                return Some("it deletes or moves files that the command does not name in full");
            }
        }
    }
    // Deleting or writing: fine inside a work folder, never a whole site, a system folder or a
    // pattern at the top of the disk.
    let deletes = any(&[" rm ", " rmdir ", " unlink ", " mv ", " -delete ", " rsync ", " find "]);
    let writes = low.contains('>') || any(&[" cp ", " tee ", " sed ", " chmod ", " chown ", " ln ", " tar ", " unzip ", " install ", " touch ", " sort ", " curl ", " wget "]);
    if (deletes || writes) && !review(command).read_only {
        for t in spaced.split(' ').map(|t| t.trim_start_matches(['>', '<', '1', '2'])).map(|t| t.rsplit('=').next().unwrap_or(t)).filter(|t| t.contains('/') || t.starts_with(['$', '~', '*']) || *t == ".") {
            if t.contains("://") {
                continue;
            }
            if t.contains("..") || t.starts_with(['~', '*']) || t == "." || (t.contains('$') && !t.starts_with('/')) {
                return Some("it changes or deletes files that the command does not name in full");
            }
            if !t.starts_with('/') {
                continue;
            }
            let parts: Vec<&str> = t.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
            if parts == ["dev", "null"] {
                continue;
            }
            let home = parts.first() == Some(&"home");
            let system = !matches!(parts.first().copied(), Some("home" | "tmp" | "var" | "root" | "opt" | "srv"));
            let var = parts.first() == Some(&"var") && !matches!(parts.get(1).copied(), Some("log" | "tmp" | "cache"));
            // /home/<user>/<something>/<below>: a folder inside one part of a user's home.
            let shallow = parts.len() < if home { 4 } else { 2 };
            let early = parts.iter().take(if home { 3 } else { 1 }).any(|p| p.contains(['*', '?', '$', '[']));
            let live = parts.contains(&"htdocs") && parts.len() < 6;
            let data = ["app.sqlite", "/bots", "databases", "uploads", "backup"].iter().any(|n| t.contains(n));
            if system || var || early || live || (deletes && (shallow || data)) {
                return Some("it changes or deletes a site, its data, a backup or a system folder");
            }
        }
    }
    None
}

/// Command names looked for behind a full path, such as /usr/bin/rm.
const COMMANDS: &[&str] = &["rm", "rmdir", "unlink", "shred", "mv", "dd", "sh", "bash", "zsh", "dash", "perl", "node", "php", "ruby", "python3", "python", "mysql", "mariadb", "mysqladmin", "reboot", "shutdown", "poweroff", "halt", "userdel", "deluser", "usermod", "passwd", "ufw", "iptables", "crontab", "xargs", "find", "rsync", "fdisk", "parted", "wipefs", "redis-cli", "clpctl", "umount"];

fn word(token: &str) -> String {
    let t = token.trim_matches(|c| c == '\'' || c == '"');
    t.rsplit('/').next().unwrap_or(t).to_string()
}

fn has(args: &[&str], any: &[&str]) -> bool {
    args.iter().any(|a| any.iter().any(|x| a == x || a.starts_with(&format!("{x}="))))
}

/// Names that change which program runs or how the shell finds it.
fn dangerous_assignment(name: &str) -> bool {
    matches!(
        name,
        "PATH" | "LD_PRELOAD" | "LD_LIBRARY_PATH" | "LD_AUDIT" | "IFS" | "ENV" | "BASH_ENV"
            | "CDPATH" | "SHELLOPTS" | "PYTHONPATH" | "PERL5LIB" | "NODE_OPTIONS" | "NODE_PATH"
            | "PROMPT_COMMAND" | "PS4"
    ) || name.starts_with("LD_")
}

/// Environment settings that only change output, never which code runs.
/// A plain folder assignment such as `D=/work/skills-test` is also safe.
fn safe_assignment(token: &str) -> bool {
    token.split_once('=').is_some_and(|(name, value)| {
        let ident = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !name.starts_with(|c: char| c.is_ascii_digit());
        if !ident || dangerous_assignment(name) || value.contains(['$', '`', '\n', ';', '|', '&', '<', '>']) {
            return false;
        }
        match name {
            "SYSTEMD_PAGER" | "PAGER" => matches!(value, "" | "cat"),
            "PM2_HOME" | "LANG" | "LC_ALL" | "TZ" | "COLUMNS" | "SYSTEMD_COLORS" => true,
            _ => false,
        }
    })
}

/// A step that only gives plain values to variables: `D=/work/x`, `d=$(ls -d x | head -1)`. No
/// command stands behind them, so none can be changed by them. `variables_plain` follows where
/// the values go.
fn only_assigns(tokens: &[&str]) -> bool {
    !tokens.is_empty()
        && tokens.iter().all(|t| {
            t.split_once('=').is_some_and(|(name, value)| {
                let value = bare(value);
                let ident = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !name.starts_with(|c: char| c.is_ascii_digit());
                ident && !dangerous_assignment(name) && !value.starts_with('-') && value.chars().all(|c| c.is_alphanumeric() || "_./:,+%@$*=-".contains(c))
            })
        })
}

/// Whether a text uses one of these variables, or the output of another command.
fn uses(text: &str, loose: &[String]) -> bool {
    text.contains("SUBST")
        || loose.iter().any(|name| {
            text.match_indices(&format!("${name}")).any(|(i, m)| !text[i + m.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
        })
}

/// Follows values that are known only when the command runs (`$(...)`, `read`, a loop over them).
/// Such a value may name a file to list or measure. It never becomes an option of a command whose
/// options can change something, and no file is opened whose name only that value gives.
fn variables_plain(flat: &str) -> bool {
    let mut loose: Vec<String> = vec![];
    for segment in segments(flat) {
        let Some(words) = shell_words(segment.trim()) else {
            if segment.contains('$') || segment.contains("SUBST") { return false } else { continue };
        };
        let mut words: &[String] = &words;
        while words.first().is_some_and(|w| matches!(w.as_str(), "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!" | "sudo")) {
            words = &words[1..];
        }
        if words.first().is_some_and(|w| w == "for") {
            let values = words.get(3..).unwrap_or_default();
            if values.iter().any(|v| v.starts_with('-') || secret_path(v)) {
                return false;
            }
            if let Some(name) = words.get(1).filter(|_| values.iter().any(|v| uses(v, &loose) || v.rsplit('/').next().is_some_and(|n| n.starts_with('.') && n.contains('*')))) {
                loose.push(name.clone());
            }
            continue;
        }
        while let Some((name, value)) = words.first().and_then(|w| w.split_once('=')).filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
            if value.starts_with('-') || secret_path(value) {
                return false;
            }
            if uses(value, &loose) {
                loose.push(name.to_string());
            }
            words = &words[1..];
        }
        let Some(cmd) = words.first().map(|w| word(w)) else { continue };
        let args = &words[1..];
        if cmd == "read" {
            loose.extend(args.iter().filter(|a| !a.starts_with('-')).cloned());
            continue;
        }
        let options_matter = !ALWAYS_READ_ONLY.contains(&cmd.as_str()) || matches!(cmd.as_str(), "sort" | "date" | "hostname" | "openssl" | "tree");
        if options_matter && args.iter().any(|a| uses(a, &loose)) {
            return false;
        }
        let opens = grep_like(&cmd) || reader(&cmd) && !matches!(cmd.as_str(), "wc" | "stat" | "file" | "md5sum" | "sha1sum" | "sha256sum");
        if opens && args.iter().any(|a| uses(a.rsplit('/').next().unwrap_or(a), &loose)) {
            return false;
        }
    }
    true
}

fn segment_read_only(segment: &str) -> bool {
    let mut tokens: Vec<&str> = segment.split_whitespace().collect();
    while tokens.first().is_some_and(|t| matches!(*t, "do" | "then" | "else" | "while" | "until" | "!")) {
        tokens.remove(0);
    }
    if only_assigns(&tokens) {
        return true;
    }
    // Prefixes that do not change what runs.
    loop {
        match tokens.first().map(|t| word(t)).as_deref() {
            Some("sudo") if tokens.get(1).is_some_and(|t| !t.starts_with('-')) => {
                tokens.remove(0);
            }
            // A shell loop or condition: what stands behind the word is checked.
            Some("do" | "then" | "else" | "elif" | "if") if tokens.len() > 1 => {
                tokens.remove(0);
            }
            Some("done" | "fi") if tokens.len() == 1 => return true,
            Some("for") if tokens.get(2) == Some(&"in") => return true,
            // Only a lower priority: nice -n 19, nice -19, ionice -c3, ionice -c 2 -n 7.
            Some("nice" | "ionice") => {
                tokens.remove(0);
                while let Some(flag) = tokens.first().copied().filter(|t| t.starts_with('-')) {
                    tokens.remove(0);
                    if matches!(flag, "-n" | "-c") && tokens.first().is_some_and(|v| v.chars().all(|c| c.is_ascii_digit())) {
                        tokens.remove(0);
                    } else if !flag[1..].trim_start_matches(['n', 'c', 't']).chars().all(|c| c.is_ascii_digit()) {
                        return false;
                    }
                }
            }
            Some("env") => {
                tokens.remove(0);
            }
            Some(_) if tokens.first().is_some_and(|t| safe_assignment(t)) => {
                tokens.remove(0);
            }
            Some("timeout") if tokens.get(1).is_some_and(|t| t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')) => {
                tokens.drain(..2);
            }
            _ => break,
        }
    }
    let Some(first) = tokens.first() else {
        return true;
    };
    if first.contains('=') {
        return false;
    }
    let cmd = word(first);
    let args: Vec<&str> = tokens[1..].iter().map(|t| t.trim_matches(|c| c == '\'' || c == '"')).collect();
    let sub = args.iter().find(|a| !a.starts_with('-')).copied().unwrap_or("");
    let low = segment.to_lowercase();
    if ALWAYS_READ_ONLY.contains(&cmd.as_str()) {
        return match cmd.as_str() {
            "sort" => !args.iter().any(|a| a.starts_with("-o") || a.starts_with("--output") || a.starts_with("--compress")),
            "openssl" => matches!(sub, "x509" | "s_client" | "version"),
            "date" => !has(&args, &["-s", "--set"]) && !args.iter().any(|a| a.starts_with("-s")) && args.iter().enumerate().all(|(i, a)| a.starts_with(['-', '+']) || i > 0),
            "hostname" => args.iter().all(|a| matches!(*a, "-f" | "-i" | "-I" | "-s" | "-d" | "--fqdn")),
            "tree" => !args.iter().any(|a| a.starts_with("-o")),
            _ => true,
        };
    }
    match cmd.as_str() {
        "find" => !has(&args, &["-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"]),
        "node" | "php" | "npm" | "ffmpeg" | "cargo" | "rustc" | "claude" if matches!(args.as_slice(), ["-v" | "--version" | "-version"]) => true,
        "read" => args.iter().all(|a| *a == "-r" || a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !dangerous_assignment(a)),
        "fail2ban-client" => matches!(args.as_slice(), ["status" | "ping" | "banned" | "version"] | ["status", _]),
        "sshd" => matches!(args.as_slice(), ["-T" | "-t"]),
        "sysctl" => !args.is_empty() && args.iter().all(|a| !a.contains('=') && (!a.starts_with('-') || matches!(*a, "-a" | "-n" | "-e" | "--all" | "--values"))),
        "swapon" => matches!(args.as_slice(), ["--show" | "-s"]),
        "loginctl" => matches!(sub, "" | "list-sessions" | "list-users" | "session-status" | "user-status" | "show-session" | "show-user"),
        "python" | "python3" => python_read_only(segment),
        "xargs" => xargs_read_only(segment),
        "sqlite3" => sqlite_cli_read_only(segment),
        "bash" | "sh" => shell_c_read_only(segment),
        // Printing or a substitution that only writes to stdout. -i still writes the file.
        "sed" => sed_read_only(segment),
        "awk" | "gawk" | "mawk" => {
            let program = low.replace("||", " ").replace(">=", " ");
            !low.contains("system") && !low.contains("getline") && !low.contains("close(") && !program.contains(['|', '>', '@'])
                && args.iter().all(|a| !a.starts_with('-') || a.starts_with("-F") || a.starts_with("-v"))
        }
        "journalctl" => !args.iter().any(|a| a.starts_with("--vacuum") || a.starts_with("--rotate") || a.starts_with("--flush") || a.starts_with("--relinquish")),
        "systemctl" => matches!(sub, "status" | "show" | "is-active" | "is-enabled" | "is-failed" | "list-units" | "list-unit-files" | "list-timers" | "list-sockets" | "list-dependencies" | "cat") || (sub.is_empty() && has(&args, &["--failed"])),
        "docker" => matches!(sub, "ps" | "images" | "logs" | "inspect" | "version" | "info" | "top" | "port") || (sub == "stats" && has(&args, &["--no-stream"])) || (sub == "system" && args.contains(&"df")),
        "pm2" => matches!(sub, "list" | "ls" | "status" | "jlist" | "show" | "describe" | "info") || (sub == "logs" && has(&args, &["--nostream"])),
        "git" => {
            // A setting given on the command line can name a program to run.
            if args.contains(&"-c") {
                return false;
            }
            let mut rest = args.as_slice();
            while let [flag, value, tail @ ..] = rest {
                if *flag == "-C" || *flag == "-c" {
                    let _ = value;
                    rest = tail;
                } else {
                    break;
                }
            }
            rest.first().is_some_and(|s| matches!(*s, "status" | "log" | "diff" | "show" | "branch" | "remote" | "rev-parse" | "describe" | "ls-files" | "blame" | "shortlog"))
                && !has(rest, &["-D", "-d", "--delete", "-m", "-M", "add", "remove", "rm", "set-url", "rename", "prune"])
        }
        "nginx" => !args.is_empty() && args.iter().all(|a| matches!(*a, "-t" | "-T" | "-v" | "-V" | "-q")),
        "apt" => matches!(sub, "list" | "show" | "policy" | "search"),
        "dpkg" => !args.is_empty() && args.iter().all(|a| matches!(*a, "-l" | "-L" | "-s" | "-S" | "--list" | "--status" | "--listfiles" | "--search") || !a.starts_with('-')) && args.iter().any(|a| matches!(*a, "-l" | "-L" | "-s" | "-S" | "--list" | "--status" | "--listfiles" | "--search")),
        "snap" => sub == "list",
        "pip" | "pip3" => matches!(sub, "list" | "show" | "freeze"),
        "crontab" => args == ["-l"] || (args.len() == 3 && args[0] == "-u" && args[2] == "-l"),
        "ufw" => sub == "status",
        "iptables" | "ip6tables" => !args.is_empty() && args.iter().all(|a| matches!(*a, "-L" | "-S" | "-n" | "-v" | "--list" | "--numeric" | "-nL" | "-vnL" | "-nvL")),
        "ip" => matches!(sub, "a" | "addr" | "address" | "r" | "route" | "link" | "neigh") && !has(&args, &["add", "del", "delete", "set", "flush", "change", "replace"]),
        "dmesg" => !has(&args, &["-c", "-C", "--clear", "--read-clear", "-D", "-E", "-n"]),
        "timedatectl" | "hostnamectl" => !args.iter().any(|a| a.starts_with("set")),
        "certbot" => sub == "certificates",
        c if c == switch_command() => matches!(sub, "status" | "check"),
        "curl" => {
            let mut ok = !has(&args, &["-d", "--data", "--data-raw", "--data-binary", "--data-urlencode", "-F", "--form", "-T", "--upload-file", "-O", "--remote-name", "-K", "--config", "-c", "--cookie-jar", "--json"]);
            for (i, a) in args.iter().enumerate() {
                if *a == "-o" || *a == "--output" {
                    ok &= args.get(i + 1) == Some(&"/dev/null");
                } else if a.starts_with("--output=") || (a.starts_with("-o") && a.len() > 2 && !a.starts_with("--")) {
                    ok = false;
                }
                if *a == "-X" || *a == "--request" {
                    ok &= args.get(i + 1).is_some_and(|m| m.eq_ignore_ascii_case("GET") || m.eq_ignore_ascii_case("HEAD"));
                } else if a.starts_with("-X") && a.len() > 2 {
                    ok &= a[2..].eq_ignore_ascii_case("GET") || a[2..].eq_ignore_ascii_case("HEAD");
                }
            }
            ok
        }
        "mysql" | "mariadb" => {
            let query = args
                .iter()
                .position(|a| *a == "-e" || *a == "--execute")
                .map(|i| tokens[1 + i + 1..].join(" "))
                .or_else(|| args.iter().find_map(|a| a.strip_prefix("--execute=").or_else(|| a.strip_prefix("-e")).filter(|q| !q.is_empty()).map(str::to_string)));
            query.is_some_and(|q| {
                let q = q.to_lowercase();
                !q.contains('\\') && !q.contains("into outfile") && !q.contains("into dumpfile") && !q.contains("sleep(")
                    && q.split(';').map(|s| s.trim().trim_matches(|c| c == '\'' || c == '"').trim()).filter(|s| !s.is_empty()).all(|s| {
                        ["select ", "show ", "describe ", "desc ", "explain "].iter().any(|p| s.starts_with(p)) && !s.contains(" for update")
                    })
            })
        }
        _ => false,
    }
}

/// The command with quoted text blanked out, so a `>` inside quotes (a curl `-w` format, an echoed
/// arrow) is not taken for a redirect. Unbalanced quotes leave the command as it is.
fn unquoted(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    let mut quote = None;
    let mut escaped = false;
    for c in command.chars() {
        // A backslash outside quotes makes the next character plain: \" opens nothing.
        if quote.is_none() && (escaped || c == '\\') {
            escaped = !escaped;
            out.push(if matches!(c, '\'' | '"') { ' ' } else { c });
            continue;
        }
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if c == '\\' => escaped = true,
            Some(q) if c == q => {
                quote = None;
                out.push(c);
                continue;
            }
            Some(_) => {}
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                }
                out.push(c);
                continue;
            }
        }
        out.push(' ');
    }
    if quote.is_some() { command.to_string() } else { out }
}

/// The commands in a line, split at ; | & and line ends outside quotes. Anything about the
/// quotes that is not plain (unbalanced, a line end inside, $'...') splits everywhere instead.
fn segments(text: &str) -> Vec<String> {
    let everywhere = || text.split(['\n', ';', '|', '&']).map(str::to_string).collect();
    if text.contains("$'") || text.contains("$\"") {
        return everywhere();
    }
    let (mut out, mut now, mut quote, mut escaped) = (vec![], String::new(), None, false);
    for c in text.chars() {
        if escaped {
            escaped = false;
            now.push(c);
            continue;
        }
        match quote {
            _ if c == '\\' && quote != Some('\'') => escaped = true,
            Some('\'' | '"') if c == '\n' => return everywhere(),
            Some(q) if q == c => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None if matches!(c, '\n' | ';' | '|' | '&') => {
                out.push(std::mem::take(&mut now));
                continue;
            }
            None => {}
        }
        now.push(c);
    }
    if quote.is_some() || escaped {
        return everywhere();
    }
    out.push(now);
    out
}

/// Redirects that only throw output away.
fn discard_redirects(text: &str) -> String {
    text.replace("2>&1", " ")
        .replace("&>/dev/null", " ")
        .replace("&> /dev/null", " ")
        .replace("2>/dev/null", " ")
        .replace("2> /dev/null", " ")
        .replace(">/dev/null", " ")
        .replace("> /dev/null", " ")
}

/// A host command we can prove only reads: known inspections, plus a few scripts
/// and substitutions whose every part is itself a known inspection.
fn proven_read_only(command: &str) -> bool {
    proven_read_only_at(command, 0)
}

fn proven_read_only_at(command: &str, depth: u8) -> bool {
    !reads_secrets(command) && proven_syntax(command, depth)
}

/// Replaces each `$(…)` and `` `…` `` with a plain word when the inner command is
/// itself proven read-only. Anything we cannot parse stays unproven.
fn flatten_substitutions(command: &str, depth: u8) -> Option<String> {
    if command.contains("${") {
        return None;
    }
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut quote = None;
    while i < chars.len() {
        let c = chars[i];
        if quote != Some('\'') && c == '\\' {
            out.push(c);
            if let Some(next) = chars.get(i + 1) {
                out.push(*next);
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                }
                out.push(c);
                i += 1;
            }
            Some('"') | None => {
                if quote.is_none() && (c == '\'' || c == '"') {
                    quote = Some(c);
                    out.push(c);
                    i += 1;
                    continue;
                }
                if quote == Some('"') && c == '"' {
                    quote = None;
                    out.push(c);
                    i += 1;
                    continue;
                }
                if c == '$' && chars.get(i + 1) == Some(&'(') {
                    let (inner, next) = take_until_paren(&chars, i + 2)?;
                    if !proven_read_only_at(&inner, depth + 1) {
                        return None;
                    }
                    out.push_str("SUBST");
                    i = next;
                    continue;
                }
                if c == '`' {
                    let (inner, next) = take_until_backtick(&chars, i + 1)?;
                    if !proven_read_only_at(&inner, depth + 1) {
                        return None;
                    }
                    out.push_str("SUBST");
                    i = next;
                    continue;
                }
                out.push(c);
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    quote.is_none().then_some(out)
}

fn take_until_paren(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut i = start;
    let mut depth = 1;
    let mut quote = None;
    let mut inner = String::new();
    while i < chars.len() {
        let c = chars[i];
        if quote != Some('\'') && c == '\\' {
            inner.push(c);
            if let Some(next) = chars.get(i + 1) {
                inner.push(*next);
                i += 2;
                continue;
            }
            return None;
        }
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c == '(' => depth += 1,
            None if c == ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((inner, i + 1));
                }
            }
            _ => {}
        }
        inner.push(c);
        i += 1;
    }
    None
}

fn take_until_backtick(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut i = start;
    let mut inner = String::new();
    while i < chars.len() {
        if chars[i] == '`' {
            return Some((inner, i + 1));
        }
        inner.push(chars[i]);
        i += 1;
    }
    None
}

/// Words of one command, keeping a quoted script as one word.
fn shell_words(segment: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut now = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut in_word = false;
    for c in segment.chars() {
        if escaped {
            now.push(c);
            escaped = false;
            in_word = true;
            continue;
        }
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    now.push(c);
                }
                in_word = true;
            }
            Some('"') => {
                if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    quote = None;
                } else {
                    now.push(c);
                }
                in_word = true;
            }
            _ => {
                if c == '\\' {
                    escaped = true;
                    in_word = true;
                } else if c == '\'' || c == '"' {
                    quote = Some(c);
                    in_word = true;
                } else if c.is_whitespace() {
                    if in_word {
                        out.push(std::mem::take(&mut now));
                        in_word = false;
                    }
                } else {
                    now.push(c);
                    in_word = true;
                }
            }
        }
    }
    if quote.is_some() || escaped {
        return None;
    }
    if in_word {
        out.push(now);
    }
    Some(out)
}

fn skip_prefixes(words: &[String]) -> &[String] {
    let mut i = 0;
    while i < words.len() {
        let t = words[i].as_str();
        let skip = matches!(t, "sudo" | "nice" | "ionice" | "timeout" | "nohup" | "env" | "time" | "command" | "do" | "then" | "else" | "if" | "!" | "(" | "{")
            || t.starts_with('-') && i == 0
            || t.chars().all(|c| c.is_ascii_digit() || c == 's' || c == 'm')
            || t.split_once('=').is_some_and(|(k, _)| k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        if !skip {
            break;
        }
        i += 1;
        if matches!(t, "timeout") && i < words.len() {
            i += 1;
        }
        if matches!(t, "nice" | "ionice") {
            while i < words.len() && words[i].starts_with('-') {
                let flag = words[i].as_str();
                i += 1;
                if matches!(flag, "-n" | "-c") && i < words.len() {
                    i += 1;
                }
            }
        }
    }
    &words[i..]
}

fn python_read_only(segment: &str) -> bool {
    let Some(words) = shell_words(segment) else { return false };
    let words = skip_prefixes(&words);
    let Some(first) = words.first() else { return false };
    if !matches!(word(first).as_str(), "python" | "python3") {
        return false;
    }
    let mut i = 1;
    let mut script = None;
    while i < words.len() {
        let a = words[i].as_str();
        if matches!(a, "-I" | "-B" | "-E" | "-s" | "-S" | "-u" | "-O" | "-OO" | "-q") {
            i += 1;
            continue;
        }
        if a == "-W" || a == "-X" {
            i += 2;
            continue;
        }
        if a == "-c" {
            script = words.get(i + 1).cloned();
            i += 2;
            if i != words.len() {
                return false;
            }
            break;
        }
        if let Some(rest) = a.strip_prefix("-c") {
            if rest.is_empty() {
                return false;
            }
            script = Some(rest.to_string());
            i += 1;
            if i != words.len() {
                return false;
            }
            break;
        }
        return false;
    }
    script.is_some_and(|s| python_script_read_only(&s))
}

/// sqlite3 opened read-only, then only SELECT / read PRAGMA, printed. Anything
/// that can write a file, start a process or hide a name is refused.
fn python_script_read_only(script: &str) -> bool {
    let low = script.to_lowercase();
    if !low.contains("sqlite3") || !low.contains("mode=ro") {
        return false;
    }
    const BAD: &[&str] = &[
        "open(", "write(", "writelines", "remove(", "unlink(", "rmtree", "rename(",
        "mkdir", "makedirs", "chmod", "chown", "subprocess", "os.system", "popen", "eval(", "exec(",
        "compile(", "__import__", "importlib", "socket", "urllib", "requests", "http.client",
        "shutil", "pathlib", "pickle", "ctypes", "getattr", "setattr", "globals(", "locals(",
        "breakpoint", "input(", "os.remove", "os.unlink", "os.rename",
        "executescript", "executemany", ".backup", "iterdump",
    ];
    if BAD.iter().any(|b| low.contains(b)) {
        return false;
    }
    let mut saw_execute = false;
    for sql in execute_sql(script) {
        if !sql_read_only(&sql) {
            return false;
        }
        saw_execute = true;
    }
    saw_execute && python_imports_ok(script)
}

fn sql_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|t| t == word)
}

fn sql_read_only(query: &str) -> bool {
    let q = query.trim().trim_end_matches(';').trim().to_lowercase();
    if q.is_empty() || q.contains(';') {
        return false;
    }
    if ["into outfile", "into dumpfile", "for update", "load_extension", "attach "].iter().any(|w| q.contains(w)) {
        return false;
    }
    let first = q.split_whitespace().next().unwrap_or("");
    match first {
        "select" | "explain" | "with" => {
            !(first == "with" && ["insert", "update", "delete", "replace"].iter().any(|w| sql_word(&q, w)))
        }
        "pragma" => {
            let rest = q.trim_start_matches("pragma").trim();
            ["table_info", "table_list", "index_list", "index_info", "database_list", "query_only"]
                .iter()
                .any(|p| rest.starts_with(p))
                && !rest.contains('=')
        }
        _ => false,
    }
}

fn execute_sql(script: &str) -> Vec<String> {
    let mut out = Vec::new();
    let low = script.to_lowercase();
    let mut from = 0;
    while let Some(at) = low[from..].find(".execute") {
        let start = from + at + ".execute".len();
        let rest = script[start..].trim_start();
        let Some(rest) = rest.strip_prefix('(') else {
            out.push(String::new());
            break;
        };
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|c| *c == '\'' || *c == '"');
        let Some(q) = quote else {
            out.push(String::new());
            break;
        };
        let body = &rest[1..];
        let Some(end) = body.find(q) else {
            out.push(String::new());
            break;
        };
        out.push(body[..end].to_string());
        from = start;
    }
    out
}

fn python_imports_ok(script: &str) -> bool {
    const DENY: &[&str] = &[
        "os", "subprocess", "pathlib", "shutil", "socket", "pickle", "ctypes", "importlib",
        "builtins", "pty", "fcntl", "mmap", "tempfile", "glob", "signal", "multiprocessing",
    ];
    for stmt in script.split([';', '\n']) {
        let t = stmt.trim();
        let rest = if let Some(r) = t.strip_prefix("import ") {
            r
        } else if let Some(r) = t.strip_prefix("from ") {
            r.split_whitespace().next().unwrap_or("")
        } else {
            continue;
        };
        for part in rest.split(',') {
            let name = part
                .trim()
                .split_whitespace()
                .next()
                .unwrap_or("")
                .split('.')
                .next()
                .unwrap_or("");
            if name.is_empty() {
                continue;
            }
            if !matches!(name, "sqlite3" | "json" | "sys") || DENY.contains(&name) {
                return false;
            }
        }
    }
    true
}

fn xargs_read_only(segment: &str) -> bool {
    let Some(words) = shell_words(segment) else { return false };
    let words = skip_prefixes(&words);
    if words.first().map(|w| word(w)).as_deref() != Some("xargs") {
        return false;
    }
    let mut i = 1;
    while i < words.len() {
        let a = words[i].as_str();
        if !a.starts_with('-') || a == "--" {
            break;
        }
        if matches!(a, "-I" | "-n" | "-L" | "-s" | "-E" | "-d" | "-a" | "-P" | "--replace" | "--max-args" | "--max-lines" | "--max-chars" | "--eof" | "--delimiter" | "--arg-file" | "--max-procs") {
            i += 2;
            continue;
        }
        if a.starts_with("-I") || a.starts_with("-n") || a.starts_with("-L") || a.starts_with("-P") || a.starts_with("-d") || a.starts_with("-a") || a.starts_with("-E") || a.starts_with("-s") || a.starts_with("--") {
            i += 1;
            continue;
        }
        if matches!(a, "-0" | "-r" | "-t" | "-x" | "-o" | "-p" | "--null" | "--no-run-if-empty" | "--verbose" | "--exit" | "--interactive") {
            i += 1;
            continue;
        }
        return false;
    }
    if i >= words.len() {
        return true;
    }
    let rest = words[i..].join(" ");
    segment_read_only(&rest)
}

fn sqlite_cli_read_only(segment: &str) -> bool {
    let Some(words) = shell_words(segment) else { return false };
    let words = skip_prefixes(&words);
    if words.first().map(|w| word(w)).as_deref() != Some("sqlite3") {
        return false;
    }
    let mut i = 1;
    let mut query = None;
    while i < words.len() {
        let a = words[i].as_str();
        if matches!(a, "-readonly" | "-header" | "-column" | "-csv" | "-json" | "-line" | "-batch" | "-noheader") {
            i += 1;
            continue;
        }
        if a.starts_with('-') {
            return false;
        }
        // database path, then the query
        if query.is_none() && i + 1 < words.len() && !words[i + 1].starts_with('-') {
            i += 1;
            continue;
        }
        query = Some(words[i..].join(" "));
        break;
    }
    query.is_some_and(|q| sql_read_only(q.trim_matches(|c| c == '\'' || c == '"')))
}

fn shell_c_read_only(segment: &str) -> bool {
    let Some(words) = shell_words(segment) else { return false };
    let words = skip_prefixes(&words);
    if !matches!(words.first().map(|w| word(w)).as_deref(), Some("bash" | "sh")) {
        return false;
    }
    match words.get(1).map(String::as_str) {
        Some("-c") => words.get(2).is_some_and(|s| proven_read_only(s)) && words.len() == 3,
        _ => false,
    }
}

/// sed that only prints or substitutes to stdout.
fn sed_read_only(segment: &str) -> bool {
    let Some(words) = shell_words(segment) else { return false };
    let words = skip_prefixes(&words);
    if words.first().map(|w| word(w)).as_deref() != Some("sed") {
        return false;
    }
    let mut scripts = Vec::new();
    let mut i = 1;
    while i < words.len() {
        let a = words[i].as_str();
        if a == "--" {
            i += 1;
            break;
        }
        if a == "-" || !a.starts_with('-') {
            break;
        }
        if a == "-i" || a.starts_with("-i") || a == "--in-place" || a.starts_with("--in-place=") {
            return false;
        }
        if matches!(a, "-f" | "--file") || a.starts_with("--file=") {
            return false;
        }
        if matches!(a, "-e" | "--expression") {
            let Some(script) = words.get(i + 1) else { return false };
            scripts.push(script.clone());
            i += 2;
            continue;
        }
        if let Some(script) = a.strip_prefix("--expression=") {
            scripts.push(script.to_string());
            i += 1;
            continue;
        }
        if let Some(script) = a.strip_prefix("-e") {
            if script.is_empty() {
                return false;
            }
            scripts.push(script.to_string());
            i += 1;
            continue;
        }
        if !sed_flag(a) {
            return false;
        }
        i += 1;
    }
    if scripts.is_empty() {
        let Some(script) = words.get(i) else { return false };
        scripts.push(script.clone());
    }
    scripts.iter().all(|s| sed_script_read_only(s))
}

fn sed_flag(flag: &str) -> bool {
    if let Some(long) = flag.strip_prefix("--") {
        return matches!(long, "quiet" | "silent" | "regexp-extended" | "null-data" | "separate" | "unbuffered" | "posix" | "sandbox");
    }
    flag.starts_with('-') && flag.len() > 1 && flag[1..].chars().all(|c| matches!(c, 'n' | 'E' | 'r' | 'u' | 's' | 'z'))
}

fn sed_script_read_only(script: &str) -> bool {
    let script = script.trim();
    if script.is_empty() {
        return false;
    }
    if script.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | '$' | 'p' | 'q' | ';')) {
        return true;
    }
    sed_substitutions_only(script)
}

fn sed_substitutions_only(script: &str) -> bool {
    let mut rest = script.trim();
    let mut any = false;
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c == ';' || c == '\n' || c.is_whitespace());
        if rest.is_empty() {
            break;
        }
        rest = skip_sed_address(rest);
        let Some(after) = rest.strip_prefix('s') else { return false };
        let mut chars = after.chars();
        let Some(delim) = chars.next() else { return false };
        if delim.is_ascii_alphanumeric() || delim.is_whitespace() || delim == '\\' {
            return false;
        }
        let Some((flags, tail)) = sed_sub_flags(chars.as_str(), delim) else { return false };
        if flags.chars().any(|c| matches!(c, 'e' | 'w')) || !flags.chars().all(|c| c.is_ascii_alphanumeric()) {
            return false;
        }
        rest = tail;
        any = true;
    }
    any
}

fn skip_sed_address(script: &str) -> &str {
    let mut rest = script;
    loop {
        let start = rest;
        rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, ',' | '$'));
        if let Some(after) = rest.strip_prefix('/')
            && let Some(end) = after.find('/')
        {
            rest = &after[end + 1..];
        }
        if rest == start {
            return rest;
        }
    }
}

/// After the opening delimiter: pattern, delimiter, replacement, delimiter, flags.
fn sed_sub_flags(body: &str, delim: char) -> Option<(&str, &str)> {
    let mut parts = 0;
    let mut escaped = false;
    for (i, c) in body.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if c == delim {
            parts += 1;
            if parts == 2 {
                let rest = &body[i + c.len_utf8()..];
                let end = rest.find(|ch: char| ch == ';' || ch == '\n').unwrap_or(rest.len());
                return Some((&rest[..end], &rest[end..]));
            }
        }
    }
    None
}

fn bare(token: &str) -> &str {
    token.trim_matches(|c| c == '\'' || c == '"')
}

/// A path whose contents are a secret store, a key, or an env file.
pub fn secret_path(path: &str) -> bool {
    let path = bare(path);
    if path.is_empty() || path.starts_with('-') {
        return false;
    }
    let low = path.to_lowercase();
    let name = low.rsplit('/').next().unwrap_or(&low);
    if name.starts_with(".env") || name.ends_with(".env") || name.contains(".env.") {
        return true;
    }
    if low.contains("/.ssh/") || low.ends_with("/.ssh") || low.starts_with(".ssh/") || low == ".ssh" || low.starts_with("~/.ssh") {
        return true;
    }
    if name.starts_with("id_") && !name.ends_with(".pub") {
        return true;
    }
    if name.ends_with(".pem") || name.ends_with(".key") || name.contains("privkey") {
        return true;
    }
    if SECRET_NAMES.contains(&name) {
        return true;
    }
    if low == "/etc/shadow" || low == "/etc/gshadow" || low.starts_with("/etc/zev/") || low == "/etc/zev" {
        return true;
    }
    false
}

/// Recursive search of a system or credential folder, not a work tree.
fn secret_search_root(path: &str) -> bool {
    let path = bare(path).trim_end_matches('/');
    let low = path.to_lowercase();
    // Plain settings of the system, where no password or key is kept.
    if ["/etc/systemd", "/etc/cron", "/etc/rc", "/etc/init.d", "/etc/logrotate", "/etc/fail2ban", "/etc/apt/sources"].iter().any(|d| low.starts_with(d)) && !low.contains("..") {
        return secret_path(path);
    }
    secret_path(path)
        || low == "/etc"
        || low.starts_with("/etc/")
        || low == "/root"
        || low.starts_with("/root/")
        || low == "/var/lib/mysql"
        || low.starts_with("/var/lib/mysql/")
}

fn grep_like(cmd: &str) -> bool {
    matches!(cmd, "grep" | "egrep" | "fgrep" | "zgrep" | "rg")
}

fn reader(cmd: &str) -> bool {
    matches!(
        cmd,
        "cat" | "head" | "tail" | "less" | "more" | "nl" | "strings" | "od" | "hexdump" | "base64"
            | "wc" | "stat" | "file" | "sed" | "awk" | "gawk" | "mawk" | "cut" | "sort" | "uniq"
            | "jq" | "diff" | "cmp" | "md5sum" | "sha1sum" | "sha256sum" | "source" | "."
    )
}

fn short_has(flag: &str, letter: char) -> bool {
    flag.starts_with('-') && !flag.starts_with("--") && flag[1..].contains(letter)
}

/// Whether this host command opens a secret file or searches a credential folder.
pub fn reads_secrets(command: &str) -> bool {
    if segments(command).iter().any(|segment| segment_reads_secrets(segment.trim())) {
        return true;
    }
    // xargs opens what the step before it names.
    if command.contains("xargs") && command.split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '(' | ')')).any(secret_path) && segments(command).iter().any(|s| {
        let words = shell_words(s.trim()).unwrap_or_default();
        words.first().map(|w| word(w)).as_deref() == Some("xargs") && words.iter().any(|w| reader(&word(w)) || grep_like(&word(w)))
    }) {
        return true;
    }
    substitution_inners(command).iter().any(|inner| reads_secrets(inner))
}

fn substitution_inners(command: &str) -> Vec<String> {
    let chars: Vec<char> = command.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && chars.get(i + 1) == Some(&'(') {
            if let Some((inner, next)) = take_until_paren(&chars, i + 2) {
                out.push(inner);
                i = next;
                continue;
            }
        }
        if chars[i] == '`'
            && let Some((inner, next)) = take_until_backtick(&chars, i + 1)
        {
            out.push(inner);
            i = next;
            continue;
        }
        i += 1;
    }
    out
}

fn segment_reads_secrets(segment: &str) -> bool {
    if segment.is_empty() {
        return false;
    }
    let Some(words) = shell_words(segment) else {
        return segment.split_whitespace().any(secret_path);
    };
    let words = skip_prefixes(&words);
    let Some(first) = words.first() else { return false };
    let cmd = word(first);
    let args = &words[1..];
    if grep_like(&cmd) {
        return grep_reads_secrets(&cmd, args);
    }
    if cmd == "find" {
        return args.iter().any(|a| secret_path(a) || matches!(bare(a).trim_end_matches('/'), "/etc/zev" | "/root/.ssh"));
    }
    if reader(&cmd) || matches!(cmd.as_str(), "bash" | "sh" | "python" | "python3") {
        if args.iter().any(|a| secret_path(a)) {
            return true;
        }
        // A script body can open a secret file by name.
        if matches!(cmd.as_str(), "bash" | "sh" | "python" | "python3" | "sed" | "awk") {
            return args.iter().any(|a| script_opens_secret(a));
        }
    }
    false
}

fn script_opens_secret(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '(' | ')' | ',' | ';'))
        .any(secret_path)
}

fn grep_reads_secrets(cmd: &str, args: &[String]) -> bool {
    let mut recursive = cmd == "rg";
    let mut pattern_from_flag = false;
    let mut files = Vec::new();
    let mut i = 0;
    let mut saw_pattern = false;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            for rest in &args[i + 1..] {
                if !saw_pattern && !pattern_from_flag {
                    saw_pattern = true;
                } else {
                    files.push(rest.as_str());
                }
            }
            break;
        }
        if a.starts_with("--") {
            let (flag, attached) = a.split_once('=').map(|(f, v)| (f, Some(v))).unwrap_or((a, None));
            if matches!(flag, "--recursive" | "--dereference-recursive") {
                recursive = true;
            }
            if matches!(flag, "--regexp" | "--file") {
                pattern_from_flag = true;
                if let Some(value) = attached {
                    if flag == "--file" && secret_path(value) {
                        return true;
                    }
                } else if let Some(value) = args.get(i + 1) {
                    if flag == "--file" && secret_path(value) {
                        return true;
                    }
                    i += 1;
                }
            } else if attached.is_none() && grep_long_value(flag) {
                i += 1;
            }
            i += 1;
            continue;
        }
        if a.starts_with('-') && a != "-" {
            if short_has(a, 'r') || short_has(a, 'R') {
                recursive = true;
            }
            if short_has(a, 'e') || short_has(a, 'f') {
                pattern_from_flag = short_has(a, 'e') || pattern_from_flag;
                if a.len() == 2 {
                    if let Some(value) = args.get(i + 1) {
                        if short_has(a, 'f') && secret_path(value) {
                            return true;
                        }
                        i += 1;
                    }
                } else if short_has(a, 'f') && secret_path(&a[2..]) {
                    return true;
                }
            } else if a.len() == 2 && grep_short_value(a.chars().nth(1).unwrap_or(' ')) {
                i += 1;
            }
            i += 1;
            continue;
        }
        if !saw_pattern && !pattern_from_flag {
            saw_pattern = true;
        } else {
            files.push(a);
        }
        i += 1;
    }
    if files.iter().any(|f| secret_path(f)) {
        return true;
    }
    recursive && files.iter().any(|f| secret_search_root(f))
}

fn grep_long_value(flag: &str) -> bool {
    matches!(
        flag,
        "--after-context" | "--before-context" | "--context" | "--max-count" | "--regexp" | "--file"
            | "--include" | "--exclude" | "--exclude-dir" | "--include-dir" | "--label" | "--binary-files"
            | "--devices" | "--directories" | "--exclude-from" | "--include-from"
    )
}

fn grep_short_value(flag: char) -> bool {
    matches!(flag, 'A' | 'B' | 'C' | 'D' | 'd' | 'e' | 'f' | 'm')
}

/// A recursive search of a work tree, whose output may contain secret values.
pub fn broad_search(command: &str) -> bool {
    segments(command).iter().any(|segment| {
        let Some(words) = shell_words(segment.trim()) else { return false };
        let words = skip_prefixes(&words);
        let Some(first) = words.first() else { return false };
        let cmd = word(first);
        if cmd == "rg" || cmd == "find" {
            return true;
        }
        grep_like(&cmd) && words.iter().any(|a| short_has(a, 'r') || short_has(a, 'R') || a == "--recursive" || a == "--dereference-recursive")
    })
}

/// Hide secret values in the output of a broad search. Names stay visible.
pub fn redact_search_output(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let _ = i;
        out.push_str(&redact_line(line));
    }
    out
}

fn redact_line(line: &str) -> String {
    let mut text = line.to_string();
    for key in ["authorization:", "Authorization:"] {
        if let Some(at) = text.find(key) {
            let start = at + key.len();
            let rest = text[start..].trim_start();
            if rest.len() > 8 {
                let keep = text.len() - rest.len();
                text.replace_range(keep.., "***");
                if line.ends_with('\n') && !text.ends_with('\n') {
                    text.push('\n');
                }
                return text;
            }
        }
    }
    if let Some(at) = text.find("sk-ant-") {
        let end = text[at..].find(|c: char| c.is_whitespace() || c == '"' || c == '\'').map(|n| at + n).unwrap_or(text.len());
        text.replace_range(at..end, "***");
    }
    // KEY=value or KEY: value when the name looks secret.
    let lower = text.to_lowercase();
    for needle in ["password", "passwd", "secret", "token", "api_key", "api-key", "apikey"] {
        let mut from = 0;
        while let Some(at) = lower[from..].find(needle) {
            let at = from + at;
            let after = at + needle.len();
            let tail = text.get(after..).unwrap_or("");
            let trimmed = tail.trim_start();
            if let Some(value) = trimmed.strip_prefix('=').or_else(|| trimmed.strip_prefix(':')) {
                let value = value.trim_start().trim_matches(|c| c == '"' || c == '\'');
                if value.len() >= 4 && !value.starts_with("***") && !value.starts_with('$') {
                    if let Some(pos) = text.find(value) {
                        text.replace_range(pos..pos + value.len(), "***");
                    }
                    break;
                }
            }
            from = after;
        }
    }
    text
}

/// Every part is a known inspection, even when a secret file still needs a card.
pub fn inspection(command: &str) -> bool {
    proven_syntax(command, 0)
}

fn proven_syntax(command: &str, depth: u8) -> bool {
    if depth > 3 || command.len() > 8000 {
        return false;
    }
    if ["<( ", "<(", ">(", "\\\n", "$(("].iter().any(|s| command.contains(s)) {
        return false;
    }
    let exact = discard_redirects(command);
    if unquoted(&exact.to_lowercase()).contains('>') {
        return false;
    }
    let Some(flat) = flatten_substitutions(&exact, depth) else {
        return false;
    };
    segments(&flat).iter().all(|segment| segment_read_only(segment.trim())) && variables_plain(&flat)
}

/// Title of the approval card for a host command.
pub fn approval_title(command: &str) -> &'static str {
    if inspection(command) || reads_secrets(command) {
        "Allow this server read? It runs as root."
    } else {
        "Allow this server change? It runs as root."
    }
}

/// What the bot is told when a server card ends without a yes.
pub fn approval_refusal(expired: bool, read: bool) -> &'static str {
    match (expired, read) {
        (true, true) => "The approval card expired. Nothing was run. Continue with other safe work. Ask again only if this read is still needed.",
        (true, false) => "The approval card expired. Nothing was run. Continue with other safe work. Do not retry this change unless the owner asks again.",
        (false, _) => "The owner did not approve this server change. Nothing was run. Do not retry or work around it without a new owner instruction.",
    }
}

/// When botd allowed a read and an older root executor refused it.
pub fn rootd_mismatch(bot_read_only: bool, root_guard: Option<&str>, error: &str) -> Option<String> {
    if bot_read_only && root_guard != Some(GUARD) && error.contains("needs the owner's approval") {
        Some("The root executor refused a read that this ZevBot allows. Rebuild and restart zev-rootd so it matches botd, then try again.".into())
    } else {
        None
    }
}

/// Checks a host command. Read-only means it can run without the owner.
pub fn review(command: &str) -> Review {
    let low = command.to_lowercase();
    let mut affects: Vec<&'static str> = vec![];
    for (needle, name) in own_sites() {
        if low.contains(needle.as_str()) && !affects.contains(&name.as_str()) {
            affects.push(name);
        }
    }
    for (needle, name) in PROTECTED {
        if low.contains(needle) && !affects.contains(name) {
            affects.push(name);
        }
    }
    let mut risks: Vec<&'static str> = vec![];
    // Redirects that only discard output are harmless.
    let cleaned = low
        .replace("2>&1", " ")
        .replace("&>/dev/null", " ")
        .replace("&> /dev/null", " ")
        .replace("2>/dev/null", " ")
        .replace("2> /dev/null", " ")
        .replace(">/dev/null", " ")
        .replace("> /dev/null", " ");
    let spaced = format!(
        " {} ",
        cleaned.replace([';', '|', '&', '(', ')', '\'', '"', '\n', '\t', '`', '$'], " ")
    );
    let redirects = unquoted(&cleaned).contains('>');
    for (needles, risk) in RISKS {
        let hit = needles.iter().any(|n| if *n == ">" { redirects } else { spaced.contains(n) });
        if hit && !risks.contains(risk) {
            risks.push(risk);
        }
    }
    if goes_live(&spaced) {
        risks.push("deploys or switches a live website");
    }
    if reads_secrets(command) {
        risks.push("may reveal passwords or keys to the AI provider");
    }
    let read_only = proven_read_only(command);
    let opaque = ["$(", "`", "<(", ">(", "\\\n"].iter().any(|s| cleaned.contains(s));
    if !read_only && opaque && !risks.contains(&"runs a script whose effect cannot be checked in advance") {
        risks.push("runs a script whose effect cannot be checked in advance");
    }
    if !read_only && ["quota", "subscription", "entitlement", "plan_id", "limits", "user_plan"].iter().any(|term| low.contains(term)) {
        risks.push("may change existing customer plans or limits. Confirm affected users and rollback before continuing");
    }
    if !read_only && risks.is_empty() {
        risks.push("changes the server in a way that is not a known read-only check");
    }
    Review { read_only, affects, risks: if read_only { vec![] } else { risks } }
}

/// Whether every part of the command is an ordinary, undoable step of putting a change live:
/// deploying, fetching code, building, a backup copy, a graceful restart, or adding to a database.
/// Such a step may run on the owner's go-ahead in chat. Everything else, above all anything that
/// deletes data, still shows the approval card.
#[cfg_attr(not(test), allow(dead_code))]
pub fn deploy_step(command: &str) -> bool {
    // No substitutions, redirects or heredocs: what runs must be plain to read.
    if command.len() > 2000 || ["$", "`", "<", "\\", "*", "?", "{"].iter().any(|c| command.contains(c)) || reads_secrets(command) {
        return false;
    }
    let plain = unquoted(command).replace("2>&1", " ");
    if plain.contains('>') {
        return false;
    }
    let mut shipped = false;
    // Quoted text may hold ; or |, such as SQL, so split only outside quotes.
    let mut start = 0;
    let mut parts = vec![];
    for (i, c) in plain.char_indices() {
        if matches!(c, ';' | '|' | '&' | '\n') {
            parts.push(start..i);
            start = i + 1;
        }
    }
    parts.push(start..plain.len());
    let whole = command.replace("2>&1", " ");
    for part in parts {
        let Some(part) = whole.get(part) else { return false };
        if segment_read_only(part.trim()) {
            continue;
        }
        if !deploy_segment(part) {
            return false;
        }
        shipped = true;
    }
    shipped
}

fn deploy_segment(segment: &str) -> bool {
    let tokens: Vec<&str> = segment.split_whitespace().skip_while(|t| *t == "sudo").collect();
    let Some(first) = tokens.first() else { return true };
    let args = &tokens[1..];
    let sub = args.first().copied().unwrap_or("");
    let low = segment.to_lowercase();
    // The parts every website shares are never a plain deploy step.
    let shared = ["mysql", "mariadb", "nginx", "ssh", "clp", "zev", "docker", "redis", "cron", "ufw"].iter().any(|n| low.contains(n));
    match word(first).as_str() {
        c if c == deploy_command() => args.is_empty() || args == ["--build-only"],
        c if c == switch_command() => matches!(args, ["blue" | "green" | "rollback"]),
        "git" => {
            let rest = if sub == "-C" { args.get(2..).unwrap_or(&[]) } else { args };
            match rest {
                ["fetch", more @ ..] => !more.iter().any(|a| a.starts_with('+') || a.starts_with("-f") || a.starts_with("--")),
                ["pull", "--ff-only", more @ ..] | ["merge", "--ff-only", more @ ..] => !more.iter().any(|a| a.starts_with('-')),
                _ => false,
            }
        }
        "npm" | "pnpm" | "yarn" => {
            let flags = ["--prefix", "-C", "--dir", "--frozen-lockfile", "--no-audit", "--no-fund"];
            let verb: Vec<&str> = args.iter().copied().filter(|a| !a.starts_with('-') && !a.starts_with('/')).collect();
            args.iter().all(|a| !a.starts_with('-') || flags.contains(a))
                && match verb.as_slice() {
                    ["ci"] | ["build"] | ["run", "build"] => true,
                    ["install"] => args.contains(&"--frozen-lockfile"),
                    _ => false,
                }
        }
        "systemctl" => !shared && matches!(sub, "restart" | "reload") && args.len() == 2 && args[1].starts_with(|c: char| c.is_ascii_alphanumeric()),
        "pm2" => !shared && matches!(sub, "restart" | "reload") && args.len() == 2 && args[1] != "all",
        "mkdir" => args.iter().all(|a| *a == "-p" || a.starts_with('/')),
        // A backup copy next to the original, never over a live file.
        "cp" => {
            let files: Vec<&&str> = args.iter().filter(|a| !a.starts_with('-')).collect();
            files.len() == 2 && files[1].starts_with(&format!("{}.bak", files[0])) && args.iter().filter(|a| a.starts_with('-')).all(|a| matches!(*a, "-a" | "-r" | "-p" | "-n"))
        }
        "mysql" | "mariadb" => additive_sql(args),
        _ => false,
    }
}

/// `mysql <database> -e "<sql>"` where every statement only adds: a new table, column or index.
fn additive_sql(args: &[&str]) -> bool {
    let Some(at) = args.iter().position(|a| *a == "-e") else { return false };
    if args[..at].iter().any(|a| a.starts_with('-')) {
        return false;
    }
    let sql = args[at + 1..].join(" ").to_lowercase();
    let sql = sql.trim_matches(|c| c == '\'' || c == '"');
    if sql.contains("--") || sql.contains("/*") || sql.contains('#') {
        return false;
    }
    let mut any = false;
    for one in sql.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let bad = [" drop ", " modify ", " change ", " rename ", " truncate ", " convert ", " partition", " discard ", " select ", " replace ", " engine", " auto_increment ="];
        let padded = format!(" {one} ");
        let adds = one.starts_with("create table if not exists ") || one.starts_with("create index ") || (one.starts_with("alter table ") && padded.contains(" add "));
        if !adds || bad.iter().any(|b| padded.contains(b)) {
            return false;
        }
        any = true;
    }
    any
}

/// The text shown on the owner's approval card.
pub fn approval_detail(command: &str, reason: &str, review: &Review) -> String {
    let mut out = format!("{command}\n");
    if !review.affects.is_empty() {
        out.push_str(&format!("\nAffects: {}", review.affects.join(", ")));
    }
    if !review.risks.is_empty() {
        out.push_str(&format!("\nRisk: {}", review.risks.join("; ")));
    }
    if !reason.trim().is_empty() {
        out.push_str(&format!("\nWhy: {}", reason.trim()));
    }
    out
}

/// Final gate used by the root executor: a changing command needs owner approval.
#[cfg_attr(not(test), allow(dead_code))]
pub fn authorize(command: &str, approved: bool) -> Result<Review, String> {
    let review = review(command);
    if review.read_only || approved {
        Ok(review)
    } else {
        Err("This host command can change the server and needs the owner's approval.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ro(c: &str) -> bool {
        review(c).read_only
    }
    /// Reads that showed a card in real use, though nothing in them changes the server.
    const REAL_READS: &[&str] = &[
        r#"grep -rnE "sshd|ssh\.service" /etc/rc.local /etc/crontab /etc/cron.d /etc/systemd/system /var/spool/cron/crontabs --include=* -s"#,
        "fail2ban-client status sshd",
        "systemctl status ssh sshd --no-pager; ss -ltnp | grep sshd; journalctl -u ssh -n 50 --no-pager",
        "sshd -T | grep -iE 'permitroot|passwordauth'",
        r#"cd /home/acme/data/bots; for b in aa bb; do d=$(ls -d $b* | head -1); echo "== $d"; stat -c '%y' $d/actions.jsonl; tail -n 3 $d/actions.jsonl | cut -c1-500; done; ls -lt --time-style=long-iso /home/acme/outputs/aa* | head -20"#,
        r#"D=/home/acme/work; ls -laR $D/runs | head -40; find $D/runs/_netlock -maxdepth 3 -name '*.jsonl' | xargs tail -n 25 | cut -c1-300; cat $D/tools/probe.sh; cd /home/acme/app; ls docs scripts 2>/dev/null; cat .git/HEAD; grep -A3 'remote "origin"' .git/config | sed -E 's#//[^@/]*@#//***@#'; date"#,
        r#"cd /home/acme/app && cat egress.rs; cat bin/egress.rs | head -200; grep -nE 'fn |rate_limit|usage' limits.rs | head -40; grep -rnE 'token.json|claude_token|x-api-key' --include=*.rs . | cut -c1-200 | head -40"#,
        r#"cd /home/acme/app && git log --oneline | head -5; git status --short | head; find . -name '*.rs' -not -path './target/*' | xargs wc -l | sort -n | tail -60"#,
        r#"grep -nEi "oauth|credential|\"--|\.env\(|env_clear|HOME" /home/acme/server/src/cli_model.rs | head -120"#,
        r#"cd /home/acme/work && tail -n 60 STATUS.md NOTES.md 2>/dev/null; for f in $(find . ../old -name 'duel*.mp4' -not -path '*/clips/*'); do echo "$f"; ffprobe -v error -show_entries format=duration -of compact "$f"; done"#,
        "ls -la /home/acme/ 2>/dev/null | head -30; ls /home/acme/api/.env* 2>/dev/null",
        r#"grep -rlE "compare trick|^name: writer" /home/acme --include=*.md --exclude-dir=.git 2>/dev/null | xargs -r -d '\n' ls -l"#,
        r#"sqlite3 -readonly -header /home/acme/app.sqlite "select a, round(b,1) pos, datetime(c/1000,'unixepoch','+5 hours') at from t order by 1, 3 desc""#,
        r#"sqlite3 -readonly /home/acme/app.sqlite "select sql from sqlite_master where type='table' and (name like '%web%' or name like '%seo%')""#,
        r#"df -B1 --output=avail /; for u in https://a.example/ https://b.example/; do curl -s -m 20 -o /dev/null -w "%{http_code} %{time_total}s $u\n" "$u"; done; systemctl is-active nginx mysql"#,
        "find /home/acme -name '*.log' | while read -r f; do wc -l \"$f\"; done",
        "loginctl list-sessions; swapon --show; sysctl vm.swappiness; cat /proc/meminfo | head -5",
    ];
    #[test]
    fn real_reads_run_without_a_card() {
        let asks: Vec<&&str> = REAL_READS.iter().filter(|c| !ro(c)).collect();
        assert!(asks.is_empty(), "{asks:#?}");
    }
    #[test]
    fn a_read_only_look_never_hides_a_change_or_a_secret() {
        let mut hidden = vec![];
        for c in [
            "find /home $(echo -delete)",
            "for x in -delete; do find /home $x; done",
            "X=-delete; find /home $X",
            "x=$(echo -delete); find /home $x",
            "F=/root/.ssh/id_rsa; cat $F",
            "for f in /home/acme/.env; do cat $f; done",
            "for f in $(ls -a /home/acme); do cat $f; done",
            "ls /home/acme/.env | xargs cat",
            "find /home -type f | while read f; do cat $f; done",
            "find /home -type f | while read f; do rm $f; done",
            "for c in reboot; do $c; done",
            "fail2ban-client set sshd unbanip 1.2.3.4",
            "sshd -D",
            "sysctl -w vm.swappiness=1",
            "sysctl vm.swappiness=1",
            "date -s 2020-01-01",
            "hostname other",
            "grep -r password /etc",
            "grep -r . /etc/letsencrypt",
            "swapon /swapfile",
            "loginctl terminate-user x",
        ] {
            if ro(c) { hidden.push(c) }
        }
        assert!(hidden.is_empty(), "{hidden:#?}");
    }
    #[test]
    fn inspections_run_without_asking() {
        for c in [
            "df -h",
            "free -m && uptime",
            "sudo site-switch status",
            "site-switch check",
            "systemctl status 'acme-api@green' --no-pager | head -20",
            "systemctl --failed --no-pager",
            "journalctl --namespace acme -u acme-api@green -n 100 --no-pager",
            "tail -n 50 /home/acme/logs/bluegreen.log",
            "cat /home/acme/deploy/shared/deployed.json",
            "systemctl status mysql",
            "ls -la /home/beacon 2>/dev/null",
            "curl -s https://app.acme.example/api/health",
            "curl -s -o /dev/null -w '%{http_code}' https://acme.example/",
            "nginx -t 2>&1",
            "mysql -e 'SHOW DATABASES'",
            "mysql acme -e \"SELECT COUNT(*) FROM users\"",
            "du -sh /home/* | sort -h",
            "git -C /home/acme/deploy/source log --oneline -5",
            "find /var/log -name '*.gz' -mtime +30",
            "docker ps -a",
            "pm2 jlist",
            "ss -ltnp",
            "awk '{print $1}' /etc/hosts",
            "sed -n '1,20p' /etc/nginx/sites-enabled/00-acme-active.conf",
            "crontab -l",
            "sudo env PM2_HOME=/root/.pm2 pm2 jlist",
            "SYSTEMD_PAGER= systemctl status nginx",
        ] {
            assert!(ro(c), "should be read-only: {c}");
        }
    }
    #[test]
    fn storage_checks_run_without_asking() {
        for c in [
            "nice -n 19 ionice -c3 du -xsh /home/*",
            "ionice -c 2 -n 7 find /home -xdev -size +500M -printf '%s %p\\n' | sort -rn | head -40",
            "for d in a b c; do du -sh /home/$d; done",
            "lsof +L1 2>/dev/null | awk '{print $1; print $7}' | sort | uniq -c",
            "find /home -name '*.mp4' -o -name 'a;b|c' | head",
            "pm2 jlist | jq '.[] | .name'",
            "grep -E 'a|b' /var/log/syslog",
        ] {
            assert!(ro(c), "should be read-only: {c}");
        }
        for c in [
            r#"echo \" ; rm -rf /home/x ; echo \""#,
            r#"echo \" > /etc/hosts \""#,
            "echo a # it's\nrm -rf /home/x # it's",
            r"echo $'\'' ; rm x ; echo '' '",
            "awk '{print > \"/etc/hosts\"}' a",
            "awk '{print | \"sh\"}' a",
            "sort -o /etc/hosts a",
            "git -c core.fsmonitor=/tmp/x status",
            "nice -n 19 rm -rf /home/x",
            "for d in a b; do rm -rf /home/$d; done",
            "for d in rm; do $d x; done",
            "mysql -e 'SELECT 1 \\! rm x'",
        ] {
            assert!(!ro(c), "must not pass as read-only: {c}");
        }
    }
    #[test]
    fn always_allow_stops_at_what_cannot_be_undone() {
        for c in [
            "ionice -c3 nice -n 19 rm -rf --one-file-system /home/zev/.local/share/zev/data/outputs/9138/work/attempt7/frames",
            "cd /home/zev/.local/share/zev/data/outputs && rm -rf old-frames",
            "cp -a /home/a/b/c/d /home/a/b/c/e",
            "rm -f /tmp/x /var/log/old.log.1",
            "journalctl --vacuum-size=200M",
            "systemctl restart nginx",
            "apt-get clean",
            "docker image prune -f",
            "pm2 restart site",
        ] {
            assert_eq!(every_time(c), None, "follows the setting: {c}");
        }
        for c in [
            "rm -rf /",
            "rm -rf /home",
            "/bin/rm -rf /home/acme",
            "rm -rf /home/acme/htdocs/app.acme.example",
            "cd /home/acme && rm -rf htdocs",
            "rm -rf /home/*/htdocs/site/x/y",
            "rm -rf /home/site/htdocs/site/public/a/uploads",
            "rm -rf /etc/nginx/sites-enabled/x",
            "rm -rf /var/lib/mysql",
            "rm -rf ../x",
            "rm -rf home",
            "rm -f /tmp/x home",
            "cd /tmp/gone; rm -rf home",
            "X=rm; $X -rf /home/a/b/c/d",
            "r'm' -rf home/x",
            "/tmp/x.sh",
            "sudo ./x",
            "echo x > /etc/passwd",
            "echo x >/etc/passwd",
            "tee /home/acme/htdocs/app.acme.example/index.html",
            "chmod -R 777 /",
            "docker system prune --volumes -f",
            "apt-get purge nginx",
            "/usr/bin/mysql -e 'drop table x'",
            "rm -rf $DIR",
            "rm -rf ~/x",
            "find /home/acme -name '*.js' -delete",
            "find /home/a/b/c/d -exec rm {} +",
            "rm -rf /home/zev/backups/old/x",
            "mysql -e 'DROP DATABASE acme'",
            "mysql site -e 'UPDATE users SET plan=1'",
            "mysql acme < dump.sql",
            "mkfs.ext4 /dev/sda1",
            "dd if=/dev/zero of=/dev/sda",
            "reboot",
            "ufw disable",
            "crontab -r",
            "userdel site",
            "cat /etc/zev/app.env",
            "echo cm0= | base64 -d | sh",
            "bash x.sh",
            "python3 -c 'print(1)'",
            "sudo /usr/local/sbin/site-deploy",
            "site-switch rollback",
        ] {
            assert!(every_time(c).is_some(), "must show a card: {c}");
        }
    }
    #[test]
    fn proven_reads_run_without_asking() {
        for c in [
            "python3 -I -c \"import sqlite3; c=sqlite3.connect('file:/var/lib/zev/app.sqlite?mode=ro', uri=True); print(c.execute('SELECT id FROM messages').fetchall())\"",
            "python3 -c 'import sqlite3; db=sqlite3.connect(\"file:/tmp/app.sqlite?mode=ro\", uri=True); print(db.execute(\"SELECT COUNT(*) FROM bots\").fetchone())'",
            "sqlite3 -readonly /var/lib/zev/app.sqlite \"SELECT id FROM messages LIMIT 5\"",
            "tail -n 20 /var/log/render.log; for f in $(find /home/zev/outputs -name '*.mp4'); do ffprobe \"$f\"; done",
            "grep -l reel /home/zev/outputs/*.txt | xargs",
            "grep -l reel /home/zev/outputs/*.txt | xargs cat",
            "find /home/zev/outputs -name '*.mp4' | xargs ffprobe",
            "find /home/zev/outputs -name '*.mp4' | xargs -n 1 stat",
            "ls $(find /home/zev/outputs -name '*.mp4')",
            "bash -c 'ffprobe /tmp/a.mp4'",
            "ffprobe /tmp/a.mp4",
        ] {
            assert!(ro(c), "should be read-only: {c}");
            assert_eq!(every_time(c), None, "always allow covers a proven read: {c}");
        }
        for c in [
            "python3 -c \"open('/tmp/x','w').write('a')\"",
            "python3 -c \"import sqlite3; c=sqlite3.connect('/tmp/app.sqlite'); c.execute('INSERT INTO t VALUES (1)'); c.commit()\"",
            "python3 -c \"import sqlite3; c=sqlite3.connect('file:/tmp/app.sqlite?mode=ro', uri=True); c.execute('DELETE FROM messages')\"",
            "python3 -c \"import os; os.remove('/tmp/x')\"",
            "python3 -c 'print(1)'",
            "grep secret /tmp/list | xargs rm",
            "find /home/zev/outputs -name '*.mp4' | xargs rm -f",
            "find /home/zev/outputs -name '*.mp4' -delete",
            "find /home/zev/outputs -name '*.mp4' -exec rm {} +",
            "echo hi > /tmp/x",
            "ffprobe /tmp/a.mp4 > /tmp/out.txt",
            "tail $(rm -rf /tmp/x)",
            "bash -c 'rm -rf /tmp/x'",
            "sqlite3 /tmp/app.sqlite \"DELETE FROM messages\"",
            "cat /home/zev/app/.env",
            "python3 -c \"import sqlite3; print(open('/home/zev/.env').read())\"",
            "python3 -c \"import sqlite3; c=sqlite3.connect('file:/tmp/app.sqlite?mode=ro', uri=True); c.execute('SELECT 1'); c.executescript('DELETE FROM messages')\"",
        ] {
            assert!(!ro(c), "must not pass as read-only: {c}");
        }
        for c in [
            "python3 -c \"open('/tmp/x','w').write('a')\"",
            "grep secret /tmp/list | xargs rm",
            "find /home/zev/outputs -name '*.mp4' | xargs rm -f",
            "find /home/zev/outputs -name '*.mp4' -delete",
            "find /home/zev/outputs -name '*.mp4' -exec rm {} +",
            "python3 -c 'print(1)'",
            "bash -c 'rm -rf /tmp/x'",
        ] {
            assert!(every_time(c).is_some(), "must still ask every time: {c}");
        }
    }
    #[test]
    fn a_go_ahead_in_chat_covers_only_plain_deploy_steps() {
        for c in [
            "/usr/local/sbin/site-deploy",
            "sudo site-deploy",
            "site-switch rollback",
            "git -C /home/site/app pull --ff-only origin main",
            "npm ci --prefix /home/site/app && npm run build --prefix /home/site/app",
            "systemctl restart site-api@green",
            "pm2 reload site",
            "cp -a /home/site/app/config.json /home/site/app/config.json.bak-20261223",
            "mysql site -e 'ALTER TABLE posts ADD COLUMN views INT NOT NULL DEFAULT 0'",
            "mysql site -e \"CREATE TABLE IF NOT EXISTS tags (id INT); CREATE INDEX t ON tags (id)\"",
        ] {
            assert!(deploy_step(c), "should follow the go-ahead: {c}");
        }
        for c in [
            "df -h",
            "rm -rf /home/site/old",
            "site-deploy; rm -rf /home/x",
            "site-deploy --force",
            "mysql site -e 'DROP TABLE users'",
            "mysql site -e 'ALTER TABLE users DROP COLUMN email'",
            "mysql site -e 'ALTER TABLE users ADD x INT, DROP COLUMN email'",
            "mysql site -e 'UPDATE users SET plan=1'",
            "mysql site -e 'DELETE FROM users'",
            "mysql site -e 'TRUNCATE users'",
            "mysql site < dump.sql",
            "systemctl stop site",
            "systemctl restart nginx",
            "systemctl restart mysql",
            "systemctl restart zev",
            "pm2 delete site",
            "pm2 restart all",
            "git reset --hard origin/main",
            "git pull --ff-only --force",
            "git clean -fd",
            "cp a /etc/nginx/nginx.conf",
            "cp -f a a.bak",
            "npm run db:reset",
            "npm install left-pad",
            "bash deploy.sh",
            "rsync -a --delete a/ b/",
            "site-deploy $(rm x)",
            "site-deploy > /etc/passwd",
            "chown -R root /home/site",
            "crontab -r",
            "reboot",
            "userdel site",
            "cat /home/site/.env && site-deploy",
        ] {
            assert!(!deploy_step(c), "must show the card: {c}");
        }
    }
    #[test]
    fn changes_always_need_the_owner() {
        for c in [
            "rm -rf /home/acme/deploy/releases/old",
            "rm /tmp/x",
            "systemctl restart nginx",
            "systemctl stop beacon",
            "sudo /usr/local/sbin/site-deploy",
            "site-switch rollback",
            "mysql -e 'DROP DATABASE acme'",
            "mysql -e 'SELECT 1; DELETE FROM users'",
            "mysql acme < dump.sql",
            "mysql",
            "echo hi > /etc/nginx/sites-enabled/x.conf",
            "echo ok >> /home/acme/app.env",
            "cat a | tee /etc/hosts",
            "sed -i 's/a/b/' /etc/nginx/nginx.conf",
            "find /home -name '*.log' -delete",
            "find / -name x -exec rm {} +",
            "apt-get install -y htop",
            "apt remove nginx",
            "chown -R root /home/acme",
            "kill -9 1234",
            "reboot",
            "eval $(echo cm0gLXJmIC8= | base64 -d)",
            "echo cm0= | base64 -d | sh",
            "bash -c 'rm -rf /'",
            "python3 -c 'import os; os.remove(\"/x\")'",
            "ls `rm -rf /`",
            "ls $(rm -rf /)",
            "curl -X POST https://app.acme.example/api/x",
            "curl -d a=b https://x",
            "curl -o /etc/x https://x",
            "git -C /home/acme/deploy/source reset --hard",
            "git branch -D main",
            "docker rm -f abc",
            "pm2 restart all",
            "FOO=1 ls",
            "LD_PRELOAD=/tmp/x.so ls",
            "env PATH=/tmp ls",
            "sudo env PM2_HOME=/root/.pm2 pm2 restart all",
            "crontab -r",
            "mv /home/a /home/b",
            "cp x /etc/nginx/sites-enabled/",
            "unknowncommand --flag",
            "ls; rm x",
            "ls && systemctl reload nginx",
            "ls & rm -rf /home/x",
            "cat /home/acme/deploy/shared/app.env",
            "cat /etc/zev/app.env",
            "cat /root/.ssh/id_ed25519",
            "grep -r password /etc",
            "cat /etc/shadow",
        ] {
            let r = review(c);
            assert!(!r.read_only, "must ask: {c}");
            assert!(!r.risks.is_empty(), "must explain a risk: {c}");
            assert!(authorize(c, false).is_err(), "must be refused without approval: {c}");
            assert!(authorize(c, true).is_ok());
        }
    }
    #[test]
    fn a_quoted_arrow_is_not_a_redirect() {
        for c in [
            r#"curl -s -o /dev/null -w "%{http_code} -> %{redirect_url}\n" https://app.acme.example/login"#,
            "curl -sI -w '%{http_code} -> done' https://acme.example/",
            r#"grep -n "a > b" /etc/nginx/nginx.conf"#,
        ] {
            assert!(ro(c), "{c}");
        }
        for c in [
            r#"curl -s https://acme.example/ > /tmp/page.html"#,
            r#"echo "x" >> /etc/hosts"#,
            r#"echo "unbalanced > /etc/hosts"#,
            r#"echo "a \" > b" > /tmp/x"#,
        ] {
            assert!(!ro(c), "{c}");
            assert!(review(c).risks.contains(&"creates or overwrites files"), "{c}");
        }
    }

    #[test]
    fn approval_card_names_protected_parts_and_risks() {
        let r = review("rm -rf /home/acme/deploy/releases/x && systemctl restart nginx");
        assert!(r.affects.contains(&"Acme"));
        assert!(r.affects.contains(&"nginx (all websites)"));
        assert!(r.risks.contains(&"deletes files"));
        assert!(r.risks.contains(&"stops, restarts or removes services"));
        let detail = approval_detail("rm -rf x", "Owner asked to free space", &r);
        assert!(detail.contains("Affects: Acme") && detail.contains("Risk: deletes files") && detail.contains("Why: Owner asked"));
    }

    /// The seven host reads from 30 Dec that raised cards and then stalled.
    #[test]
    fn todays_seven_reads_run_without_asking() {
        for c in [
            r#"grep -rnIlE "ANTHROPIC_BASE_URL|CLAUDE_CODE_OAUTH_TOKEN|ANTHROPIC_AUTH_TOKEN" /home/zevai --include=*.py --include=*.ts --include=*.js --include=*.mjs --include=*.md --exclude-dir=node_modules --exclude-dir=.git --exclude-dir=.next | head -30"#,
            r#"grep -rnIlEi "claude-agent-sdk|oauth_token|CLAUDE_CONFIG_DIR|api\.anthropic\.com" /home/zevai --include=*.py --include=*.ts --include=*.js --include=*.mjs --include=*.rs --include=*.go --exclude-dir=node_modules --exclude-dir=.git --exclude-dir=.next --exclude-dir=data --exclude-dir=site-packages | head -30"#,
            r#"grep -nEi "oauth|CLAUDE_CONFIG|anthropic|credential|\"--|\.env\(|env_clear|allowed|disallowed|HOME" /home/zevai/htdocs/zevai.top/server/src/adapters/cli_model.rs | head -120"#,
            r#"cd /home/zevai/zevbot && git log --oneline | head -5; git status --short | head; find . -name '*.rs' -not -path './target/*' | xargs wc -l | sort -n | tail -60; grep -rnE 'CLAUDE_CODE_OAUTH_TOKEN|ANTHROPIC_BASE_URL|ANTHROPIC_API_KEY|api\.anthropic\.com' --include=*.rs --include=*.md --include=*.py --include=*.sh --include=*.ts . | grep -v '^./target' | cut -c1-230 | head -50"#,
            r#"cat /home/zevai/.local/share/zev/data/outputs/9138e57e/work/skills-test/tools/netlock.py; cd /home/zevai/zevbot/server/src; cat sandbox.rs; grep -rln '18080' . ; ls . adapters; ls /home/zevai/.local/share/zev/data; systemctl cat zevai | sed -E 's/(Environment=[^=]*(KEY|TOKEN|SECRET|PASS)[^=]*=).*/\1***/'"#,
            r#"cd /home/zevai/zevbot/server/src && cat egress.rs; cat bin/zev-egress.rs | head -200; cat pi_provider.rs 2>/dev/null | head -5; grep -nE 'fn |rate_limit|usage' limits.rs | head -40; grep -rnE 'token.json|claude_token|relay|inference_proxy|x-api-key' --include=*.rs . | cut -c1-200 | head -40"#,
            r#"D=/home/zevai/.local/share/zev/data/outputs/9138e57e/work/skills-test; ls -laR $D/runs/_netlock | head -40; find $D/runs/_netlock -maxdepth 3 -name '*.jsonl' | xargs tail -n 25 | cut -c1-300; cat $D/tools/probe_net.sh; cd /home/zevai/zevbot; ls; ls docs scripts 2>/dev/null; cat .git/HEAD; grep -A3 'remote "origin"' .git/config | sed -E 's#//[^@/]*@#//***@#'; tail -n 25 docs/deploy.md 2>/dev/null; tail -n 3 /home/zevai/.local/share/zev/data/bots/9138e57e/actions.jsonl | cut -c1-500; date"#,
        ] {
            assert!(ro(c), "should be read-only: {c}");
            assert_eq!(every_time(c), None, "always allow covers this read: {c}");
            assert!(authorize(c, false).is_ok(), "root executor allows this read: {c}");
        }
    }

    #[test]
    fn secret_files_and_writes_still_ask() {
        for c in [
            "cat .env",
            "cat /home/site/app/.env",
            "cat ~/.ssh/id_rsa",
            "cat ~/.ssh/id_ed25519",
            "cat ~/.ssh/id_*",
            "grep -r PASSWORD /etc",
            "grep -r password /etc",
            "grep PASSWORD /home/site/app/.env",
            "grep -r TOKEN /root/.ssh",
            "sed -i 's/a/b/' /tmp/x",
            "sed -i.bak 's/a/b/' /etc/nginx/nginx.conf",
            "rm -rf /tmp/x",
            "echo hi > /tmp/x",
            "find /tmp -name '*.log' | xargs rm",
            "find /tmp -name '*.log' | xargs rm -f",
        ] {
            assert!(!ro(c), "must ask: {c}");
            assert!(authorize(c, false).is_err(), "must be refused without approval: {c}");
        }
        for c in [
            "cat .env",
            "cat ~/.ssh/id_rsa",
            "grep -r PASSWORD /etc",
            "sed -i 's/a/b/' /tmp/x",
            "rm -rf /tmp/x",
            "echo hi > /tmp/x",
            "find /tmp -name '*.log' | xargs rm",
        ] {
            assert!(every_time(c).is_some() || !ro(c), "must still ask: {c}");
        }
        assert_eq!(every_time("cat .env"), Some("it may show or change passwords or keys"));
        assert!(every_time("find /tmp -name '*.log' | xargs rm").is_some());
        assert!(every_time("sed -i 's/a/b/' /tmp/x").is_none() || !ro("sed -i 's/a/b/' /tmp/x"));
    }

    #[test]
    fn search_output_hides_secret_values() {
        let raw = "TOKEN=super-secret-value\npassword: hunter2xx\nAuthorization: Bearer abcdefghijk\nname only TOKEN\n";
        let clean = redact_search_output(raw);
        assert!(!clean.contains("super-secret-value"), "{clean}");
        assert!(!clean.contains("hunter2xx"), "{clean}");
        assert!(!clean.contains("abcdefghijk"), "{clean}");
        assert!(clean.contains("TOKEN="), "{clean}");
        assert!(broad_search("grep -rn TOKEN /home/site"));
        assert!(!broad_search("grep -n TOKEN file.rs"));
    }

    #[test]
    fn a_read_card_and_an_expired_card_say_what_happened() {
        assert_eq!(approval_title("cat /home/site/app/.env"), "Allow this server read? It runs as root.");
        assert_eq!(approval_title("systemctl restart nginx"), "Allow this server change? It runs as root.");
        assert!(approval_refusal(true, true).contains("expired"));
        assert!(approval_refusal(true, true).contains("Continue with other safe work"));
        assert!(!approval_refusal(true, false).contains("did not approve"));
        assert!(approval_refusal(false, false).contains("did not approve"));
        assert!(rootd_mismatch(true, None, "This host command can change the server and needs the owner's approval.").is_some());
        assert!(rootd_mismatch(true, Some(GUARD), "This host command can change the server and needs the owner's approval.").is_none());
        assert!(rootd_mismatch(false, None, "This host command can change the server and needs the owner's approval.").is_none());
    }
}
