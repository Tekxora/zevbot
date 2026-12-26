# search-console

> Daily Google Search Console check for the owner's tracked websites via the connected Google Search Console API (`websites_overview` and `websites_sync`). Never scrape Search Console in the browser for routine reports — GSC OAuth API syncs automatically every 4 hours into ZevBot.

## Access (API First — No Browser Needed)
- Always call `websites_overview` (with `days: 28` or `days: 14`) for each tracked website.
- If `lastSyncAt` is missing or older than 4 hours, call `websites_sync` first to pull fresh Search Console & GA4 API data, then call `websites_overview`.
- **DO NOT** open `search.google.com/search-console` in the browser for daily checks or topic plans.
- If you also need Google Keyword Planner search volumes for a topic plan, use the `browser` tool with `list_profiles` -> `use_profile(profile: "research")` (if the owner keeps a separate profile for research).

## Daily check (every site)
1. Call `websites_overview` for each tracked website (calling `websites_sync` first if data is stale > 4 hours).
2. Compare the last 7 days vs the previous 7 days from the `daily` series: total clicks, impressions, average position, and GA4 visitors (where configured).
3. Review `blogIdeas` (high-impression / striking-distance queries at position 8–25 or low CTR) to pick 2–3 concrete article or optimization opportunities.
4. Check `latestHealthCheck` for any site issues flagged by the morning browser check.
5. Save today's totals in memory (keep the last 14 days) so trends stay easy to track.

## Report
Send one concise, scannable report per site:
- Clicks & impressions (7-day total + % change vs previous 7 days) + average position
- Top 2–3 striking-distance query / article opportunities from `blogIdeas`
- Any health-check warnings (if present, hand technical fixes to the main bot with `ask_bot`)
