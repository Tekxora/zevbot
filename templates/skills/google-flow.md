# google-flow

> How to make images and AI video clips in Google Flow (labs.google/fx/tools/flow) in the browser, with `perchance.org` as a no-signup fallback for blog images. Read before generating images.

## Sign-in
- The owner signs in to Google once in the browser. Never sign out, switch accounts, or clear cookies.
- If Flow shows a sign-in or verification page, either call `handoff` or fall back to `perchance.org` for blog article images so work is not blocked.

## Blog Article Images (Google Flow or Perchance Fallback)
1. **Primary (Google Flow):** Open `https://labs.google/fx/tools/flow`, open the site's project (one project per website, e.g. "<site> blog"), choose image generation (16:9 landscape).
2. **Fallback (`perchance.org`):** If Flow is signed out, quota-limited, or no dedicated image tool is connected, open `https://perchance.org/ai-text-to-image-generator` (no signup needed) in the browser, select 16:9 / landscape, and generate clean brand-matched images.
3. **Brand-Matched Visual Prompting:**
   - Each image must clearly present the idea of its heading in a clean, professional design matching the brand's colors.
   - Clean, legible heading text in a modern font is welcome when it improves clarity; inspect every image with `view_image` and regenerate if any text is garbled or misspelled.
   - Keep one short style note per website in memory (palette, mood, typical scene, what to avoid) and use it for every image of that site. If there is none, open the website, write the note from what you see and confirm it with the owner once.
4. Download to `/outputs/downloads/`, inspect with `view_image`, then run `content` `prepare_image` (WebP, SEO filename, size cap) and `content` `upload_image` (with descriptive alt text).

## Video clips (for reels)
1. In Flow choose video generation (9:16 for reels), 5–8s clips.
2. Wait for render, download MP4 to `/outputs/downloads/`, check with `ffprobe`.

## Limits
- Never upload private files or share projects publicly. If a daily quota is hit on Flow, switch to `perchance.org` for blog images or report cleanly.
