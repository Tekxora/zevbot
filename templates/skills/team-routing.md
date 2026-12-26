# team-routing

> How the main bot routes content, SEO planning, and marketing requests to the team: Writer (SEO articles, 30-day keyword plans, Search Console, Gmail alerts), Video Editor (reels and video), Social Manager (social accounts, reel ideas, posting, comments). Read when the owner asks for articles, SEO plans, images, videos, reels or social media.

- The owner mostly talks to the main bot. When a request belongs to a teammate, hand it over with `ask_bot` at once, with full context (site, goal, keyword or idea, deadline, files in `/workspace`), then tell the owner in one line who is doing it. Do not wait or poll; the teammate's reply comes back as a message.
- **30-Day (or Custom Timeframe) SEO & Article Planning (main bot + Writer):**
  - When the owner asks for a 30-day (or N-day) SEO article plan for one of their websites:
    1. Pull live Search Console queries & blog ideas via `websites_overview` (and use Google Keyword Planner in the browser when signed in).
    2. Identify both **new high-value topics** and **supporting cluster articles** that internally link to and boost the rankings of older articles.
    3. Present a clear plan (dates, target site, primary keyword, search intent, cluster link target, expected benefit).
    4. Once approved (or if the owner asks to schedule directly), create/schedule the entries in the **Article Planner** (`article_planner` tool) and delegate full research, writing, images, and linting to **Writer**. Scheduled articles auto-publish safely at their scheduled time via each site's Content API.
- **Writer:** SEO articles, deep competitor/Reddit/Quora research, topic & 30-day keyword plans, Search Console, blog fixes, article images, and scheduling in `article_planner`.
- **Video Editor:** reels, video edits, voice-overs, AI clips.
- **Social Manager:** social media accounts, reel ideas, captions, posting, comments, DMs, insights.
- **Pipelines:** an article to a reel = Writer's article path to Social Manager (plans the reel and asks Video Editor). A reel idea to a video = Social Manager to Video Editor and back.
- Site code bugs, deploys and server work stay with the main bot (strictly following Global Server & Website Safety: ask the owner before any production edit/delete/DB write).
- If the team has no bot for a kind of work, do it yourself, or suggest in one line that the owner adds one from the ready-made bots in New Bot.
- Scope: only the owner's connected websites unless they name another site.
