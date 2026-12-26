// Zev preview gateway: runs inside the bot's computer only. It serves a stub API for the app
// under preview and passes every other request to the app's dev server. It never talks to live
// services: the computer has no route to the server's databases, and the owner's live websites are
// refused by the preload (net.cjs) in the app itself.
"use strict";
const http = require("node:http");
const net = require("node:net");
const fs = require("node:fs");

const DIR = process.env.ZEV_PREVIEW_DIR || "/tmp/zev-preview";
const PORT = Number(process.env.ZEV_PREVIEW_GATEWAY_PORT);
const APP = Number(process.env.ZEV_PREVIEW_APP_PORT);
const STUB = "/api-stub";
const COOKIES = process.env.ZEV_PREVIEW_COOKIES || "";

function fixtures() {
  try {
    return JSON.parse(fs.readFileSync(`${DIR}/fixtures.json`, "utf8"));
  } catch {
    return {};
  }
}

function log(line) {
  fs.appendFile(`${DIR}/requests.log`, `${new Date().toISOString()} ${line}\n`, () => {});
}

// "GET /me", then "/me", then the longest "GET /zev/*" or "/zev/*" prefix.
function lookup(all, method, path) {
  for (const key of [`${method} ${path}`, path]) if (key in all) return { key, value: all[key] };
  let best = null;
  for (const key of Object.keys(all)) {
    if (!key.endsWith("*")) continue;
    const [m, p] = key.includes(" ") ? key.split(" ", 2) : [null, key];
    if (m && m !== method) continue;
    const prefix = p.slice(0, -1);
    if (path.startsWith(prefix) && (!best || prefix.length > best.prefix.length)) best = { key, value: all[key], prefix };
  }
  return best;
}

function stub(req, res, path) {
  const chunks = [];
  req.on("data", (c) => chunks.push(c));
  req.on("end", () => {
    const hit = lookup(fixtures(), req.method, path);
    const headers = { "content-type": "application/json", "cache-control": "no-store", "access-control-allow-origin": req.headers.origin || "*", "access-control-allow-credentials": "true" };
    if (req.method === "OPTIONS") {
      res.writeHead(204, { ...headers, "access-control-allow-headers": req.headers["access-control-request-headers"] || "*", "access-control-allow-methods": "GET,POST,PUT,PATCH,DELETE" });
      return res.end();
    }
    if (!hit) {
      log(`MISS ${req.method} ${path}`);
      res.writeHead(200, headers);
      return res.end(req.method === "GET" ? "{}" : '{"ok":true}');
    }
    log(`HIT ${req.method} ${path} (${hit.key})`);
    const v = hit.value;
    if (v && typeof v === "object" && Array.isArray(v.__sse)) {
      res.writeHead(200, { ...headers, "content-type": "text/event-stream" });
      for (const event of v.__sse) res.write(`${typeof event === "string" ? event : `data: ${JSON.stringify(event)}`}\n\n`);
      return res.end();
    }
    if (v && typeof v === "object" && "__status" in v) {
      res.writeHead(v.__status, headers);
      return res.end(JSON.stringify(v.__body ?? {}));
    }
    res.writeHead(200, headers);
    res.end(JSON.stringify(v));
  });
}

function withCookies(headers) {
  if (!COOKIES) return headers;
  const have = headers.cookie || "";
  const add = COOKIES.split(";").map((c) => c.trim()).filter((c) => c && !have.includes(`${c.split("=")[0]}=`));
  return add.length ? { ...headers, cookie: [have, ...add].filter(Boolean).join("; ") } : headers;
}

function toApp(req, res) {
  const upstream = http.request({ host: "127.0.0.1", port: APP, method: req.method, path: req.url, headers: withCookies(req.headers) }, (r) => {
    res.writeHead(r.statusCode || 502, r.headers);
    r.pipe(res);
  });
  upstream.on("error", (e) => {
    res.writeHead(502, { "content-type": "text/plain" });
    res.end(`Preview app is not answering yet (${e.code || e.message}). It may still be compiling.`);
  });
  req.pipe(upstream);
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, "http://preview.local");
  const path = url.pathname;
  if (path === "/__zev/health") {
    res.writeHead(200, { "content-type": "text/plain" });
    return res.end("ok");
  }
  if (path.startsWith("/__zev/marketing")) {
    res.writeHead(200, { "content-type": "text/html" });
    return res.end("<!doctype html><title>Preview</title><p>Marketing pages and real sign-in are not part of this preview. The stub API signs you in as the preview user.</p>");
  }
  if (path === STUB || path.startsWith(`${STUB}/`)) return stub(req, res, path.slice(STUB.length) || "/");
  toApp(req, res);
});

// Dev servers push updates over WebSockets (/_next/webpack-hmr): pass upgrades through.
server.on("upgrade", (req, socket, head) => {
  const upstream = net.connect(APP, "127.0.0.1", () => {
    const lines = [`${req.method} ${req.url} HTTP/${req.httpVersion}`];
    for (let i = 0; i < req.rawHeaders.length; i += 2) lines.push(`${req.rawHeaders[i]}: ${req.rawHeaders[i + 1]}`);
    upstream.write(`${lines.join("\r\n")}\r\n\r\n`);
    if (head && head.length) upstream.write(head);
    socket.pipe(upstream).pipe(socket);
  });
  upstream.on("error", () => socket.destroy());
  socket.on("error", () => upstream.destroy());
});

server.listen(PORT, "127.0.0.1", () => log(`gateway on ${PORT}, app on ${APP}`));
