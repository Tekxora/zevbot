# content-quality

> Quality and SEO standards every article for the owner's websites must pass. The `content` linter enforces hard rules automatically and blocks publishing on a hard fail. Follow as strong defaults; the owner's explicit brief always overrides defaults.

## Human Voice & Experience
- Write like an experienced practitioner who genuinely knows the topic and product — practical, specific, helpful, and natural.
- Write in the language of the website (English unless the owner says otherwise). Mix short and medium sentences. Talk directly to the reader ("you"). Active voice, concrete steps, real numbers.
- Zero filler intros ("In this article we will..."). Deliver value immediately so the reader never needs to visit another page.
- At most 1 em dash per 150 words. No emoji. No exclamation hype.

## Banned AI-Cliché Phrases (Hard Fail)
in today's world, in today's fast-paced, in today's digital, in this era, in the digital age, in the ever-evolving, ever-changing/ever-evolving landscape, landscape of, navigate the complexities, delve (any form), dive deep, deep dive, dive into, unlock the power/potential, unleash, harness the power, game-changer, revolutionize, seamless(ly), robust solution, cutting-edge, elevate (your), empower (any form), embark on, tapestry, testament to, realm of, look no further, whether you're a … or a …, not just … but, it's important to note, it is worth noting, in conclusion, to sum up, at the end of the day, when it comes to, plays a crucial role, crucial, pivotal, paramount, myriad, plethora, a wide range of, foster, leverage, boasts, nestled, bustling, vibrant, comprehensive guide, ultimate guide, stands out, top-notch, let's explore, buckle up, picture this, imagine a world, the world of, more than just, rest assured, transformative, synergy, holistic, actionable insights, streamline, unparalleled, supercharge.

## Structure & SEO Rules (* = Hard Enforced by Linter)
1. * **Intro paragraph first — NEVER start with a heading:** The article body must open with an intro `<p>` paragraph before any `<h2>`/`<h3>`.
2. * **Primary keyword in paragraph 1:** Include the focus keyword naturally in the first paragraph (ideally sentence 1).
3. * **Core answer in paragraphs 1–2:** Directly answer the search query within the first 2 paragraphs (>=40 words).
4. * **Paragraph length — 3 to 3.5 lines normal, strict 4-line max:** Keep paragraphs crisp (~3–3.5 lines, <=55 words). Any paragraph exceeding 4 lines (>75 words or >440 characters) is a **hard fail** — split it with clean spacing.
5. * **Clean heading hierarchy:** No `<h1>` in body (title is H1). At least 3 H2s (aim for 5–9 H2s for 1,500–2,500 words). H3 only under H2.
6. * **Linking (Internal dofollow / External nofollow):**
   - Include 3–5 **internal links** (same site) as normal **dofollow** links.
   - Include 1–3 **external links** to authentic primary sources with **`rel="nofollow noopener"`** (hard enforced by linter & auto-applied on publish).
7. **Deep Semantic Coverage:** Cover competitor subtopics, People Also Ask, People Also Search For, and real Reddit/Quora user problems. Include an FAQ H2 (4–6 H3 questions) and a concise Conclusion H2 with a natural CTA.

## Heading Images & Image SEO (* = Hard Enforced)
- * **NO images for Conclusion or FAQs.**
- * **Every other main H2 above Conclusion/FAQs gets an image** (`<figure><img ...></figure>` directly above the `<h2>`), plus a **featured image**.
- **Visual design:** Clean, professional, design in the website's brand colors that visually communicates the heading's idea. Sharp, well-styled heading text inside the image is allowed when clean and spelled accurately; always verify with `view_image`.
- * **WebP & Image SEO:** WebP only via `content` `prepare_image` (1200px wide, <=150 KB; featured <=200 KB), descriptive SEO filename (`<keyword>-<heading-slug>.webp`), and literal keyword-relevant alt text (<=125 chars).
- **Fallback generator:** If Google Flow or a dedicated image tool is unavailable, use `perchance.org` AI text-to-image generator (or another no-signup generator) in the browser.
