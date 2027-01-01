"""The helper on the GPU machine: botd leaves requests in /zev/ask (calls of the functions below)
and reads their answers from /zev/answer. One helper runs per machine."""
import fcntl, glob, json, os, shutil, signal, subprocess, tarfile, threading, time

ZEV = "/zev"
ROOTS = ("/outputs", "/workspace")
os.makedirs(ZEV, exist_ok=True)


_now = threading.local()


def _say(v):
    """The answer to the request this thread works on."""
    path = f"{ZEV}/answer/{_now.id}.json"
    with open(path + ".tmp", "w") as f:
        json.dump(v, f)
    os.replace(path + ".tmp", path)


def _tail(path, n):
    try:
        with open(path, "rb") as f:
            f.seek(0, 2)
            f.seek(max(0, f.tell() - n))
            return f.read().decode("utf-8", "replace")
    except OSError:
        return ""


def zev_launch(id, script, cwd, env):
    """Starts a script in its own process group; zev_state follows it."""
    d = f"{ZEV}/{id}"
    os.makedirs(d, exist_ok=True)
    for n in ("exit", "log"):
        if os.path.exists(f"{d}/{n}"):
            os.remove(f"{d}/{n}")
    with open(d + "/cmd", "w") as f:
        f.write(script)
    os.makedirs(cwd, exist_ok=True)
    e = dict(os.environ)
    e.update(env)
    run = f"bash {d}/cmd > {d}/log 2>&1; echo $? > {d}/exit.tmp; mv {d}/exit.tmp {d}/exit"
    open(d + "/started", "w").write(str(time.time()))
    p = subprocess.Popen(["bash", "-c", run], cwd=cwd, env=e, start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    open(d + "/pid", "w").write(str(p.pid))
    _say({"ok": True})


def zev_state(id):
    d = f"{ZEV}/{id}"
    code = _tail(d + "/exit", 20).strip()
    _say({"exit": int(code) if code else None, "log": _tail(d + "/log", 6000), "known": os.path.isdir(d)})


def zev_idle(id):
    """Seconds since the job last wrote anything: its log, or a file under the roots."""
    newest = 0
    try:
        newest = os.path.getmtime(f"{ZEV}/{id}/log")
    except OSError:
        pass
    for r in ROOTS:
        for at, dirs, files in os.walk(r):
            dirs[:] = [x for x in dirs if x != "node_modules"]
            for n in files:
                try:
                    newest = max(newest, os.lstat(at + "/" + n).st_mtime)
                except OSError:
                    pass
    _say({"idle": max(0, int(time.time() - newest))})


def zev_kill(id):
    try:
        os.killpg(int(open(f"{ZEV}/{id}/pid").read()), signal.SIGKILL)
    except (OSError, ValueError):
        pass
    _say({"ok": True})


def zev_have(id):
    """What the machine already holds: {path: [size, time]}."""
    os.makedirs(f"{ZEV}/{id}", exist_ok=True)
    have = {}
    for r in ROOTS:
        for at, dirs, files in os.walk(r):
            for n in files:
                p = at + "/" + n
                if n.endswith(".real"):
                    continue
                try:
                    s = os.stat(p + ".real") if os.path.exists(p + ".real") else os.lstat(p)
                except OSError:
                    continue
                if not os.path.islink(p):
                    have[p] = [s.st_size, int(s.st_mtime)]
    path = f"{ZEV}/{id}/have.json"
    json.dump(have, open(path, "w"))
    _say({"path": path, "bytes": os.path.getsize(path)})


def zev_unpack(id, parts, gone):
    d = f"{ZEV}/{id}"
    for p in gone:
        for q in (p, p + ".real"):
            if q.startswith(tuple(r + "/" for r in ROOTS)) and os.path.lexists(q) and not os.path.isdir(q):
                os.remove(q)
    with open(d + "/in.tgz", "wb") as out:
        for i in range(parts):
            with open(f"{d}/in.{i}", "rb") as f:
                shutil.copyfileobj(f, out, 1 << 20)
            os.remove(f"{d}/in.{i}")
    r = subprocess.run(["tar", "-xzf", d + "/in.tgz", "-C", "/", "--no-same-owner", "--unlink-first"], capture_output=True, text=True)
    os.remove(d + "/in.tgz")
    if r.returncode:
        _say({"error": r.stderr[-400:]})
        return
    subprocess.run(["zev-gpu-chrome", *ROOTS])
    _say({"ok": True})


def zev_collect(id, patterns, limit):
    """Packs what the job made: files under the wanted paths that are newer than its start."""
    d = f"{ZEV}/{id}"
    start = float(open(d + "/started").read())
    files, missing = [], []
    for pat in patterns:
        found = 0
        for top in sorted(glob.glob(pat, recursive=True)):
            walk = [top] if not os.path.isdir(top) else [a + "/" + n for a, _, ns in os.walk(top) for n in ns]
            for p in walk:
                p = os.path.normpath(p)
                if os.path.isfile(p) and p.startswith("/outputs/") and os.stat(p).st_ctime >= start:
                    found += 1
                    if p not in files:
                        files.append(p)
        if not found:
            missing.append(pat)
    size = sum(os.path.getsize(p) for p in files)
    if size > limit:
        _say({"error": f"The results are {size >> 20} MB, over the limit of {limit >> 20} MB. Ask only for the finished files", "missing": missing})
        return
    path = d + "/out.tar"
    with tarfile.open(path, "w", dereference=True) as t:
        for p in files:
            t.add(p, arcname=p.lstrip("/"), recursive=False)
    _say({"path": path, "bytes": os.path.getsize(path), "files": [[p, os.path.getsize(p)] for p in files[:60]], "count": len(files), "missing": missing})


def _work(id, code):
    _now.id = id
    try:
        exec(code, globals())
    except BaseException as e:
        _say({"error": f"{type(e).__name__}: {e}"[:600]})


def _serve():
    lock = open(ZEV + "/lock", "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        return
    done = set()
    while True:
        for n in os.listdir(ZEV + "/ask"):
            id = n[:-5]
            if not n.endswith(".json") or id in done:
                continue
            try:
                code = json.load(open(f"{ZEV}/ask/{n}"))["code"]
            except (OSError, ValueError, KeyError):
                continue  # still being written
            done.add(id)
            threading.Thread(target=_work, args=(id, code), daemon=True).start()
        time.sleep(0.1)


if __name__ == "__main__":
    os.makedirs(ZEV + "/ask", exist_ok=True)
    os.makedirs(ZEV + "/answer", exist_ok=True)
    _serve()
