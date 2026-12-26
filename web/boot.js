// Runs before the first paint. The page's look hangs on data-theme, so it is set here and not
// at the end of app.js; and the first data is asked for while the rest of the code still loads.
(() => {
  const root = document.documentElement;
  const stored = (key) => { try { return localStorage.getItem(key); } catch { return null; } };
  const saved = stored("zev_theme");
  root.dataset.mode = saved === "light" || saved === "dark" ? saved : "device";
  const dark = saved === "dark" || (saved !== "light" && matchMedia("(prefers-color-scheme: dark)").matches);
  root.dataset.theme = dark ? "dark" : "light";
  const early = window.zevEarly = {};
  const ask = (path) => { (early[path] = fetch(path, { cache: "no-store" })).catch(() => {}); };
  ask("/api/auth/status");
  ask("/api/state");
  ask("/api/delegations");
  const first = stored("zevPrimary");
  if (/^[\w-]{1,64}$/.test(first || "")) ask(`/api/bots/${first}/messages`);
  // Anything not used soon is old news by then.
  setTimeout(() => { for (const path in early) delete early[path]; }, 10000);
})();
