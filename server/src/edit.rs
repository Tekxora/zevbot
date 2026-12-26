//! The `edit` tool: view (whole or a line range), replace (one or several snippets at once, all
//! or nothing) and create files in a repository checkout under /outputs/work or /tmp. The edit
//! runs inside the bot's sandbox through a fixed script, so it has exactly the shell's reach; the
//! broker passes the request as base64 and never builds shell text from it.
use crate::AppState;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::path::{Component, Path};

const MAX_CONTENT: usize = 150_000;

/// Runs inside the sandbox. Every file must sit in a git work tree below /outputs or /tmp.
const SCRIPT: &str = r#"
import base64, json, os, sys
a = json.loads(base64.b64decode(sys.argv[1]))
def out(**v):
    print(json.dumps(v)); sys.exit()
roots = ("/outputs/", "/tmp/")
def repo_of(p):
    d = os.path.realpath(p)
    d = d if os.path.isdir(d) else os.path.dirname(d)
    while d.startswith(roots) and not os.path.isdir(os.path.join(d, ".git")):
        d = os.path.dirname(d)
    return d if d.startswith(roots) else None
def checked(p):
    return os.path.realpath(p) if repo_of(p) else None
def load(p):
    try:
        with open(p, encoding="utf-8") as f:
            return f.read().splitlines(), None
    except FileNotFoundError:
        return None, {"error": "File not found"}
    except UnicodeDecodeError:
        return None, {"error": "This is not a UTF-8 text file"}
    except OSError:
        return None, {"error": "Not a readable file; for a folder use search"}
import re
JS = [
    ("function", re.compile(r"^(\s*)(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)")),
    ("class", re.compile(r"^(\s*)(?:export\s+)?(?:default\s+)?(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)")),
    ("type", re.compile(r"^(\s*)(?:export\s+)?(?:declare\s+)?(?:interface|type|enum)\s+([A-Za-z_$][\w$]*)")),
    ("const", re.compile(r"^(\s*)(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]{0,80})?=\s*(?:async\s*)?(?:\(|function|[A-Za-z_$][\w$]*\s*=>|React\.|use[A-Za-z]*\(|memo\(|forwardRef|styled|create|new\s|\{|\[)")),
    ("hook", re.compile(r"^(\s*)(useEffect|useLayoutEffect|useMemo|useCallback)\(")),
    ("method", re.compile(r"^(\s{2,4})(?:public\s+|private\s+|protected\s+|static\s+|async\s+)*([A-Za-z_$][\w$]*)\s*\([^)]*\)\s*(?::[^{]{0,80})?\{\s*$")),
]
PY = [("def", re.compile(r"^(\s*)(?:async\s+)?(?:def|class)\s+([A-Za-z_]\w*)"))]
RS = [("item", re.compile(r"^(\s*)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:fn|struct|enum|impl|trait|mod|const|static|type)\s+([A-Za-z_][\w]*)"))]
KEYWORDS = {"if", "for", "while", "switch", "catch", "return", "else", "do", "try", "function"}
def braced_end(lines, i):
    depth, opened = 0, False
    for j in range(i, min(len(lines), i + 6000)):
        l = lines[j]
        depth += l.count("{") - l.count("}")
        opened = opened or depth > 0
        if opened and depth <= 0:
            return j + 1
        if not opened and l.rstrip().endswith((";", ",")):
            return j + 1
    return None
def outline(p, lines):
    ext = os.path.splitext(p)[1].lower()
    items = []
    if ext in (".css", ".scss", ".less"):
        depth, top = 0, None
        for i, l in enumerate(lines):
            s = l.strip()
            if depth == 0 and "{" in s and not s.startswith(("/*", "*")):
                top = [i + 1, None, "rule", s.split("{")[0].strip()[:120]]
                items.append(top)
            depth = max(0, depth + l.count("{") - l.count("}"))
            if depth == 0 and top is not None and top[1] is None:
                top[1] = i + 1
        for it in items:
            it[1] = it[1] or len(lines)
    else:
        rules = PY if ext == ".py" else RS if ext == ".rs" else JS
        found = []
        for i, l in enumerate(lines):
            for kind, rx in rules:
                m = rx.match(l)
                if m and m.group(2) not in KEYWORDS and len(m.group(1).expandtabs(4)) <= 4:
                    found.append((i, len(m.group(1).expandtabs(4)), kind, m.group(2)))
                    break
        for k, (i, indent, kind, name) in enumerate(found):
            end = len(lines)
            for j, ind2, _, _ in found[k + 1:]:
                if ind2 <= indent:
                    end = j
                    break
            if ext != ".py":
                end = min(end, braced_end(lines, i) or end)
            while end - 1 > i and not lines[end - 1].strip():
                end -= 1
            items.append([i + 1, end, kind, name])
    return items
def outline_text(items):
    text = "\n".join("%6d-%-6d %s %s" % (a, b, k, n) for a, b, k, n in items[:400])
    return text + ("\n... %d more; view a range to see them" % (len(items) - 400) if len(items) > 400 else "")
