//! Website content for the owner's own sites: an article checker (AI-slop phrases and SEO
//! structure), WebP image preparation with SEO file names, and publishing through each site's
//! scoped content API. Site addresses and tokens live in `<data>/content-sites.json`
//! (see `sites`) and never reach the model.
use crate::{AppState, db::Bot};
use serde_json::{Value, json};
use std::time::Duration;

/// Phrases that mark machine-written text. Any hit fails the check.
pub const BANNED: &[&str] = &[
    "in today's world", "in today's fast-paced", "in today's digital", "in this era", "in the digital age", "in the ever-evolving",
    "ever-changing landscape", "ever-evolving landscape", "landscape of", "navigate the complexities", "navigating the complexities",
    "delve", "delves", "delving", "dive deep", "deep dive", "dive into", "unlock the power", "unlock the potential", "unleash", "harness the power",
    "game-changer", "game changer", "revolutionize", "revolutionise", "seamless", "seamlessly", "robust solution", "cutting-edge",
    "elevate your", "empower", "empowers", "empowering", "embark on", "tapestry", "testament to", "realm of", "look no further",
    "it's important to note", "it is important to note", "it is worth noting", "it's worth noting", "in conclusion", "to sum up",
    "at the end of the day", "when it comes to", "plays a crucial role", "crucial", "pivotal", "paramount", "myriad", "plethora",
    "a wide range of", "foster", "fostering", "leverage", "leveraging", "boasts", "nestled", "bustling", "vibrant",
    "comprehensive guide", "ultimate guide", "stands out", "top-notch", "let's explore", "buckle up", "picture this",
    "imagine a world", "the world of", "more than just", "rest assured", "transformative", "synergy", "holistic",
    "actionable insights", "streamline", "streamlines", "unparalleled", "in the realm", "elevate", "supercharge",
];
const IMAGE_EXEMPT: &[&str] = &["faq", "frequently asked", "conclusion", "final thoughts", "summary", "wrapping up", "key takeaways"];
const MAX_IMAGE: usize = 20 * 1024 * 1024;

pub fn tool() -> Value {
    json!({"type":"function","function":{"name":"content","description":format!("Articles and images for the owner's own websites: {}. lint checks article HTML (source: a relative /outputs path, or path in /workspace) for AI-slop phrases and the SEO rules: keyword in the first paragraph, a direct answer in the first 2 paragraphs, a WebP image with alt text right above every H2 except FAQ and Conclusion. prepare_image turns a downloaded PNG/JPEG/WebP (source or path) into a WebP with an SEO file name (name: e.g. online-store-setup-guide) in /outputs/images, resized to width (default 1200) and kept under max_kb (default 150; featured 200). upload_image sends a prepared WebP to the site's media library with alt and returns its URL. save creates (no id) or updates (id) a post from post fields and the article HTML; it runs lint first and refuses to publish when lint fails. get and list read posts. Every call is logged.", crate::sites::listed()),"parameters":{"type":"object","properties":{
        "operation":{"type":"string","enum":["lint","prepare_image","upload_image","save","get","list"]},
        "site":crate::sites::schema(&[]),
        "source":{"type":"string","description":"Relative /outputs path of the file."},
        "path":{"type":"string","description":"Relative /workspace path of the file (instead of source)."},
        "keyword":{"type":"string","description":"Focus keyword."},
        "name":{"type":"string","description":"SEO file name without extension: lowercase words joined by hyphens."},
        "alt":{"type":"string","description":"Literal image description, up to 125 characters."},
        "width":{"type":"integer","minimum":320,"maximum":2400},
        "max_kb":{"type":"integer","minimum":40,"maximum":400},
        "id":{"type":"string"},
        "query":{"type":"string"},
        "post":{"type":"object","description":"title, slug, excerpt, metaTitle, metaDescription, focusKeyword, featuredImage (URL from upload_image), featuredAlt, category, tags (list), author, published (true publishes now). Only for a website that schedules posts itself: status (draft, scheduled or published) with scheduledAt (ISO time with zone) makes the website publish it at that time."}
    },"required":["operation"],"additionalProperties":false}}})
}

/// One line for logs and approval cards, without the article body.
pub fn describe(v: &Value) -> String {
    let mut v = v.clone();
    if let Some(post) = v.get_mut("post").and_then(Value::as_object_mut) {
        post.remove("html");
    }
    v.to_string().chars().take(600).collect()
}

