// Waits until the previewed page answers through the gateway, or the app process exits, or the
// time is up. Prints one JSON line: {ready, status, seconds, exited}.
"use strict";
const http = require("node:http");
const fs = require("node:fs");
const [gateway, path, seconds, pidFile] = process.argv.slice(2);
const started = Date.now();
const limit = Number(seconds) * 1000;

function alive() {
  try {
    process.kill(Number(fs.readFileSync(pidFile, "utf8")), 0);
    return true;
  } catch {
    return false;
  }
}

function probe() {
  return new Promise((resolve) => {
    const req = http.get({ host: "127.0.0.1", port: Number(gateway), path, timeout: 120000 }, (res) => {
      res.resume();
      resolve(res.statusCode);
    });
    req.on("error", () => resolve(0));
    req.on("timeout", () => {
      req.destroy();
      resolve(0);
    });
  });
}

(async () => {
  let status = 0;
  for (;;) {
    status = await probe();
    const done = status > 0 && status !== 502;
    const exited = !alive();
    if (done || exited || Date.now() - started > limit) {
      console.log(JSON.stringify({ ready: status >= 200 && status < 400, status, seconds: Math.round((Date.now() - started) / 1000), exited }));
      return;
    }
    await new Promise((r) => setTimeout(r, 2000));
  }
})();