BIG = 400
HEAD = 150
def numbered(p, start, end, symbol=None):
    lines, err = load(p)
    if err:
        return err
    if symbol:
        items = outline(p, lines)
        hit = next((it for it in items if it[3] == symbol), None)
        if not hit:
            names = ", ".join(sorted(set(it[3] for it in items))[:60])
            return {"error": "No definition named %s in this file. Names in its outline: %s" % (symbol, names)}
        start, end = hit[0], min(hit[1], hit[0] + BIG - 1)
    elif start is None and end is None and len(lines) > BIG:
        shown = range(0, HEAD)
        return {"lines": len(lines), "outline": outline_text(outline(p, lines)), "text": "\n".join("%6d  %s" % (i + 1, lines[i]) for i in shown), "note": "This file has %d lines, so you get its outline (line ranges of its functions, components, types or CSS rules) and lines 1-%d. View only the ranges you need with start and end, or a definition with symbol." % (len(lines), HEAD)}
    start = start or 1
    end = end or len(lines)
    if end - start >= 4000:
        return {"error": "The file has more than 4000 lines; view it in parts with start and end"}
    shown = range(start - 1, min(end, len(lines)))
    return {"text": "\n".join("%6d  %s" % (i + 1, lines[i]) for i in shown), "lines": len(lines), "start": start, "end": min(end, len(lines))}
if a["operation"] == "views":
    files = []
    for v in a["views"]:
        p = checked(v["path"])
        r = numbered(p, v.get("start"), v.get("end"), v.get("symbol")) if p else {"error": "Outside a repository checkout"}
        r["path"] = v["path"]
        files.append(r)
    out(files=files)
if a["operation"] == "search":
    import fnmatch, re
    base = checked(a["path"])
    if not base:
        out(error="Search works only inside a git repository under /outputs/work or /tmp. This folder has none: search its files with the shell tool (rg)")
    try:
        rx = re.compile(a["pattern"], re.I if a.get("ignore_case") else 0)
    except re.error as e:
        out(error="Invalid pattern: %s" % e)
    ctx, glob, hits, files, more = a.get("context", 0), a.get("glob"), [], 0, False
    skip = {".git", "node_modules", ".next", "dist", "build", "target", "coverage", ".turbo", "vendor"}
    walk = [(os.path.dirname(base), [], [os.path.basename(base)])] if os.path.isfile(base) else os.walk(base)
    for d, dirs, names in walk:
        dirs[:] = sorted(x for x in dirs if x not in skip)
        for n in sorted(names):
            if glob and not fnmatch.fnmatch(n, glob):
                continue
            f = os.path.join(d, n)
            try:
                if os.path.getsize(f) > 2000000:
                    continue
                with open(f, encoding="utf-8") as h:
                    lines = h.read().splitlines()
            except (UnicodeDecodeError, OSError):
                continue
            found = [i for i, l in enumerate(lines) if rx.search(l)]
            hit = set(found)
            if not found:
                continue
            files += 1
            shown = set()
            for i in found:
                shown.update(range(max(0, i - ctx), min(len(lines), i + ctx + 1)))
            block, last = [], None
            for i in sorted(shown):
                if last is not None and i != last + 1:
                    block.append("    --")
                block.append("%6d%s %s" % (i + 1, ":" if i in hit else " ", lines[i][:400]))
                last = i
            hits.append({"path": f, "matches": len(found), "text": "\n".join(block)})
            if sum(h["matches"] for h in hits) >= a["limit"]:
                more = True
                break
        if more:
            break
    out(files=hits, matched_files=files, truncated=more)
path = checked(a["path"])
if not path:
    out(error="This tool edits only inside a git repository under /outputs/work or /tmp. This folder has none: write and change its files with the shell tool")
op = a["operation"]
if op == "create":
    if os.path.lexists(path):
        out(error="The file exists; change it with replace")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "x", encoding="utf-8") as f:
        f.write(a["content"])
    out(created=path, root=repo_of(path))
try:
    with open(path, encoding="utf-8") as f:
        text = f.read()
except FileNotFoundError:
    out(error="File not found")
except UnicodeDecodeError:
    out(error="This is not a UTF-8 text file")
except OSError:
    out(error="Not a readable file; for a folder use search")
if op == "view":
    out(**numbered(path, a.get("start"), a.get("end"), a.get("symbol")))
if op == "outline":
    items = outline(path, text.splitlines())
    out(outline=outline_text(items), items=len(items), lines=len(text.splitlines()))
import difflib
def scored(old):
    """Candidate windows for old: [(ratio, start line, end line)], best first."""
    want = old.splitlines() or [old]
    have = text.splitlines()
    first = next((l.strip() for l in want if l.strip()), "")
    if not first:
        return []
    starts = [i for i, l in enumerate(have) if l.strip() and difflib.SequenceMatcher(None, first, l.strip()).quick_ratio() > 0.6]
    starts = [i for i in starts if difflib.SequenceMatcher(None, first, have[i].strip()).ratio() > 0.6][:200]
    found = []
    for i in starts:
        end = min(len(have), i + len(want))
        r = difflib.SequenceMatcher(None, old, "\n".join(have[i:end])).ratio()
        found.append((r, i, end))
    found.sort(key=lambda x: -x[0])
    return found
