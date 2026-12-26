// Preloaded into the app under preview (NODE_OPTIONS=--require). Server-side fetches to the
// preview's own hostname go to the gateway inside this computer (that name does not resolve
// here), and requests to the owner's live websites fail: a preview never reads or
// writes real data.
"use strict";
const GATEWAY = process.env.ZEV_PREVIEW_GATEWAY;
const HOSTS = (process.env.ZEV_PREVIEW_LIVE || "").toLowerCase().split(",").filter(Boolean);
const LIVE = { test: (name) => HOSTS.some((h) => String(name).toLowerCase() === h || String(name).toLowerCase().endsWith(`.${h}`)) };
const PREVIEW = /\.zev-preview\.invalid$/i;

function refuse(host) {
  return new Error(`Zev preview: ${host} is a live service and is blocked in previews. Use the stub API (fixtures).`);
}

const original = globalThis.fetch;
if (original) {
  globalThis.fetch = function (input, init) {
    const href = typeof input === "string" ? input : input instanceof URL ? input.href : input && input.url;
    let url;
    try {
      url = new URL(href);
    } catch {
      return original.call(this, input, init);
    }
    if (LIVE.test(url.hostname)) return Promise.reject(refuse(url.hostname));
    if (GATEWAY && PREVIEW.test(url.hostname)) {
      const target = `${GATEWAY}${url.pathname}${url.search}`;
      input = typeof input === "string" || input instanceof URL ? target : new Request(target, input);
    }
    return original.call(this, input, init);
  };
}

for (const name of ["http", "https"]) {
  const mod = require(`node:${name}`);
  for (const fn of ["request", "get"]) {
    const real = mod[fn];
    mod[fn] = function (...args) {
      const first = args[0];
      let host;
      try {
        host = typeof first === "string" || first instanceof URL ? new URL(first).hostname : first && (first.hostname || first.host);
      } catch {
        host = undefined;
      }
      if (host && LIVE.test(String(host).split(":")[0])) throw refuse(host);
      return real.apply(this, args);
    };
  }
}