pub async fn run(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    match v["operation"].as_str().unwrap_or("") {
        "lint" => {
            let html = article(app, bot, v)?;
            Ok(lint_for_site(
                &html,
                v["keyword"].as_str().or(v["post"]["focusKeyword"].as_str()).unwrap_or(""),
                v["site"].as_str(),
            ))
        }
        "prepare_image" => prepare_image(app, bot, v).await,
        "upload_image" => {
            let site = Site::load(v)?;
            let (name, scratch) = named(v)?;
            if !name.ends_with(".webp") {
                return Err("Upload a WebP made with prepare_image".into());
            }
            let alt = v["alt"].as_str().map(str::trim).filter(|a| !a.is_empty()).ok_or("Give alt text for the image")?;
            if alt.chars().count() > 125 {
                return Err("Keep alt text to 125 characters".into());
            }
            let _ = crate::storage::ensure_named_local(app, &bot.id, name, scratch).await;
            let _ = crate::storage::ensure_named_local(app, &bot.id, name, scratch).await;
    let bytes = crate::broker_files::read_named(app, &bot.id, name, scratch)?;
            let file = name.rsplit('/').next().unwrap_or(name);
            let seo = file.trim_end_matches(".webp");
            site.upload(file, &bytes, seo, alt).await
        }
        "save" => {
            let site = Site::load(v)?;
            let mut post = v["post"].as_object().cloned().ok_or("Give post fields")?;
            if v["source"].is_string() || v["path"].is_string() {
                let html = article(app, bot, v)?;
                post.insert("html".into(), json!(html));
            }
            // A scheduled post goes live by itself later, so it meets the same bar as publishing.
            let publish = post.get("published") == Some(&json!(true))
                || post.get("status").and_then(Value::as_str).is_some_and(|s| s != "draft");
            if let Some(html) = post.get("html").and_then(Value::as_str) {
                let sanitized = enforce_external_nofollow(html, &site.name);
                post.insert("html".into(), json!(sanitized));
                let keyword = post.get("focusKeyword").and_then(Value::as_str).unwrap_or("");
                let report = lint_for_site(&sanitized, keyword, Some(&site.name));
                if publish && report["pass"] != true {
                    return Ok(json!({"saved": false, "error": "Lint failed: fix the hard problems, then save again.", "lint": report}));
                }
                if publish {
                    let featured = post.get("featuredImage").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
                    let alt = post.get("featuredAlt").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
                    if !featured || !alt {
                        return Ok(json!({"saved": false, "error": "Publishing needs featuredImage and featuredAlt.", "lint": report}));
                    }
                }
                let mut result = site.save(v["id"].as_str(), &Value::Object(post)).await?;
                result["lint"] = report;
                return Ok(result);
            }
            if v["id"].as_str().is_none() {
                return Err("A new post needs the article HTML (source or path)".into());
            }
            site.save(v["id"].as_str(), &Value::Object(post)).await
        }
        "get" => Site::load(v)?.get(v["id"].as_str().ok_or("Give the post id")?).await,
        "list" => Site::load(v)?.list(v["query"].as_str().unwrap_or("")).await,
        _ => Err("Choose lint, prepare_image, upload_image, save, get or list".into()),
    }
}

fn named(v: &Value) -> Result<(&str, bool), String> {
    match (v["path"].as_str(), v["source"].as_str()) {
        (Some(path), None) => Ok((path, false)),
        (None, Some(source)) => Ok((source, true)),
        _ => Err("Give either path or source".into()),
    }
}

fn article(app: &AppState, bot: &Bot, v: &Value) -> Result<String, String> {
    let (name, scratch) = named(v)?;
    String::from_utf8(crate::broker_files::read_named(app, &bot.id, name, scratch)?).map_err(|_| "The article must be UTF-8 HTML".into())
}

/// `my-online-store` stays; anything else becomes lowercase words joined by hyphens.
pub fn seo_name(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.trim().trim_end_matches(".webp").chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(90).collect::<String>().trim_matches('-').to_string()
}