def near(old):
    found = scored(old)
    if not found or found[0][0] < 0.5:
        return ""
    best, at, end = found[0]
    have = text.splitlines()
    where = "line %d" % (at + 1) if end - at == 1 else "lines %d-%d" % (at + 1, end)
    shown = "\n".join("%6d  %s" % (i + 1, have[i]) for i in range(at, min(end, at + 30)))
    return "; the closest text is at %s (%d%% similar), copy it exactly as old:\n%s" % (where, best * 100, shown)
FUZZY = 0.99
def lead(l):
    return l[: len(l) - len(l.lstrip())]
def fuzzy(old, new):
    """A unique window that is old with tiny differences: whitespace only, or at least 99%
    similar with only a few changed characters. Returns (start, end, new text, report) or None."""
    if any(c in text for c in "\x0b\x0c\x1c\x1d\x1e\x85\u2028\u2029"):
        return None
    found = scored(old)
    if not found:
        return None
    best, at, end = found[0]
    have = text.splitlines()
    window = "\n".join(have[at:end])
    want = old.splitlines()
    if len(want) != end - at or not old.strip():
        return None
    same_lines = all(o.strip() == w.strip() for o, w in zip(want, have[at:end]))
    if not same_lines:
        if best < FUZZY:
            return None
        changed = 0
        for tag, i1, i2, j1, j2 in difflib.SequenceMatcher(None, old, window, autojunk=False).get_opcodes():
            if tag == "equal":
                continue
            a_part, b_part = old[i1:i2], window[j1:j2]
            if not a_part.strip() and not b_part.strip():
                continue
            if tag != "replace":
                return None
            changed += max(len(a_part.strip()), len(b_part.strip()))
        if changed > max(3, len(old) // 100):
            return None
    # Ambiguous when another, separate place is nearly as close.
    for r, i, e in found[1:]:
        if r >= 0.97 and (e <= at or i >= end):
            return None
    # Indentation drift: move the new text by the same amount as the old one was off.
    pairs = [(lead(o), lead(w)) for o, w in zip(want, have[at:end]) if o.strip()]
    adjusted = new
    if pairs and any(o != w for o, w in pairs):
        prefix = None
        if all(w.endswith(o) for o, w in pairs) and len({w[: len(w) - len(o)] for o, w in pairs}) == 1:
            prefix = pairs[0][1][: len(pairs[0][1]) - len(pairs[0][0])]
            adjusted = "\n".join(prefix + l if l.strip() else l for l in new.split("\n"))
        elif all(o.endswith(w) for o, w in pairs) and len({o[: len(o) - len(w)] for o, w in pairs}) == 1:
            prefix = pairs[0][0][: len(pairs[0][0]) - len(pairs[0][1])]
            if any(l.strip() and not l.startswith(prefix) for l in new.split("\n")):
                return None
            adjusted = "\n".join(l[len(prefix):] if l.strip() else l for l in new.split("\n"))
        elif path.endswith(".py"):
            return None
    diff = [l for l in difflib.unified_diff(want, have[at:end], "old (yours)", "file", n=0, lineterm="") if not l.startswith(("---", "+++", "@@"))]
    where = "line %d" % (at + 1) if end - at == 1 else "lines %d-%d" % (at + 1, end)
    report = {"at": where, "similar": round(best * 100, 1), "diff": "\n".join(diff[:20])}
    raw = text.split("\n")
    starts = [0]
    for l in raw:
        starts.append(starts[-1] + len(l) + 1)
    return starts[at], starts[end - 1] + len(raw[end - 1].rstrip("\r")), adjusted, report
lines, fuzzed = [], []
for n, e in enumerate(a["edits"], 1):
    count = text.count(e["old"])
    if count == 0:
        hit = fuzzy(e["old"], e["new"])
        if hit:
            start, stop, new, report = hit
            report["edit"] = n
            fuzzed.append(report)
            lines.append(text[:start].count("\n") + 1)
            text = text[:start] + new + text[stop:]
            continue
    if count != 1:
        hint = near(e["old"]) if count == 0 else ""
        out(error="Edit %d of %d: the old text was found %d times; give a snippet that appears exactly once%s. Nothing was changed." % (n, len(a["edits"]), count, hint))
    lines.append(text[: text.index(e["old"])].count("\n") + 1)
    text = text.replace(e["old"], e["new"], 1)
with open(path, "w", encoding="utf-8") as f:
    f.write(text)
if fuzzed:
    out(replaced=path, lines=lines, root=repo_of(path), fuzzy=fuzzed, note="Some old text did not match exactly; the near-identical text shown in fuzzy (diff: - your old, + the file) was replaced instead. Check those lines are what you meant.")
out(replaced=path, lines=lines, root=repo_of(path))
"#;

/// Files one batched view may show.
const MAX_VIEWS: usize = 10;

fn checked_path(path: &str) -> Result<&str, String> {
    let p = Path::new(path);
    if path.len() > 512
        || !(p.starts_with("/outputs") || p.starts_with("/tmp"))
        || p.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(
            "Give an absolute path inside your checkout under /outputs/work or /tmp".into(),
        );
    }
    Ok(path)
}

