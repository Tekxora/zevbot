# Working on ZevBot

ZevBot is open source: AI bots with a memory and a computer of their own, on the owner's server, with any AI model.

- **Language.** Answer briefly, in simple English. So do the docs and the app.
- **Rust.** New work goes into the server or its tools in Rust. The browser gets only the JavaScript, HTML and CSS it needs.
- **Harnesses.** What one AI program needs stands in its file under `server/src/adapters/` and nowhere else.
- **No owner in the code.** Websites, hosts, names and commands come from Settings, the environment or the data folder ([configuration](docs/configuration.md)). An example uses `shop.example`.
- **Public.** Never commit an address of a server, a real domain, a path on somebody's disk, an email, a name, a token or a key. Notes for yourself go into `private/`, settings into `.env`; Git ignores both.
- **Names.** The product is ZevBot, its main bot ZevBot. No name of another company in our names, packages or images.
- **Decisions.** A choice that others will ask about gets a page in `docs/adr/`.
- **Skills.** They live in `.agents/skills/`; `.claude/skills` points there.
