# 0013: Vision, skills, repository bundles and review

**Vision.** The broker sends images as OpenAI-style `image_url` data-URL parts: images the owner attaches in chat, browser screenshots and files read with `view_image`. Claude connections get the same images as image blocks. CLI model connections, `ZEV_VISION=off`, and any provider that rejects a request carrying images (HTTP 400, 413, 415, 422) get a text note instead; after a rejection the request is retried once without images and vision stays off until restart. Only the latest four images stay in the context, and image data does not count against the history budget. Desktop recordings stay unreadable to the model (ADR 0008); the browser screenshot covers only the page.

**Browser.** Besides open, snapshot, tabs, click and type, the browser tool can take screenshots, scroll, press a key, upload a workspace or scratch file, download a file into `/outputs/downloads`, and emulate a viewport size and colour scheme for testing. Files cross between the browser and the bot through a private staging folder, so links the sandbox plants in its scratch space cannot redirect a read or write. Uploads ask with the file-sharing permission.

**Long commands.** A shell command may run up to an hour. The tool description teaches the background job and poll pattern for longer work.

**Repositories.** The bot never holds the GitHub token. The `repo` tool keeps a broker-only bare clone and gives the bot a git bundle in `/outputs/repos`. To publish, the bot bundles its branch; the broker fetches that bundle into its clone, shows the owner the commits on an approval card, and pushes. Only bundle files cross the boundary, so no git config or hooks from the sandbox ever run with the token, and the token travels only in the git process environment. The default branch cannot be pushed; changes land through pull requests.

**Review.** The `review` tool sends the goal and a diff to a fresh call of the bot's model with reviewer instructions and no tools. It is an independent second pass before a pull request or deploy. (Since ADR 0015 it runs at most twice and reports only blocking problems; there is no APPROVED loop.)

**Skills.** `skills/*.md` are checklists built into the binary: coding workflow with the owner's code-quality rules, debugging, frontend design, and UI testing with screenshots. Their summaries are in the system prompt and the `knowledge` tool returns the full text, as for owner runbooks. Sources and licences are listed in `skills/README.md`.
