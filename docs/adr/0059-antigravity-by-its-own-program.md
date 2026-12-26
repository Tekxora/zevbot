# 0059: Google Antigravity by its own program

Status: accepted.

## Context

Owners with a Google Antigravity subscription want its models for their bots. Taking its sign-in token and calling Google directly is forbidden by its terms, and accounts were suspended for it. The terms allow running the unmodified command line program `agy` in headless mode, calling it from another harness, and extending it with MCP servers and custom agents. They forbid using it as a raw model proxy, and sharing one subscription.

## Decision

- **`agy` runs as the agent.** One process per conversation, as with Claude (ADR 0022). The bot's instructions are a custom agent, ZevBot's tools an MCP server. The broker still checks and carries out every action; agy's own tools are denied in its settings.
- **ZevBot never reads the sign-in.** `agy login --no-browser` gives the address, the owner pastes the code, and the token stays in the folder agy keeps it in.
- **All models of `agy models` are listed,** each strength as a model of its own, as Google names them.
- **`claude_session.rs` is shared.** `antigravity.rs` translates agy's stream into the lines that module reads.

## What Google says

[Its FAQ](https://antigravity.google/docs/faq) (read in December 2026) permits running the unmodified program in headless mode, also from another harness, with MCP servers and custom agents. Earlier forum answers by its staff contradict each other. Not settled: whether answering in a teammate's chat all day counts as normal use. The owner decides and is told so before signing in. A Gemini API key has none of these limits.

## Consequences

Text only: agy takes no images in this mode. Limits count per model, so a fallback may be another model of the same account. Google decides what its terms cover, and the app says so before sign-in. A fallback model of another provider is a good idea.
