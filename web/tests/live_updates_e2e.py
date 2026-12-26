"""Live updates in the real page: messages missed while the event stream was dead must appear
without a manual refresh.

Run from the repository root after `cargo build --bin botd`:
    python3 web/tests/live_updates_e2e.py
It starts a throwaway botd on a free local port with an empty data directory and drives the app
with Playwright's Chromium (or the browser at $CHROME). Nothing outside the temporary directory is touched.
"""
import json
import os
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import time
import urllib.request

from playwright.sync_api import expect, sync_playwright

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BOTD = os.environ.get("BOTD") or os.path.join(ROOT, "target", "debug", "botd")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self, port, directory):
        self.port, self.directory, self.proc = port, directory, None

    def start(self):
        env = {
            "PATH": "/usr/bin:/bin",
            "PORT": str(self.port),
            "HOST": "127.0.0.1",
            "DEFAULT_HARNESS": "pi",
            "SCREENS": "off",
            "ZEV_EVENTS_PING_SECONDS": "1",
            "DATA_DIR": os.path.join(self.directory, "data"),
            "WORKSPACE_DIR": os.path.join(self.directory, "workspace"),
        }
        self.proc = subprocess.Popen([BOTD], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(100):
            try:
                urllib.request.urlopen(f"{self.base}/healthz", timeout=1)
                return
            except OSError:
                time.sleep(0.1)
        raise RuntimeError("botd did not start")

    def stop(self):
        if self.proc:
            self.proc.kill()
            self.proc.wait()

    @property
    def base(self):
        return f"http://127.0.0.1:{self.port}"

    def call(self, method, path, body=None):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(f"{self.base}{path}", data=data, method=method,
                                     headers={"content-type": "application/json", "origin": self.base})
        with urllib.request.urlopen(req, timeout=10) as r:
            return json.loads(r.read() or b"null")


def main():
    directory = tempfile.mkdtemp(prefix="zev-live-e2e-")
    server = Server(free_port(), directory)
    server.start()
    try:
        bots = server.call("GET", "/api/state")["bots"]
        bot = bots[0]["id"] if bots else server.call("POST", "/api/bots", {"name": "Live"})["id"]
        with sync_playwright() as p:
            browser = p.chromium.launch(executable_path=os.environ.get("CHROME") or None)
            context = browser.new_context()
            page = context.new_page()
            page.goto(f"{server.base}/app")
            page.wait_for_function("() => live.stream && live.stream.readyState === EventSource.OPEN")
            build = server.call("GET", "/api/state")["build"]
            assert build and page.evaluate("live.build") == build, "the page knows which build it runs"

            def say(text):
                server.call("POST", f"/api/bots/{bot}/messages", {"text": text})

            def shows(text, timeout=15000):
                expect(page.locator("#messages")).to_contain_text(text, timeout=timeout)

            # 1. A quiet stream stays visibly alive through pings.
            before = page.evaluate("live.lastEvent")
            page.wait_for_function(f"() => live.lastEvent > {before}", timeout=5000)
            print("ok: pings reach the page")

            # 2. Ordinary live delivery.
            say("live one")
            shows("live one", 5000)
            print("ok: a new message appears live")

            # 3. A stream that died without an error (frozen background app) is noticed.
            page.evaluate("live.stream.close()")
            say("missed while dead")
            shows("missed while dead")
            print("ok: a silently dead stream reconnects and refetches")

            # 4. Coming back to the app after a while reconnects at once.
            page.evaluate("live.stream.close()")
            say("missed in background")
            page.evaluate("""() => {
                live.hiddenAt = Date.now() - 60000;
                Object.defineProperty(document, 'visibilityState', { value: 'visible', configurable: true });
                document.dispatchEvent(new Event('visibilitychange'));
            }""")
            shows("missed in background", 3000)
            print("ok: returning to the app refetches immediately")

            # 5. A network change: offline, a message arrives, online again.
            context.set_offline(True)
            time.sleep(1)
            say("missed offline")
            context.set_offline(False)
            shows("missed offline", 5000)
            print("ok: going back online refetches")

            # 6. A stream that opens but never delivers a byte (seen on the owner's phone: nginx logged
            # 40 s and 8 min streams with 0 bytes): the fallback poll shows new messages anyway.
            page.evaluate("""() => {
                window.RealEventSource = EventSource;
                window.EventSource = class extends EventTarget {  // connects, never delivers
                    constructor(url) { super(); this.url = url; this.readyState = 0; }
                    close() { this.readyState = 2; }
                };
                window.EventSource.CONNECTING = 0; window.EventSource.OPEN = 1; window.EventSource.CLOSED = 2;
                connect();
            }""")
            time.sleep(1)
            assert page.evaluate("live.stream instanceof RealEventSource") is False
            polls = []
            page.on("request", lambda r: polls.append(time.time()) if r.url.endswith("/api/state") else None)
            sent = time.time()
            say("while the stream is silent")
            shows("while the stream is silent", 30000)
            took = time.time() - sent
            assert polls and polls[0] - sent > 3, "shown by the fallback poll, not something else"
            assert took < 15, "a stream that never said hello is caught within seconds"
            print("ok: a silent stream falls back to polling (%.1f s)" % took)

            # 7. Opening a chat again always fetches it fresh, even with no stream at all.
            other = server.call("POST", "/api/bots", {"name": "Other"})["id"]
            page.evaluate("resync()")
            page.locator(f'.bot-row[data-id="{other}"]').first.click()
            page.wait_for_function(f"() => activeId === '{other}'")
            page.evaluate("live.lastEvent = Date.now() + 3600000")  # silence the safety net
            say("missed while in the other chat")
            page.locator(f'.bot-row[data-id="{bot}"]').first.click()
            shows("missed while in the other chat", 3000)
            print("ok: switching back to a chat fetches it fresh")

            # 8. A notification tap on an open page opens that chat with fresh messages.
            page.evaluate(f"open('{other}')")
            say("tapped from a notification")
            page.evaluate(f"location.hash = 'bot={bot}'")
            shows("tapped from a notification", 3000)
            print("ok: a notification tap opens the chat fresh")
            page.evaluate("window.EventSource = RealEventSource; live.lastEvent = Date.now(); connect()")
            page.wait_for_function("() => live.stream.readyState === EventSource.OPEN")

            # 9. A page left open across a deploy reloads into the new code, but not mid-typing.
            page.fill("#input", "half typed")
            page.evaluate("noteBuild('a-newer-build')")
            time.sleep(1)
            assert page.evaluate("reloadPending") and page.input_value("#input") == "half typed"
            page.fill("#input", "")
            with page.expect_navigation(timeout=10000):
                page.evaluate("reloadIfIdle()")
            page.wait_for_function("() => live.stream && live.stream.readyState === EventSource.OPEN")
            print("ok: a new build reloads the page once the composer is empty")

            # 10. Plain chat: a plan record (here one left "in progress" by a run that was stopped)
            # never shows as a card or pinned widget; only messages are rendered.
            db = sqlite3.connect(os.path.join(directory, "data", "app.sqlite"), timeout=10)
            card = {"type": "plan", "title": "Purana kaam", "steps": [
                {"title": "Pehla qadam", "status": "active"}, {"title": "Doosra qadam", "status": "pending"}]}
            plan_id = db.execute("INSERT INTO messages (bot_id, role, text, question, error, created_at) VALUES (?, 'plan', '', ?, 0, ?)",
                                 (bot, json.dumps(card), int(time.time() * 1000))).lastrowid
            db.commit()
            say("after a stopped plan")
            page.evaluate(f"refreshChat('{bot}')")
            shows("after a stopped plan", 5000)
            time.sleep(0.5)
            assert page.locator(".plan-card, .plan-spinner, .plan-step").count() == 0, "no plan card"
            assert "Pehla qadam" not in page.inner_text("#messages"), "plan steps are not shown"
            assert all(m["role"] != "plan" for m in server.call("GET", f"/api/bots/{bot}/messages"))
            # Each message is one keyed block (.m, display: contents) holding its rows.
            rows = page.locator("#messages > .m > *, #messages > :not(.m)").evaluate_all(
                "els => els.filter(e => !e.matches('.msg-row, .timestamp')).map(e => e.className)")
            assert not rows, f"only message rows in the chat: {rows}"
            print("ok: no plan card, plain messages only")

            # 11. The server restarts; a plan left in progress before it shows as ended.
            server.stop()
            time.sleep(1)
            server.start()
            say("after restart")
            shows("after restart", 35000)
            print("ok: a server restart reconnects with backoff")
            saved = json.loads(db.execute("SELECT question FROM messages WHERE id = ?", (plan_id,)).fetchone()[0])
            db.close()
            assert all(s["status"] != "active" for s in saved["steps"]), saved
            print("ok: a plan left in progress before the restart has ended")
            browser.close()
    finally:
        server.stop()
        shutil.rmtree(directory, ignore_errors=True)
    print("all live update checks passed")


if __name__ == "__main__":
    main()
