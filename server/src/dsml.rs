//! Tool-call markup some models (DeepSeek through some gateways) write as plain text instead of
//! using the tool-calling format: `<｜DSML｜ invoke name="shell">` blocks, or `<｜tool▁calls▁begin｜>`.
//! It is turned back into real tool calls, stripped from text and never shown to the owner.
use serde_json::{Map, Value, json};

const MARKERS: &[&str] = &["｜DSML｜", "<｜tool▁calls", "<｜tool▁call", "<tool_call>", "<function_calls>"];

/// Whether a text carries tool-call markup.
pub fn has_markup(text: &str) -> bool {
    MARKERS.iter().any(|m| text.contains(m))
}

/// The text before the first marker, trimmed: what is safe to show.
pub fn strip(text: &str) -> String {
    let cut = MARKERS
        .iter()
        .filter_map(|m| text.find(m))
        .min()
        .map(|i| text[..i].rfind('<').filter(|j| i - j <= 2).unwrap_or(i))
        .unwrap_or(text.len());
    text[..cut].trim().to_string()
}

/// The value of attribute `name="..."` in a tag's text.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let start = tag.find(&key)? + key.len();
    let end = tag[start..].find('"')? + start;
    Some(&tag[start..end])
}

/// A parameter's value: JSON when it is marked string="false" and parses, else the text.
fn value(raw: &str, string: bool) -> Value {
    let raw = raw.trim_matches('\n');
    if !string && let Ok(v) = serde_json::from_str::<Value>(raw.trim()) {
        return v;
    }
    json!(raw)
}

/// Parameters from DSML text: `<｜DSML｜ parameter name="k" string="true">v</｜DSML｜ parameter>`.
/// A missing closing tag ends the value at the next tag or the end.
fn parameters(body: &str) -> Map<String, Value> {
    let mut args = Map::new();
    let open = "<｜DSML｜ parameter";
    let mut rest = body;
    while let Some(at) = rest.find(open) {
        rest = &rest[at + open.len()..];
        let Some(close) = rest.find('>') else { break };
        let tag = &rest[..close];
        let Some(name) = attribute(tag, "name") else { break };
        let string = attribute(tag, "string") != Some("false");
        let after = &rest[close + 1..];
        let end = after.find("</｜DSML｜").or_else(|| after.find("<｜DSML｜")).unwrap_or(after.len());
        args.insert(name.to_string(), value(&after[..end], string));
        rest = &after[end..];
    }
    args
}

/// Tool calls written as DSML text, in order. Calls whose name is missing are dropped.
fn dsml_calls(text: &str) -> Vec<(String, Map<String, Value>)> {
    let open = "<｜DSML｜ invoke";
    let mut calls = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(open) {
        rest = &rest[at + open.len()..];
        let Some(close) = rest.find('>') else { break };
        let name = attribute(&rest[..close], "name").map(str::to_string);
        let body = &rest[close + 1..];
        let end = body.find("</｜DSML｜ invoke").or_else(|| body.find(open)).unwrap_or(body.len());
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            calls.push((name, parameters(&body[..end])));
        }
        rest = &body[end..];
    }
    calls
}

/// Older DeepSeek markup: `<｜tool▁call▁begin｜>function<｜tool▁sep｜>name\n```json\n{..}\n```<｜tool▁call▁end｜>`.
fn sep_calls(text: &str) -> Vec<(String, Map<String, Value>)> {
    let mut calls = Vec::new();
    for part in text.split("<｜tool▁call▁begin｜>").skip(1) {
        let part = part.split("<｜tool▁call▁end｜>").next().unwrap_or(part);
        let Some((_, rest)) = part.split_once("<｜tool▁sep｜>") else { continue };
        let (name, args) = rest.split_once('\n').unwrap_or((rest, "{}"));
        let args = args.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(args) {
            calls.push((name.trim().to_string(), map));
        }
    }
    calls
}

/// Repairs a model reply in place: tool-call markup in its text becomes real tool calls (after
/// any it already had) and leaves the text. Returns how many calls were recovered; when markup
/// was found but nothing could be parsed, the markup is still removed from the text.
pub fn repair(message: &mut Value) -> usize {
    let Some(text) = message["content"].as_str().map(str::to_string) else { return 0 };
    if !has_markup(&text) {
        return 0;
    }
    let mut found = dsml_calls(&text);
    found.extend(sep_calls(&text));
    let mut calls = message["tool_calls"].as_array().cloned().unwrap_or_default();
    let first = calls.len();
    for (i, (name, args)) in found.iter().enumerate() {
        calls.push(json!({"id":format!("dsml_{}_{}", crate::short_id(), first + i),"type":"function","function":{"name":name,"arguments":Value::Object(args.clone()).to_string()}}));
    }
    message["content"] = json!(strip(&text));
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    found.len()
}

