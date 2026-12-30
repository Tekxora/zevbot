//! Owner guard for host (root) commands. Shared by botd and zev-rootd.
//!
//! A host command runs without asking only when every part of it is a known
//! read-only inspection, including a few scripts and substitutions we can prove
//! only read (ADR 0064). Anything else, including anything this module cannot
//! prove read-only, needs the owner's approval: a card for that exact command, or
//! "always allow" for server changes in the owner's permissions (ADR 0053). What
//! could not be undone or would hand out secrets shows a card every time.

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

/// Reading these sends secrets to the model provider, so the owner decides.
const SECRETS: &[&str] = &[
    ".env", "/etc/shadow", "/etc/gshadow", ".ssh/", "id_rsa", "id_ed25519", "id_ecdsa", ".pem", ".key",
    "my.cnf", "database.cnf", "debian.cnf", "credentials", "secret", "token", "password", "passwd",
    "wp-config", "auth.json", "/etc/zev/", "vault", ".netrc", ".git-credentials", "privkey", "htpasswd",
];

const ALWAYS_READ_ONLY: &[&str] = &[
    "ls", "cat", "head", "tail", "grep", "egrep", "fgrep", "zgrep", "zcat", "rg", "du", "df", "free",
    "uptime", "ps", "pgrep", "pstree", "ss", "netstat", "lsblk", "lsof", "stat", "file", "wc",
    "sort", "uniq", "cut", "tr", "column", "jq", "diff", "cmp", "md5sum", "sha1sum", "sha256sum",
    "id", "whoami", "hostname", "date", "uname", "which", "whereis", "echo", "printf", "true",
    "false", "test", "[", "nproc", "lscpu", "lsmem", "vmstat", "iostat", "mpstat", "readlink",
    "realpath", "basename", "dirname", "tree", "findmnt", "dig", "host", "nslookup", "getent",
    "last", "w", "who", "cd", "pwd", "nl", "rev", "tac", "strings", "sleep", "systemd-analyze",
    "apt-cache", "openssl", "ping", "ffprobe",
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
    if SECRETS.iter().any(|n| low.contains(n)) {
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

/// Environment settings that only change output, never which code runs.
fn safe_assignment(token: &str) -> bool {
    token.split_once('=').is_some_and(|(name, value)| {
        matches!(name, "PM2_HOME" | "SYSTEMD_PAGER" | "PAGER" | "LANG" | "LC_ALL" | "TZ" | "COLUMNS" | "SYSTEMD_COLORS")
            && !value.contains(['$', '`'])
    })
}

fn segment_read_only(segment: &str) -> bool {
    let mut tokens: Vec<&str> = segment.split_whitespace().collect();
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
            _ => true,
        };
    }
    match cmd.as_str() {
        "find" => !has(&args, &["-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"]),
        "python" | "python3" => python_read_only(segment),
        "xargs" => xargs_read_only(segment),
        "sqlite3" => sqlite_cli_read_only(segment),
        "bash" | "sh" => shell_c_read_only(segment),
        // Only line-range printing, such as sed -n '1,20p' file.
        "sed" => args.iter().all(|a| !a.starts_with('-') || *a == "-n")
            && args.iter().find(|a| !a.starts_with('-')).is_some_and(|script| {
                !script.is_empty() && script.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | '$' | 'p' | 'q' | ';'))
            }),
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
    if depth > 3 || command.len() > 8000 {
        return false;
    }
    let low = command.to_lowercase();
    if SECRETS.iter().any(|n| low.contains(n)) {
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
    segments(&flat).iter().all(|segment| segment_read_only(segment.trim()))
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
    let secret = SECRETS.iter().any(|n| low.contains(n));
    if secret {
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
    let low = command.to_lowercase();
    // No substitutions, redirects or heredocs: what runs must be plain to read.
    if command.len() > 2000 || ["$", "`", "<", "\\", "*", "?", "{"].iter().any(|c| command.contains(c)) || SECRETS.iter().any(|n| low.contains(n)) {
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
}
