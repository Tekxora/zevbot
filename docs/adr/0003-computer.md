# 0003: A screen for every bot, used through command-line tools

Date: 2026-11-15. Status: accepted.

## The question

Much of the web has no API. Bots need a browser, sometimes a desktop app, and a person must be able to look on and step in.

## Decision

- Each bot has a virtual screen (Xvfb, Openbox) that `botd` opens when needed and closes when idle.
- `agent-browser` and `agent-desktop` work the screen. They are command-line tools, so every harness can use them as it is.
- Each bot has a browser profile, so it stays signed in.
- `voxl` shows the screen in the app. You can watch, take over and give back.

## Why these

They are open source, written in Rust and widely used. Against noVNC, voxl moves more smoothly and rests when the picture does. Chrome keeps its sandbox: we allow it in AppArmor and never pass `--no-sandbox`.

agent-workspace-linux does a similar job. We start the three programs ourselves, because we must decide when they live and on which ports they answer.

## What it does not give

Screens share one Linux user, so they do not protect bots from each other, and no bot has a memory limit. Swap and `earlyoom` catch the worst. [0008](0008-enforced-action-broker.md) adds real separation.