/// Repairs arguments a gateway broke by leaking markup into a value, e.g. operation
/// `search">\n<｜DSML｜ parameter name="path" string="true">/outputs/x`. The value is cut at the
/// leak and the leaked parameters are added. Returns whether anything changed.
pub fn repair_arguments(args: &mut Value) -> bool {
    let Some(map) = args.as_object_mut() else { return false };
    let mut extra = Map::new();
    let mut changed = false;
    for (_, v) in map.iter_mut() {
        let Some(text) = v.as_str() else { continue };
        if !has_markup(text) {
            continue;
        }
        changed = true;
        let head = text.find("<｜").map_or(text, |i| &text[..i]);
        let head = head.trim_end().trim_end_matches('>').trim_end_matches('"');
        extra.extend(parameters(text));
        *v = json!(head);
    }
    for (k, v) in extra {
        map.entry(k).or_insert(v);
    }
    map.retain(|k, _| !has_markup(k));
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMMARY_303: &str = "\n\n<｜DSML｜ calls>\n<｜DSML｜ invoke name=\"edit\">\n<｜DSML｜ parameter name=\"operation\" string=\"true\">view</｜DSML｜ parameter>\n<｜DSML｜ parameter name=\"paths\" string=\"false\">[{\"path\": \"/outputs/work/Acme/dashboard/src/components/zev/ZevThemes.tsx\"}]</｜DSML｜ parameter>\n</｜DSML｜ invoke>\n<｜DSML｜ invoke name=\"shell\">\n<｜DSML｜ parameter name=\"command\" string=\"true\">cd /outputs/work/Acme && ls scripts/ | grep -i zev</｜DSML｜ parameter>\n</｜DSML｜ invoke>\n</｜DSML｜ calls>";

    #[test]
    fn dsml_text_from_run_303_becomes_tool_calls_and_leaves_the_text() {
        let mut m = json!({"role":"assistant","content":format!("Ab dekhta hoon.{SUMMARY_303}")});
        assert_eq!(repair(&mut m), 2);
        assert_eq!(m["content"], "Ab dekhta hoon.");
        let calls = m["tool_calls"].as_array().unwrap();
        assert_eq!(calls[0]["function"]["name"], "edit");
        let a: Value = serde_json::from_str(calls[0]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(a["operation"], "view");
        assert_eq!(a["paths"][0]["path"], "/outputs/work/Acme/dashboard/src/components/zev/ZevThemes.tsx");
        let b: Value = serde_json::from_str(calls[1]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(b["command"], "cd /outputs/work/Acme && ls scripts/ | grep -i zev");
        assert!(!has_markup(m.to_string().split("tool_calls").next().unwrap()));
    }

    #[test]
    fn plain_text_is_untouched_and_unparsable_markup_is_still_hidden() {
        let mut m = json!({"content":"Ho gaya: 3 files theek."});
        assert_eq!(repair(&mut m), 0);
        assert_eq!(m["content"], "Ho gaya: 3 files theek.");
        let mut broken = json!({"content":"Theek hai <｜DSML｜ calls> garbage"});
        assert_eq!(repair(&mut broken), 0);
        assert_eq!(broken["content"], "Theek hai");
        assert!(broken.get("tool_calls").is_none());
        assert_eq!(strip("<｜tool▁calls▁begin｜>x"), "");
    }

    #[test]
    fn older_separator_markup_is_parsed() {
        let mut m = json!({"content":"<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>shell\n```json\n{\"command\":\"ls\"}\n```<｜tool▁call▁end｜><｜tool▁calls▁end｜>"});
        assert_eq!(repair(&mut m), 1);
        assert_eq!(m["tool_calls"][0]["function"]["name"], "shell");
        assert_eq!(m["content"], "");
    }

    #[test]
    fn arguments_with_leaked_markup_from_run_300_are_repaired() {
        let mut a = json!({"operation":"search\">\n<｜DSML｜ parameter name=\"path\" string=\"true\">/outputs/work/Acme/shared/prisma"});
        assert!(repair_arguments(&mut a));
        assert_eq!(a, json!({"operation":"search","path":"/outputs/work/Acme/shared/prisma"}));
        let mut ok = json!({"operation":"view","path":"/outputs/a.ts"});
        assert!(!repair_arguments(&mut ok));
    }
}
