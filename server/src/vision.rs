//! Images for vision-capable models, sent as OpenAI-style `image_url` content parts.
//! `ZEV_VISION=off`, CLI model connections and providers that reject images get a text note instead.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// Largest image sent to the model.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;
/// Images kept in the model context; older ones are replaced by a note. Two fit a screenshot
/// next to its reference design.
pub const KEEP_RECENT: usize = 2;
/// Max images kept in the current unanswered turn (supports batched view_image QA frames).
pub const MAX_BATCH_IMAGES: usize = 8;
/// Batch threshold: only prune answered images once this many active images accumulate,
/// avoiding per-turn mutations that invalidate the provider's prompt cache.
pub const PRUNE_BATCH_IMAGES: usize = 6;
/// Emergency image cap: only prune outside compaction if this many active images accumulate.
pub const PRUNE_EMERGENCY_IMAGES: usize = 12;
/// Approximate context-budget weight (in characters) counted per active image.
pub const IMAGE_BUDGET_CHARS: usize = 6_000;
const OMITTED: &str = "[image not shown: this model connection does not accept images]";
pub(crate) const PRUNED: &str = "[earlier image removed to save context]";

fn rejected_models() -> &'static Mutex<HashSet<String>> {
    static REJECTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    REJECTED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Whether vision is enabled globally via environment (ZEV_VISION != "off").
pub fn enabled() -> bool {
    crate::env("ZEV_VISION", "on") != "off"
}

/// Whether vision is enabled for a specific provider/model id.
/// A non-vision model rejecting images only disables vision for that model, never globally.
pub fn enabled_for(model_id: &str) -> bool {
    enabled() && !rejected_models().lock().unwrap_or_else(|e| e.into_inner()).contains(model_id)
}

/// The provider refused a request carrying images for this specific provider/model:
/// send text notes for that model only without affecting other vision-capable models.
pub fn disable_for(model_id: &str) {
    if !model_id.is_empty() {
        rejected_models().lock().unwrap_or_else(|e| e.into_inner()).insert(model_id.to_string());
    }
}

#[cfg(test)]
pub fn reset_disabled_for_test() {
    rejected_models().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn media_type(path: &str) -> Option<&'static str> {
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

pub fn part(media_type: &str, bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > MAX_BYTES {
        return Err("Image is larger than 5 MiB".into());
    }
    Ok(
        json!({"type":"image_url","image_url":{"url":format!("data:{media_type};base64,{}", STANDARD.encode(bytes))}}),
    )
}

/// A user message with text and images; plain text when there are no images.
pub fn message(text: &str, images: Vec<Value>) -> Value {
    if images.is_empty() {
        return json!({"role":"user","content":text});
    }
    let mut content = vec![json!({"type":"text","text":text})];
    content.extend(images);
    json!({"role":"user","content":content})
}

/// Image paths listed by the chat composer under "Attached workspace files:".
pub fn attached_images(prompt: &str) -> Vec<String> {
    prompt
        .split_once("Attached workspace files:\n")
        .map_or("", |(_, list)| list)
        .lines()
        .filter_map(|line| serde_json::from_str::<String>(line).ok())
        .filter(|path| media_type(path).is_some())
        .collect()
}

fn is_image(part: &Value) -> bool {
    part["type"] == "image_url"
}

pub fn has_images(history: &[Value]) -> bool {
    history.iter().any(|m| {
        m["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(is_image))
    })
}

/// Characters of image data in a message, which the context budget does not count.
pub fn image_chars(message: &Value) -> usize {
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["image_url"]["url"].as_str())
        .map(str::len)
        .sum()
}

/// Number of active `image_url` parts in a single message.
pub fn image_count(message: &Value) -> usize {
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| is_image(p))
        .count()
}

/// Total active `image_url` parts across the conversation history.
pub fn total_images(history: &[Value]) -> usize {
    history.iter().map(image_count).sum()
}

/// Cache-preserving image pruning: leaves history untouched until at least
/// `PRUNE_BATCH_IMAGES` active images accumulate, then prunes answered images in one batch.
/// Returns the number of images pruned.
pub fn prune_if_batch(history: &mut [Value]) -> usize {
    let before = total_images(history);
    if before < PRUNE_BATCH_IMAGES {
        return 0;
    }
    prune_answered(history);
    before.saturating_sub(total_images(history))
}

/// Emergency image pruning when under text budget: only prunes once at least
/// `PRUNE_EMERGENCY_IMAGES` active images accumulate, avoiding mid-window cache busts.
pub fn prune_if_emergency(history: &mut [Value]) -> usize {
    let before = total_images(history);
    if before < PRUNE_EMERGENCY_IMAGES {
        return 0;
    }
    prune_answered(history);
    before.saturating_sub(total_images(history))
}