async fn prepare_image(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    let (name, scratch) = named(v)?;
    let seo = seo_name(v["name"].as_str().ok_or("Give the SEO file name")?);
    if seo.len() < 3 {
        return Err("Give a descriptive SEO file name".into());
    }
    let bytes = crate::broker_files::read_named(app, &bot.id, name, scratch)?;
    if bytes.len() > MAX_IMAGE {
        return Err("The image is larger than 20 MiB".into());
    }
    let width = v["width"].as_u64().unwrap_or(1200).clamp(320, 2400);
    let max = v["max_kb"].as_u64().unwrap_or(150).clamp(40, 400) as usize * 1024;
    let dir = app.cfg.data_dir.join("tmp-images").join(crate::short_id());
    tokio::fs::create_dir_all(&dir).await.map_err(|_| "Cannot prepare the image")?;
    let input = dir.join("input");
    tokio::fs::write(&input, &bytes).await.map_err(|_| "Cannot prepare the image")?;
    let mut result = Err("ffmpeg could not convert this image".to_string());
    for quality in [82u32, 74, 66, 58, 50, 42] {
        let output = dir.join(format!("q{quality}.webp"));
        let mut c = tokio::process::Command::new("ffmpeg");
        c.env_clear().env("PATH", "/usr/bin:/bin").args(["-hide_banner", "-loglevel", "error", "-y", "-i"]).arg(&input).args([
            "-frames:v", "1", "-vf", &format!("scale='min({width},iw)':-2"), "-c:v", "libwebp", "-quality", &quality.to_string(),
            "-compression_level", "6", "-map_metadata", "-1",
        ]).arg(&output);
        let ok = crate::broker::captured(c, 60).await.is_ok_and(|s| s.starts_with("Exit: 0"));
        let Ok(webp) = tokio::fs::read(&output).await.map_err(|_| ()) else { continue };
        if !ok || webp.is_empty() {
            continue;
        }
        let fits = webp.len() <= max;
        result = Ok((webp, quality));
        if fits {
            break;
        }
    }
    let _ = tokio::fs::remove_dir_all(&dir).await;
    let (webp, quality) = result?;
    let mut file = format!("images/{seo}.webp");
    let mut n = 2;
    while crate::broker_files::read_named(app, &bot.id, &file, true).is_ok() {
        file = format!("images/{seo}-{n}.webp");
        n += 1;
    }
    crate::broker_files::save_scratch(app, &bot.id, &file, &webp)?;
    let (w, h) = webp_size(&webp).unwrap_or((0, 0));
    Ok(json!({"saved": format!("/outputs/{file}"), "source": file, "bytes": webp.len(), "kb": webp.len() / 1024, "width": w, "height": h, "quality": quality, "fits": webp.len() <= max}))
}

/// Width and height from a WebP header (VP8, VP8L or VP8X).
fn webp_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 30 || &b[0..4] != b"RIFF" || &b[8..12] != b"WEBP" {
        return None;
    }
    let le24 = |i: usize| u32::from(b[i]) | u32::from(b[i + 1]) << 8 | u32::from(b[i + 2]) << 16;
    match &b[12..16] {
        b"VP8X" => Some((le24(24) + 1, le24(27) + 1)),
        b"VP8L" => {
            let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8 " => Some((u32::from(u16::from_le_bytes([b[26], b[27]]) & 0x3fff), u32::from(u16::from_le_bytes([b[28], b[29]]) & 0x3fff))),
        _ => None,
    }
}

struct Site {
    api: String,
    token: String,
    name: String,
}

impl Site {
    fn load(v: &Value) -> Result<Site, String> {
        let site = crate::sites::find(v["site"].as_str().unwrap_or("")).ok_or_else(|| format!("Give a connected website: {}", crate::sites::listed()))?;
        if !site.api.starts_with("https://") || site.token.is_empty() {
            return Err("This site has no content connection".into());
        }
        Ok(Site { api: site.api, token: site.token, name: site.id })
    }
    fn client() -> Result<reqwest::Client, String> {
        reqwest::Client::builder().timeout(Duration::from_secs(90)).build().map_err(|_| "HTTP client unavailable".into())
    }
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value, String> {
        let r = request.bearer_auth(&self.token).send().await.map_err(|_| format!("{} did not answer", self.name))?;
        let status = r.status();
        let body = r.text().await.unwrap_or_default();
        let value: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({"text": body.chars().take(2000).collect::<String>()}));
        if !status.is_success() {
            let error = value["error"].as_str().map(str::to_string).unwrap_or_else(|| value.to_string().chars().take(600).collect());
            return Err(format!("{} answered {}: {error}", self.name, status.as_u16()));
        }
        Ok(value)
    }
    async fn upload(&self, file: &str, bytes: &[u8], seo: &str, alt: &str) -> Result<Value, String> {
        let boundary = format!("zev{}", crate::short_id());
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file}\"\r\nContent-Type: image/webp\r\n\r\n").into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let request = Site::client()?
            .post(format!("{}/media", self.api))
            .query(&[("name", seo), ("alt", alt)])
            .header("content-type", format!("multipart/form-data; boundary={boundary}"))
            .body(body);
        self.send(request).await
    }
    async fn save(&self, id: Option<&str>, post: &Value) -> Result<Value, String> {
        let client = Site::client()?;
        let request = match id {
            Some(id) => client.put(format!("{}/posts/{}", self.api, path_part(id)?)),
            None => client.post(format!("{}/posts", self.api)),
        };
        self.send(request.json(post)).await
    }
    async fn get(&self, id: &str) -> Result<Value, String> {
        self.send(Site::client()?.get(format!("{}/posts/{}", self.api, path_part(id)?))).await
    }
    async fn list(&self, query: &str) -> Result<Value, String> {
        self.send(Site::client()?.get(format!("{}/posts", self.api)).query(&[("q", query)])).await
    }
}

