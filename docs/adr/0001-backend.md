# 0001: One Rust program, and other people's agents inside it

Date: 2026-11-15. Status: accepted.

## The question

A bot needs a loop that talks to a model, uses tools and keeps its place. Good ones exist, and they change every week. Do we write another?

## Decision

No. `botd` is a single Rust program with SQLite and the web app inside. It starts the agent programs people already have (Claude Code, Codex, Pi) and reads the JSON they print. What is particular to one of them stays in its adapter file.

What must outlive any of them is ours, and simple: the chat in SQLite, memory in text files, schedules in the server. An agent program without our tools reaches these through a small command, `botctl`.

## What follows

- A new agent program costs one file.
- We depend on the output format of programs we do not control, so adapters have tests with recorded lines.
- We save before we show, work on when the browser goes away, and take up waiting messages after a crash.

## Looked at and left

Pi Durable (`@earendil-works/pi-durable`) offers conversations that survive a crash. It is a TypeScript library marked experimental, and with it we would own the loop after all. We kept the three habits above and run plain `pi`.

Later, [0010](0010-connected-inference-and-live-work.md) added direct model connections and [0022](0022-claude-native-sessions-and-quiet-chat.md) lasting Claude sessions.