/// Replaces every image with a note and turns multi-part content back into text.
pub fn strip(history: &mut [Value]) {
    for m in history {
        let Some(parts) = m["content"].as_array() else {
            continue;
        };
        let text = parts
            .iter()
            .map(|p| {
                if is_image(p) {
                    OMITTED
                } else {
                    p["text"].as_str().unwrap_or("")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        m["content"] = json!(text);
    }
}

/// Prunes any image from turns that the model has already answered (an assistant message
/// appears after it), and keeps at most KEEP_RECENT images in the current unanswered tail.
/// Prevents 100k+ token bloat during long visual/video QA runs with hundreds of view_image calls.
pub fn prune_answered(history: &mut [Value]) {
    let last_assistant = history
        .iter()
        .rposition(|m| m["role"].as_str() == Some("assistant"));
    if let Some(cut) = last_assistant {
        for m in history[..cut].iter_mut() {
            for p in m["content"].as_array_mut().into_iter().flatten() {
                if is_image(p) {
                    *p = json!({"type":"text","text":PRUNED});
                }
            }
        }
    }
    prune_to(history, MAX_BATCH_IMAGES);
}

/// Keeps the most recent images and replaces older ones with a note.
pub fn prune(history: &mut [Value]) {
    prune_to(history, KEEP_RECENT);
}

fn prune_to(history: &mut [Value], keep: usize) {
    let mut seen = 0;
    for m in history.iter_mut().rev() {
        for p in m["content"].as_array_mut().into_iter().flatten().rev() {
            if is_image(p) {
                seen += 1;
                if seen > keep {
                    *p = json!({"type":"text","text":PRUNED});
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> Value {
        part("image/png", b"png").unwrap()
    }

    #[test]
    fn images_become_data_url_parts() {
        assert_eq!(image()["image_url"]["url"], "data:image/png;base64,cG5n");
        assert!(part("image/png", &vec![0; MAX_BYTES + 1]).is_err());
        assert_eq!(message("hi", vec![]), json!({"role":"user","content":"hi"}));
        let m = message("look", vec![image()]);
        assert_eq!(m["content"][0]["text"], "look");
        assert!(has_images(&[m.clone()]));
        assert_eq!(image_chars(&m), "data:image/png;base64,cG5n".len());
    }

    #[test]
    fn only_attached_image_files_are_picked() {
        let prompt = "Fix this\nAttached workspace files:\n\".zev-files/b/sent/1/shot.PNG\"\n\".zev-files/b/sent/2/notes.txt\"";
        assert_eq!(
            attached_images(prompt),
            vec![".zev-files/b/sent/1/shot.PNG"]
        );
        assert!(attached_images("no files \"a.png\"").is_empty());
        assert_eq!(media_type("a.jpeg"), Some("image/jpeg"));
        assert_eq!(media_type("png"), None);
    }

    #[test]
    fn strip_and_prune_keep_the_text() {
        let mut history: Vec<Value> = (0..6)
            .map(|i| message(&format!("m{i}"), vec![image()]))
            .collect();
        prune(&mut history);
        assert_eq!(history[3]["content"][1]["text"], PRUNED);
        assert!(is_image(&history[4]["content"][1]));
        strip(&mut history);
        assert_eq!(history[5]["content"], format!("m5\n{OMITTED}"));
        assert!(!has_images(&history));
    }

    #[test]
    fn prune_if_batch_preserves_prefix_until_threshold() {
        let mut history: Vec<Value> = vec![
            message("shot 1", vec![image()]),
            json!({"role":"assistant","content":"ok 1"}),
            message("shot 2", vec![image()]),
            json!({"role":"assistant","content":"ok 2"}),
            message("shot 3", vec![image()]),
        ];
        // Under PRUNE_BATCH_IMAGES (6), prefix stays untouched so prompt cache is preserved.
        assert_eq!(prune_if_batch(&mut history), 0);
        assert_eq!(total_images(&history), 3);

        // Once 6 images accumulate, batch prune removes older answered images in one shot.
        history.push(json!({"role":"assistant","content":"ok 3"}));
        history.push(message("shot 4", vec![image()]));
        history.push(json!({"role":"assistant","content":"ok 4"}));
        history.push(message("shot 5", vec![image()]));
        history.push(json!({"role":"assistant","content":"ok 5"}));
        history.push(message("shot 6", vec![image()]));
        assert_eq!(total_images(&history), 6);
        let pruned = prune_if_batch(&mut history);
        assert_eq!(pruned, 5);
        assert_eq!(total_images(&history), 1);
    }

    #[test]
    fn disabling_vision_for_one_model_never_disables_other_models() {
        reset_disabled_for_test();
        assert!(enabled_for("deepseek/deepseek-chat"));
        assert!(enabled_for("openai/gpt-4.1"));
        disable_for("deepseek/deepseek-chat");
        assert!(!enabled_for("deepseek/deepseek-chat"));
        assert!(enabled_for("openai/gpt-4.1"), "other models must remain vision-capable");
        assert!(enabled(), "global env toggle must remain intact");
        reset_disabled_for_test();
    }
}
