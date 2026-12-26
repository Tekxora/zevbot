"""Isolated owner UI tests using a temporary ZevBot instance."""
import json
import os
import sqlite3
import tempfile
import time
from pathlib import Path

from live_updates_e2e import Server, free_port, sync_playwright, expect, ROOT


def run(root):
    server = Server(free_port(), root)
    server.start()
    try:
        bots = server.call("GET", "/api/state")["bots"]
        bot = bots[0]["id"] if bots else server.call("POST", "/api/bots", {"name": "Test"})["id"]
        db = sqlite3.connect(Path(root, "data", "app.sqlite"))
        question = {"title": "Pick a format", "options": ["Short", "Long"]}
        def add(q):
            mid = db.execute("INSERT INTO messages (bot_id,role,text,question,error,created_at) VALUES (?, 'bot','',?,0,?)",
                             (bot, json.dumps(q, separators=(',', ':'), sort_keys=True), int(time.time()*1000))).lastrowid
            db.commit()
            return mid
        def state(mid):
            return json.loads(db.execute("SELECT question FROM messages WHERE id=?", (mid,)).fetchone()[0])
        mid = add(question)
        folder = Path(root, "data", "outputs", bot, "downloads")
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "sample.txt").write_text("hello")
        (folder / "link").symlink_to(folder / "sample.txt")
        path = f"/api/bots/{bot}/browser-files"
        assert [f["name"] for f in server.call("GET", path)] == ["sample.txt"]
        with sync_playwright() as p:
            browser = p.chromium.launch(executable_path=os.environ.get("CHROME") or None)
            page = browser.new_page()
            page.set_default_timeout(6000)
            errors = []
            page.on("pageerror", lambda err: errors.append(str(err)))
            page.route("**/screen", lambda r: r.fulfill(json={"size": "1920x1080", "url":"about:blank"}))
            page.goto(server.base + "/app")
            page.click(".custom-answer")
            expect(page.locator("#reply-chip")).to_contain_text(question["title"])
            page.fill("#input", "Medium")
            page.press("#input", "Enter")
            expect(page.locator(".question.answered").first).to_contain_text("Answered")
            assert state(mid)["state"] == "answered"
            plain = add(question)
            server.call("POST", f"/api/bots/{bot}/messages", {"text":"Something else"})
            assert state(plain)["state"] == "answered"
            for protected in [dict(question, handoff=True), dict(question, type="approval", state="pending")]:
                ask = add(protected)
                server.call("POST", f"/api/bots/{bot}/messages", {"text":"status"})
                assert state(ask) in (protected, dict(protected, state="expired")), state(ask)
            for kind in ["paste","drop"]:
                page.evaluate("""kind => {
                    const data = new DataTransfer(), canvas = document.createElement('canvas');
                    canvas.width=80;canvas.height=40;
                    const bytes = Uint8Array.from(atob(canvas.toDataURL().split(',')[1]), c=>c.charCodeAt(0));
                    data.items.add(new File([bytes],kind+'.png',{type:'image/png'}));
                    $('input').dispatchEvent(kind==='paste' ? new ClipboardEvent(kind,{clipboardData:data,bubbles:true}) :
                        new DragEvent(kind,{dataTransfer:data,bubbles:true}));
                }""",kind)
                expect(page.locator("#attachments button.att-face")).to_have_count(1 if kind == "paste" else 2)
            draft = "Line one\n\n    indented  text\nLast line"
            page.fill("#input", draft)
            page.reload()
            expect(page.locator("#input")).to_have_value(draft)
            expect(page.locator("#attachments button.att-face")).to_have_count(2)
            expect(page.locator("#attachments .att-face img").first).to_be_visible()
            page.evaluate(r"""() => {
              const dt=new DataTransfer();dt.setData('text/plain','\n  pasted  words\n');
              const input=$('input');input.setSelectionRange(input.value.length,input.value.length);
              input.dispatchEvent(new ClipboardEvent('paste',{clipboardData:dt,bubbles:true,cancelable:true}));
            }""")
            expect(page.locator("#input")).to_have_value(draft+"\n  pasted  words\n")
            page.evaluate("saveComposer()")
            html = page.evaluate(r"""() => md('Summary\n- First\n- Second\nValues\n| Item | Amount |\n\n|---|---|\n\n| Sample | 12 |')""")
            assert "<table>" in html and "<ul>" in html, html
            page.evaluate("""html => {$('messages').innerHTML='<div class="m"><div class="msg-row bot" data-msg="101"><div class="bubble">'+html+'</div>'+messageActions({id:101,text:'Summary',at:Date.now()})+'</div></div>'}""",html)
            for theme in ["light","dark"]:
                page.evaluate("theme => document.documentElement.dataset.theme=theme",theme)
                page.screenshot(path=os.path.join(ROOT,"private",f"chat-{theme}-dec21.png"),full_page=True)
            for chart in ["pie","bar","line"]:
                html = page.evaluate("""chart => md('```zev-card\\n'+JSON.stringify({title:'Data',chart,items:[{title:'<img>',value:2},{title:'B',value:3}]})+'\\n```')""",chart)
                assert "zev-card-row" in html and "<img>" not in html and "&lt;img&gt;" in html
            page.evaluate("openScreen()")
            page.click("#screen-files")
            expect(page.locator("#screen-storage")).to_contain_text("sample.txt")
            for width in [1280, 1024, 390]:
                page.set_viewport_size({"width":width,"height":780})
                if width > 900:
                    page.press("#screen-resize","ArrowLeft")
                box = page.locator("#screen-frame").bounding_box()
                assert box["height"] > 1 and abs(box["width"]/box["height"]-16/9)<.02, box
            assert not errors, errors
            browser.close()
        db.close()
    finally:
        server.stop()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as root:
        run(root)
    print("Browser and chat checks passed")
