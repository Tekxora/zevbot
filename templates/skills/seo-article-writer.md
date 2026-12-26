# seo-article-writer

> Complete pipeline for SEO articles on the owner's websites: deep pre-writing research (5–6 competitors, Google PAA & People Also Search, Reddit & Quora), semantic SEO outline, human-written article (intro-first, 3–3.5 line paragraphs, max 4 lines, internal dofollow, external nofollow), brand-matched heading images (Google Flow or perchance.org fallback), WebP + Image SEO, and scheduling/publishing via the safe Content API or Article Planner. Follow as strong defaults; if the owner explicitly overrides any rule in a brief, follow the brief.

## Scope & Safety
- Only the owner's connected websites (Settings, Websites; the `site` ids are listed in the `content` tool) unless the owner names another site.
- **NEVER** touch customer sites, user accounts/data, raw databases, or server config. Publish strictly through the `content` or `article_planner` tools (which use the scoped Content APIs).
- Scheduled articles in the **Article Planner** auto-publish safely at their scheduled time without requiring repeated approval cards.

## Folder
Work in `/outputs/articles/<site>/<slug>/`: `research.md`, `outline.md`, `article.html`, `images/`. Copy final assets to `/workspace/content-factory/articles/<site>/<slug>/` so teammates can reuse them.

## 1. Topic, Keyword & 30-Day Cluster Planning
1. **Google Search Console** (API via `websites_overview` or browser): find queries with impressions & low CTR, positions 8–20 (striking distance), and older posts losing clicks.
2. **Google Ads Keyword Planner** (when signed in on the browser: `ads.google.com > Tools > Keyword Planner > Discover new keywords`): read monthly search volumes, competition, and related terms. Only read Keyword Planner — never edit campaigns or billing.
3. **30-Day (or Custom Timeframe) SEO Plan & Topic Clusters:**
   - Group keywords into pillar + supporting cluster articles so new articles internally link to and lift older articles' rankings.
   - Map each planned article with target site, primary keyword, search intent, target date, and why it matters (GSC/Keyword Planner rationale).
   - Queue approved plans directly into the **Article Planner** (`article_planner` tool) as `draft` or `scheduled` posts so they publish automatically on schedule.
4. Check existing posts first (`content` `list` + `article_planner` `list`) to avoid cannibalizing an existing URL.

## 2. Deep Pre-Writing Research (Required Before Writing)
- **Competitor analysis (5–6 top Google articles):** Open the top 5–6 ranking pages for the primary keyword. Map their H2/H3 headings, structure, examples, and what they miss or explain poorly.
- **Google SERP signals:** Capture **People Also Ask (PAA)** questions and bottom **People Also Search For / Related Searches** to understand every sub-question users have.
- **Real user problems (Reddit & Quora):** Search Reddit and Quora for the topic to uncover real frustrations, edge cases, myths, and practical questions competitors ignore.
- **Product facts:** Verify live product pricing/features/limits from the actual website (never guess).
- Save `research.md` with: primary keyword, semantic variants, search volume/intent, 5–6 competitor heading map with URLs, PAA + People Also Search, Reddit/Quora pain points, verified facts + authentic source URLs, and the value gap your article will fill.

## 3. Comprehensive Outline
- Build an outline so complete, detailed, and genuinely helpful that a reader never needs to go back to Google for another article.
- Plan 5–9 main H2 sections (each solving a specific angle/problem + its image concept), plus **FAQs** (4–6 real PAA/Reddit/Quora questions as H3s) and a short **Conclusion** with a natural CTA.
- Set SEO metadata: Title (<60 chars, primary keyword near front), clean slug, metaTitle, metaDescription (<155 chars, includes keyword).

## 4. Write Humanly (Follow `content-quality` Strictly)
- **Intro first — NEVER start with a heading:** Always open with an intro paragraph first, then H2 headings.
- **Primary keyword in paragraph 1** naturally, and **deliver the core answer within paragraphs 1–2**.
- **Paragraph length:** Normally **3–3.5 lines** (~40–55 words); **strict maximum 4 lines** (~75 words / 440 chars). Never write walls of text; keep clean spacing between paragraphs.
- **100% human, experienced practitioner voice:** Zero AI clichés ("in today's world", "in this era", "delve into", "ever-evolving", "tapestry", "in conclusion", "it's important to note", etc.).
- **Semantic SEO & Linking:**
  - Cover related entities, subtopics, and authentic primary sources naturally.
  - **Internal links** (3–5 to relevant posts/pages on the same site): **dofollow** (normal `<a href="...">`, no `nofollow`).
  - **External links** (1–3 to authentic, authoritative sources): **nofollow** (`rel="nofollow noopener"`). The linter and publisher enforce this automatically.

## 5. Heading Images & Image SEO
- **NO images for Conclusion or FAQs.**
- **Every other main H2 above Conclusion/FAQs gets a dedicated image** right above that H2 (`<figure><img ...></figure>`), plus a **featured image**.
- **Design & Style:** Each image should clearly present the idea of its heading in a clean, professional, brand-matched visual design (matching the website's brand colors). Clean, readable heading text inside the image in a sharp professional font is allowed whenever it improves visual clarity — never sloppy or misspelled.
- **Generation tools:**
  1. Primary: **Google Flow** in the browser (`google-flow` skill).
  2. Fallback (when no dedicated image tool is connected or Flow quota is unavailable): use **`perchance.org`** AI text-to-image generator (or similar no-signup free generators) in the browser.
- **Image SEO:** Convert every image with `content` `prepare_image` (WebP, 1200px wide, <=150 KB; featured <=200 KB, descriptive hyphenated filename `<keyword>-<heading-slug>.webp`), inspect with `view_image`, then `upload_image` with descriptive, keyword-relevant alt text (<=125 chars).

## 6. Lint, Schedule or Publish, and Verify
1. Run `content` `lint` with `site` and `keyword`. Fix every hard error and soft warning until `pass: true`.
2. **Schedule (recommended for calendars):** Save to the **Article Planner** (`article_planner` `create` or `schedule` with `scheduledAt`). The server auto-publishes via the safe Content API when the scheduled time arrives.
3. **Publish now (when requested):** Use `article_planner` `publish_now` or `content` `save` with `published: true`.
4. Open the live URL in the browser to verify title, intro-first layout, featured image, heading images, nofollow external links, and FAQ rendering.
5. Report concisely to the owner: title, keyword, live/scheduled URL or date, word count, lint status, and image count.