fn path_part(id: &str) -> Result<&str, String> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err("Invalid post id".into());
    }
    Ok(id)
}

/// One post of a site, with its body.
pub async fn site_post(_app: &AppState, site_name: &str, id: &str) -> Result<Value, String> {
    let site = Site::load(&json!({"site": site_name}))?;
    let v = site.get(id).await?;
    Ok(if v["post"].is_object() { v["post"].clone() } else { v })
}

/// Every post of a site, whatever its status, without bodies. An error when any page is missing,
/// so a caller never mistakes a partial list for deleted posts.
pub async fn site_posts(_app: &AppState, site_name: &str) -> Result<Vec<Value>, String> {
    let site = Site::load(&json!({"site": site_name}))?;
    let mut posts = Vec::new();
    for page in 1..=50u64 {
        let request = Site::client()?.get(format!("{}/posts", site.api)).query(&[("page", page)]);
        let v = site.send(request).await?;
        posts.extend(v["posts"].as_array().ok_or("The site sent no posts list")?.iter().cloned());
        if page >= v["pagination"]["totalPages"].as_u64().unwrap_or(1) {
            return Ok(posts);
        }
    }
    Err("The site has too many posts to list".into())
}

/// Publish or update a post on a connected website through its
/// scoped Content API (content-sites.json). Never touches raw databases.
pub async fn publish_to_site(_app: &AppState, site_name: &str, remote_id: Option<&str>, post: &Value) -> Result<Value, String> {
    let site = Site::load(&json!({"site": site_name}))?;
    site.save(remote_id, post).await
}

fn is_internal_href(href: &str, site: Option<&str>) -> bool {
    let h = href.trim().to_ascii_lowercase();
    if h.is_empty() || h.starts_with('/') || h.starts_with('#') || h.starts_with("mailto:") || h.starts_with("tel:") {
        return true;
    }
    let after = h.strip_prefix("https://").or_else(|| h.strip_prefix("http://"));
    let Some(rest) = after else { return true };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    crate::sites::owns(site, host)
}

