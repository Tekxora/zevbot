#!/usr/bin/env python3
"""Summarise one run from a bot's actions.jsonl: wall time, model calls, tokens, tool calls.

Usage: run_metrics.py ACTIONS_JSONL --since ISO [--until ISO] [--json]
Only numbers and tool names are printed, never tool output.
"""
import argparse, collections, datetime as dt, json, sys

def parse(ts):
    """Unix seconds (or milliseconds), or an ISO time."""
    if isinstance(ts, (int, float)) or str(ts).isdigit():
        n = int(ts)
        return dt.datetime.fromtimestamp(n / 1000 if n > 10**11 else n, dt.timezone.utc)
    return dt.datetime.fromisoformat(str(ts).replace("Z", "+00:00"))

def main():
    p = argparse.ArgumentParser()
    p.add_argument("actions")
    p.add_argument("--since", required=True)
    p.add_argument("--until")
    p.add_argument("--json", action="store_true")
    a = p.parse_args()
    since = parse(a.since)
    until = parse(a.until) if a.until else None
    rows = []
    for line in open(a.actions, encoding="utf-8"):
        try:
            d = json.loads(line)
            at = parse(d["at"])
        except Exception:
            continue
        if at < since or (until and at > until):
            continue
        rows.append((at, d))
    if not rows:
        print("no entries in window"); return
    all_models = [d for _, d in rows if d.get("tool") == "model"]
    # Main-loop rounds; summaries, helpers and quick calls are counted apart (older logs: all main).
    models = [d for d in all_models if d.get("purpose") in (None, "work", "report")]
    side = collections.Counter(d.get("purpose") for d in all_models if d.get("purpose") not in (None, "work", "report"))
    tools = [d for _, d in rows if d.get("tool") not in ("model", "status", "nudge", "summary", "quick_reply")]
    names = collections.Counter(d.get("tool") for d in tools)
    firsts = [d["first_token_ms"] for d in models if d.get("first_token_ms") is not None]
    out = {
        "wall_s": round((rows[-1][0] - since).total_seconds(), 1),
        "model_calls": len(models),
        "model_s": round(sum(d.get("model_ms", 0) for d in models) / 1000, 1),
        "first_token_ms_median": sorted(firsts)[len(firsts) // 2] if firsts else None,
        "input_tokens": sum(d.get("input_tokens", 0) for d in models),
        "cached_input_tokens": sum(d.get("cached_tokens", 0) or 0 for d in models),
        "output_tokens": sum(d.get("output_tokens", 0) for d in models),
        "retries": sum(d.get("retries", 0) for d in models),
        "tool_calls": len(tools),
        "tool_s": round(sum(d.get("tool_ms", 0) or 0 for d in tools) / 1000, 1),
        "cache_ratio": round(sum(d.get("cached_tokens", 0) or 0 for d in models) / max(1, sum(d.get("input_tokens", 0) for d in models)), 3),
        "calls_per_round": round(sum(d.get("tool_calls", 0) or 0 for d in models) / max(1, len(models)), 2) if any("tool_calls" in d for d in models) else None,
        "repaired_markup_calls": sum(d.get("repaired_calls", 0) or 0 for d in all_models),
        "side_model_calls": dict(side),
        "side_model_s": round(sum(d.get("model_ms", 0) or 0 for d in all_models if d not in models) / 1000, 1),
        "summaries": sum(1 for _, d in rows if d.get("tool") == "summary"),
        "summaries_rejected": sum(1 for _, d in rows if d.get("tool") == "nudge" and str(d.get("result", "")).startswith("Summary rejected")),
        "nudges": sum(1 for _, d in rows if d.get("tool") == "nudge" and not str(d.get("result", "")).startswith("Summary rejected")),
        "quick_replies": sum(1 for _, d in rows if d.get("tool") == "quick_reply"),
        "read_warnings": sum(1 for d in tools if '"warning":"Many single reads' in str(d.get("result", ""))),
        "refused_reads": sum(1 for d in tools if str(d.get("result", "")).startswith(('{"error":"Read budget', '{"error":"Read refused'))),
        "errors": sum(1 for d in tools if str(d.get("result", "")).startswith('{"error"')),
        "by_tool": dict(names.most_common()),
    }
    if a.json:
        print(json.dumps(out))
    else:
        for k, v in out.items():
            print(f"{k}: {v}")

if __name__ == "__main__":
    main()
