"""Runs in the bot's own computer. Packs the files a GPU job needs, at the paths they have here.

Links are followed to what they point at, so a project that borrows another project's folder still
works. Files the GPU machine already has (same size and time) are left out. Secrets stay here."""
import json, os, shutil, stat, sys, tarfile

d = sys.argv[1]
ask = json.load(open(d + "/ask.json"))
ROOTS = tuple(ask.get("roots") or ["/outputs", "/workspace"])
HIDDEN = {".git", ".gpu", ".preview", ".ssh", ".aws", ".gnupg", ".netrc", ".npmrc", ".pypirc", ".git-credentials"}


def secret(name):
    return name in HIDDEN or name == ".env" or name.startswith((".env.", "id_rsa", "id_ed25519")) or name.endswith(".pem")


def inside(p):
    return any(p.startswith(r + "/") for r in ROOTS)


entries, tops, skipped, seen = {}, [], [], set()


def add(p):
    """One path: links on the way to it are kept, and what they point at is added too."""
    p = os.path.normpath(p)
    if p in seen:
        return
    seen.add(p)
    if not inside(p):
        return
    root = next(r for r in ROOTS if p.startswith(r + "/"))
    at = root
    parts = p[len(root) + 1:].split("/")
    for i, part in enumerate(parts):
        if secret(part):
            skipped.append(p)
            return
        at = at + "/" + part
        if os.path.islink(at):
            entries[at] = None
            to = os.path.join(os.path.dirname(at), os.readlink(at))
            add(os.path.join(to, *parts[i + 1:]))
            return
    try:
        s = os.lstat(p)
    except OSError:
        return
    if stat.S_ISREG(s.st_mode):
        entries[p] = (s.st_size, int(s.st_mtime))
    elif stat.S_ISDIR(s.st_mode):
        names = sorted(os.listdir(p))
        if not names:
            entries[p] = None
        for n in names:
            add(p + "/" + n)


def fail(why):
    print(json.dumps({"error": why}))
    sys.exit(0)


sys.setrecursionlimit(20000)
for f in ask["files"]:
    p = os.path.normpath(f)
    if not inside(p):
        fail(f"{f}: send files from /outputs or /workspace, by their full path, and not the whole folder")
    if not os.path.exists(p):
        fail(f"{f} was not found")
    tops.append(p)
    add(p)

have = {}
if os.path.exists(d + "/have.json"):
    have = json.load(open(d + "/have.json"))
send = [p for p, v in entries.items() if v is None or have.get(p) != [v[0], v[1]]]
gone = [p for p in have if p not in entries and any(p == t or p.startswith(t + "/") for t in tops)]
size = sum(entries[p][0] for p in send if entries[p])
total = sum(v[0] for v in entries.values() if v)
if size > ask["limit"]:
    big = {}
    for p in send:
        if entries[p]:
            k = os.path.dirname(p)
            big[k] = big.get(k, 0) + entries[p][0]
    top = ", ".join(f"{k} {v >> 20} MB" for k, v in sorted(big.items(), key=lambda x: -x[1])[:5])
    fail(f"{size >> 20} MB is too much to send (limit {ask['limit'] >> 20} MB). Biggest folders: {top}. Send only what the command reads")
if shutil.disk_usage(d).free < size + (2 << 30):
    fail("The server's disk is too full to pack these files")
# Pictures, video and sound do not get smaller: squeezing 2 GB of them cost minutes for nothing.
MEDIA = (".jpg", ".jpeg", ".png", ".webp", ".mp4", ".mov", ".webm", ".mkv", ".mp3", ".m4a", ".aac", ".ogg", ".zip", ".gz", ".tgz", ".zst", ".woff2", ".safetensors")
media = sum(entries[p][0] for p in send if entries[p] and p.lower().endswith(MEDIA))
with tarfile.open(d + "/in.tgz", "w:gz", compresslevel=0 if media > size * 0.7 else 1) as t:
    for p in send:
        try:
            t.add(p, arcname=p.lstrip("/"), recursive=False)
        except FileNotFoundError:
            pass
json.dump(gone, open(d + "/gone.json", "w"))
print(json.dumps({"files": len(entries), "sent": len(send), "bytes": size, "total": total,
                  "archive": os.path.getsize(d + "/in.tgz"), "skipped": skipped[:20]}))