/// Ensures every external <a href="http..."> link carries rel="...nofollow noopener..." while
/// leaving internal links dofollow.
pub fn enforce_external_nofollow(html: &str, site: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() + 64);
    let mut cursor = 0;
    while let Some(rel_i) = lower[cursor..].find("<a") {
        let i = cursor + rel_i;
        let next_b = lower.as_bytes().get(i + 2).copied().unwrap_or(b' ');
        if !(next_b.is_ascii_whitespace() || next_b == b'>') {
            out.push_str(&html[cursor..i + 2]);
            cursor = i + 2;
            continue;
        }
        let Some(rel_gt) = lower[i..].find('>') else {
            break;
        };
        let end = i + rel_gt + 1;
        out.push_str(&html[cursor..i]);
        let tag = &html[i..end];
        let href = attribute(tag, "href").unwrap_or_default();
        if !is_internal_href(&href, Some(site)) {
            if let Some(existing_rel) = attribute(tag, "rel") {
                let mut tokens: Vec<String> = existing_rel.split_whitespace().map(|s| s.to_string()).collect();
                if !tokens.iter().any(|t| t.eq_ignore_ascii_case("nofollow")) {
                    tokens.push("nofollow".into());
                }
                if !tokens.iter().any(|t| t.eq_ignore_ascii_case("noopener")) {
                    tokens.push("noopener".into());
                }
                let new_rel = tokens.join(" ");
                let tag_lower = tag.to_ascii_lowercase();
                if let Some(ri) = tag_lower.find("rel=") {
                    let after_eq = &tag[ri + 4..];
                    let trimmed = after_eq.trim_start();
                    let ws_len = after_eq.len() - trimmed.len();
                    let q = trimmed.chars().next().unwrap_or('"');
                    if q == '"' || q == '\'' {
                        if let Some(close_q) = trimmed[1..].find(q) {
                            let val_end = ri + 4 + ws_len + 1 + close_q + 1;
                            out.push_str(&tag[..ri]);
                            out.push_str(&format!("rel=\"{new_rel}\""));
                            out.push_str(&tag[val_end..]);
                        } else {
                            out.push_str(tag);
                        }
                    } else {
                        let tok_end = trimmed.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(trimmed.len());
                        let val_end = ri + 4 + ws_len + tok_end;
                        out.push_str(&tag[..ri]);
                        out.push_str(&format!("rel=\"{new_rel}\""));
                        out.push_str(&tag[val_end..]);
                    }
                } else {
                    out.push_str(tag);
                }
            } else {
                out.push_str(&tag[..tag.len() - 1]);
                out.push_str(" rel=\"nofollow noopener\">");
            }
        } else {
            out.push_str(tag);
        }
        cursor = end;
    }
    out.push_str(&html[cursor..]);
    out
}

// ---- article checker ---------------------------------------------------------------------

/// Visible text of an HTML fragment, with entities for quotes and spaces decoded.
fn text_of(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&#39;", "'").replace("&rsquo;", "'").replace("&quot;", "\"").replace(['\u{2019}', '\u{2018}'], "'")
}

fn words(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// Lowercase with every run of non-letters as one space, padded, so phrases match whole words.
fn normalized(text: &str) -> String {
    let mut out = String::from(" ");
    for c in text.to_lowercase().chars() {
        if c.is_alphanumeric() || c == '\'' || c == '-' {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.push(' ');
    out
}

/// Inner HTML of each `<tag …>…</tag>` in order, with its start offset.
fn elements<'a>(html: &'a str, tag: &str) -> Vec<(usize, &'a str)> {
    let lower = html.to_ascii_lowercase();
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find(&open).map(|i| i + at) {
        let after = lower.as_bytes().get(i + open.len()).copied().unwrap_or(b' ');
        let Some(gt) = lower[i..].find('>').map(|g| g + i) else { break };
        if !(after == b'>' || after.is_ascii_whitespace()) {
            at = gt;
            continue;
        }
        let Some(end) = lower[gt..].find(&close).map(|e| e + gt) else { break };
        out.push((i, &html[gt + 1..end]));
        at = end + close.len();
    }
    out
}

/// The `<img …>` tags in order, with their offsets.
fn images(html: &str) -> Vec<(usize, &str)> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<img").map(|i| i + at) {
        let end = lower[i..].find('>').map(|e| e + i + 1).unwrap_or(html.len());
        out.push((i, &html[i..end]));
        at = end;
    }
    out
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = lower[at..].find(name).map(|i| i + at) {
        let before = lower.as_bytes().get(i.wrapping_sub(1)).copied().unwrap_or(b' ');
        let rest = lower[i + name.len()..].trim_start();
        if before.is_ascii_whitespace() && rest.starts_with('=') {
            let value = tag[tag.len() - rest.len() + 1..].trim_start();
            let quote = value.chars().next()?;
            return Some(if quote == '"' || quote == '\'' {
                value[1..].split(quote).next().unwrap_or("").to_string()
            } else {
                value.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("").to_string()
            });
        }
        at = i + name.len();
    }
    None
}

/// Checks an article. `hard` problems block publishing; `soft` ones are advice.
pub fn lint(html: &str, keyword: &str) -> Value {
    lint_for_site(html, keyword, None)
}