fn line_number(v: &Value, key: &str) -> Result<Option<u64>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(n) => n
            .as_u64()
            .filter(|n| *n >= 1)
            .map(Some)
            .ok_or(format!("{key} must be a line number from 1")),
    }
}

/// Fills in the operation the model left out: `paths` or a `symbol` mean view, a `pattern`
/// search, `edits` or `old` replace, and a lone `path` view.
pub fn normalize(v: &mut Value) {
    if v["operation"].as_str().is_some_and(|o| !o.is_empty()) || !v.is_object() {
        return;
    }
    let operation = if v.get("edits").is_some() || v.get("old").is_some() {
        "replace"
    } else if v.get("pattern").is_some() {
        "search"
    } else if v.get("content").is_some() {
        "create"
    } else if v.get("paths").is_some() || v.get("path").is_some() || v.get("symbol").is_some() {
        "view"
    } else {
        return;
    };
    v["operation"] = json!(operation);
}

/// Whether an edit call only reads.
pub fn reads(v: &Value) -> bool {
    matches!(v["operation"].as_str(), Some("view" | "search" | "outline"))
}

/// A view of several files at once: `paths`, each a path or {path, start, end}.
fn views(list: &[Value]) -> Result<Value, String> {
    if list.is_empty() || list.len() > MAX_VIEWS {
        return Err(format!("Give 1 to {MAX_VIEWS} paths"));
    }
    let views = list
        .iter()
        .map(|item| {
            let path = item.as_str().or(item["path"].as_str()).ok_or("Every entry of paths needs a path")?;
            let (start, end) = (line_number(item, "start")?, line_number(item, "end")?);
            if start.zip(end).is_some_and(|(s, e)| e < s) {
                return Err("end must not be before start".to_string());
            }
            Ok(json!({"path": checked_path(path)?, "start": start, "end": end, "symbol": symbol(item)?}))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(json!({"operation":"views","views":views}))
}

/// A definition name to view, from the outline (function, component, type, CSS selector).
fn symbol(v: &Value) -> Result<Option<String>, String> {
    match v.get("symbol") {
        None | Some(Value::Null) => Ok(None),
        Some(s) => s
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 200)
            .map(|s| Some(s.to_string()))
            .ok_or("symbol must be a definition name".into()),
    }
}

/// Checks the arguments and turns them into the script's request.
fn request(v: &Value) -> Result<Value, String> {
    let mut v = v.clone();
    normalize(&mut v);
    let v = &v;
    if v["operation"] == "view"
        && let Some(list) = v["paths"].as_array()
    {
        return views(list);
    }
    let path = checked_path(v["path"].as_str().ok_or("Missing path")?)?;
    if v["operation"] == "search" {
        let pattern = v["pattern"].as_str().filter(|p| !p.is_empty() && p.len() <= 500).ok_or("Give a pattern (a Python regular expression)")?;
        let context = v["context"].as_u64().unwrap_or(2).min(10);
        let limit = v["limit"].as_u64().unwrap_or(100).clamp(1, 300);
        return Ok(json!({"operation":"search","path":path,"pattern":pattern,"glob":v["glob"].as_str(),"context":context,"limit":limit,"ignore_case":v["ignore_case"].as_bool().unwrap_or(false)}));
    }
    let text = |key: &str| v[key].as_str().ok_or(format!("Missing {key}"));
    let operation = v["operation"].as_str().or(
        (v.get("edits").is_some() || v.get("old").is_some()).then_some("replace"),
    );
    let request = match operation {
        Some("view") => {
            let (start, end) = (line_number(v, "start")?, line_number(v, "end")?);
            if start.zip(end).is_some_and(|(s, e)| e < s) {
                return Err("end must not be before start".into());
            }
            json!({"operation":"view","path":path,"start":start,"end":end,"symbol":symbol(v)?})
        }
        Some("outline") => json!({"operation":"outline","path":path}),
        Some("replace") => json!({"operation":"replace","path":path,"edits":edits(v)?}),
        Some("create") => json!({"operation":"create","path":path,"content":text("content")?}),
        _ => return Err("Choose view, outline, search, replace or create".into()),
    };
    if request.to_string().len() > MAX_CONTENT {
        return Err("The edit is too large; split it into smaller replacements".into());
    }
    Ok(request)
}

/// The replacements of a replace: `edits` [{old, new}], or a single `old` and `new`.
fn edits(v: &Value) -> Result<Vec<Value>, String> {
    let list = match v.get("edits") {
        Some(list) => list.as_array().cloned().ok_or("edits must be a list")?,
        None => vec![json!({"old": v["old"], "new": v["new"]})],
    };
    if list.is_empty() || list.len() > 50 {
        return Err("Give 1 to 50 edits".into());
    }
    list.iter()
        .enumerate()
        .map(|(i, e)| {
            let old = e["old"].as_str().ok_or(format!("Edit {}: missing old", i + 1))?;
            let new = e["new"].as_str().ok_or(format!("Edit {}: missing new", i + 1))?;
            if old.is_empty() {
                return Err(format!("Edit {}: old must not be empty", i + 1));
            }
            Ok(json!({"old": old, "new": new}))
        })
        .collect()
}

/// The shell command that runs the script on a request.
fn command(request: &Value) -> String {
    format!(
        "python3 -c '{SCRIPT}' {}",
        STANDARD.encode(request.to_string())
    )
}

fn result(output: &str) -> Result<Value, String> {
    let output = output
        .strip_prefix("Exit: 0\n")
        .ok_or("The edit could not run in your computer")?;
    let v: Value =
        serde_json::from_str(output.trim()).map_err(|_| "The edit returned no result")?;
    match v["error"].as_str() {
        Some(e) => Err(e.into()),
        None => Ok(v),
    }
}

/// Output of a check kept in the result: its end, where errors are.
const CHECK_TAIL: usize = 6000;

fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The command a check runs: the owner's check command from the repository root.
pub fn check_command(root: &str, check: &str) -> String {
    format!("cd {} && {check}", quoted(root))
}

/// The end of a check's output, with its exit code.
pub fn check_result(out: &Value) -> Value {
    let text = out["output"].as_str().or(out["error"].as_str()).unwrap_or("");
    let (code, body) = match text.strip_prefix("Exit: ").and_then(|t| t.split_once('\n')) {
        Some((code, body)) => (code.trim().parse::<i64>().ok(), body),
        None => (None, text),
    };
    let total = body.chars().count();
    let tail: String = body.chars().skip(total.saturating_sub(CHECK_TAIL)).collect();
    json!({"exit": code, "passed": code == Some(0), "output": tail})
}

pub async fn run(app: &AppState, bot: &str, v: &Value) -> Result<Value, String> {
    let request = request(v)?;
    let out = crate::sandbox::execute(app, bot, &command(&request), 60).await?;
    result(out["output"].as_str().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(v: Value) -> Result<Value, String> {
        let out = std::process::Command::new("sh")
            .args(["-c", &command(&request(&v)?)])
            .output()
            .unwrap();
        result(&format!(
            "Exit: {}\n{}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout)
        ))
    }

    #[test]
    fn search_finds_matches_with_context_and_skips_dependencies() {
        let repo = format!("/tmp/zev-search-test-{}", crate::short_id());
        for d in [".git", "src", "node_modules/x"] {
            std::fs::create_dir_all(format!("{repo}/{d}")).unwrap();
        }
        std::fs::write(format!("{repo}/src/a.tsx"), "one\ntwo\nstatus === \"done\"\nfour\nfive\nsix\n").unwrap();
        std::fs::write(format!("{repo}/src/b.css"), "status done\n").unwrap();
        std::fs::write(format!("{repo}/node_modules/x/c.tsx"), "status === \"done\"\n").unwrap();
        let found = edit(json!({"operation":"search","path":repo,"pattern":"status === \"done\"","glob":"*.tsx","context":1})).unwrap();
        assert_eq!(found["matched_files"], 1);
        assert_eq!(found["files"][0]["text"], "     2  two\n     3: status === \"done\"\n     4  four");
        let all = edit(json!({"operation":"search","path":repo,"pattern":"STATUS","ignore_case":true,"context":0})).unwrap();
        assert_eq!(all["matched_files"], 2);
        assert!(edit(json!({"operation":"search","path":repo,"pattern":"("})).unwrap_err().contains("Invalid pattern"));
        assert!(edit(json!({"operation":"search","path":"/etc","pattern":"x"})).is_err());
        assert!(edit(json!({"operation":"view","path":repo})).unwrap_err().contains("folder"));
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn a_check_runs_from_the_repository_root_and_keeps_the_output_end() {
        assert_eq!(check_command("/outputs/work/it's", "npm test"), "cd '/outputs/work/it'\\''s' && npm test");
        let r = check_result(&json!({"output":"Exit: 2\nsrc/a.ts(3,1): error TS2304"}));
        assert_eq!((r["exit"].as_i64(), r["passed"].as_bool()), (Some(2), Some(false)));
        assert_eq!(r["output"], "src/a.ts(3,1): error TS2304");
        assert_eq!(check_result(&json!({"output":"Exit: 0\n"}))["passed"], true);
    }

    #[test]
    fn edits_stay_inside_a_checkout() {
        let repo = format!("/tmp/zev-edit-test-{}", crate::short_id());
        std::fs::create_dir_all(format!("{repo}/.git")).unwrap();
        std::fs::create_dir_all(format!("{repo}/src")).unwrap();
        let file = format!("{repo}/src/a.ts");
        std::fs::write(&file, "const a = 1;\nconst b = 'x';\nconst a2 = 1;\n").unwrap();
        let view = edit(json!({"operation":"view","path":file})).unwrap();
        assert_eq!(
            view["text"],
            "     1  const a = 1;\n     2  const b = 'x';\n     3  const a2 = 1;"
        );
        let replaced = edit(json!({"operation":"replace","path":file,"old":"const b = 'x';","new":"const b = \"it's\";"})).unwrap();
        assert_eq!(replaced["root"], repo.as_str());
        assert_eq!(replaced["lines"], json!([2]));
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("const b = \"it's\";")
        );
        assert!(
            edit(json!({"operation":"replace","path":file,"old":" = 1;","new":""}))
                .unwrap_err()
                .contains("2 times")
        );
        let new = format!("{repo}/src/new/b.ts");
        edit(json!({"operation":"create","path":new,"content":"export {};\n"})).unwrap();
        assert!(edit(json!({"operation":"create","path":new,"content":""})).is_err());
        let outside = format!("/tmp/zev-edit-outside-{}.ts", crate::short_id());
        std::fs::write(&outside, "x").unwrap();
        assert!(
            edit(json!({"operation":"view","path":outside}))
                .unwrap_err()
                .contains("only inside a git repository")
        );
        std::os::unix::fs::symlink("/etc", format!("{repo}/etc")).unwrap();
        assert!(edit(json!({"operation":"view","path":format!("{repo}/etc/hostname")})).is_err());
        assert!(request(&json!({"operation":"view","path":"/outputs/work/app-1/a.ts"})).is_ok());
        for bad in [
            "/etc/passwd",
            "relative.ts",
            "/tmp/../etc/passwd",
            "/outputs/../x",
        ] {
            assert!(
                edit(json!({"operation":"view","path":bad})).is_err(),
                "{bad}"
            );
        }
        std::fs::remove_file(outside).unwrap();
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn several_edits_apply_together_or_not_at_all() {
        let repo = format!("/tmp/zev-edit-test-{}", crate::short_id());
        std::fs::create_dir_all(format!("{repo}/.git")).unwrap();
        let file = format!("{repo}/a.css");
        let before = ".a { margin: 12px; }\n.b { color: red; }\n.c { outline: 2px; }\n";
        std::fs::write(&file, before).unwrap();
        let missing = edit(json!({"path":file,"edits":[
            {"old":".a { margin: 12px; }","new":".a { margin: 0; }"},
            {"old":".c { outline: 3px; }","new":""}
        ]}))
        .unwrap_err();
        assert!(missing.starts_with("Edit 2 of 2: the old text was found 0 times"), "{missing}");
        assert!(missing.contains("line 3"), "points at the nearest line: {missing}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "nothing written");
        let done = edit(json!({"path":file,"edits":[
            {"old":".a { margin: 12px; }","new":".a { margin: 0; }"},
            {"old":".c { outline: 2px; }","new":".c { outline: none; }"}
        ]}))
        .unwrap();
        assert_eq!(done["lines"], json!([1, 3]));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            ".a { margin: 0; }\n.b { color: red; }\n.c { outline: none; }\n"
        );
        let part = edit(json!({"operation":"view","path":file,"start":2,"end":3})).unwrap();
        assert_eq!(part["text"], "     2  .b { color: red; }\n     3  .c { outline: none; }");
        assert_eq!(part["lines"], 3);
        assert!(request(&json!({"operation":"view","path":file,"start":3,"end":2})).is_err());
        assert!(request(&json!({"operation":"view","path":file,"start":0})).is_err());
        assert!(request(&json!({"path":file,"edits":[]})).is_err());
        let other = format!("{repo}/b.css");
        std::fs::write(&other, "x\ny\nz\n").unwrap();
        let both = edit(json!({"operation":"view","paths":[file, {"path":other,"start":2,"end":2}, "/tmp/zev-not-a-checkout/x"]})).unwrap();
        assert_eq!(both["files"][0]["lines"], 3);
        assert_eq!(both["files"][1]["text"], "     2  y");
        assert!(both["files"][2]["error"].is_string(), "{both}");
        assert!(request(&json!({"operation":"view","paths":["/etc/passwd"]})).is_err());
        assert!(request(&json!({"operation":"view","paths":[]})).is_err());
        assert!(request(&json!({"path":file,"edits":[{"old":"","new":"x"}]})).is_err());
        std::fs::remove_dir_all(repo).unwrap();
    }

    fn component_file(repo: &str) -> String {
        let mut text = String::from("import React from \"react\";\n\nexport interface Theme {\n  id: string;\n}\n\n");
        text.push_str("export function ZevThemes({ themes }: { themes: Theme[] }) {\n  const [index, setIndex] = React.useState(0);\n  const next = () => setIndex(index + 1);\n");
        for i in 0..300 {
            text.push_str(&format!("  // line {i}\n"));
        }
        text.push_str("  return null;\n}\n\nexport const useThemeCards = (id: string) => {\n  return id;\n};\n\nfunction helper() {\n  if (true) {\n    return 1;\n  }\n}\n");
        for i in 0..200 {
            text.push_str(&format!("// tail {i}\n"));
        }
        let file = format!("{repo}/src/ZevThemes.tsx");
        std::fs::write(&file, text).unwrap();
        file
    }

    #[test]
    fn outline_lists_definitions_with_line_ranges_and_symbol_views_one() {
        let repo = format!("/tmp/zev-outline-test-{}", crate::short_id());
        std::fs::create_dir_all(format!("{repo}/.git")).unwrap();
        std::fs::create_dir_all(format!("{repo}/src")).unwrap();
        let file = component_file(&repo);
        let outline = edit(json!({"operation":"outline","path":file})).unwrap();
        let text = outline["outline"].as_str().unwrap();
        assert!(text.contains("type Theme"), "{text}");
        assert!(text.contains("     7-311    function ZevThemes"), "{text}");
        assert!(text.contains("     9-9      const next"), "{text}");
        assert!(text.contains("   317-321    function helper"), "{text}");
        assert!(text.contains("const next"), "nested definitions are listed: {text}");
        assert!(text.contains("const useThemeCards"), "{text}");
        assert!(text.contains("function helper"), "{text}");
        assert!(!text.contains(" if"), "control flow is not a definition: {text}");
        let one = edit(json!({"operation":"view","path":file,"symbol":"useThemeCards"})).unwrap();
        assert_eq!(one["text"], "   313  export const useThemeCards = (id: string) => {\n   314    return id;\n   315  };");
        assert!(edit(json!({"operation":"view","path":file,"symbol":"Missing"})).unwrap_err().contains("ZevThemes"));
        // A big file viewed whole: outline and the first lines, never the whole paste.
        let whole = edit(json!({"operation":"view","path":file})).unwrap();
        assert!(whole["lines"].as_u64().unwrap() > 400);
        assert!(whole["outline"].as_str().unwrap().contains("function ZevThemes"));
        assert_eq!(whole["text"].as_str().unwrap().lines().count(), 150);
        assert!(whole["note"].as_str().unwrap().contains("symbol"));
        let range = edit(json!({"operation":"view","path":file,"start":300,"end":302})).unwrap();
        assert_eq!(range["text"].as_str().unwrap().lines().count(), 3);
        let batch = edit(json!({"paths":[file, {"path":file,"start":1,"end":2}]})).unwrap();
        assert!(batch["files"][0]["outline"].is_string(), "paths without operation is a view");
        assert_eq!(batch["files"][1]["text"].as_str().unwrap().lines().count(), 2);
        let css = format!("{repo}/src/zev.css");
        std::fs::write(&css, ".zev-themes {\n  display: flex;\n}\n\n@media (max-width: 600px) {\n  .zev-themes {\n    display: block;\n  }\n}\n.card,\n.card--active { color: red; }\n").unwrap();
        let rules = edit(json!({"operation":"outline","path":css})).unwrap();
        assert_eq!(rules["outline"], "     1-3      rule .zev-themes\n     5-9      rule @media (max-width: 600px)\n    11-11     rule .card--active");
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn a_missed_replacement_shows_the_closest_text_to_copy() {
        let repo = format!("/tmp/zev-near-test-{}", crate::short_id());
        std::fs::create_dir_all(format!("{repo}/.git")).unwrap();
        let file = format!("{repo}/turn.ts");
        std::fs::write(&file, "a\nconst x = 1;\nif (t.status === \"done\") {\n  show(t);\n}\nz\n").unwrap();
        let miss = edit(json!({"path":file,"old":"if (t.status == \"done\") {\n  show(t)\n}","new":"x"})).unwrap_err();
        assert!(miss.contains("closest text is at lines 3-5"), "{miss}");
        assert!(miss.contains("     3  if (t.status === \"done\") {"), "{miss}");
        assert!(edit(json!({"path":file,"old":"qqqqqqqqqqqqqqqqqqqqq","new":"x"})).unwrap_err().contains("found 0 times"));
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn a_near_identical_snippet_is_replaced_with_a_diff_and_risky_ones_are_refused() {
        let repo = format!("/tmp/zev-fuzzy-test-{}", crate::short_id());
        std::fs::create_dir_all(format!("{repo}/.git")).unwrap();
        let file = format!("{repo}/PanelTabs.tsx");
        let close = "          <button type=\"button\" className=\"kb-page-tab-close\" aria-label={`Close ${tab.title} tab`} onClick={() => void context.close(tab.href)}><X size={12}/></button>";
        let body = format!("export function Tabs() {{\n  return (\n        <div>\n          <Link href={{tab.href}} prefetch={{false}} role=\"tab\" title={{tab.title}}>{{tab.title}}</Link>\n{close}\n        </div>\n  );\n}}\n");
        std::fs::write(&file, &body).unwrap();
        // Run 359: the model's copy differed by one character (X size={14} for {12}) at 99% similarity.
        let wrong = close.replace("size={12}", "size={14}");
        let done = edit(json!({"path":file,"edits":[{"old":"export function Tabs() {","new":"export function Tabs(): JSX.Element {"},{"old":wrong,"new":"          {pinned ? null : <button type=\"button\">x</button>}"}]})).unwrap();
        assert_eq!(done["fuzzy"][0]["edit"], 2);
        assert_eq!(done["fuzzy"][0]["at"], "line 5");
        assert!(done["fuzzy"][0]["diff"].as_str().unwrap().contains("-") && done["fuzzy"][0]["diff"].as_str().unwrap().contains("size={12}"), "{done}");
        let now = std::fs::read_to_string(&file).unwrap();
        assert!(now.contains("{pinned ? null :") && !now.contains("kb-page-tab-close") && now.contains("Tabs(): JSX.Element"), "{now}");
        assert!(now.contains("</Link>\n          {pinned") && now.ends_with("        </div>\n  );\n}\n"), "the rest of the file is untouched: {now}");

        // Indentation drift only: the new text moves by the same amount.
        std::fs::write(&file, "fn() {\n    if (a) {\n        go(a);\n    }\n}\n").unwrap();
        let shifted = edit(json!({"path":file,"old":"if (a) {\n    go(a);\n}","new":"if (a && b) {\n    go(a, b);\n}"})).unwrap();
        assert_eq!(shifted["fuzzy"][0]["at"], "lines 2-4");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn() {\n    if (a && b) {\n        go(a, b);\n    }\n}\n");

        // A real difference (=== against !==) on a short line is far below 99%: refused, file kept.
        std::fs::write(&file, "a\nif (t.status !== \"done\") {\n  show(t);\n}\nz\n").unwrap();
        let refused = edit(json!({"path":file,"old":"if (t.status === \"done\") {\n  show(t);\n}","new":"x"})).unwrap_err();
        assert!(refused.contains("found 0 times") && refused.contains("closest text"), "{refused}");
        // A snippet that is only part of a line never swallows the rest of it.
        std::fs::write(&file, "const value = computeSomethingRatherLong(alpha, beta, gamma, delta, epsilon, zeta, eta);\n").unwrap();
        assert!(edit(json!({"path":file,"old":"computeSomethingRatherLong(alpha, beta, gamma, delta, epsilon, zeta, eta);","new":"x;"})).is_ok(), "exact substring still works");
        std::fs::write(&file, "const value = computeSomethingRatherLong(alpha, beta, gamma, delta, epsilon, zeta, eta);\n").unwrap();
        assert!(edit(json!({"path":file,"old":"value = computeSomethingRatherLong(alpha, beta, gamma, delta, epsilon, zeta, eta)","new":"x"})).is_ok());
        let partial = "computeSomethingRatherLong(alpha, beta, gamma, delta, epsilon, zeta, eta); // ok";
        std::fs::write(&file, "const value = computeSomethingRatherLong(alpha, beta, gamma, delta, epsilon, zeta, eta);\n").unwrap();
        assert!(edit(json!({"path":file,"old":partial,"new":"x"})).is_err(), "a missing prefix is not a tiny difference");
        assert!(std::fs::read_to_string(&file).unwrap().starts_with("const value"));
        // Two places almost the same: ambiguous, refused.
        let line = "          <button type=\"button\" className=\"kb-tab-close\" aria-label=\"Close tab\" onClick={() => close(tab.href)}>x</button>";
        std::fs::write(&file, format!("{line}\nmiddle\n{line}\n")).unwrap();
        assert!(edit(json!({"path":file,"old":line.replace("Close tab", "Close tob"),"new":"y"})).is_err());
        // Python: indentation that does not shift uniformly is refused.
        let py = format!("{repo}/x.py");
        std::fs::write(&py, "def f():\n    if a:\n        return 1\n").unwrap();
        assert!(edit(json!({"path":py,"old":"      if a:\n        return 1","new":"      if b:\n        return 2"})).is_err());
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn a_missing_operation_is_inferred() {
        let mut v = json!({"paths":["/outputs/work/a/x.ts"]});
        normalize(&mut v);
        assert_eq!(v["operation"], "view");
        for (args, op) in [
            (json!({"path":"/outputs/a.ts"}), "view"),
            (json!({"path":"/outputs/a.ts","symbol":"Zev"}), "view"),
            (json!({"path":"/outputs/a","pattern":"x"}), "search"),
            (json!({"path":"/outputs/a.ts","old":"a","new":"b"}), "replace"),
            (json!({"path":"/outputs/a.ts","content":"x"}), "create"),
        ] {
            let mut a = args.clone();
            normalize(&mut a);
            assert_eq!(a["operation"], op, "{args}");
        }
        let mut kept = json!({"operation":"search","path":"/outputs/a","pattern":"x"});
        normalize(&mut kept);
        assert_eq!(kept["operation"], "search");
        assert!(reads(&json!({"operation":"outline"})));
        assert!(!reads(&json!({"operation":"replace"})));
    }
}
