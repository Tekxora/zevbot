"""Live voice typing against a stand-in for Gemini Live: python3 web/tests/voice_live_e2e.py [botd]

Checks what a long dictation needs: the older model takes over when the new one is refused, a
session that gets old or breaks in the middle of a phrase is replaced, and no audio is lost.
"""
import asyncio, json, base64, os, subprocess, sys, tempfile, time, urllib.request
import websockets

BOTD = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "../../target/debug/botd")
PORT, FAKE = 3937, 3938
FRAMES = 160
seen = {"models": [], "sessions": 0, "breaks": 0}


async def gemini(ws):
    setup = json.loads(await ws.recv())["setup"]
    seen["models"].append((setup["model"], tuple(setup["inputAudioTranscription"]["languageCodes"])))
    assert "Zev" in setup["inputAudioTranscription"]["customVocabulary"]
    if "transcribe-live-1" in setup["model"]:
        await ws.close(1008, "models/gemini-transcribe-live-1 is not found for API version v1beta")
        return
    await ws.send(json.dumps({"setupComplete": {}}))
    seen["sessions"] += 1
    mine, heard = seen["sessions"], []

    async def final():
        if heard:
            await ws.send(json.dumps({"serverContent": {"inputTranscription": {"text": " ".join(heard)}}}))
            heard.clear()

    async for m in ws:
        v = json.loads(m)["realtimeInput"]
        if v.get("audioStreamEnd"):
            await final()
            continue
        n = int.from_bytes(base64.b64decode(v["audio"]["data"])[:2], "little")
        heard.append(f"f{n}")
        if len(heard) % 4 == 0:
            await ws.send(json.dumps({"serverContent": {"interimInputTranscription": {"text": " ".join(heard)}}}))
        if len(heard) == 9 and mine == 2:  # breaks in the middle of a phrase
            seen["breaks"] += 1
            ws.transport.abort()
            return
        if len(heard) >= 14:
            await final()


async def speak(frames, gap):
    async with websockets.connect(f"ws://127.0.0.1:{PORT}/api/voice-live") as ws:
        got, first, t0 = {"interim": 0, "final": 0}, None, time.time()

        async def talk():
            for n in range(frames):
                await ws.send(n.to_bytes(2, "little") + bytes(3198))
                await asyncio.sleep(gap)
            await ws.send(json.dumps({"type": "stop"}))
            return time.time()

        talking = asyncio.create_task(talk())
        async for m in ws:
            v = json.loads(m)
            if v["type"] in got:
                got[v["type"]] += 1
                first = first or time.time() - t0
            if v["type"] in ("done", "error"):
                return v, got, first, time.time() - await talking


async def main():
    data = tempfile.mkdtemp()
    env = {**os.environ, "PORT": str(PORT), "HOST": "127.0.0.1", "DATA_DIR": data, "WORKSPACE_DIR": data,
           "GEMINI_API_KEY": "test-key", "ZEV_GEMINI_LIVE_URL": f"ws://127.0.0.1:{FAKE}", "ZEV_GEMINI_LIVE_RENEW_MS": "2500"}
    async with websockets.serve(gemini, "127.0.0.1", FAKE):
        p = subprocess.Popen([BOTD], env=env, stdout=subprocess.DEVNULL, stderr=open(os.path.join(data, "log"), "w"))
        try:
            for _ in range(60):
                try:
                    await asyncio.to_thread(urllib.request.urlopen, f"http://127.0.0.1:{PORT}/api/state")
                    break
                except OSError:
                    await asyncio.sleep(.25)
            raw = await asyncio.to_thread(lambda: urllib.request.urlopen(f"http://127.0.0.1:{PORT}/api/voice-live/check").read())
            check = json.loads(raw)
            assert check["ok"] and check["model"] == "gemini-3.5-transcribe-live", check
            seen["sessions"] = 0
            done, got, first, after = await speak(FRAMES, .05)
            assert done["type"] == "done", (done, open(os.path.join(data, "log")).read()[-1500:])
            words = done["text"].split()
            missing = [n for n in range(FRAMES) if f"f{n}" not in words]
            assert not missing, f"lost audio {missing}"
            again = len(words) - len(set(words))
            assert again <= 5 * seen["sessions"], f"{again} pieces heard twice"
            assert seen["sessions"] >= 3 and seen["breaks"] == 1, seen
            assert got["interim"] > 10 and first < 1.5, (got, first)
            assert after < 4, f"done came {after:.1f}s after the last word"
            short, *_ = await speak(3, .05)
            assert short["text"].split() == ["f0", "f1", "f2"], short
            print(f"ok: {seen['sessions']} sessions, {got}, first words {first:.2f}s, done {after:.2f}s after stop, {again} heard twice")
        finally:
            p.terminate()


asyncio.run(main())