pub fn lint_for_site(html: &str, keyword: &str, site: Option<&str>) -> Value {
    let mut hard: Vec<String> = Vec::new();
    let mut soft: Vec<String> = Vec::new();
    let text = text_of(html);
    let norm = normalized(&text);
    let total = words(&text);
    let mut hits: Vec<&str> = BANNED.iter().copied().filter(|p| norm.contains(&normalized(p))).collect();
    if let Some(i) = norm.find(" whether you're a ").or_else(|| norm.find(" whether you are a "))
        && norm[i..].chars().take(90).collect::<String>().contains(" or a ")
    {
        hits.push("whether you're a … or a …");
    }
    if let Some(i) = norm.find(" not just ")
        && norm[i..].chars().take(80).collect::<String>().contains(" but ")
    {
        hits.push("not just … but");
    }
    if !hits.is_empty() {
        hard.push(format!("AI-slop phrases: {}", hits.join(", ")));
    }
    let p_elems = elements(html, "p");
    let first_p_pos = p_elems.iter().find(|(_, p)| words(&text_of(p)) > 0).map(|(pos, _)| *pos);
    let first_heading_pos = ["h1", "h2", "h3", "h4", "h5", "h6"]
        .iter()
        .filter_map(|tag| elements(html, tag).first().map(|(pos, _)| *pos))
        .min();
    if let Some(hpos) = first_heading_pos
        && first_p_pos.is_none_or(|ppos| hpos < ppos)
    {
        hard.push("Never start an article with a heading: begin with an intro paragraph first".into());
    }
    let paragraphs: Vec<String> = p_elems.into_iter().map(|(_, p)| text_of(p)).filter(|p| words(p) > 0).collect();
    let key = normalized(keyword.trim());
    if keyword.trim().is_empty() {
        hard.push("Give the focus keyword".into());
    } else {
        match paragraphs.first() {
            Some(first) if normalized(first).contains(&key) => {}
            _ => hard.push(format!("The first paragraph must contain the keyword \"{}\"", keyword.trim())),
        }
        let title_ok = elements(html, "h2").iter().any(|(_, h)| normalized(&text_of(h)).split(' ').filter(|w| w.len() > 3).any(|w| key.contains(&format!(" {w} "))));
        if !title_ok {
            soft.push("No H2 uses the keyword or a close variant".into());
        }
    }
    let opening: usize = paragraphs.iter().take(2).map(|p| words(p)).sum();
    if opening < 40 {
        hard.push("The first 2 paragraphs must answer the search directly in at least 40 words".into());
    }
    if elements(html, "h1").len() > 0 {
        hard.push("Remove the H1 from the body: the title is the H1".into());
    }
    let h2s = elements(html, "h2");
    if h2s.len() < 3 {
        hard.push(format!("Use at least 3 H2 sections (found {})", h2s.len()));
    } else if total > 1400 && !(5..=10).contains(&h2s.len()) {
        soft.push(format!("{} H2s for {total} words: aim for 5 to 9", h2s.len()));
    }
    let exempt = |h: &str| {
        let t = text_of(h).to_lowercase();
        IMAGE_EXEMPT.iter().any(|e| t.contains(e))
    };
    let has = |name: &str| h2s.iter().any(|(_, h)| text_of(h).to_lowercase().contains(name));
    if !has("faq") && !has("frequently asked") && !has("questions") {
        soft.push("Add an FAQ section (4 to 6 questions people also ask)".into());
    }
    if !has("conclusion") && !has("final thoughts") && !has("wrapping up") {
        soft.push("Add a short Conclusion with a call to action".into());
    }
    let mut missing = Vec::new();
    for (at, h) in &h2s {
        if exempt(h) {
            continue;
        }
        let before = html[..*at].trim_end().to_ascii_lowercase();
        let last_tag = before.rfind('<').map(|i| &before[i..]).unwrap_or("");
        if !(before.ends_with("</figure>") || last_tag.starts_with("<img")) {
            missing.push(text_of(h).trim().to_string());
        }
    }
    if !missing.is_empty() {
        hard.push(format!("Put an image right above these H2s: {}", missing.join("; ")));
    }
    for (_, img) in images(html) {
        let src = attribute(img, "src").unwrap_or_default();
        let alt = attribute(img, "alt").unwrap_or_default();
        if alt.trim().is_empty() {
            hard.push(format!("Image without alt text: {src}"));
        } else if alt.chars().count() > 125 {
            hard.push(format!("Alt text over 125 characters: {src}"));
        }
        if !src.to_ascii_lowercase().split('?').next().unwrap_or("").ends_with(".webp") {
            hard.push(format!("Image is not WebP: {src}"));
        }
    }
    let dashes = text.matches('\u{2014}').count();
    if dashes * 150 > total.max(1) {
        soft.push(format!("{dashes} em dashes in {total} words: use at most 1 per 150 words"));
    }
    if text.chars().any(|c| ('\u{1F300}'..='\u{1FAFF}').contains(&c) || ('\u{2600}'..='\u{27BF}').contains(&c)) {
        soft.push("Remove emoji from the article".into());
    }
    // Paragraph length: target 3-3.5 lines (~45-55 words), strict max 4 lines (~75 words / 440 chars).
    let too_long_lines: Vec<usize> = paragraphs
        .iter()
        .enumerate()
        .filter(|(_, p)| words(p) > 75 || p.trim().chars().count() > 440)
        .map(|(i, _)| i + 1)
        .collect();
    if !too_long_lines.is_empty() {
        hard.push(format!("Paragraphs exceed strict 4-line maximum (>75 words / 440 chars): {too_long_lines:?}. Split into shorter 3-3.5 line paragraphs."));
    }
    let long: Vec<usize> = paragraphs
        .iter()
        .enumerate()
        .filter(|(_, p)| words(p) > 55 || p.matches(|c| c == '.' || c == '?' || c == '!').count() > 4)
        .map(|(i, _)| i + 1)
        .collect();
    if !long.is_empty() {
        soft.push(format!("Paragraphs approaching 4-line limit (aim for 3-3.5 lines / <=55 words): {long:?}"));
    }
    // External links must carry rel="nofollow"; internal links stay dofollow.
    let lower_html = html.to_ascii_lowercase();
    let mut missing_nofollow: Vec<String> = Vec::new();
    let mut a_cursor = 0;
    while let Some(rel_i) = lower_html[a_cursor..].find("<a") {
        let i = a_cursor + rel_i;
        let next_b = lower_html.as_bytes().get(i + 2).copied().unwrap_or(b' ');
        if !(next_b.is_ascii_whitespace() || next_b == b'>') {
            a_cursor = i + 2;
            continue;
        }
        let Some(rel_gt) = lower_html[i..].find('>') else { break };
        let tag = &html[i..i + rel_gt + 1];
        a_cursor = i + rel_gt + 1;
        let href = attribute(tag, "href").unwrap_or_default();
        if !is_internal_href(&href, site) {
            let rel = attribute(tag, "rel").unwrap_or_default().to_ascii_lowercase();
            if !rel.split_whitespace().any(|t| t == "nofollow") {
                missing_nofollow.push(href);
            }
        }
    }
    if !missing_nofollow.is_empty() {
        hard.push(format!("External links must have rel=\"nofollow\": {}", missing_nofollow.into_iter().take(5).collect::<Vec<_>>().join(", ")));
    }
    let lengths: Vec<f64> = text.split(['.', '?', '!']).map(words).filter(|n| *n > 2).map(|n| n as f64).collect();
    if lengths.len() >= 8 {
        let mean = lengths.iter().sum::<f64>() / lengths.len() as f64;
        let spread = (lengths.iter().map(|n| (n - mean).powi(2)).sum::<f64>() / lengths.len() as f64).sqrt();
        if spread < 4.0 {
            soft.push("Sentences are all about the same length: mix short and long ones".into());
        }
    }
    if total < 900 {
        soft.push(format!("Only {total} words: deep articles are usually 1500 to 2500"));
    }
    json!({"pass": hard.is_empty(), "hard": hard, "soft": soft, "words": total, "h2": h2s.len(), "images": images(html).len(), "paragraphs": paragraphs.len()})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> String {
        let p = "Setting up a Acme online store takes about ten minutes when your product photos and prices are ready. You sign up, pick a theme, add products and connect payments, and the store goes live on a free acme.example address.";
        let body = "This section explains one step with a real example from the dashboard. Short sentences help. Longer ones, like this one that walks through the product form field by field, give the detail readers came for.";
        let mut html = format!("<p>{p}</p><p>Most owners finish the first version in one sitting and improve it later. The rest of this guide shows every step.</p>");
        for h in ["Create your Acme online store account", "Pick a theme", "Add products"] {
            html.push_str(&format!("<figure><img src=\"/u/{}.webp\" alt=\"Acme dashboard step\" width=\"1200\" height=\"675\"></figure><h2>{h}</h2><p>{body}</p>", seo_name(h)));
        }
        html.push_str("<h2>FAQ</h2><p>Can I use my own domain? Yes, on a paid plan.</p><h2>Conclusion</h2><p>Start free today.</p>");
        html
    }

    #[test]
    fn a_clean_article_passes() {
        let r = lint(&good(), "Acme online store");
        assert_eq!(r["pass"], true, "{r}");
        assert_eq!(r["h2"], 5);
    }

    #[test]
    fn slop_phrases_fail_even_with_curly_quotes_and_case() {
        let html = good().replace("Short sentences help.", "In Today\u{2019}s World, we Delve into a seamless, game-changer setup. Whether you're a baker or a tailor, it works.");
        let r = lint(&html, "Acme online store");
        assert_eq!(r["pass"], false);
        let msg = r["hard"][0].as_str().unwrap();
        for p in ["in today's world", "delve", "seamless", "game-changer", "whether you're a"] {
            assert!(msg.contains(p), "{p}: {msg}");
        }
        // Whole words only: "crucially" and "delvers" are not banned words.
        assert!(!normalized("crucially fine").contains(&normalized("crucial")));
    }

    #[test]
    fn keyword_answer_images_and_alt_are_enforced() {
        let r = lint(&good(), "marketplace alternative");
        assert!(r["hard"].to_string().contains("first paragraph"), "{r}");
        let no_image = good().replacen("<figure><img src=\"/u/pick-a-theme.webp\" alt=\"Acme dashboard step\" width=\"1200\" height=\"675\"></figure>", "", 1);
        assert!(lint(&no_image, "Acme online store")["hard"].to_string().contains("Pick a theme"));
        let no_alt = good().replacen("alt=\"Acme dashboard step\"", "alt=\"\"", 1).replacen(".webp\"", ".png\"", 1);
        let h = lint(&no_alt, "Acme online store")["hard"].to_string();
        assert!(h.contains("without alt") && h.contains("not WebP"), "{h}");
        let short = "<p>Acme online store setup.</p><h2>A</h2><h2>B</h2><h2>C</h2>";
        assert!(lint(short, "Acme online store")["hard"].to_string().contains("40 words"));
    }

    #[test]
    fn intro_first_four_line_limit_and_external_nofollow() {
        let starts_with_h2 = format!("<h2>Early heading</h2>{}", good());
        let r = lint(&starts_with_h2, "Acme online store");
        assert_eq!(r["pass"], false);
        assert!(r["hard"].to_string().contains("Never start an article with a heading"), "{r}");

        let wall = format!("<p>{}</p>", "word ".repeat(85));
        let r2 = lint(&good().replace("<p>Start free today.</p>", &wall), "Acme online store");
        assert_eq!(r2["pass"], false);
        assert!(r2["hard"].to_string().contains("4-line maximum"), "{r2}");

        let with_ext = good().replace(
            "Start free today.",
            "Compare <a href=\"https://example.com/pricing\">Marketplace pricing</a> and <a href=\"https://acme.example/pricing\">Acme pricing</a>.",
        );
        let r3 = lint_for_site(&with_ext, "Acme online store", Some("acme"));
        assert_eq!(r3["pass"], false);
        assert!(r3["hard"].to_string().contains("nofollow"), "{r3}");

        let fixed = enforce_external_nofollow(&with_ext, "acme");
        assert!(fixed.contains("href=\"https://example.com/pricing\" rel=\"nofollow noopener\""), "{fixed}");
        assert!(fixed.contains("<a href=\"https://acme.example/pricing\">"), "{fixed}");
        let r4 = lint_for_site(&fixed, "Acme online store", Some("acme"));
        assert_eq!(r4["pass"], true, "{r4}");
    }

    #[test]
    fn file_names_and_webp_sizes() {
        assert_eq!(seo_name("  Acme Online Store: Setup (2026).webp"), "acme-online-store-setup-2026");
        assert_eq!(seo_name("../../etc/passwd"), "etc-passwd");
        let mut vp8x = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        vp8x.extend_from_slice(&[0xaf, 0x04, 0x00, 0xa2, 0x02, 0x00]);
        assert_eq!(webp_size(&vp8x), Some((1200, 675)));
        assert_eq!(attribute("<img src=\"/a.webp\" alt='A cat'>", "alt").as_deref(), Some("A cat"));
        assert_eq!(attribute("<img data-alt=\"x\" src=a.webp>", "alt"), None);
        assert_eq!(path_part("ab-12"), Ok("ab-12"));
        assert!(path_part("../x").is_err());
    }
}
