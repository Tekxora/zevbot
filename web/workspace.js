// The workspace: Content, Planner, Ads, Websites and Routines, beside the chat
// (ADR 0028, redesigned in ADR 0031). Stats, Projects and the detailed Ads view stay one click away.
// It reuses app.js's helpers ($, esc, api, bots, openChat, isPhone) and draws each view from the
// server's /api endpoints; the server's "workspace" events redraw the view that is on screen.
(() => {
  "use strict";
  const root = $("workspace");
  const shell = document.querySelector(".shell");
  const VIEWS = ["chat", "content", "planner", "articles", "ads", "websites", "routines", "stats", "projects"];
  // Views reached from another one light that one up in the sidebar.
  const PARENT = { stats: "content", projects: "routines" };
  const AREAS = { content: ["content", "planner", "jobs"], planner: ["planner"], articles: ["articles"], websites: ["websites", "routines", "articles"], routines: ["routines"], stats: ["stats", "planner"], projects: ["projects"], ads: ["ads"] };
  const PLATFORM = { youtube: ["YT", "YouTube"], instagram: ["IG", "Instagram"], facebook: ["f", "Facebook"], x: ["X", "X"], tiktok: ["TT", "TikTok"], linkedin: ["in", "LinkedIn"], meta: ["M", "Meta"], google: ["G", "Google"] };
  const STATUS = { draft: "Draft", approval: "Needs approval", scheduled: "Scheduled", publishing: "Publishing", published: "Published", failed: "Failed" };
  const STAGE = { inbox: "Inbox", research: "Research", prototype: "Prototype", approval: "Your approval", building: "Building", review: "Review", live: "Live", resolved: "Resolved" };
  const BRAND_COLORS = ["#5b8cff", "#f0883e", "#3fb950", "#d2a8ff", "#f85149", "#e3b341", "#39c5cf", "#db61a2"];
  const DAY = 86400000;

  let view = "chat";
  const ui = {
    planner: { mode: localStorage.getItem("zevPlanMode") || "list", anchor: startOfDay(Date.now()), brand: null, waiting: false },
    content: { brand: null, tab: "videos" },
    stats: { days: 28, brand: null },
    projects: { project: null },
    ads: { days: 30 },
    websites: { siteId: null },
    articles: { site: "all", status: "all", mode: "list", anchor: startOfDay(Date.now()) },
  };
  const cache = {};
  let drawerClose = null;

  // ---- small helpers ----
  function startOfDay(ms) { const d = new Date(ms); d.setHours(0, 0, 0, 0); return d.getTime(); }
  function addDays(ms, n) { const d = new Date(ms); d.setDate(d.getDate() + n); return d.getTime(); }
  function monday(ms) { const d = new Date(startOfDay(ms)); const k = (d.getDay() + 6) % 7; return addDays(d.getTime(), -k); }
  const dayKey = (ms) => { const d = new Date(ms); return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`; };
  const _vd = (ms) => { const d = new Date(ms ?? ""); return Number.isNaN(d.getTime()) ? null : d; };
const timeOf = (ms) => { const d = _vd(ms); return d ? d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : ""; };
  const dateLong = (ms) => { const d = _vd(ms); return d ? d.toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" }) : ""; };
  const dateShort = (ms) => { const d = _vd(ms); return d ? d.toLocaleDateString([], { day: "numeric", month: "short" }) : "Today"; };
  const ago = (ms) => {
    if (!ms) return "never";
    const m = Math.round((Date.now() - ms) / 60000);
    if (m < 1) return "just now";
    if (m < 60) return `${m} min ago`;
    if (m < 1440) return `${Math.round(m / 60)} h ago`;
    return dateShort(ms);
  };
  const num = (n) => {
    if (n == null) return "–";
    const a = Math.abs(n);
    if (a >= 1e6) return `${(n / 1e6).toFixed(a >= 1e7 ? 0 : 1)}M`;
    if (a >= 1e4) return `${(n / 1e3).toFixed(a >= 1e5 ? 0 : 1)}K`;
    return Math.round(n).toLocaleString();
  };
  const money = (n, cur = "USD") => {
    if (n == null) return "–";
    try { return new Intl.NumberFormat(undefined, { style: "currency", currency: cur, maximumFractionDigits: n >= 1000 ? 0 : 2 }).format(n); }
    catch { return `${n.toFixed(2)} ${cur}`; }
  };
  const pct = (n) => (n == null ? "–" : `${n.toFixed(2)}%`);
  function delta(now, before) {
    if (!before || now == null) return `<span class="delta flat">no earlier figures</span>`;
    const p = ((now - before) / before) * 100;
    const cls = Math.abs(p) < 0.5 ? "flat" : p > 0 ? "up" : "down";
    return `<span class="delta ${cls}">${p > 0 ? "+" : ""}${p.toFixed(0)}% vs before</span>`;
  }
  const pf = (p) => `<span class="pf ${esc(p)}" title="${esc(PLATFORM[p]?.[1] || p)}">${esc(PLATFORM[p]?.[0] || "?")}</span>`;
  const status = (s) => `<span class="status ${esc(s)}">${esc(STATUS[s] || s)}</span>`;
  // app.js fills `bots` once it has loaded; until then the views use their own copy.
  let team = [];
  const allBots = () => (bots.length ? bots : team);
  const botName = (id) => (allBots().find((b) => b.id === id)?.name) || "a bot";
  const ICON = {
    plus: '<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>',
    left: '<svg viewBox="0 0 24 24"><path d="M15 5l-7 7 7 7"/></svg>',
    right: '<svg viewBox="0 0 24 24"><path d="M9 5l7 7-7 7"/></svg>',
    close: '<svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg>',
    refresh: '<svg viewBox="0 0 24 24"><path d="M20 11a8 8 0 1 0-2.3 5.7M20 4v7h-7"/></svg>',
    gear: '<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/></svg>',
  };

  // ---- routing ----
  function wanted() {
    const p = new URLSearchParams(location.hash.slice(1));
    if (p.get("bot")) return "chat";
    const v = p.get("view");
    return VIEWS.includes(v) ? v : "chat";
  }
  function show(next) {
    view = VIEWS.includes(next) ? next : "chat";
    shell.dataset.tab = view;
    root.hidden = view === "chat";
    for (const a of document.querySelectorAll("[data-goto]")) {
      if ((a.dataset.goto === view || a.dataset.goto === PARENT[view]) && !a.classList.contains("brand")) a.setAttribute("aria-current", "page");
      else a.removeAttribute("aria-current");
    }
    closeDrawer();
    if (view === "chat") { if (typeof render === "function") render(true); return; }
    root.scrollTop = 0;
    paint();
    load();
  }
  document.addEventListener("click", (event) => {
    const link = event.target.closest("a[data-goto]");
    if (!link || event.metaKey || event.ctrlKey) return;
    event.preventDefault();
    const next = link.dataset.goto;
    history.replaceState(history.state, "", `#view=${next}`);
    show(next);
  });
  window.addEventListener("hashchange", () => show(wanted()));

  // ---- loading ----
  let loading = 0;
  async function load() {
    const v = view;
    if (v === "chat") return;
    const n = ++loading;
    try {
      const [data] = await Promise.all([fetchView(v), bots.length || team.length ? null : api("GET", "/api/bots").then((list) => { team = list; }, () => {})]);
      if (n !== loading || v !== view) return;
      cache[v] = data;
      cache[`${v}Error`] = null;
    } catch (e) {
      if (n !== loading) return;
      cache[`${v}Error`] = e.message;
    }
    paint();
  }
  function fetchView(v) {
    if (v === "planner") {
      const [from, to] = planRange();
      const brand = ui.planner.brand ? `&brand=${encodeURIComponent(ui.planner.brand)}` : "";
      return api("GET", `/api/planner?from=${from}&to=${to}${brand}`);
    }
    if (v === "stats") {
      const bq = ui.stats.brand ? `&brand=${encodeURIComponent(ui.stats.brand)}` : "";
      return Promise.all([
        api("GET", `/api/stats?days=${ui.stats.days}${bq}`),
        api("GET", `/api/stats/posts?days=${ui.stats.days}${bq}`).catch(() => ({ posts: [] })),
      ]).then(([st, ps]) => ({ ...st, postStats: ps.posts || [] }));
    }
    if (v === "projects") return api("GET", "/api/projects");
    if (v === "content") {
      return Promise.all([
        api("GET", "/api/content/overview"),
        api("GET", `/api/planner?from=${addDays(startOfDay(Date.now()), -30)}&to=${addDays(startOfDay(Date.now()), 60)}`),
      ]).then(([ov, pl]) => ({ ...ov, brands: pl.brands || [], posts: pl.posts || [] }));
    }
    if (v === "routines") return api("GET", "/api/routines");
    if (v === "ads") {
      return Promise.all([
        api("GET", `/api/ads?days=${ui.ads.days}`),
        api("GET", "/api/ads/plans").catch(() => ({ plans: [] })),
      ]).then(([ads, plans]) => ({ ...ads, plans: plans.plans || [] }));
    }
    if (v === "articles") {
      const params = new URLSearchParams();
      if (ui.articles.site && ui.articles.site !== "all") params.set("site", ui.articles.site);
      if (ui.articles.status && ui.articles.status !== "all") params.set("status", ui.articles.status);
      const qs = params.toString() ? "?" + params.toString() : "";
      return api("GET", `/api/article-planner/posts${qs}`);
    }
    if (v === "websites") {
      const sq = ui.websites.siteId ? `?site=${encodeURIComponent(ui.websites.siteId)}` : "";
      return Promise.all([
        api("GET", `/api/websites/overview${sq}`).catch(() => ({ sites: [], stats: {}, healthChecks: [], blogIdeas: [], connected: false })),
        api("GET", "/api/connections/google-sites").catch(() => ({ configured: false, connected: false })),
      ]).then(([ov, oauth]) => ({ ...ov, oauth }));
    }
    return api("GET", `/api/ads?days=${ui.ads.days}`);
  }
  let refreshTimer = 0;
  window.addEventListener("zev:workspace", (event) => {
    const area = event.detail?.area;
    if (view === "chat" || (area !== "all" && !AREAS[view]?.includes(area))) return;
    clearTimeout(refreshTimer);
    refreshTimer = setTimeout(load, 250);
  });

  const narrow = matchMedia("(max-width: 900px)");
  narrow.addEventListener("change", () => {
    delete root.dataset.markup;
    paint();
  });
  // One header row on every page: the page name on the left, buttons on the right. Views and
  // filters (List / Calendar, site and status chips) go into a filter menu in that same row; on a
  // narrow screen the page's actions join them. Calendar month arrows stay on the page.
  function compactHeader() {
    const head = root.querySelector(".ws-appbar");
    if (!head) return;
    const moved = [...root.querySelectorAll(".ws-head-switchers, .ws > .ws-toolbar")].filter(el => !el.querySelector(".plan-range"));
    // Keep the main button (and on a computer two more) in the row; the rest go in the menu.
    const acts = head.querySelector(":scope > .ws-actions");
    if (acts) {
      const items = [...acts.children];
      const primary = items.find(el => el.matches(".primary")) || null;
      const keep = new Set(narrow.matches
        ? (primary && primary.textContent.trim().length <= 14 ? [primary] : [])
        : [primary, ...items.filter(el => el !== primary).slice(0, 2)]);
      const extra = items.filter(el => !keep.has(el));
      if (extra.length) {
        const box = document.createElement("div");
        box.className = "ws-actions";
        box.append(...extra);
        moved.unshift(box);
      }
      if (!acts.children.length) acts.remove();
    }
    if (!moved.length) return;
    const menu = document.createElement("details");
    menu.className = "ws-controls";
    menu.innerHTML = '<summary aria-label="Filters and actions" title="Filters and actions"><svg viewBox="0 0 24 24"><path d="M3 7h4m4 0h10M3 17h10m4 0h4"/><circle cx="9" cy="7" r="2"/><circle cx="15" cy="17" r="2"/></svg></summary><div></div>';
    menu.lastElementChild.append(...moved);
    head.append(menu);
  }
  document.addEventListener("click", event => {
    const menu = root.querySelector(".ws-controls[open]");
    if (menu && (!menu.contains(event.target) || event.target.closest("[data-act]"))) menu.open = false;
  });
  root.addEventListener("keydown", event => {
    const menu = root.querySelector(".ws-controls[open]");
    if (menu && event.key === "Escape") {
      menu.open = false;
      menu.firstElementChild.focus();
    }
  });

  function paint() {
    if (view === "chat") return;
    const data = cache[view];
    const error = cache[`${view}Error`];
    let html;
    if (!data) html = `<div class="ws ws-wide">${error ? `<div class="banner danger">${esc(error)}</div>` : `<div class="empty">Loading…</div>`}</div>`;
    else html = { content, planner, articles, websites, routines, stats, projects, ads }[view](data);
    if (error && data) html = html.replace('<div class="ws ws-wide">', `<div class="ws ws-wide"><div class="banner danger">${esc(error)}</div>`);
    if (root.dataset.markup !== html) { root.innerHTML = html; root.dataset.markup = html; compactHeader(); }
  }
  const act = {};
  root.addEventListener("click", (event) => {
    const el = event.target.closest("[data-act]");
    if (!el || !root.contains(el)) return;
    const fn = act[el.dataset.act];
    if (fn) fn(el.dataset, el);
  });
  async function run(button, fn) {
    if (button) button.disabled = true;
    try { await fn(); }
    catch (e) { toast(e.message); }
    finally { if (button) button.disabled = false; }
  }
  function toast(text) {
    const old = document.querySelector(".ws-toast");
    old?.remove();
    const el = document.createElement("div");
    el.className = "ws-toast";
    el.textContent = text;
    document.body.append(el);
    setTimeout(() => el.remove(), 4200);
  }


  // ---- Phase 0 workspace views: Content, Ads, Websites, Routines (ADR 0031) ----
  const askZev = (text) => {
    const lead = (typeof primary === "function" && primary()) || allBots().find((b) => b.primary) || allBots()[0];
    history.replaceState(history.state, "", "#view=chat");
    show("chat");
    if (lead && typeof openChat === "function") openChat(lead.id);
    const input = $("input");
    if (input) {
      input.value = text || "";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      setTimeout(() => input.focus(), 60);
    }
  };
  window.zevAsk = askZev;
  act.ask = ({ text }) => askZev(text || "");
  act.goto = ({ view: v }) => { history.replaceState(history.state, "", "#view=" + v); show(v); };
  const pageHead = (title, switchers = "", actions = "") => '<header class="ws-head ws-appbar"><div class="ws-head-left"><h1>' + esc(title) + '</h1>' + (switchers ? '<div class="ws-head-switchers">' + switchers + '</div>' : '') + '</div>' + (actions ? '<div class="ws-actions">' + actions + '</div>' : '') + '</header>';

  const metrics = { clicks: "Clicks", impressions: "Impressions", ctr: "CTR", position: "Avg. position" };
  const shortDay = new Intl.DateTimeFormat("en-US", { month:"short", day:"numeric", timeZone:"UTC" });
  const fullDay = new Intl.DateTimeFormat("en-US", { weekday:"short", month:"short", day:"numeric", year:"numeric", timeZone:"UTC" });
  const tipDay = (v) => { const t = Date.parse(v); return Number.isNaN(t) ? String(v || "") : fullDay.format(t); };
  function websitesTrendSvg(data) {
    if (!data.daily?.length) return "";
    return `<section class="card search-trend">
      <zev-trend data-days="${esc(JSON.stringify(data.daily))}"></zev-trend>
    </section>`;
  }

  // Keep hover, keyboard navigation and metric changes entirely local.
  customElements.define("zev-trend", class extends HTMLElement {
    connectedCallback() {
      const days = JSON.parse(this.dataset.days).map(d => ({
        ...d, time: Date.parse(d.date), position: d.position || null,
        ctr: d.impressions ? 100 * d.clicks / d.impressions : null
      }));
      const format = (key,v) => v == null ? "—" : key === "ctr" ? pct(v) :
        key === "position" ? v.toFixed(1) : v.toLocaleString();
      this.innerHTML = `<div class="trend-head"><div><h2>Search performance</h2>
        <small>${shortDay.format(days[0].time)} – ${shortDay.format(days.at(-1).time)}</small></div>
        <div class="trend-options" role="group" aria-label="Chart metric">${Object.entries(metrics).map(([k,label]) =>
          `<button type="button" data-metric="${k}">${label}</button>`).join("")}</div></div>
        <div class="trend-plot" tabindex="0" role="slider" aria-valuemin="1" aria-valuemax="${days.length}">
          <div class="trend-lines"></div><div class="trend-cursor" hidden><i></i></div>
          <div class="trend-tip" hidden></div>
        </div>`;
      const plot = this.querySelector(".trend-plot"), lines = plot.firstElementChild;
      const tip = plot.lastElementChild, cursor = tip.previousElementSibling;
      const buttons = [...this.querySelectorAll("button")];
      const span = days.at(-1).time - days[0].time;
      const x = d => span ? (d.time - days[0].time) / span * 100 : 50;
      let index = days.length - 1, metric = "clicks", y;
      function hide() { cursor.hidden = tip.hidden = true; }
      function select(i, visible = true) {
        index = Math.max(0, Math.min(days.length - 1, i));
        const d = days[index], date = fullDay.format(d.time);
        plot.setAttribute("aria-valuenow", index + 1);
        plot.setAttribute("aria-valuetext", date + ", " + Object.keys(metrics).map(k => metrics[k] + " " + format(k,d[k])).join(", "));
        tip.innerHTML = `<strong>${esc(date)}</strong>` + Object.keys(metrics).map(k =>
          `<div class="${k === metric ? "selected" : ""}"><span>${esc(metrics[k])}</span><b>${esc(format(k,d[k]))}</b></div>`).join("");
        if (!visible) return hide();
        cursor.hidden = tip.hidden = false;
        cursor.style.left = x(d) + "%";
        cursor.firstElementChild.hidden = d[metric] == null;
        cursor.firstElementChild.style.top = y(d) + "%";
        const px = plot.clientWidth * x(d) / 100;
        const left = x(d) > 50 ? px - tip.offsetWidth - 14 : px + 14;
        tip.style.left = Math.max(0, Math.min(left, plot.clientWidth - tip.offsetWidth)) + "px";
      }
      function draw(key) {
        metric = key;
        plot.setAttribute("aria-label", metrics[key] + " by day");
        buttons.forEach(b => b.setAttribute("aria-pressed", b.dataset.metric === key));
        const rank = key === "position";
        const max = Math.max(1, ...days.map(d => d[key] || 0));
        const step = Math.ceil(max / 4), top = step * 4;
        y = d => rank ? (d[key] - 1) / top * 100 : 100 - d[key] / top * 100;
        const grid = Array.from({length:5}, (_,i) => {
          const tick = rank ? 1 + i * step : (4-i)*step;
          return `<div class="trend-grid" style="top:${rank ? (tick-1)/top*100 : i*25}%"><span>${num(tick)}${key==="ctr"?"%":""}</span></div>`;
        }).join("");
        const segments = [];
        days.forEach((d,i) => {
          if (d[key] == null) return;
          const prev = days[i-1];
          if (!prev || prev[key] == null || d.time-prev.time > DAY) segments.push([]);
          segments.at(-1).push([x(d),y(d)]);
        });
        const paths = segments.map(points => {
          const first = points[0][0], last = points.at(-1)[0];
          if (points.length === 1) return "";
          const line = points.join(" ");
          return `<polygon points="${first},100 ${line} ${last},100" fill="url(#search-fill)"/>
            <polyline points="${line}" fill="none" vector-effect="non-scaling-stroke"/>`;
        }).join("");
        const markers = segments.filter(a=>a.length===1 || a===segments.at(-1)).map(a=>{
          const [left,top] = a.at(-1);
          return `<i class="trend-end" style="left:${left}%;top:${top}%"></i>`;
        }).join("");
        lines.innerHTML = grid + `<svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
          <defs><linearGradient id="search-fill" x1="0" y1="0" x2="0" y2="1">
          <stop stop-color="currentColor" stop-opacity=".17"/><stop offset="1" stop-color="currentColor" stop-opacity=".01"/>
          </linearGradient></defs>${paths}</svg>` + markers +
          (segments.length ? "" : '<span class="trend-empty">No data for this metric</span>');
        select(index,false);
        labels();
      }
      function labels() {
        lines.querySelectorAll("time").forEach(t=>t.remove());
        const count = Math.min(days.length, Math.max(2, Math.min(9, Math.floor(plot.clientWidth/85))));
        for(let i=0;i<count;i++) {
          const time = document.createElement("time");
          const fraction = count === 1 ? .5 : i/(count-1);
          time.style.left = fraction*100+"%";
          time.textContent = shortDay.format(days[0].time + Math.round(span/DAY*fraction)*DAY);
          lines.append(time);
        }
      }
      buttons.forEach(b => b.onclick = () => draw(b.dataset.metric));
      plot.onpointerdown = plot.onpointermove = e => {
        const rect = plot.getBoundingClientRect();
        const target = (e.clientX - rect.left) / rect.width * 100;
        const nearest = days.reduce((best,d,i)=>Math.abs(x(d)-target)<Math.abs(x(days[best])-target)?i:best,0);
        if (nearest !== index || tip.hidden) select(nearest);
      };
      plot.onpointerleave = e => { if(e.pointerType !== "touch") hide(); };
      plot.onblur = plot.onpointercancel = hide;
      plot.onfocus = () => { if(plot.matches(":focus-visible")) select(index); };
      plot.onkeydown = e => {
        if (e.key === "Escape") return hide();
        const dest = {ArrowLeft:index-1,ArrowRight:index+1,ArrowUp:index+1,ArrowDown:index-1,Home:0,End:days.length-1}[e.key];
        if (dest != null) { e.preventDefault(); select(dest); }
      };
      draw(metric);
      this.resize = new ResizeObserver(()=>{hide(); labels();});
      this.resize.observe(plot);
    }
    disconnectedCallback() { this.resize?.disconnect(); }
  });

  const quiet = (title, text, button = "") => '<div class="card empty"><h3>' + esc(title) + '</h3>' + text + button + '</div>';
  const dotted = (tone, text) => '<span class="state"><i class="dot ' + tone + '"></i>' + esc(text) + '</span>';

  const REEL_STATUS = { planned: "Planned", rendering: "Rendering", ready: "Ready", approved: "Approved", scheduled: "Scheduled", published: "Published", failed: "Failed" };
  const viaBadge = (via) => via ? '<span class="via-badge ' + esc(via) + '">' + esc(via === "api" ? "API" : via === "pc" ? "PC" : "Browser") + '</span>' : "";
  const PLAY = '<svg viewBox="0 0 24 24"><path d="M8 5.5v13l11-6.5z"/></svg>';
  const DOTS = '<svg class="dots" viewBox="0 0 24 24"><circle cx="12" cy="5.5" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="12" cy="18.5" r="1.7"/></svg>';
  const clock = (s) => { const n = Math.round(s), h = Math.floor(n / 3600); return (h ? h + ":" + String(Math.floor(n / 60) % 60).padStart(2, "0") : Math.floor(n / 60)) + ":" + String(n % 60).padStart(2, "0"); };
  const fmtSec = (s) => { if (s == null) return ""; const m = Math.floor(s / 60), r = Math.round(s % 60); return m ? m + "m " + String(r).padStart(2, "0") + "s" : r + "s"; };
  const reelStatsInline = (st) => {
    if (!st) return "";
    const parts = [];
    if (st.views != null) parts.push(num(st.views) + " views");
    if (st.holdRate3s != null) parts.push(Number(st.holdRate3s).toFixed(0) + "% 3s hold");
    if (st.avgWatchSec != null) parts.push(Number(st.avgWatchSec).toFixed(1) + "s avg");
    return parts.length ? '<span class="reel-metrics">' + esc(parts.join(" · ")) + '</span>' : "";
  };

  function content(d) {
    const c = ui.content;
    const brands = d.brands || [];
    const brand = brands.find((b) => b.id === c.brand) || brands[0];
    if (brand && c.brand !== brand.id) c.brand = brand.id;
    const bid = brand?.id || null;
    const name = brand ? esc(brand.name) : "your brand";
    const styles = (d.styles || []).filter((s) => !bid || s.brandId === bid);
    const videos = (d.videos || []).filter((v) => !bid || v.brandId === bid);
    const ideas = (d.ideas || []).filter((i) => !bid || i.brandId === bid);
    const reels = (d.reels || []).filter((r) => !bid || r.brandId === bid);
    const styleName = (id) => styles.find((s) => s.id === id)?.name || "";

    const switcher = brands.length ? '<div class="seg brand-seg" role="group" aria-label="Brand">' + brands.map((b) => '<button type="button" data-act="contentBrand" data-id="' + esc(b.id) + '" aria-pressed="' + (brand && b.id === brand.id) + '">' + esc(b.name) + '</button>').join("") + '</div>' : "";
    const tabs = '<div class="seg" role="group" aria-label="Section">' + [["videos", "Videos"], ["shorts", "Shorts"], ["ideas", "Ideas & Hooks"], ["styles", "Brand Styles"]].map(([k, l]) => '<button type="button" data-act="contentTab" data-tab="' + k + '" aria-pressed="' + (c.tab === k) + '">' + l + '</button>').join("") + '</div>';

    const poster = (x) => x.posterUrl ? '<img src="' + esc(x.posterUrl) + '" alt="" loading="lazy">' : '<span class="no-poster" aria-hidden="true">' + PLAY + '</span>';
    const shortTile = (r) => {
      const busy = r.status === "rendering" || (r.status === "planned" && r.botId);
      const state = r.status === "planned" && r.botId ? "Being made" : REEL_STATUS[r.status] || r.status;
      return '<button type="button" class="short-tile" data-act="shortOpen" data-id="' + esc(r.id) + '" data-kind="' + (r.kind ? "video" : "reel") + '" aria-label="Open short ' + esc(r.title) + '">' +
        '<span class="short-frame' + (r.posterUrl ? "" : " blank") + '">' + poster(r) +
          (!r.kind && !["ready", "published"].includes(r.status) ? '<span class="short-state ' + esc(r.status) + (busy ? " busy" : "") + '">' + esc(state) + '</span>' : "") +
          (!r.posterUrl && r.hookText ? '<span class="short-hook">' + esc(r.hookText) + '</span>' : "") +
          (r.durationSec ? '<span class="clip-time">' + clock(r.durationSec) + '</span>' : "") + '</span>' +
        '<b>' + esc(r.title) + '</b>' + (r.stats?.views != null ? '<small>' + num(r.stats.views) + ' views</small>' : "") + '</button>';
    };
    const addShort = (video) => '<button type="button" class="short-tile add" data-act="reelNew" data-video="' + esc(video || "") + '"><span class="short-frame blank">' + ICON.plus + '</span><b>Add short</b></button>';

    let main;
    if (c.tab === "videos") {
      const diskBanner = d.disk && d.disk.ok === false
        ? '<div class="banner warn"><span class="grow">Render queue paused: ' + (d.disk.freeGb == null ? "free disk space is low" : "only " + esc(d.disk.freeGb) + " GB of disk space is free") + ' (it needs at least 8 GB).</span></div>'
        : "";
      const long = videos.filter((v) => v.kind !== "reel");
      const card = (v) => {
        const linked = reels.filter((r) => r.sourceVideoId === v.id);
        const sName = styleName(v.styleId);
        const meta = [v.kind === "ad" ? "Ad" : "", sName, dateShort(v.createdAt), linked.length ? linked.length + (linked.length === 1 ? " short" : " shorts") : ""].filter(Boolean);
        return '<article class="clip">' +
          '<button type="button" class="clip-frame' + (v.height > v.width ? " tall" : "") + (v.posterUrl ? "" : " blank") + '" data-act="videoOpen" data-id="' + esc(v.id) + '" aria-label="Play ' + esc(v.title) + '">' + poster(v) +
            '<span class="clip-play" aria-hidden="true">' + PLAY + '</span>' + (v.durationSec ? '<span class="clip-time">' + clock(v.durationSec) + '</span>' : "") + '</button>' +
          '<div class="clip-words"><div class="grow"><h3>' + esc(v.title) + '</h3><small>' + esc(meta.join(" · ")) + '</small></div>' +
            '<button type="button" class="btn ghost icon" data-act="videoEdit" data-id="' + esc(v.id) + '" aria-label="Edit ' + esc(v.title) + '" title="Edit">' + DOTS + '</button></div>' +
          '<div class="shorts-strip" role="group" aria-label="Shorts of ' + esc(v.title) + '">' + (linked.length ? linked.map(shortTile).join("") + addShort(v.id) : '<button type="button" class="btn" data-act="reelNew" data-video="' + esc(v.id) + '">+ Add short</button>') + '</div>' +
        '</article>';
      };
      main = diskBanner + (long.length ? '<div class="clips">' + long.map(card).join("") + '</div>'
        : quiet("No videos yet", "", '<button class="btn" data-act="videoNew">+ Add video</button> <button class="btn primary" data-act="ask" data-text="' + esc("Make shorts from this video: ") + '">Send a video to ZevBot</button>'));
    } else if (c.tab === "shorts") {
      const alone = [...reels.filter((r) => !videos.some((v) => v.id === r.sourceVideoId)), ...videos.filter((v) => v.kind === "reel")].sort((a, b) => b.createdAt - a.createdAt);
      main = '<div class="shorts-grid">' + addShort("") + alone.map(shortTile).join("") + '</div>';
    } else if (c.tab === "ideas") {
      main = ideas.length
        ? '<section class="card"><div class="card-head"><h2>Ideas & Hooks</h2><small>' + ideas.length + ' saved</small></div><div class="rows idea-grid2">' + ideas.map((i) =>
            '<button type="button" class="row" data-act="ideaEdit" data-id="' + esc(i.id) + '">' +
              '<span class="grow"><b>' + esc(i.title) + '</b>' +
              (i.hookText ? '<small>“' + esc(i.hookText) + '”</small>' : '') +
              (i.angle ? '<small>' + esc(i.angle) + '</small>' : '') +
              '</span>' +
              (i.hookType ? '<span class="pill-tag">' + esc(i.hookType) + '</span>' : '') +
              '<span class="status ' + esc(i.status) + '">' + esc(i.status) + '</span>' +
            '</button>'
          ).join("") + '</div></section>'
        : quiet("No saved ideas yet", "", '<button class="btn" data-act="ideaNew">+ New idea</button> <button class="btn primary" data-act="ask" data-text="' + esc("Give me 5 content ideas with hooks for this week for " + (brand ? brand.name : "my brand")) + '">Ask ZevBot for ideas</button>');
    } else {
      const styleCards = styles.map((s) => {
        const r = s.rules || {};
        const lines = [r.pacing, r.musicMood, r.captionsStyle, r.voice, r.endCard].filter(Boolean);
        return '<button type="button" class="style-card" data-act="styleEdit" data-id="' + esc(s.id) + '">' +
          '<div class="style-top"><b>' + esc(s.name) + '</b>' + (s.isDefault ? '<span class="pill-tag">Default</span>' : '') + '</div>' +
          (s.description ? '<small>' + esc(s.description) + '</small>' : '') +
          (lines.length ? '<div class="style-meta">' + lines.slice(0, 3).map((l) => '<span>' + esc(l) + '</span>').join("") + '</div>' : '') +
        '</button>';
      }).join("");
      main = '<section class="card"><div class="card-head"><h2>Brand styles</h2><small>Rules ZevBot follows when editing for ' + name + '</small></div><div class="card-body"><div class="style-grid">' +
        styleCards +
        '<button type="button" class="style-card add" data-act="styleNew"><b>+ New style</b><small>Save pacing, captions, music mood, voice and custom rules for ' + name + '.</small></button>' +
        '</div><p class="hint">Music and sound effects always come from the library; voice comes from ElevenLabs.</p></div></section>';
    }

    const primaryAction = c.tab === "videos"
      ? '<button class="btn" data-act="videoNew">+ Add video</button>'
      : c.tab === "shorts" ? '<button class="btn" data-act="reelNew" data-video="">+ Add short</button>'
      : c.tab === "ideas"
        ? '<button class="btn" data-act="ideaNew">+ New idea</button>'
        : '<button class="btn" data-act="styleNew">+ New style</button>';

    return '<div class="ws ws-wide">' +
      pageHead("Content", brands.length > 1 ? switcher : "", primaryAction + '<button class="btn" data-act="goto" data-view="stats">Post stats</button><button class="btn primary" data-act="ask" data-text="">Ask ZevBot</button>') +
      '<div class="studio-tabs">' + tabs + '</div>' +
      main + '</div>';
  }

  act.contentBrand = ({ id }) => { ui.content.brand = id; paint(); };
  act.contentTab = ({ tab }) => { ui.content.tab = tab; paint(); };
  const player = (x) => x.playUrl || x.outputUrl
    ? `<video class="reel-player" controls playsinline preload="metadata"${x.posterUrl ? ` poster="${esc(x.posterUrl)}"` : ""} src="${esc(x.playUrl || x.outputUrl)}"></video>`
    : x.posterUrl ? `<img class="reel-player" src="${esc(x.posterUrl)}" alt="">` : "";
  const openLink = (x) => x.openUrl ? `<a class="btn" href="${esc(x.openUrl)}" target="_blank" rel="noopener">Open on YouTube</a>` : "";
  const longText = (label, text) => text ? `<section class="studio-text"><h3>${label}</h3><p>${esc(text)}</p></section>` : "";
  act.videoOpen = ({ id }) => {
    const v = (cache.content?.videos || []).find((x) => x.id === id);
    if (!v) return;
    const body = (player(v) || `<p class="hint">No video file yet. Add it with Edit.</p>`) + longText("Notes", v.notes) + longText("Script", v.script);
    openDrawer(v.title, body, `${openLink(v)}<span class="grow"></span><button class="btn" data-edit>Edit</button><button class="btn primary" data-short>+ Add short</button>`, (el, close) => {
      el.classList.add("wide");
      el.querySelector("video")?.play().catch(() => {});
      el.querySelector("[data-edit]").addEventListener("click", () => { close(); videoDrawer(v); });
      el.querySelector("[data-short]").addEventListener("click", () => { close(); reelDrawer(null, v.id); });
    });
  };
  act.shortOpen = ({ id, kind }) => {
    if (kind === "video") return act.videoOpen({ id });
    const r = (cache.content?.reels || []).find((x) => x.id === id);
    if (!r) return;
    const video = (cache.content?.videos || []).find((x) => x.id === r.sourceVideoId);
    const editor = (cache.content?.editor || {}).name || "ZevBot";
    const made = r.playUrl || r.outputUrl;
    const facts = [REEL_STATUS[r.status] || r.status, video ? "From " + video.title : "", r.scheduledAt ? "Scheduled " + dateShort(r.scheduledAt) + ", " + timeOf(r.scheduledAt) : ""].filter(Boolean).join(" · ");
    const body = player(r) + `<p class="hint">${esc(facts)}</p>` + (r.stats ? `<p>${reelStatsInline(r.stats)}</p>` : "") +
      (r.proofUrl ? `<p><a href="${esc(r.proofUrl)}" target="_blank" rel="noopener">See the post</a></p>` : "") +
      (!made && r.botId && r.status === "planned" ? `<p class="hint">${esc(editor)} is working on this short.</p>` : "") +
      longText("Hook", r.hookText) + longText("Script", r.script) + longText("Angle", r.ideaAngle) + longText("Instructions", r.notes);
    const foot = `<button class="btn danger" data-delete>Delete</button>${openLink(r)}<span class="grow"></span>` +
      (made ? `<button class="btn primary" data-plan>${r.plannerPostId ? "Reschedule" : "Schedule"}</button>` : `<button class="btn primary" data-make>${r.botId ? "Ask again" : `Send to ${esc(editor)}`}</button>`);
    openDrawer(r.title, body, foot, (el, close, fail) => {
      el.querySelector("[data-plan]")?.addEventListener("click", () => { close(); scheduleReelDrawer(r); });
      el.querySelector("[data-make]")?.addEventListener("click", busy(el, fail, async () => {
        const out = await api("POST", `/api/content/reels/${encodeURIComponent(id)}/make`);
        close(); toast(`Sent to ${out.editor.name}.`); load();
      }));
      el.querySelector("[data-delete]").addEventListener("click", busy(el, fail, async () => {
        if (!confirm("Delete this short?")) return;
        await api("DELETE", `/api/content/reels/${encodeURIComponent(id)}`); close(); load();
      }));
    });
  };
  act.videoNew = () => videoDrawer(null);
  act.videoEdit = ({ id }) => { const v = (cache.content?.videos || []).find((x) => x.id === id); if (v) videoDrawer(v); };
  act.ideaNew = () => ideaDrawer(null);
  act.ideaEdit = ({ id }) => { const i = (cache.content?.ideas || []).find((x) => x.id === id); if (i) ideaDrawer(i); };
  act.styleNew = () => styleDrawer(null);
  act.styleEdit = ({ id }) => { const s = (cache.content?.styles || []).find((x) => x.id === id); if (s) styleDrawer(s); };
  act.reelNew = ({ video }) => reelDrawer(null, video);

  function videoDrawer(v) {
    const d = cache.content || {};
    const bid = v?.brandId || ui.content.brand || d.brands?.[0]?.id || "";
    const styles = (d.styles || []).filter((s) => s.brandId === bid);
    const body = `<p class="form-error" hidden></p>
      <label class="field"><span>Title</span><input name="title" maxlength="160" value="${esc(v?.title || "")}" placeholder="e.g. Store Launch Walkthrough"></label>
      <div class="field-row">
        <label class="field"><span>Kind</span><select name="kind"><option value="long_form" ${(!v || v.kind === "long_form") ? "selected" : ""}>Long video</option><option value="reel" ${v?.kind === "reel" ? "selected" : ""}>Short</option><option value="ad" ${v?.kind === "ad" ? "selected" : ""}>Ad</option></select></label>
        <label class="field"><span>Duration (sec)</span><input name="durationSec" type="number" min="0" step="1" value="${v?.durationSec ?? ""}" placeholder="Optional"></label>
      </div>
      <div class="field"><span>Video file</span><div class="file-pick"><span class="grow" data-file-name>${esc((v?.sourceUrlOrPath || "").split("/").pop() || "No file yet")}</span><button type="button" class="btn" data-upload>${v?.sourceUrlOrPath ? "Replace" : "Upload"}</button></div><input type="file" accept="video/mp4,video/quicktime,video/webm,.m4v" data-file hidden><input type="hidden" name="sourceUrlOrPath" value="${esc(v?.sourceUrlOrPath || "")}"></div>
      <label class="field"><span>YouTube link</span><input name="youtubeUrl" type="url" maxlength="300" value="${esc(v?.youtubeUrl || "")}" placeholder="Optional"></label>
      <label class="field"><span>Default style</span><select name="styleId"><option value="">None</option>${styles.map((s) => `<option value="${esc(s.id)}" ${v?.styleId === s.id ? "selected" : ""}>${esc(s.name)}</option>`).join("")}</select></label>
      <label class="field"><span>Notes</span><textarea name="notes" rows="3" placeholder="Key points, target audience, offer rules">${esc(v?.notes || "")}</textarea></label>`;
    const foot = `${v ? '<button class="btn danger" data-delete>Delete</button>' : ''}<span class="grow"></span><button class="btn primary" data-save>${v ? "Save" : "Add video"}</button>`;
    openDrawer(v ? "Edit video" : "Add video", body, foot, (el, close, fail) => {
      const file = el.querySelector("[data-file]"), pick = el.querySelector("[data-upload]"), save = el.querySelector("[data-save]");
      pick.addEventListener("click", () => file.click());
      file.addEventListener("change", busy(el, fail, async () => {
        const f = file.files[0];
        file.value = "";
        if (!f) return;
        const name = el.querySelector("[data-file-name]"), before = name.textContent;
        name.textContent = `Uploading ${f.name}…`;
        pick.disabled = save.disabled = true;
        try {
          const up = await apiBytes("POST", `/api/planner/media?name=${encodeURIComponent(f.name)}`, f);
          el.querySelector('[name="sourceUrlOrPath"]').value = up.path;
          name.textContent = f.name;
          const title = el.querySelector('[name="title"]');
          if (!title.value) title.value = f.name.replace(/\.[^.]+$/, "").replace(/[-_]+/g, " ");
        } catch (error) { name.textContent = before; throw error; } finally { pick.disabled = save.disabled = false; }
      }));
      el.querySelector("[data-save]").addEventListener("click", busy(el, fail, async () => {
        const payload = {
          brandId: bid,
          title: val(el, "title"),
          kind: val(el, "kind"),
          sourceUrlOrPath: val(el, "sourceUrlOrPath"),
          youtubeUrl: val(el, "youtubeUrl").trim(),
          durationSec: val(el, "durationSec") === "" ? null : Number(val(el, "durationSec")),
          styleId: val(el, "styleId") || null,
          notes: val(el, "notes"),
        };
        if (v) await api("PATCH", `/api/content/videos/${encodeURIComponent(v.id)}`, payload);
        else await api("POST", "/api/content/videos", payload);
        close(); load();
      }));
      el.querySelector("[data-delete]")?.addEventListener("click", busy(el, fail, async () => {
        if (!confirm("Delete this video?")) return;
        await api("DELETE", `/api/content/videos/${encodeURIComponent(v.id)}`); close(); load();
      }));
    });
  }

  function ideaDrawer(i) {
    const d = cache.content || {};
    const bid = i?.brandId || ui.content.brand || d.brands?.[0]?.id || "";
    const body = `<p class="form-error" hidden></p>
      <label class="field"><span>Title</span><input name="title" maxlength="160" value="${esc(i?.title || "")}" placeholder="e.g. 5-minute store setup"></label>
      <div class="field-row">
        <label class="field"><span>Hook type</span><input name="hookType" maxlength="60" value="${esc(i?.hookType || "")}" placeholder="POV, Contrarian, Demo"></label>
        <label class="field"><span>Status</span><select name="status">${["idea", "approved", "used", "archived"].map((s) => `<option value="${s}" ${(i?.status || "idea") === s ? "selected" : ""}>${s}</option>`).join("")}</select></label>
      </div>
      <label class="field"><span>Hook line</span><input name="hookText" maxlength="400" value="${esc(i?.hookText || "")}" placeholder="Opening 3-second hook"></label>
      <label class="field"><span>Idea angle</span><input name="angle" maxlength="400" value="${esc(i?.angle || "")}" placeholder="Why this angle converts"></label>
      <label class="field"><span>Notes</span><textarea name="notes" rows="3">${esc(i?.notes || "")}</textarea></label>`;
    const foot = `${i ? '<button class="btn danger" data-delete>Delete</button>' : ''}<span class="grow"></span><button class="btn primary" data-save>${i ? "Save" : "Save idea"}</button>`;
    openDrawer(i ? "Edit idea" : "New idea & hook", body, foot, (el, close, fail) => {
      el.querySelector("[data-save]").addEventListener("click", busy(el, fail, async () => {
        const payload = { brandId: bid, title: val(el, "title"), hookType: val(el, "hookType"), hookText: val(el, "hookText"), angle: val(el, "angle"), status: val(el, "status"), notes: val(el, "notes") };
        if (i) await api("PATCH", `/api/content/ideas/${encodeURIComponent(i.id)}`, payload);
        else await api("POST", "/api/content/ideas", payload);
        close(); load();
      }));
      el.querySelector("[data-delete]")?.addEventListener("click", busy(el, fail, async () => {
        if (!confirm("Delete this idea?")) return;
        await api("DELETE", `/api/content/ideas/${encodeURIComponent(i.id)}`); close(); load();
      }));
    });
  }

  function styleDrawer(s) {
    const d = cache.content || {};
    const bid = s?.brandId || ui.content.brand || d.brands?.[0]?.id || "";
    const r = s?.rules || {};
    const custom = Array.isArray(r.customRules) ? r.customRules.join("\n") : "";
    const body = `<p class="form-error" hidden></p>
      <label class="field"><span>Style name</span><input name="name" maxlength="80" value="${esc(s?.name || "")}" placeholder="e.g. Energetic Promo"></label>
      <label class="field"><span>Description</span><input name="description" maxlength="400" value="${esc(s?.description || "")}" placeholder="Short summary"></label>
      <label class="field"><span>Pacing</span><input name="pacing" value="${esc(r.pacing || "")}" placeholder="Fast cuts every 2-3s"></label>
      <label class="field"><span>Music mood</span><input name="musicMood" value="${esc(r.musicMood || "")}" placeholder="Tension / energetic beat"></label>
      <label class="field"><span>Captions style</span><input name="captionsStyle" value="${esc(r.captionsStyle || "")}" placeholder="Bold centered dialogue captions"></label>
      <label class="field"><span>Voice (ElevenLabs)</span><input name="voice" value="${esc(r.voice || "")}" placeholder="Voice name or id"></label>
      <label class="field"><span>End card</span><input name="endCard" value="${esc(r.endCard || "")}" placeholder="Clear offer CTA"></label>
      <label class="field"><span>Custom rules (one per line)</span><textarea name="customRules" rows="3" placeholder="Never promise a delivery date">${esc(custom)}</textarea></label>
      <label class="check"><input type="checkbox" name="isDefault" ${s?.isDefault ? "checked" : ""}><span>Default style for this brand</span></label>`;
    const foot = `${s ? '<button class="btn danger" data-delete>Delete</button>' : ''}<span class="grow"></span><button class="btn primary" data-save>${s ? "Save" : "Save style"}</button>`;
    openDrawer(s ? s.name : "New brand style", body, foot, (el, close, fail) => {
      el.querySelector("[data-save]").addEventListener("click", busy(el, fail, async () => {
        const rules = {
          pacing: val(el, "pacing").trim(),
          musicMood: val(el, "musicMood").trim(),
          captionsStyle: val(el, "captionsStyle").trim(),
          voice: val(el, "voice").trim(),
          endCard: val(el, "endCard").trim(),
          customRules: val(el, "customRules").split("\n").map((x) => x.trim()).filter(Boolean),
        };
        const payload = { brandId: bid, name: val(el, "name"), description: val(el, "description"), isDefault: el.querySelector('[name="isDefault"]').checked, rules };
        if (s) await api("PATCH", `/api/content/styles/${encodeURIComponent(s.id)}`, payload);
        else await api("POST", "/api/content/styles", payload);
        close(); load();
      }));
      el.querySelector("[data-delete]")?.addEventListener("click", busy(el, fail, async () => {
        if (!confirm("Delete this brand style?")) return;
        await api("DELETE", `/api/content/styles/${encodeURIComponent(s.id)}`); close(); load();
      }));
    });
  }

  // A new short: a title is enough; the bot that edits videos gets the order at once.
  function reelDrawer(r, videoId) {
    const d = cache.content || {};
    const video = (d.videos || []).find((x) => x.id === videoId);
    const bid = video?.brandId || ui.content.brand || d.brands?.[0]?.id || "";
    const styles = (d.styles || []).filter((s) => s.brandId === bid);
    const editor = d.editor?.name || "ZevBot";
    const body = `${video ? `<div class="short-from">${video.posterUrl ? `<img src="${esc(video.posterUrl)}" alt="">` : ""}<span><small>Promotes</small><b>${esc(video.title)}</b></span></div>` : ""}
      <label class="field"><span>Title or topic</span><input name="title" maxlength="160" placeholder="${video ? "e.g. The part where the watch opens" : "What is this short about?"}"></label>
      <label class="field"><span>Hook</span><input name="hookText" maxlength="400" placeholder="Leave empty and ${esc(editor)} writes one"></label>
      <label class="field"><span>Instructions</span><textarea name="notes" rows="3" maxlength="2000" placeholder="Optional"></textarea></label>
      <label class="field"><span>Style</span><select name="styleId"><option value="">Brand default</option>${styles.map((s) => `<option value="${esc(s.id)}">${esc(s.name)}</option>`).join("")}</select></label>
      ${video ? `<div class="field-row"><label class="field"><span>From (sec)</span><input name="startSec" type="number" min="0" step="0.5" placeholder="Any part"></label>
        <label class="field"><span>To (sec)</span><input name="endSec" type="number" min="0" step="0.5" placeholder="Any part"></label></div>` : ""}
      <p class="hint">${esc(editor)} gets a message at once, writes the script and makes the short.</p>`;
    openDrawer("Add short", body, `<button class="btn" data-plan>Only save</button><span class="grow"></span><button class="btn primary" data-save>Send to ${esc(editor)}</button>`, (el, close, fail) => {
      const save = (make) => busy(el, fail, async () => {
        const seconds = (name) => val(el, name) === "" ? null : Number(val(el, name));
        const title = val(el, "title").trim() || (video ? `Short: ${video.title}`.slice(0, 160) : "");
        if (!title) throw new Error("Write what the short is about.");
        await api("POST", "/api/content/reels", { brandId: bid, sourceVideoId: videoId || null, title, hookText: val(el, "hookText"), notes: val(el, "notes"),
          styleId: val(el, "styleId") || null, startSec: seconds("startSec"), endSec: seconds("endSec"), make });
        close(); if (make) toast(`Sent to ${editor}.`); load();
      });
      el.querySelector("[data-save]").addEventListener("click", save(true));
      el.querySelector("[data-plan]").addEventListener("click", save(false));
    });
  }

  function scheduleReelDrawer(r) {
    const d = cache.content || {};
    const b = (d.brands || []).find((x) => x.id === r.brandId);
    const profiles = b?.profiles || [];
    const nextHour = (() => { const t = new Date(); t.setMinutes(0, 0, 0); t.setHours(t.getHours() + 1); return t.getTime(); })();
    const body = `<p class="form-error" hidden></p>
      <label class="field"><span>Post title</span><input name="title" maxlength="120" value="${esc(r.title)}"></label>
      <label class="field"><span>Caption</span><textarea name="caption" rows="3">${esc(r.hookText || r.title)}</textarea></label>
      <label class="field"><span>Publish at</span><input name="at" type="datetime-local" value="${localInput(nextHour)}"></label>
      <div class="field"><span>Profiles</span>${profiles.length ? profiles.map((p) => `<label class="check"><input type="checkbox" name="target" value="${esc(p.id)}" checked>${pf(p.platform)}<span>${esc(p.handle)}</span>${p.api ? '<span class="api-badge">API</span>' : ""}</label>`).join("") : '<p class="hint">Add social profiles for this brand in Planner first.</p>'}</div>`;
    openDrawer("Schedule reel", body, `<span class="grow"></span><button class="btn primary" data-save ${profiles.length ? "" : "disabled"}>Schedule</button>`, (el, close, fail) => {
      el.querySelector("[data-save]")?.addEventListener("click", busy(el, fail, async () => {
        const targets = [...el.querySelectorAll('input[name="target"]:checked')].map((i) => ({ profileId: i.value, caption: "" }));
        const at = new Date(val(el, "at")).getTime();
        await api("POST", `/api/content/reels/${encodeURIComponent(r.id)}/schedule`, { title: val(el, "title"), caption: val(el, "caption"), at, targets });
        toast("Reel scheduled in Planner.");
        close(); load();
      }));
    });
  }

  function metaMoney(minor, currency) {
    if (minor == null || !currency) return "—";
    // Meta reports PKR in paisa even when the browser defaults to whole rupees.
    const format = new Intl.NumberFormat(undefined, {
      style: "currency", currency,
      ...(currency === "PKR" ? { minimumFractionDigits: 2, maximumFractionDigits: 2 } : {}),
    });
    return format.format(minor / 10 ** format.resolvedOptions().maximumFractionDigits);
  }

  function metaBilling(account) {
    if (!account.billing) return "";
    const events = account.billing.events || [];
    const rows = events.map(row => `<tr>
      <td>${esc(row.at?.slice(0, 10) || "—")}</td>
      <td>${esc(row.event)}</td>
      <td>${esc(row.transactionId || "—")}</td>
      <td>${esc(metaMoney(row.amountMinor, row.currency))}</td>
      </tr>`).join("");
    return `<details class="card-body">
      <summary>Billing events · ${events.length} in the last 30 days</summary>
      <p class="hint">Meta account activity. Check Billing Hub for final payment status.</p>
      ${account.billing.error ? `<p class="hint">${esc(account.billing.error)}</p>` :
        rows ? `<div class="table-wrap"><table class="tbl"><thead>
          <tr><th>Date</th><th>Event</th><th>Transaction</th><th>Amount</th></tr>
          </thead><tbody>${rows}</tbody></table></div>` : "<p>No billing events returned.</p>"}
      </details>`;
  }

  function metaReportCard(report) {
    if (!report) return "";
    const rows = report.accounts.map(account => {
      const totals = account.lastSevenDays?.[0];
      const statuses = Object.entries(account.adsByEffectiveStatus).map(([status, count]) =>
        `${num(count)} ${status.toLowerCase().replaceAll("_", " ")}`).join(" · ");
      return `<div class="row"><span class="grow"><b>${esc(account.name || account.id)}</b>
        <small>${esc(account.id)} · ${esc(statuses || "No ads returned")}</small></span>
        <b>${totals ? esc(money(Number(totals.spend), account.currency)) : "—"}</b></div>${metaBilling(account)}`;
    }).join("");
    return `<section class="card"><div class="card-head"><div><h2>Meta Ads performance</h2>
      <small>7-day spend · Synced ${esc(ago(report.updatedAt))}</small></div>
      <button type="button" class="btn" data-act="metaAdsLive">Refresh and view details</button>
      </div><div class="rows">${rows || '<div class="card-body">No ad accounts returned.</div>'}</div></section>`;
  }

  function websites(data) {
    const sites = data.sites || [];
    const active = data.activeSite || sites[0] || null;
    const stats = data.totals || {};
    const hc = data.healthCheck || null;
    const health = Array.isArray(hc?.issues) ? hc.issues : [];
    const ideas = data.blogIdeas || [];
    const connected = Boolean(data.googleConnected || data.oauth?.connected);
    const issuesCount = hc?.issuesCount ?? health.filter((h) => h.severity === "error" || h.severity === "warn").length;

    const freshness = active?.lastSyncAt ? `Updated ${new Date(active.lastSyncAt).toLocaleString()} · Recent search figures may change` : "Waiting for first sync";
    const sitePills = sites.length
      ? `<div class="site-strip">` + sites.map((s) => `<button class="seg-btn ${active && s.id === active.id ? "on" : ""}" data-act="webSelectSite" data-id="${esc(s.id)}">${esc(s.domain)}</button>`).join("") + `<span class="grow"></span><span class="faint">Last 28 days</span></div>`
      : "";

    const connectBanner = !connected
      ? `<section class="card"><div class="card-head"><div><h2>Google Search Console & Analytics</h2><small>Sign in once and pick which sites to track</small></div><div class="row-actions"><button class="btn" data-act="webChooseSites">+ Add site</button><button class="btn primary" data-act="webConnectGoogle">Connect Google</button></div></div><div class="card-body"><p class="hint">Connect Google with read-only Search Console & GA4 scopes to pull clicks, impressions, average position, visitors and automatic blog ideas.</p></div></section>`
      : "";

    const traffic = `<div class="figures">
      <div class="figure"><span>Clicks</span><b class="num">${esc(stats.clicks != null ? num(stats.clicks) : "–")}</b><small>Last 28 days</small></div>
      <div class="figure"><span>Impressions</span><b class="num">${esc(stats.impressions != null ? num(stats.impressions) : "–")}</b><small>${esc(freshness)}</small></div>
      <div class="figure"><span>Avg. position</span><b class="num">${esc(stats.avgPosition != null ? Number(stats.avgPosition).toFixed(1) : "–")}</b><small>Lower is higher</small></div>
      <div class="figure"><span>Active users</span><b class="num">${esc(active?.ga4PropertyId ? num(stats.visitors || 0) : "–")}</b><small>GA4 · Sum of daily counts</small></div>
    </div>`;

    const healthBadge = health.length
      ? (issuesCount > 0 ? `<span class="source-pill warn">${issuesCount} issue${issuesCount === 1 ? "" : "s"}</span>` : `<span class="source-pill ok">All clear</span>`)
      : `<small>Every day at 7:00 AM</small>`;

    const healthCard = `<section class="card"><div class="card-head"><div><h2>Morning health check</h2>${healthBadge}</div><button class="btn" data-act="webHealthCheck" ${active ? "" : "disabled"}>Run now</button></div>` +
      (health.length
        ? `<div class="rows">` + health.slice(0, 8).map((h) => `<div class="row">
            ${dotted(h.severity === "error" ? "bad" : h.severity === "warn" ? "warn" : "ok", h.kind || h.severity)}
            <span class="grow"><b>${esc(h.title)}</b><small>${esc(h.detail || h.url || "")} ${hc?.checkedAt ? ' · ' + esc(ago(hc.checkedAt)) : ''}</small></span>
          </div>`).join("") + `</div>`
        : '<div class="card-body"><p class="hint">No issues reported.</p></div>') + `</section>`;

    const ideasCard = `<section class="card"><div class="card-head"><div><h2>Blog ideas from Search</h2><small>From Search Console queries</small></div><button class="btn" data-act="ask" data-text="${esc("Suggest 3 new SEO ideas for " + (active ? active.domain : "my website") + "'s blog")}">More ideas</button></div>` +
      (ideas.length
        ? `<div class="rows">` + ideas.slice(0, 6).map((b) => `<div class="row">
            <span class="grow"><b>${esc(b.title)}</b><small>${b.query ? `Query: "${esc(b.query)}"` : ""}${b.impressions ? ` · ${num(b.impressions)} imp` : ""}${b.position ? ` · pos ${Number(b.position).toFixed(1)}` : ""}</small></span>
            <button class="btn" data-act="ask" data-text="${esc("Write a full SEO draft for this blog idea: " + b.title)}">Ask ZevBot to draft</button>
          </div>`).join("") + `</div>`
        : '<div class="card-body"><p class="hint">Once a site is synced, ZevBot generates blog post ideas directly from real search queries.</p></div>') + `</section>`;

    const headBtns = `<a class="btn" href="#view=articles" data-goto="articles">Articles Planner</a><button class="btn" data-act="webChooseSites">Choose sites</button>` +
      (connected ? `<button class="btn" data-act="webSync">Sync</button>` : "") +
      `<button class="btn primary" data-act="webEnableRoutines">Enable morning routines</button>`;

    return `<div class="ws ws-wide">${pageHead("Websites", sitePills, headBtns)}${connectBanner}${traffic}${websitesTrendSvg(data)}<div class="grid2">${healthCard}${ideasCard}</div></div>`;
  }

  function routines(list) {
    const rows = list.length
      ? '<section class="card"><div class="rows">' + list.map((r) => '<div class="row routine"><span class="grow"><b>' + esc(r.name) + '</b><small>' + esc(r.cron) + ' · ' + esc(botName(r.bot_id ?? r.botId)) + ' · last run ' + esc((r.last_run_at ?? r.lastRunAt) ? ago(r.last_run_at ?? r.lastRunAt) : 'never') + '</small><span class="instr">' + esc(r.instruction) + '</span></span>' +
        '<label class="switch" title="' + (r.enabled ? "On" : "Off") + '"><input type="checkbox" data-routine="' + esc(r.id) + '"' + (r.enabled ? " checked" : "") + ' aria-label="' + esc(r.name) + ' on or off"><span></span></label></div>').join("") + '</div></section>'
      : quiet("No routines yet", "", '<button class="btn primary" data-act="ask" data-text="Every morning at 7, ">New routine</button>');
    return '<div class="ws ws-wide">' + pageHead("Routines", "", '<button class="btn" data-act="goto" data-view="projects">Projects</button><button class="btn primary" data-act="ask" data-text="Create a new routine: ">New routine</button>') + rows + '</div>';
  }
  root.addEventListener("change", (event) => {
    const box = event.target.closest("input[data-routine]");
    if (!box) return;
    const id = box.dataset.routine;
    box.disabled = true;
    api("PATCH", "/api/routines/" + encodeURIComponent(id), { enabled: box.checked })
      .then((r) => { const x = (cache.routines || []).find((y) => y.id === id); if (x && r) x.enabled = r.enabled; toast(box.checked ? "Routine is on." : "Routine is paused."); })
      .catch((e) => { box.checked = !box.checked; toast(e.message); })
      .finally(() => { box.disabled = false; });
  });

  // ---- the drawer: one side sheet for every form ----
  function openDrawer(title, body, foot, onReady) {
    closeDrawer();
    const back = document.createElement("div");
    back.className = "drawer-back";
    const el = document.createElement("aside");
    el.className = "drawer";
    el.setAttribute("role", "dialog");
    el.setAttribute("aria-label", title);
    el.innerHTML = `<header class="drawer-head"><h2>${esc(title)}</h2><button type="button" class="btn ghost icon" data-close aria-label="Close">${ICON.close}</button></header>
      <div class="drawer-body">${body}<p class="form-error" hidden></p></div>${foot ? `<footer class="drawer-foot">${foot}</footer>` : ""}`;
    const shell = document.querySelector(".shell");
    const previousFocus = document.activeElement;
    if (shell) shell.inert = true;
    el.setAttribute("aria-modal", "true");
    document.body.append(back, el);
    const close = () => {
      back.remove(); el.remove(); drawerClose = null;
      document.removeEventListener("keydown", onKey);
      if (shell) shell.inert = false;
      previousFocus?.focus({ preventScroll: true });
    };
    const onKey = (e) => { if (e.key === "Escape") close(); };
    document.addEventListener("keydown", onKey);
    back.addEventListener("click", close);
    el.querySelector("[data-close]").addEventListener("click", close);
    drawerClose = close;
    const fail = (msg) => { const p = el.querySelector(".form-error"); p.textContent = msg; p.hidden = !msg; };
    onReady?.(el, close, fail);
    el.querySelector("input:not([type=checkbox]), textarea, select")?.focus({ preventScroll: true });
    return el;
  }
  function closeDrawer() { drawerClose?.(); }
  const val = (el, name) => el.querySelector(`[name="${name}"]`)?.value ?? "";
  function busy(el, fail, fn) {
    return async (event) => {
      const button = event.currentTarget;
      fail("");
      button.disabled = true;
      try { await fn(button); }
      catch (e) { fail(e.message); }
      finally { button.disabled = false; }
    };
  }
  const botOptions = (selected, none) => `${none ? `<option value="">${esc(none)}</option>` : ""}${allBots().map((b) => `<option value="${esc(b.id)}" ${b.id === selected ? "selected" : ""}>${esc(b.name)}</option>`).join("")}`;
  const localInput = (ms) => { const d = new Date(ms); d.setMinutes(d.getMinutes() - d.getTimezoneOffset()); return d.toISOString().slice(0, 16); };

  // ======================================================================
  // Planner
  // ======================================================================
  function planRange() {
    const p = ui.planner;
    if (p.mode === "week") { const s = monday(p.anchor); return [s, addDays(s, 7)]; }
    if (p.mode === "month") {
      const d = new Date(p.anchor); const first = new Date(d.getFullYear(), d.getMonth(), 1).getTime();
      const s = monday(first); const last = new Date(d.getFullYear(), d.getMonth() + 1, 0).getTime();
      return [s, addDays(monday(last), 7)];
    }
    return [addDays(p.anchor, -7), addDays(p.anchor, 42)];
  }
  function rangeLabel() {
    const p = ui.planner;
    if (p.mode === "month") return new Date(p.anchor).toLocaleDateString([], { month: "long", year: "numeric" });
    if (p.mode === "week") { const s = monday(p.anchor); return `${dateShort(s)} – ${dateShort(addDays(s, 6))}`; }
    return "Next 6 weeks";
  }
  const brandOf = (d, id) => d.brands.find((b) => b.id === id);

  function planner(d) {
    const p = ui.planner;
    const posts = p.waiting ? d.posts.filter((x) => x.status === "approval" || x.status === "failed") : d.posts;
    const profiles = d.brands.reduce((n, b) => n + b.profiles.length, 0);
    const waiting = posts.filter((x) => x.status === "approval");
    const failed = posts.filter((x) => x.status === "failed");
    const who = d.bot ? esc(d.bot.name) : "your social bot";
    const chips = `<div class="chips"><button class="chip" data-act="planWaiting" aria-pressed="${p.waiting}"><span class="dot warn"></span>Waiting for you<small>${d.posts.filter((x) => x.status === "approval" || x.status === "failed").length}</small></button><button class="chip" data-act="planBrand" data-id="" aria-pressed="${!p.brand}">All brands</button>${d.brands.map((b) => `<button class="chip" data-act="planBrand" data-id="${esc(b.id)}" aria-pressed="${p.brand === b.id}"><span class="dot" style="background:${esc(b.color)}"></span>${esc(b.name)}<small>${b.profiles.length}</small></button>`).join("")}</div>`;
    const seg = `<div class="seg" role="group" aria-label="View">${["list", "week", "month"].map((m) => `<button type="button" data-act="planMode" data-mode="${m}" aria-pressed="${p.mode === m}">${m[0].toUpperCase() + m.slice(1)}</button>`).join("")}</div>`;
    const nav = p.mode === "list" ? "" : `<div class="plan-range"><button class="btn icon" data-act="planMove" data-by="-1" aria-label="Earlier">${ICON.left}</button><button class="btn" data-act="planToday">Today</button><button class="btn icon" data-act="planMove" data-by="1" aria-label="Later">${ICON.right}</button><strong>${esc(rangeLabel())}</strong></div>`;
    let body;
    if (!profiles) body = `<div class="card empty"><h3>No profiles connected</h3><button class="btn primary" data-act="planBrands">Add profiles</button></div>`;
    else if (p.mode === "list") body = planList(d, posts);
    else body = planCalendar(d, posts);
    const banners = [
      waiting.length ? `<div class="banner warning"><span class="grow"><b>${waiting.length} ${waiting.length === 1 ? "post needs" : "posts need"} your approval.</b> A bot wrote ${waiting.length === 1 ? "it" : "them"}; nothing goes out until you approve.</span><button class="btn" data-act="planOpen" data-id="${esc(waiting[0].id)}">Review</button></div>` : "",
      failed.length ? `<div class="banner danger"><span class="grow"><b>${failed.length} ${failed.length === 1 ? "post" : "posts"} failed to publish.</b> Open ${failed.length === 1 ? "it" : "one"} to see why and retry.</span><button class="btn" data-act="planOpen" data-id="${esc(failed[0].id)}">Open</button></div>` : "",
    ].join("");
    return `<div class="ws ws-wide">
      <header class="ws-head ws-appbar"><div class="ws-head-left"><h1>Planner</h1><div class="ws-head-switchers">${seg}${chips}</div></div>
        <div class="ws-actions"><a class="btn" href="#view=articles" data-goto="articles">Articles</a><button class="btn" data-act="planBrands">${ICON.gear}Brands &amp; profiles</button><button class="btn primary" data-act="planNew" ${profiles ? "" : "disabled"}>${ICON.plus}New post</button></div></header>
      ${banners}
      ${nav ? `<div class="ws-toolbar">${nav}</div>` : ""}
      ${body}</div>`;
  }
  function postMeta(d, x) {
    const b = brandOf(d, x.brandId);
    const by = x.createdBy === "owner" ? "" : `<span>· by ${esc(botName(x.createdBy))}</span>`;
    const via = x.publishedVia ? viaBadge(x.publishedVia) : "";
    const proof = x.proofUrl ? `<span class="proof-chip" title="Verified publishing proof">Proof ✓</span>` : "";
    const st = x.stats ? reelStatsInline(x.stats) : "";
    return `<span class="post-meta">${b ? `<span class="brand-dot" style="background:${esc(b.color)}"></span>${esc(b.name)}` : ""}<span class="pfs">${x.targets.map((t) => pf(t.platform)).join("")}</span>${via}${proof}${st}${by}</span>`;
  }
  function planList(d, posts) {
    if (!posts.length) return `<div class="card empty"><h3>Nothing planned yet</h3><button class="btn primary" data-act="planNew">${ICON.plus}New post</button></div>`;
    const today = startOfDay(Date.now());
    const groups = new Map();
    for (const x of posts) { const k = startOfDay(x.at); if (!groups.has(k)) groups.set(k, []); groups.get(k).push(x); }
    return `<div class="plan-list">${[...groups].map(([k, list]) => `<section class="plan-day"><h3>${k === today ? "<b>Today</b> · " : k === addDays(today, 1) ? "<b>Tomorrow</b> · " : ""}${esc(dateLong(k))}</h3>
      ${list.map((x) => `<button type="button" class="post-row" data-act="planOpen" data-id="${esc(x.id)}"><span class="post-time">${esc(timeOf(x.at))}</span>
        <span class="post-main"><span class="post-title">${esc(x.title)}</span>${postMeta(d, x)}</span>${status(x.status)}</button>`).join("")}</section>`).join("")}</div>`;
  }
  function planCalendar(d, posts) {
    const [from, to] = planRange();
    const today = startOfDay(Date.now());
    const month = new Date(ui.planner.anchor).getMonth();
    const week = ui.planner.mode === "week";
    const byDay = new Map();
    for (const x of posts) { const k = dayKey(x.at); if (!byDay.has(k)) byDay.set(k, []); byDay.get(k).push(x); }
    const dows = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].map((n) => `<div class="cal-dow">${n}</div>`).join("");
    let cells = "";
    for (let t = from; t < to; t = addDays(t, 1)) {
      const list = byDay.get(dayKey(t)) || [];
      const max = week ? 12 : 3;
      const other = !week && new Date(t).getMonth() !== month;
      cells += `<div class="cal-cell${other ? " other" : ""}${t === today ? " today" : ""}"><div class="cal-top"><span class="cal-date">${week ? `${new Date(t).getDate()}` : new Date(t).getDate()}</span>${t >= today ? `<button type="button" class="cal-add" data-act="planNew" data-day="${t}" aria-label="New post on ${esc(dateLong(t))}">${ICON.plus}</button>` : ""}</div>
        ${list.slice(0, max).map((x) => `<button type="button" class="cal-post ${esc(x.status)}" style="--c:${esc(brandOf(d, x.brandId)?.color || "#5b8cff")}" data-act="planOpen" data-id="${esc(x.id)}" title="${esc(x.title)}"><time>${esc(timeOf(x.at))}</time><span>${esc(x.title)}</span></button>`).join("")}
        ${list.length > max ? `<button type="button" class="cal-more" data-act="planDay" data-day="${t}">+${list.length - max} more</button>` : ""}</div>`;
    }
    return `<div class="cal${week ? " week" : ""}">${dows}${cells}</div>`;
  }
  act.planWaiting = () => { ui.planner.waiting = !ui.planner.waiting; paint(); };
  act.planBrand = ({ id }) => { ui.planner.brand = id || null; load(); paint(); };
  act.planMode = ({ mode }) => { ui.planner.mode = mode; localStorage.setItem("zevPlanMode", mode); if (mode === "list") ui.planner.anchor = startOfDay(Date.now()); load(); paint(); };
  act.planToday = () => { ui.planner.anchor = startOfDay(Date.now()); load(); };
  act.planMove = ({ by }) => {
    const p = ui.planner; const n = Number(by);
    if (p.mode === "week") p.anchor = addDays(p.anchor, 7 * n);
    else { const d = new Date(p.anchor); p.anchor = new Date(d.getFullYear(), d.getMonth() + n, 1).getTime(); }
    load();
  };
  act.planDay = ({ day }) => { ui.planner.mode = "week"; ui.planner.anchor = Number(day); load(); };
  act.planOpen = ({ id }) => { const x = cache.planner?.posts.find((p) => p.id === id); if (x) postDrawer(x); };
  act.planNew = ({ day }) => postDrawer(null, day ? Number(day) : null);
  act.planBrands = () => brandsDrawer();

  const YT_LANGS = [["", "Default"], ["en", "English (en)"], ["ur", "Urdu (ur)"], ["hi", "Hindi (hi)"], ["ar", "Arabic (ar)"], ["es", "Spanish (es)"], ["fr", "French (fr)"], ["de", "German (de)"], ["tr", "Turkish (tr)"]];
  const YT_CATS = [["22", "People & Blogs (22)"], ["28", "Science & Tech (28)"], ["27", "Education (27)"], ["24", "Entertainment (24)"], ["26", "Howto & Style (26)"], ["10", "Music (10)"], ["20", "Gaming (20)"], ["1", "Film & Animation (1)"]];
  const triVal = (v) => v === true ? "true" : v === false ? "false" : "";
  const parseTri = (v) => v === "true" ? true : v === "false" ? false : undefined;
  const optHtml = (list, cur) => list.map(([v, l]) => `<option value="${esc(v)}" ${String(cur ?? "") === String(v) ? "selected" : ""}>${esc(l)}</option>`).join("");

  function renderPlatformSettingsHtml(platforms, ps, disabled) {
    const dis = disabled ? "disabled" : "";
    const list = [...new Set(platforms)];
    if (!list.length) return `<p class="faint" style="margin:0;font-size:12.5px">Select at least one target profile above to configure platform settings.</p>`;
    return list.map((plat) => {
      const s = ps?.[plat] || {};
      if (plat === "youtube") {
        const tagsStr = Array.isArray(s.tags) ? s.tags.join(", ") : (s.tags || "");
        return `<div class="ps-group" data-ps-plat="youtube">
          <div class="ps-group-title">YouTube Settings</div>
          <div class="ps-grid">
            <label class="field"><span>Privacy Status</span><select data-ps="youtube.privacyStatus" ${dis}>${optHtml([["public", "Public"], ["unlisted", "Unlisted"], ["private", "Private"]], s.privacyStatus || "public")}</select></label>
            <label class="field"><span>AI / Synthetic Content</span><select data-ps="youtube.containsSyntheticMedia" ${dis}>${optHtml([["", "Unset"], ["false", "No (Not AI/altered)"], ["true", "Yes (Altered/synthetic)"]], triVal(s.containsSyntheticMedia))}</select></label>
            <label class="field"><span>Video Language</span><select data-ps="youtube.defaultLanguage" ${dis}>${optHtml(YT_LANGS, s.defaultLanguage || "")}</select></label>
            <label class="field"><span>Audio Language</span><select data-ps="youtube.defaultAudioLanguage" ${dis}>${optHtml(YT_LANGS, s.defaultAudioLanguage || "")}</select></label>
            <label class="field"><span>Category</span><select data-ps="youtube.categoryId" ${dis}>${optHtml(YT_CATS, s.categoryId || "22")}</select></label>
            <label class="field"><span>License</span><select data-ps="youtube.license" ${dis}>${optHtml([["youtube", "Standard YouTube"], ["creativeCommon", "Creative Commons"]], s.license || "youtube")}</select></label>
          </div>
          <label class="field"><span>Tags (comma-separated)</span><input data-ps="youtube.tags" value="${esc(tagsStr)}" placeholder="e.g. tutorial, tech, shorts" ${dis}></label>
          <label class="field"><span>Custom Thumbnail (path or URL)</span>
            <div class="ps-thumb-row"><input data-ps="youtube.thumbnail" value="${esc(s.thumbnail || "")}" placeholder="/outputs/thumb.jpg or upload" ${dis}>${disabled ? "" : `<button type="button" class="btn" data-ps-upload="youtube.thumbnail">Upload</button><input type="file" accept="image/*" hidden data-ps-file="youtube.thumbnail">`}</div>
          </label>
          <div class="ps-grid">
            <label class="field"><span>Playlist ID (optional)</span><input data-ps="youtube.playlistId" value="${esc(s.playlistId || "")}" placeholder="PL..." ${dis}></label>
            <label class="field"><span>Scheduled publishAt (ISO, private)</span><input data-ps="youtube.publishAt" value="${esc(s.publishAt || "")}" placeholder="2026-12-30T15:00:00Z" ${dis}></label>
          </div>
          <div class="ps-checks">
            <label class="check"><input type="checkbox" data-ps="youtube.selfDeclaredMadeForKids" ${s.selfDeclaredMadeForKids ? "checked" : ""} ${dis}><span>Made for kids</span></label>
            <label class="check"><input type="checkbox" data-ps="youtube.embeddable" ${s.embeddable !== false ? "checked" : ""} ${dis}><span>Embeddable</span></label>
            <label class="check"><input type="checkbox" data-ps="youtube.publicStatsViewable" ${s.publicStatsViewable !== false ? "checked" : ""} ${dis}><span>Public stats</span></label>
            <label class="check"><input type="checkbox" data-ps="youtube.notifySubscribers" ${s.notifySubscribers !== false ? "checked" : ""} ${dis}><span>Notify subscribers</span></label>
          </div>
        </div>`;
      }
      if (plat === "instagram") {
        const collabs = Array.isArray(s.collaborators) ? s.collaborators.join(", ") : (s.collaborators || "");
        return `<div class="ps-group" data-ps-plat="instagram">
          <div class="ps-group-title">Instagram Settings</div>
          <div class="ps-grid">
            <label class="field"><span>Format</span><select data-ps="instagram.mediaType" ${dis}>${optHtml([["", "Auto"], ["REELS", "Reel"], ["FEED", "Feed"], ["STORIES", "Story"]], s.mediaType || "")}</select></label>
            <label class="field"><span>Thumb Offset (ms)</span><input type="number" min="0" data-ps="instagram.thumbOffset" value="${esc(s.thumbOffset ?? "")}" placeholder="0" ${dis}></label>
            <label class="field"><span>Audio Name (Reels)</span><input data-ps="instagram.audioName" value="${esc(s.audioName || "")}" placeholder="Original audio" ${dis}></label>
            <label class="field"><span>Location ID</span><input data-ps="instagram.locationId" value="${esc(s.locationId || "")}" placeholder="Meta location ID" ${dis}></label>
          </div>
          <label class="field"><span>Cover Image (URL or path)</span>
            <div class="ps-thumb-row"><input data-ps="instagram.coverUrl" value="${esc(s.coverUrl || "")}" placeholder="https://... or upload" ${dis}>${disabled ? "" : `<button type="button" class="btn" data-ps-upload="instagram.coverUrl">Upload</button><input type="file" accept="image/*" hidden data-ps-file="instagram.coverUrl">`}</div>
          </label>
          <div class="ps-grid">
            <label class="field"><span>Collaborators (up to 3)</span><input data-ps="instagram.collaborators" value="${esc(collabs)}" placeholder="@user1, @user2" ${dis}></label>
            <label class="field"><span>Alt Text (images)</span><input data-ps="instagram.altText" value="${esc(s.altText || "")}" placeholder="Image description" ${dis}></label>
          </div>
          <label class="field"><span>First Comment (auto-posted)</span><input data-ps="instagram.firstComment" value="${esc(s.firstComment || "")}" placeholder="Hashtags or link note..." ${dis}></label>
          <div class="ps-checks">
            <label class="check"><input type="checkbox" data-ps="instagram.shareToFeed" ${s.shareToFeed !== false ? "checked" : ""} ${dis}><span>Share Reel to feed</span></label>
          </div>
        </div>`;
      }
      if (plat === "facebook") {
        return `<div class="ps-group" data-ps-plat="facebook">
          <div class="ps-group-title">Facebook Settings</div>
          <div class="ps-grid">
            <label class="field"><span>Video Title</span><input data-ps="facebook.title" value="${esc(s.title || "")}" placeholder="Optional video/reel title" ${dis}></label>
            <label class="field"><span>Scheduled Publish Time (ISO/Unix)</span><input data-ps="facebook.scheduledPublishTime" value="${esc(s.scheduledPublishTime || "")}" placeholder="Optional when draft" ${dis}></label>
          </div>
          <label class="field"><span>Custom Thumbnail (path or URL)</span>
            <div class="ps-thumb-row"><input data-ps="facebook.thumbnail" value="${esc(s.thumbnail || "")}" placeholder="Optional thumbnail" ${dis}>${disabled ? "" : `<button type="button" class="btn" data-ps-upload="facebook.thumbnail">Upload</button><input type="file" accept="image/*" hidden data-ps-file="facebook.thumbnail">`}</div>
          </label>
          <label class="field"><span>First Comment (auto-posted)</span><input data-ps="facebook.firstComment" value="${esc(s.firstComment || "")}" placeholder="First comment after publish" ${dis}></label>
          <div class="ps-checks">
            <label class="check"><input type="checkbox" data-ps="facebook.published" ${s.published !== false ? "checked" : ""} ${dis}><span>Publish live immediately (uncheck for draft)</span></label>
          </div>
        </div>`;
      }
      if (plat === "tiktok") {
        return `<div class="ps-group" data-ps-plat="tiktok">
          <div class="ps-group-title">TikTok Settings</div>
          <div class="ps-grid">
            <label class="field"><span>Privacy Level</span><select data-ps="tiktok.privacyLevel" ${dis}>${optHtml([["PUBLIC_TO_EVERYONE", "Public to everyone"], ["MUTUAL_FOLLOW_FRIENDS", "Friends (Mutual)"], ["FOLLOWER_OF_CREATOR", "Followers only"], ["SELF_ONLY", "Private (Self only)"]], s.privacyLevel || "PUBLIC_TO_EVERYONE")}</select></label>
            <label class="field"><span>AI-Generated Content (is_aigc)</span><select data-ps="tiktok.isAigc" ${dis}>${optHtml([["", "Unset"], ["false", "No"], ["true", "Yes (AI-generated)"]], triVal(s.isAigc))}</select></label>
            <label class="field"><span>Cover Timestamp (ms)</span><input type="number" min="0" data-ps="tiktok.videoCoverTimestampMs" value="${esc(s.videoCoverTimestampMs ?? "")}" placeholder="1000" ${dis}></label>
          </div>
          <div class="ps-checks">
            <label class="check"><input type="checkbox" data-ps="tiktok.disableComment" ${s.disableComment ? "checked" : ""} ${dis}><span>Disable comments</span></label>
            <label class="check"><input type="checkbox" data-ps="tiktok.disableDuet" ${s.disableDuet ? "checked" : ""} ${dis}><span>Disable duet</span></label>
            <label class="check"><input type="checkbox" data-ps="tiktok.disableStitch" ${s.disableStitch ? "checked" : ""} ${dis}><span>Disable stitch</span></label>
            <label class="check"><input type="checkbox" data-ps="tiktok.brandOrganicToggle" ${s.brandOrganicToggle ? "checked" : ""} ${dis}><span>Own brand promo</span></label>
            <label class="check"><input type="checkbox" data-ps="tiktok.brandContentToggle" ${s.brandContentToggle ? "checked" : ""} ${dis}><span>Paid partnership</span></label>
            <label class="check"><input type="checkbox" data-ps="tiktok.autoAddMusic" ${s.autoAddMusic ? "checked" : ""} ${dis}><span>Auto add music (photos)</span></label>
          </div>
        </div>`;
      }
      if (plat === "linkedin") {
        return `<div class="ps-group" data-ps-plat="linkedin">
          <div class="ps-group-title">LinkedIn Settings</div>
          <div class="ps-grid">
            <label class="field"><span>Visibility</span><select data-ps="linkedin.visibility" ${dis}>${optHtml([["PUBLIC", "Public (Anyone)"], ["CONNECTIONS", "Connections only"]], s.visibility || "PUBLIC")}</select></label>
            <label class="field"><span>Feed Distribution</span><select data-ps="linkedin.feedDistribution" ${dis}>${optHtml([["MAIN_FEED", "Main Feed"], ["NONE", "None"]], s.feedDistribution || "MAIN_FEED")}</select></label>
            <label class="field"><span>Media / Link Title</span><input data-ps="linkedin.title" value="${esc(s.title || "")}" placeholder="Optional title" ${dis}></label>
            <label class="field"><span>Alt Text</span><input data-ps="linkedin.altText" value="${esc(s.altText || "")}" placeholder="Image alt text" ${dis}></label>
          </div>
          <label class="field"><span>First Comment (auto-posted)</span><input data-ps="linkedin.firstComment" value="${esc(s.firstComment || "")}" placeholder="First comment after publish" ${dis}></label>
          <div class="ps-checks">
            <label class="check"><input type="checkbox" data-ps="linkedin.disableReshare" ${s.disableReshare ? "checked" : ""} ${dis}><span>Disable reshare</span></label>
          </div>
        </div>`;
      }
      if (plat === "x") {
        return `<div class="ps-group" data-ps-plat="x">
          <div class="ps-group-title">X Settings</div>
          <div class="ps-grid">
            <label class="field"><span>Who can reply</span><select data-ps="x.replySettings" ${dis}>${optHtml([["everyone", "Everyone"], ["following", "Accounts you follow"], ["mentionedUsers", "Only mentioned"], ["subscribers", "Subscribers"]], s.replySettings || "everyone")}</select></label>
            <label class="field"><span>Reply to Tweet ID</span><input data-ps="x.replyToTweetId" value="${esc(s.replyToTweetId || "")}" placeholder="Optional tweet ID" ${dis}></label>
          </div>
          <label class="field"><span>Image Alt Text</span><input data-ps="x.altText" value="${esc(s.altText || "")}" placeholder="Media alt text" ${dis}></label>
        </div>`;
      }
      return "";
    }).join("");
  }

  function readPlatformSettings(root) {
    const out = {};
    for (const inp of root.querySelectorAll("[data-ps]")) {
      const [plat, key] = inp.dataset.ps.split(".");
      if (!plat || !key) continue;
      out[plat] = out[plat] || {};
      if (inp.type === "checkbox") {
        out[plat][key] = inp.checked;
      } else if (key === "containsSyntheticMedia" || key === "isAigc") {
        const tri = parseTri(inp.value);
        if (tri !== undefined) out[plat][key] = tri;
      } else if (key === "tags" || key === "collaborators") {
        const arr = inp.value.split(",").map((s) => s.trim()).filter(Boolean);
        if (arr.length) out[plat][key] = arr;
      } else if (inp.type === "number") {
        if (inp.value.trim() !== "") out[plat][key] = Number(inp.value);
      } else {
        const v = inp.value.trim();
        if (v !== "") out[plat][key] = v;
      }
    }
    return out;
  }

  function bindPsUploads(root, fail) {
    for (const btn of root.querySelectorAll("[data-ps-upload]")) {
      const key = btn.dataset.psUpload;
      const fileInp = root.querySelector(`[data-ps-file="${key}"]`);
      const textInp = root.querySelector(`[data-ps="${key}"]`);
      if (!fileInp || !textInp) continue;
      btn.addEventListener("click", () => fileInp.click());
      fileInp.addEventListener("change", busy(root, fail, async () => {
        const f = fileInp.files?.[0];
        fileInp.value = "";
        if (!f) return;
        btn.textContent = "Uploading…";
        try {
          const r = await apiBytes("POST", `/api/planner/media?name=${encodeURIComponent(f.name)}`, f);
          textInp.value = r.path;
          toast("Thumbnail uploaded.");
        } finally {
          btn.textContent = "Upload";
        }
      }));
    }
  }

  function liveUpdateDrawer(x) {
    const plats = [...new Set((x.targets || []).map((t) => t.platform).filter((p) => p === "youtube" || p === "facebook"))];
    const body = `<div class="banner" style="margin:0">Update live settings on already-published video/post (privacy status, title, description, tags, AI content flag, languages, category, or custom thumbnail).</div>
      <label class="field"><span>Title</span><input name="title" maxlength="120" value="${esc(x.title || "")}"></label>
      <label class="field"><span>Caption / Description</span><textarea name="caption" maxlength="5000">${esc(x.caption || "")}</textarea></label>
      <div data-live-ps>${renderPlatformSettingsHtml(plats, x.platformSettings || {}, false)}</div>`;
    const foot = `<span class="grow"></span><button class="btn" data-cancel>Cancel</button><button class="btn primary" data-push-live>Push Live Update</button>`;
    openDrawer("Edit Live Settings / Status", body, foot, (el, close, fail) => {
      bindPsUploads(el, fail);
      el.querySelector("[data-cancel]")?.addEventListener("click", close);
      el.querySelector("[data-push-live]")?.addEventListener("click", busy(el, fail, async () => {
        const payload = {
          title: val(el, "title"),
          caption: val(el, "caption"),
          platformSettings: readPlatformSettings(el),
        };
        await api("POST", `/api/planner/posts/${encodeURIComponent(x.id)}/update-remote`, payload);
        close();
        toast("Live settings updated!");
        load();
      }));
    });
  }

  function postDrawer(x, day) {
    const d = cache.planner;
    if (!d) return;
    const brands = d.brands.filter((b) => b.profiles.length);
    if (!brands.length) return brandsDrawer();
    const locked = x && ["publishing", "published"].includes(x.status);
    let brandId = x?.brandId || ui.planner.brand || brands[0].id;
    if (!brands.some((b) => b.id === brandId)) brandId = brands[0].id;
    const nextHour = (() => { const t = new Date(); t.setMinutes(0, 0, 0); t.setHours(t.getHours() + 1); return t.getTime(); })();
    const at = x?.at || (day ? Math.max(addDays(day, 0) + 10 * 3600000, nextHour) : nextHour);
    const chosen = new Set(x ? x.targets.map((t) => t.profileId) : []);
    const profileChecks = (bid) => (brandOf(d, bid)?.profiles || []).map((p) => `<label class="check"><input type="checkbox" name="target" value="${esc(p.id)}" data-plat="${esc(p.platform)}" ${chosen.has(p.id) || (!x && false) ? "checked" : ""} ${locked ? "disabled" : ""}>${pf(p.platform)}<span>${esc(p.handle)}</span>${p.api ? `<span class="api-badge" title="Published through the API">API</span>` : ""}</label>`).join("");
    const head = x ? `<div class="toggle-row">${status(x.status)}<span class="grow faint">${x.createdBy === "owner" ? "Added by you" : `Written by ${esc(botName(x.createdBy))}`} · updated ${esc(ago(x.updatedAt))}</span></div>` : "";
    const error = x?.status === "failed" && x.error ? `<div class="banner danger" style="margin:0">${esc(x.error)}</div>` : "";
    const links = x ? x.targets.filter((t) => t.url) : [];
    const problems = x ? x.targets.filter((t) => !t.url && t.error) : [];
    const targetErrors = problems.length && !(x.status === "failed" && x.error && problems.length === 1 && problems[0].error === x.error) ? `<div class="field"><span>Not published</span><div class="links">${problems.map((t) => `<span>${esc(PLATFORM[t.platform]?.[1] || t.platform)}: ${esc(t.error)}</span>`).join("")}</div></div>` : "";
    const published = links.length ? `<div class="field"><span>Published</span><div class="links">${links.map((t) => `<a href="${esc(t.url)}" target="_blank" rel="noopener">${esc(PLATFORM[t.platform]?.[1] || t.platform)}: ${esc(t.url)}</a>`).join("")}</div></div>` : "";
    const body = `${head}${error}
      <label class="field"><span>Brand</span><select name="brand" ${x ? "disabled" : ""}>${brands.map((b) => `<option value="${esc(b.id)}" ${b.id === brandId ? "selected" : ""}>${esc(b.name)}</option>`).join("")}</select></label>
      <label class="field"><span>Title</span><input name="title" maxlength="120" value="${esc(x?.title || "")}" placeholder="For you, not shown on the post" ${locked ? "disabled" : ""}></label>
      <label class="field"><span>Caption</span><textarea name="caption" maxlength="5000" placeholder="What the post says" ${locked ? "disabled" : ""}>${esc(x?.caption || "")}</textarea></label>
      <div class="field"><span class="field-label">Post to</span><div class="checks" data-profiles>${profileChecks(brandId)}</div></div>
      <label class="field"><span>Date and time</span><input type="datetime-local" name="at" value="${esc(localInput(at))}" ${locked ? "disabled" : ""}></label>
      <label class="field"><span>Media</span><textarea name="media" rows="3" style="min-height:70px" placeholder="Paths or links to the photo or video, one per line" ${locked ? "disabled" : ""}>${esc((x?.media || []).join("\n"))}</textarea>${locked ? "" : `<span class="media-upload"><button type="button" class="btn" data-upload>${ICON.plus}Upload photo or video</button><input type="file" accept="image/*,video/*" multiple hidden data-file><span class="faint" data-upload-state></span></span>`}<small>Leave empty for a text post. ${esc(d.bot?.name || "The social bot")} can also find the file you mention in the caption.</small></label>
      <details class="ps-panel" data-ps-panel ${Object.keys(x?.platformSettings || {}).length ? "open" : ""}>
        <summary>Advanced Platform Settings</summary>
        <div class="ps-body" data-ps-body>${renderPlatformSettingsHtml(x ? x.targets.map((t) => t.platform) : [], x?.platformSettings || {}, locked)}</div>
      </details>
      ${published}${targetErrors}`;
    const s = x?.status;
    let foot;
    if (!x) foot = `<span class="grow"></span><button class="btn" data-save="draft">Save as draft</button><button class="btn primary" data-save="scheduled">Schedule</button>`;
    else if (locked) {
      const canLiveEdit = s === "published" && (x.targets || []).some((t) => t.platform === "youtube" || t.platform === "facebook");
      foot = `<span class="grow faint">${s === "publishing" ? `${esc(d.bot?.name || "The bot")} is publishing it now.` : "This post is out."}</span>${canLiveEdit ? `<button class="btn primary" data-live-edit>Edit Live Settings / Status</button>` : ""}${s === "published" ? `<button class="btn danger" data-delete>Delete</button>` : ""}`;
    }
    else {
      const del = `<button class="btn danger" data-delete>Delete</button><span class="grow"></span>`;
      if (s === "approval") foot = `${del}<button class="btn" data-save="draft">Back to draft</button><button class="btn primary" data-save="scheduled">Approve &amp; schedule</button>`;
      else if (s === "failed") foot = `${del}<button class="btn" data-save="draft">Move to draft</button><button class="btn primary" data-save="scheduled">Retry at this time</button>`;
      else if (s === "scheduled") foot = `${del}<button class="btn" data-save="draft">Unschedule</button><button class="btn primary" data-save="scheduled">Save</button>`;
      else foot = `${del}<button class="btn" data-save="draft">Save draft</button><button class="btn primary" data-save="scheduled">Schedule</button>`;
    }
    openDrawer(x ? "Post" : "New post", body, foot, (el, close, fail) => {
      let draftPs = structuredClone(x?.platformSettings || {});
      const syncPs = () => {
        const psBody = el.querySelector("[data-ps-body]");
        if (!psBody) return;
        draftPs = { ...draftPs, ...readPlatformSettings(psBody) };
        const plats = [...el.querySelectorAll('[name="target"]:checked')].map((i) => i.dataset.plat).filter(Boolean);
        psBody.innerHTML = renderPlatformSettingsHtml(plats, draftPs, locked);
        if (!locked) bindPsUploads(psBody, fail);
      };
      if (!locked) bindPsUploads(el, fail);
      el.querySelector("[data-profiles]").addEventListener("change", syncPs);
      el.querySelector('[name="brand"]').addEventListener("change", (e) => { chosen.clear(); el.querySelector("[data-profiles]").innerHTML = profileChecks(e.target.value); syncPs(); });
      el.querySelector("[data-live-edit]")?.addEventListener("click", () => { close(); liveUpdateDrawer(x); });
      const file = el.querySelector("[data-file]");
      el.querySelector("[data-upload]")?.addEventListener("click", () => file.click());
      file?.addEventListener("change", busy(el, fail, async () => {
        const state = el.querySelector("[data-upload-state]");
        const box = el.querySelector('[name="media"]');
        const files = [...file.files];
        file.value = "";
        for (const [i, f] of files.entries()) {
          state.textContent = `Uploading ${files.length > 1 ? `${i + 1} of ${files.length}` : f.name}…`;
          const r = await apiBytes("POST", `/api/planner/media?name=${encodeURIComponent(f.name)}`, f);
          box.value = [...box.value.split("\n").map((m) => m.trim()).filter(Boolean), r.path].join("\n");
        }
        state.textContent = files.length ? "Uploaded." : "";
      }));
      for (const b of el.querySelectorAll("[data-save]")) b.addEventListener("click", busy(el, fail, async (button) => {
        const targets = [...el.querySelectorAll('[name="target"]:checked')].map((i) => {
          const old = x?.targets.find((t) => t.profileId === i.value);
          return old?.caption ? { profileId: i.value, caption: old.caption } : i.value;
        });
        const when = new Date(val(el, "at")).getTime();
        if (!val(el, "title").trim()) throw new Error("Give the post a short title.");
        if (!targets.length) throw new Error("Pick at least one profile.");
        if (!when) throw new Error("Pick a date and time.");
        const platformSettings = readPlatformSettings(el);
        const body = { title: val(el, "title"), caption: val(el, "caption"), targets, at: when, media: val(el, "media").split("\n").map((m) => m.trim()).filter(Boolean), platformSettings, status: button.dataset.save };
        if (x) await api("PATCH", `/api/planner/posts/${encodeURIComponent(x.id)}`, body);
        else await api("POST", "/api/planner/posts", { ...body, brandId: val(el, "brand") });
        close();
        toast(button.dataset.save === "scheduled" ? `Scheduled for ${dateShort(when)}, ${timeOf(when)}.` : "Saved as a draft.");
        load();
      }));
      el.querySelector("[data-delete]")?.addEventListener("click", busy(el, fail, async () => {
        if (!confirm("Delete this post?")) return;
        await api("DELETE", `/api/planner/posts/${encodeURIComponent(x.id)}`);
        close(); load();
      }));
    });
  }

  function brandsDrawer() {
    const d = cache.planner || cache.stats;
    if (!d) return;
    const settings = d.settings || {};
    const platforms = d.platforms || ["youtube", "instagram", "facebook", "x", "tiktok", "linkedin"];
    const brandBlock = (b) => `<section class="card" data-brand="${esc(b.id)}"><div class="card-head"><h3><span class="dot" style="display:inline-block;width:9px;height:9px;border-radius:50%;background:${esc(b.color)};margin-right:8px"></span>${esc(b.name)}</h3><button class="btn ghost" data-del-brand="${esc(b.id)}">Remove brand</button></div>
      <div class="card-body"><div class="list-rows">${b.profiles.length ? b.profiles.map((p) => `<div class="list-row">${pf(p.platform)}<span class="grow">${esc(p.handle)}${p.api ? ` <span class="api-badge" title="Published and read through the API">API</span>` : ""}${p.url ? ` <span class="faint">· ${esc(p.url.replace(/^https?:\/\//, ""))}</span>` : ""}</span><button class="btn ghost icon" data-del-profile="${esc(p.id)}" aria-label="Remove ${esc(p.handle)}">${ICON.close}</button></div>`).join("") : `<p class="faint" style="margin:0 0 8px;font-size:13px">No profiles yet.</p>`}</div>
        <div class="row2" style="grid-template-columns:130px 1fr;margin-top:10px"><select class="input" name="platform">${platforms.map((p) => `<option value="${esc(p)}">${esc(PLATFORM[p]?.[1] || p)}</option>`).join("")}</select><input class="input" name="handle" placeholder="@handle or page name"></div>
        <div class="row2" style="grid-template-columns:1fr auto;margin-top:8px"><input class="input" name="url" placeholder="Profile link (optional)"><button class="btn" data-add-profile="${esc(b.id)}">${ICON.plus}Add</button></div></div></section>`;
    const body = `<div class="card"><div class="card-body" style="padding-top:14px;display:grid;gap:14px">
        <label class="field"><span>Who publishes and reads stats</span><select name="bot">${botOptions(settings.bot || d.bot?.id || "", "")}</select><small>This bot posts each scheduled post from its own computer, using the logins on it, and records the daily figures.</small></label>
        <label class="toggle-row"><span class="grow"><b>Read stats every morning</b><small>At 06:00, the bot opens each profile and records followers, views and engagement.</small></span><input type="checkbox" name="daily" ${settings.statsDaily ? "checked" : ""} style="width:18px;height:18px;accent-color:var(--accent-ui)"></label>
      </div></div>
      <p class="section-title">Brands</p>
      ${d.brands.map(brandBlock).join("")}
      <div class="card"><div class="card-body" style="padding-top:14px"><div class="row2" style="grid-template-columns:1fr auto"><input class="input" name="newBrand" placeholder="New brand name"><button class="btn" data-add-brand>${ICON.plus}Add brand</button></div></div></div>`;
    openDrawer("Brands & profiles", body, null, (el, close, fail) => {
      const again = async () => {
        const fresh = await api("GET", "/api/planner");
        cache.planner = { ...fresh, posts: cache.planner?.posts || fresh.posts };
        brandsDrawer();
        load();
      };
      el.querySelector('[name="bot"]').addEventListener("change", busy(el, fail, async () => { await api("PATCH", "/api/planner/settings", { bot: val(el, "bot") }); toast("Saved."); }));
      el.querySelector('[name="daily"]').addEventListener("change", busy(el, fail, async () => { await api("PATCH", "/api/planner/settings", { statsDaily: el.querySelector('[name="daily"]').checked }); toast("Saved."); }));
      for (const b of el.querySelectorAll("[data-add-profile]")) b.addEventListener("click", busy(el, fail, async () => {
        const card = b.closest("[data-brand]");
        const handle = card.querySelector('[name="handle"]').value.trim();
        if (!handle) throw new Error("Type the profile's handle or page name.");
        await api("POST", "/api/planner/profiles", { brandId: b.dataset.addProfile, platform: card.querySelector('[name="platform"]').value, handle, url: card.querySelector('[name="url"]').value.trim() || null });
        await again();
      }));
      for (const b of el.querySelectorAll("[data-del-profile]")) b.addEventListener("click", busy(el, fail, async () => { await api("DELETE", `/api/planner/profiles/${encodeURIComponent(b.dataset.delProfile)}`); await again(); }));
      for (const b of el.querySelectorAll("[data-del-brand]")) b.addEventListener("click", busy(el, fail, async () => {
        if (!confirm("Remove this brand, its profiles and its posts?")) return;
        await api("DELETE", `/api/planner/brands/${encodeURIComponent(b.dataset.delBrand)}`); await again();
      }));
      el.querySelector("[data-add-brand]").addEventListener("click", busy(el, fail, async () => {
        const name = val(el, "newBrand").trim();
        if (!name) throw new Error("Type the brand's name.");
        await api("POST", "/api/planner/brands", { name, color: BRAND_COLORS[d.brands.length % BRAND_COLORS.length] });
        await again();
      }));
    });
  }

  // ======================================================================
  // Stats
  // ======================================================================
  function spark(series, key, w = 96, h = 28) {
    const vals = series.map((r) => r[key]).filter((v) => v != null);
    if (vals.length < 2) return `<span class="faint">–</span>`;
    const min = Math.min(...vals), max = Math.max(...vals), span = max - min || 1;
    const pts = vals.map((v, i) => `${(i / (vals.length - 1)) * (w - 2) + 1},${h - 2 - ((v - min) / span) * (h - 4)}`).join(" ");
    return `<svg class="spark" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" style="width:${w}px;height:${h}px;stroke:var(--accent-ui);stroke-width:1.6;fill:none"><polyline points="${pts}"/></svg>`;
  }
  function stats(d) {
    const s = ui.stats;
    const who = d.bot ? esc(d.bot.name) : "Your social bot";
    const ps = d.profiles;
    const chips = `<div class="chips"><button class="chip" data-act="statBrand" data-id="" aria-pressed="${!s.brand}">All brands</button>${d.brands.map((b) => `<button class="chip" data-act="statBrand" data-id="${esc(b.id)}" aria-pressed="${s.brand === b.id}"><span class="dot" style="background:${esc(b.color)}"></span>${esc(b.name)}</button>`).join("")}</div>`;
    const seg = `<div class="seg" role="group" aria-label="Period">${[7, 28, 90].map((n) => `<button type="button" data-act="statDays" data-n="${n}" aria-pressed="${s.days === n}">${n} days</button>`).join("")}</div>`;
    const updated = Math.max(0, ...ps.map((p) => p.updatedAt || 0));
    const asked = d.settings?.statsAskedAt;
    const waiting = asked && asked > updated && Date.now() - asked < 3 * 3600000;
    const head = `<header class="ws-head ws-appbar"><div class="ws-head-left"><h1>Stats</h1></div>
      <div class="ws-actions"><button class="btn" data-act="planBrandsFromStats">${ICON.gear}Profiles</button><button class="btn primary" data-act="statRefresh" ${ps.length ? "" : "disabled"}>${ICON.refresh}Update now</button></div></header>`;
    if (!ps.length) return `<div class="ws ws-wide">${head}<div class="ws-toolbar">${chips}</div><div class="card empty"><h3>No profiles connected</h3><button class="btn primary" data-act="planBrandsFromStats">Add profiles</button></div></div>`;
    const followers = ps.reduce((n, p) => n + (p.followers || 0), 0);
    const fChange = ps.reduce((n, p) => n + (p.followersChange || 0), 0);
    const views = ps.reduce((n, p) => n + p.views, 0), viewsB = ps.reduce((n, p) => n + p.viewsBefore, 0);
    const eng = ps.reduce((n, p) => n + p.engagement, 0), engB = ps.reduce((n, p) => n + p.engagementBefore, 0);
    const posts = ps.reduce((n, p) => n + p.posts, 0);
    const hasData = ps.some((p) => p.series.length);
    const kpis = `<div class="kpis">
      <div class="kpi"><span>Followers</span><b>${num(followers)}</b><small>${fChange ? `<span class="delta ${fChange > 0 ? "up" : "down"}">${fChange > 0 ? "+" : ""}${num(fChange)}</span> in ${s.days} days` : `across ${ps.length} profiles`}</small></div>
      <div class="kpi"><span>Views</span><b>${num(views)}</b><small>${delta(views, viewsB)}</small></div>
      <div class="kpi"><span>Engagement</span><b>${num(eng)}</b><small>${delta(eng, engB)}</small></div>
      <div class="kpi"><span>Posts</span><b>${num(posts)}</b><small>in the last ${s.days} days</small></div></div>`;
    const rows = ps.map((p) => `<tr><td><span class="who">${pf(p.platform)}<span><b>${esc(p.handle)}</b><small>${esc(p.brand)}</small></span></span></td>
      <td>${num(p.followers)}</td><td>${p.followersChange == null ? "–" : `<span class="delta ${p.followersChange > 0 ? "up" : p.followersChange < 0 ? "down" : "flat"}">${p.followersChange > 0 ? "+" : ""}${num(p.followersChange)}</span>`}</td>
      <td>${num(p.views)}</td><td>${num(p.engagement)}</td><td>${num(p.posts)}</td><td>${spark(p.series, "views")}</td></tr>`).join("");
    const table = `<div class="card"><div class="card-head"><h2>Profiles</h2><small>${s.days}-day totals</small></div><div class="table-wrap"><table class="tbl tbl-profiles"><thead><tr><th>Profile</th><th>Followers</th><th>Change</th><th>Views</th><th>Engagement</th><th>Posts</th><th>Views trend</th></tr></thead><tbody>${rows}</tbody></table></div></div>`;
    const top = ps.flatMap((p) => p.top.map((t) => ({ ...t, platform: p.platform }))).sort((a, b) => (b.views || 0) - (a.views || 0)).slice(0, 8);
    const byDay = new Map();
    for (const p of ps) for (const r of p.series) byDay.set(r.day, (byDay.get(r.day) || 0) + (r.views || 0));
    const days = [];
    for (let i = s.days - 1; i >= 0; i--) { const k = dayKey(addDays(Date.now(), -i)); days.push([k, byDay.get(k) || 0]); }
    const max = Math.max(1, ...days.map(([, v]) => v));
    const bars = `<div class="card"><div class="card-head"><h2>Views by day</h2><small>all chosen profiles</small></div><div class="card-body"><div class="bars" data-touch-bars>${days.map(([k, v]) => `<i class="${v ? "" : "zero"}" style="height:${(v / max) * 100}%" data-tip-day="${esc(tipDay(k))}" data-tip-val="${esc(num(v))} views"></i>`).join("")}</div><div class="bar-axis"><span>${esc(dateShort(addDays(Date.now(), -(s.days - 1))))}</span><span>Today</span></div></div></div>`;
    const topCard = `<div class="card"><div class="card-head"><h2>Top posts</h2><small>by views</small></div><div class="card-body">${top.length ? top.map((t) => `<a class="top-post" href="${esc(t.url)}" target="_blank" rel="noopener">${pf(t.platform)}<span class="grow">${esc(t.title)}</span><span class="muted">${num(t.views)}</span></a>`).join("") : `<p class="faint" style="margin:0;font-size:13px">No posts recorded yet.</p>`}</div></div>`;
    const note = waiting ? `<div class="banner accent"><span class="grow">${who} is reading the profiles now. The figures update here by themselves.</span></div>` : !hasData ? `<div class="banner accent"><span class="grow">No figures yet. Press Update now and ${who} opens each profile and records them.</span></div>` : "";
    const postPerfRows = (d.postStats || []).slice(0, 12).map((p) => `<tr>
      <td><b>${esc(p.title)}</b><small style="display:block;color:var(--muted)">${esc(dateShort(p.at))}</small></td>
      <td>${viaBadge(p.publishedVia)}${p.proofUrl ? ` <a class="proof-link" href="${esc(p.proofUrl)}" target="_blank" rel="noopener">Link ↗</a>` : ""}</td>
      <td>${num(p.views)}</td><td>${num(p.likes)}</td><td>${p.holdRate3s != null ? Number(p.holdRate3s).toFixed(1) + "%" : "–"}</td><td>${p.avgWatchSec != null ? Number(p.avgWatchSec).toFixed(1) + "s" : "–"}</td>
    </tr>`).join("");
    const postPerfCard = postPerfRows
      ? `<div class="card"><div class="card-head"><h2>Post performance & proof</h2><small>Per-post metrics & publishing method</small></div><div class="table-wrap"><table class="tbl"><thead><tr><th>Post</th><th>Published via</th><th>Views</th><th>Likes</th><th>3s hold</th><th>Avg watch</th></tr></thead><tbody>${postPerfRows}</tbody></table></div></div>`
      : "";
    return `<div class="ws ws-wide">${head}${note}<div class="ws-toolbar">${chips}<span class="grow"></span>${seg}</div>${kpis}${table}${postPerfCard}<div class="grid2">${bars}${topCard}</div></div>`;
  }
  act.statBrand = ({ id }) => { ui.stats.brand = id || null; load(); paint(); };
  act.statDays = ({ n }) => { ui.stats.days = Number(n); load(); };
  act.statRefresh = (_, b) => run(b, async () => { const r = await api("POST", "/api/stats/refresh"); toast(`${r.bot} is reading the profiles now.`); load(); });
  act.planBrandsFromStats = async (_, b) => run(b, async () => { cache.planner = cache.planner || await api("GET", "/api/planner"); brandsDrawer(); });

  // ======================================================================
  // Projects
  // ======================================================================
  const BOARD = ["inbox", "research", "prototype", "approval", "building", "review", "live"];
  function projects(d) {
    const sel = ui.projects.project && d.projects.some((p) => p.id === ui.projects.project) ? ui.projects.project : d.projects[0]?.id;
    ui.projects.project = sel;
    const p = d.projects.find((x) => x.id === sel);
    const cards = d.projects.map((x) => `<button type="button" class="proj" data-act="projPick" data-id="${esc(x.id)}" aria-pressed="${x.id === sel}">
      <span class="proj-top">${x.monitor ? `<span class="up-dot ${x.up === true ? "up" : x.up === false ? "down" : ""}" title="${x.up === false ? "Site not responding" : x.up ? "Site up" : "Not checked yet"}"></span>` : ""}<b>${esc(x.name)}</b>${x.errors ? `<span class="status danger">${x.errors} ${x.errors === 1 ? "error" : "errors"}</span>` : ""}</span>
      <span class="proj-line"><span>${x.open} open</span><span>${x.worker ? `Worked on by ${esc(x.worker.name)}` : "No bot yet"}</span></span></button>`).join("");
    const head = `<header class="ws-head ws-appbar"><div class="ws-head-left"><h1>Projects</h1></div>
      <div class="ws-actions"><button class="btn" data-act="projNewProject">${ICON.plus}Project</button>${p ? `<button class="btn" data-act="projEdit">${ICON.gear}Settings</button><button class="btn primary" data-act="projNewItem">${ICON.plus}New item</button>` : ""}</div></header>`;
    if (!p) return `<div class="ws ws-wide">${head}<div class="card empty"><h3>No projects yet</h3><button class="btn primary" data-act="projNewProject">Add project</button></div></div>`;
    const items = d.items.filter((i) => i.projectId === p.id);
    const errors = items.filter((i) => i.kind === "error" && i.stage === "inbox");
    const waiting = items.filter((i) => i.stage === "approval");
    const col = (stage) => {
      const list = items.filter((i) => i.stage === stage && !(stage === "inbox" && i.kind === "error"));
      return `<section class="col"><div class="col-head">${esc(STAGE[stage])}<span class="count">${list.length}</span></div>${list.map(itemCard).join("") || ""}</section>`;
    };
    const errorBox = errors.length ? `<div class="card err-card"><div class="card-head"><h2>Errors</h2><small>${errors.length} new</small></div><div class="card-body inbox-list">${errors.map((i) => `<div class="item err-item"><span class="err-text"><span class="item-title">${esc(i.title)}</span><span class="item-meta">${i.count > 1 ? `${i.count} times · ` : ""}last ${esc(ago(i.lastSeen || i.updatedAt))}</span></span><span class="ws-actions"><button class="btn" data-act="itemStart" data-id="${esc(i.id)}">Hand to ${esc(p.worker?.name || "bot")}</button><button class="btn ghost" data-act="itemOpen" data-id="${esc(i.id)}">Open</button></span></div>`).join("")}</div></div>` : "";
    const resolved = items.filter((i) => i.stage === "resolved").length;
    const banner = waiting.length ? `<div class="banner warning"><span class="grow"><b>${waiting.length} ${waiting.length === 1 ? "item waits" : "items wait"} for your approval.</b> Look at the research or prototype, then approve the build.</span><button class="btn" data-act="itemOpen" data-id="${esc(waiting[0].id)}">Review</button></div>` : "";
    return `<div class="ws ws-wide">${head}<div class="proj-cards">${cards}</div>${banner}${errorBox}
      <div class="board">${BOARD.map(col).join("")}</div>${resolved ? `<p class="faint" style="font-size:12.5px;margin:10px 2px 0">${resolved} resolved ${resolved === 1 ? "item is" : "items are"} hidden.</p>` : ""}</div>`;
  }
  function itemCard(i) {
    return `<button type="button" class="item" data-act="itemOpen" data-id="${esc(i.id)}"><span class="item-top"><span class="kind ${esc(i.kind)}">${esc(i.kind)}</span>${i.approved && ["building", "review"].includes(i.stage) ? `<span class="status ok">Approved</span>` : ""}</span>
      <span class="item-title">${esc(i.title)}</span><span class="item-meta">${i.createdBy === "owner" ? "You" : esc(i.createdBy === "monitor" ? "Site check" : botName(i.createdBy))} · ${esc(ago(i.updatedAt))}</span></button>`;
  }
  act.projPick = ({ id }) => { ui.projects.project = id; paint(); };
  act.projNewProject = () => projectDrawer(null);
  act.projEdit = () => projectDrawer(cache.projects.projects.find((p) => p.id === ui.projects.project));
  act.projNewItem = () => itemDrawer(null);
  act.itemOpen = ({ id }) => itemDrawer(cache.projects.items.find((i) => i.id === id));
  act.itemStart = ({ id }, b) => run(b, async () => { const r = await api("POST", `/api/work/${encodeURIComponent(id)}/start`); toast(`Handed to ${r.bot}.`); load(); });

  function projectDrawer(p) {
    const body = `<label class="field"><span>Name</span><input name="name" maxlength="60" value="${esc(p?.name || "")}"></label>
      <label class="field"><span>Repository</span><input name="repo" maxlength="200" value="${esc(p?.repo || "")}" placeholder="owner/name"></label>
      <label class="field"><span>Website</span><input name="site" maxlength="300" value="${esc(p?.site || "")}" placeholder="https://"></label>
      <label class="toggle-row"><span class="grow"><b>Watch the website</b><small>Checks it every 5 minutes and files an error here when it stops responding.</small></span><input type="checkbox" name="monitor" ${p?.monitor ? "checked" : ""} style="width:18px;height:18px;accent-color:var(--accent-ui)"></label>
      <label class="field"><span>Bot that works on it</span><select name="bot">${botOptions(p?.botId || "", "Pick automatically (a developer bot, else ZevBot)")}</select></label>
      <label class="field"><span>Notes for the bot</span><textarea name="notes" placeholder="Stack, where it runs, what to be careful with">${esc(p?.notes || "")}</textarea></label>`;
    const foot = `${p ? `<button class="btn danger" data-delete>Delete</button>` : ""}<span class="grow"></span><button class="btn primary" data-save>${p ? "Save" : "Add project"}</button>`;
    openDrawer(p ? p.name : "New project", body, foot, (el, close, fail) => {
      el.querySelector("[data-save]").addEventListener("click", busy(el, fail, async () => {
        const v = { name: val(el, "name"), repo: val(el, "repo").trim() || null, site: val(el, "site").trim() || null, notes: val(el, "notes"), botId: val(el, "bot") || null, monitor: el.querySelector('[name="monitor"]').checked };
        if (p) await api("PATCH", `/api/projects/${encodeURIComponent(p.id)}`, v);
        else { const r = await api("POST", "/api/projects", v); ui.projects.project = r.id; }
        close(); load();
      }));
      el.querySelector("[data-delete]")?.addEventListener("click", busy(el, fail, async () => {
        if (!confirm(`Delete ${p.name} and all its items?`)) return;
        await api("DELETE", `/api/projects/${encodeURIComponent(p.id)}`); ui.projects.project = null; close(); load();
      }));
    });
  }
  function itemDrawer(i) {
    const d = cache.projects;
    const p = d.projects.find((x) => x.id === (i?.projectId || ui.projects.project));
    if (!p) return;
    const stage = i?.stage || "inbox";
    const body = `<label class="field"><span>Title</span><input name="title" maxlength="160" value="${esc(i?.title || "")}" placeholder="What should change"></label>
      <div class="row2"><label class="field"><span>Kind</span><select name="kind">${["task", "improvement", "bug", "error"].map((k) => `<option value="${k}" ${k === (i?.kind || "task") ? "selected" : ""}>${k[0].toUpperCase() + k.slice(1)}</option>`).join("")}</select></label>
        <label class="field"><span>Project</span><input value="${esc(p.name)}" disabled></label></div>
      <label class="field"><span>Details</span><textarea name="detail" placeholder="What you want, why, and anything the bot should know">${esc(i?.detail || "")}</textarea></label>
      ${i ? `<div class="field"><span class="field-label">Stage</span><div class="stage-steps">${Object.keys(STAGE).map((s) => `<button type="button" data-stage="${s}" aria-pressed="${s === stage}">${esc(STAGE[s])}</button>`).join("")}</div><small>Moving it to Building approves the build.</small></div>` : ""}
      <label class="field"><span>Link</span><input name="link" maxlength="300" value="${esc(i?.link || "")}" placeholder="Prototype, pull request or report"></label>
      ${i?.link ? `<a class="btn" href="${esc(i.link)}" target="_blank" rel="noopener" style="justify-self:start">Open link</a>` : ""}
      ${i ? `<div class="note">Worked on by ${esc(p.worker?.name || "no bot yet")}. ${i.approved ? "You approved the build." : "Not approved to build yet."}${i.count > 1 ? ` Seen ${i.count} times.` : ""}</div>` : `<div class="note">It starts in the Inbox. Hand it to ${esc(p.worker?.name || "a bot")} and it does the research and a prototype first, then waits for your approval.</div>`}`;
    let primary = `<button class="btn primary" data-save>${i ? "Save" : "Add item"}</button>`;
    if (i?.stage === "approval") primary = `<button class="btn primary" data-move="building">Approve &amp; build</button>`;
    else if (i?.stage === "review") primary = `<button class="btn primary" data-move="live">Mark live</button>`;
    const start = i && ["inbox", "research", "prototype"].includes(i.stage) || (i?.stage === "building") ? `<button class="btn" data-start>Hand to ${esc(p.worker?.name || "bot")}</button>` : "";
    const foot = `${i ? `<button class="btn danger" data-delete>Delete</button>` : ""}<span class="grow"></span>${start}${i && primary.includes("data-move") ? `<button class="btn" data-save>Save</button>` : ""}${primary}`;
    openDrawer(i ? "Item" : `New item in ${p.name}`, body, foot, (el, close, fail) => {
      let pick = stage;
      for (const b of el.querySelectorAll("[data-stage]")) b.addEventListener("click", () => { pick = b.dataset.stage; for (const o of el.querySelectorAll("[data-stage]")) o.setAttribute("aria-pressed", String(o === b)); });
      const fields = () => ({ title: val(el, "title"), kind: val(el, "kind"), detail: val(el, "detail"), link: val(el, "link").trim() || null });
      el.querySelector("[data-save]").addEventListener("click", busy(el, fail, async () => {
        if (!val(el, "title").trim()) throw new Error("Give it a title.");
        if (i) await api("PATCH", `/api/work/${encodeURIComponent(i.id)}`, { ...fields(), stage: pick });
        else await api("POST", `/api/projects/${encodeURIComponent(p.id)}/items`, fields());
        close(); load();
      }));
      el.querySelector("[data-move]")?.addEventListener("click", busy(el, fail, async (b) => {
        await api("PATCH", `/api/work/${encodeURIComponent(i.id)}`, { ...fields(), stage: b.dataset.move });
        if (b.dataset.move === "building") { const r = await api("POST", `/api/work/${encodeURIComponent(i.id)}/start`).catch(() => null); if (r) toast(`Approved. ${r.bot} starts the build.`); }
        close(); load();
      }));
      el.querySelector("[data-start]")?.addEventListener("click", busy(el, fail, async () => {
        await api("PATCH", `/api/work/${encodeURIComponent(i.id)}`, fields());
        const r = await api("POST", `/api/work/${encodeURIComponent(i.id)}/start`); toast(`Handed to ${r.bot}.`); close(); load();
      }));
      el.querySelector("[data-delete]")?.addEventListener("click", busy(el, fail, async () => {
        if (!confirm("Delete this item?")) return;
        await api("DELETE", `/api/work/${encodeURIComponent(i.id)}`); close(); load();
      }));
    });
  }

  // ======================================================================
  // Ads
  // ======================================================================
  function ads(d) {
    const a = ui.ads;
    const cur = d.accounts[0]?.currency || "USD";
    const mixed = new Set(d.accounts.map((x) => x.currency)).size > 1;
    const who = d.bot ? esc(d.bot.name) : "your bot";
    const adsBot = allBots().find((b) => /\bads?\b/i.test(b.name));
    const updated = d.accounts.map((x) => x.updatedAt).filter(Boolean).sort().pop();
    const head = `<header class="ws-head ws-appbar"><div class="ws-head-left"><h1>Ads</h1></div>
      <div class="ws-actions"><button class="btn" data-act="adsAccount">${ICON.plus}Ad account</button><button class="btn" data-act="metaAdsConnect">Authorize Meta Ads</button><button class="btn" data-act="metaAdsConnect" data-manage="true">Authorize Meta launch</button><button class="btn primary" data-act="metaAdsLive">Read live Meta Ads</button><button class="btn" data-act="adsRefresh" ${d.accounts.length ? "" : "disabled"}>${ICON.refresh}Update now</button></div></header>`;
    const botBanner = adsBot ? "" : `<div class="banner accent"><span class="grow">A separate Ads bot keeps ad work apart from posting. Until you add one, ${who} reads the figures.</span><button class="btn" data-act="adsBot">Create Ads bot</button></div>`;
    if (!d.accounts.length) return `<div class="ws ws-wide">${head}${metaReportCard(d.metaReport)}${botBanner}<div class="card empty"><h3>No ad accounts yet</h3><button class="btn primary" data-act="adsAccount">Add ad account</button></div></div>`;
    const t = d.totals, b = d.before;
    const seg = `<div class="seg" role="group" aria-label="Period">${[7, 30, 90].map((n) => `<button type="button" data-act="adsDays" data-n="${n}" aria-pressed="${a.days === n}">${n} days</button>`).join("")}</div>`;
    const m = (n) => (mixed ? num(n) : money(n, cur));
    const kpis = `<div class="kpis">
      <div class="kpi"><span>Spend</span><b>${m(t.spend)}</b><small>${delta(t.spend, b.spend)}</small></div>
      <div class="kpi"><span>Results</span><b>${num(t.results)}</b><small>${t.costPerResult != null ? `${m(t.costPerResult)} each` : delta(t.results, b.results)}</small></div>
      <div class="kpi"><span>Clicks</span><b>${num(t.clicks)}</b><small>CTR ${pct(t.ctr)}</small></div>
      <div class="kpi"><span>${t.roas != null ? "Return on spend" : "Cost per click"}</span><b>${t.roas != null ? `${t.roas.toFixed(2)}×` : m(t.cpc)}</b><small>${t.roas != null ? `${m(t.revenue)} revenue` : `${num(t.impressions)} impressions`}</small></div></div>`;
    const max = Math.max(1, ...d.daily.map((x) => x.spend));
    const bars = `<div class="card"><div class="card-head"><h2>Daily spend</h2><small>${updated ? `figures up to ${esc(updated)}` : "no figures yet"}</small></div><div class="card-body"><div class="bars" data-touch-bars>${d.daily.map((x) => `<i class="${x.spend ? "" : "zero"}" style="height:${(x.spend / max) * 100}%" data-tip-day="${esc(tipDay(x.day))}" data-tip-val="${esc(m(x.spend))} spent${x.clicks != null ? ` · ${esc(num(x.clicks))} clicks` : ""}"></i>`).join("")}</div><div class="bar-axis"><span>${esc(dateShort(new Date(d.daily[0]?.day || Date.now()).getTime()))}</span><span>Today</span></div></div></div>`;
    const pending = d.requests.filter((r) => r.status === "pending");
    const reqCard = `<div class="card"><div class="card-head"><h2>Change requests</h2><small>${pending.length ? `${pending.length} waiting` : "none waiting"}</small></div><div class="card-body">${d.requests.length ? d.requests.slice(0, 6).map((r) => {
      const acct = d.accounts.find((x) => x.id === r.accountId);
      return `<div class="req"><span class="grow"><b>${esc(r.action)}${r.campaign ? ` · ${esc(r.campaign)}` : ""}</b><p>${esc(r.detail)}</p><p class="faint">${esc(acct?.name || "")} · ${esc(botName(r.createdBy))} · ${esc(ago(r.createdAt))}</p></span>${r.status === "pending" ? `<span class="ws-actions"><button class="btn" data-act="adsDecide" data-id="${esc(r.id)}" data-d="decline">Decline</button><button class="btn primary" data-act="adsDecide" data-id="${esc(r.id)}" data-d="approve">Approve</button></span>` : `<span class="status ${r.status === "approved" ? "ok" : ""}">${esc(r.status[0].toUpperCase() + r.status.slice(1))}</span>`}</div>`;
    }).join("") : `<p class="faint" style="margin:0;font-size:13px;line-height:1.5">When ${who} thinks a budget, bid or ad should change, the request shows here. Nothing changes until you approve it.</p>`}</div></div>`;
    const alerts = d.alerts.length ? `<div class="alerts">${d.alerts.map((x) => `<div class="banner ${esc(x.tone === "accent" ? "accent" : x.tone)}"><span class="grow">${esc(x.text)}</span></div>`).join("")}</div>` : "";
    const accounts = d.accounts.map((x) => {
      const share = x.budget ? Math.min(100, (x.monthSpend / x.budget) * 100) : null;
      const tone = share == null ? "" : share >= 100 ? "danger" : share >= 90 ? "warning" : "";
      const camp = x.campaigns.length ? `<div class="table-wrap"><table class="tbl tbl-camps"><thead><tr><th>Campaign</th><th>Status</th><th>Spend</th><th>Results</th><th>Per result</th><th>CTR</th><th>CPC</th></tr></thead><tbody>${x.campaigns.map((c) => `<tr><td>${esc(c.name)}</td><td>${c.status ? `<span class="status ${/disapprov|reject/i.test(c.status) ? "danger" : /active/i.test(c.status) ? "ok" : ""}">${esc(c.status)}</span>` : "–"}</td><td>${esc(money(c.spend, x.currency))}</td><td>${num(c.results)}</td><td>${esc(money(c.costPerResult, x.currency))}</td><td>${pct(c.ctr)}</td><td>${esc(money(c.cpc, x.currency))}</td></tr>`).join("")}</tbody></table></div>` : `<p class="faint" style="margin:14px 16px;font-size:13px">No campaign figures in this period yet.</p>`;
      return `<section class="card acct"><div class="card-head"><span class="acct-meta">${pf(x.platform)}<span><h3>${esc(x.name)}</h3><small class="faint">${esc(PLATFORM[x.platform][1])}${x.ref ? ` · ${esc(x.ref)}` : ""} · ${esc(x.currency)}</small></span></span>
        <span class="acct-budget">${x.budget ? `<span>${esc(money(x.monthSpend, x.currency))} of ${esc(money(x.budget, x.currency))} this month</span><span class="budget ${tone}"><i style="width:${share}%"></i></span>` : `<span>${esc(money(x.monthSpend, x.currency))} this month · <button class="btn ghost" style="height:auto;padding:0;color:var(--blue-dot)" data-act="adsAccount" data-id="${esc(x.id)}">set a budget</button></span>`}</span>
        <button class="btn ghost icon" data-act="adsAccount" data-id="${esc(x.id)}" aria-label="Edit ${esc(x.name)}">${ICON.gear}</button></div>${camp}</section>`;
    }).join("");
    const plans = d.plans || [];
    const plansCard = `<section class="card"><div class="card-head"><div><h2>Ad plans</h2></div><button class="btn" data-act="ask" data-text="Plan a paused Meta campaign for me">Plan in chat</button></div>` +
      (plans.length
        ? `<div class="rows">` + plans.slice(0, 8).map((p) => {
            const st = p.status === "pending_approval" ? dotted("warn", "Needs confirmation") : p.status === "paused_created" ? dotted("ok", "Paused created") : dotted("idle", p.status);
            const btns = p.status === "pending_approval"
              ? `<button class="btn primary" data-act="adPlanDecide" data-id="${esc(p.id)}" data-decision="approve">Approve (paused)</button><button class="btn" data-act="adPlanDecide" data-id="${esc(p.id)}" data-decision="decline">Decline</button>`
              : "";
            return `<div class="row">
              <span class="grow"><b>${esc(p.name)}</b><small>${esc((p.platform || "meta").toUpperCase())} · Proposed daily limit ${esc(money(p.dailyBudgetProposed, p.currency || "USD"))} · ${(p.adSets || []).length} ad set(s)</small></span>
              ${st}${btns}
            </div>`;
          }).join("") + `</div>`
        : '<div class="card-body"><p class="hint">New plans start paused and require approval.</p></div>') + `</section>`;

    return `<div class="ws ws-wide">${head}${metaReportCard(d.metaReport)}${botBanner}${alerts}<div class="ws-toolbar"><span class="grow faint" style="font-size:13px">${mixed ? "Totals mix currencies, so they show as plain numbers." : ""}</span>${seg}</div>${kpis}<div class="grid2">${bars}${reqCard}</div>${plansCard}${accounts}</div>`;
  }
  act.adsDays = ({ n }) => { ui.ads.days = Number(n); load(); };
  act.metaAdsConnect = ({ manage }, button) => run(button, async () => {
    const result = await api("POST", `/api/connections/meta/connect?ads_reporting=true&ads_management=${manage === "true"}`, {});
    location.href = result.url;
  });
  act.metaAdsLive = (_, button) => run(button, async () => {
    const report = await api("POST", "/api/ads/meta/live", {});
    const body = report.accounts.map(account => {
      const statuses = Object.entries(account.adsByEffectiveStatus).map(([status, count]) =>
        `<div class="row"><span class="grow">${esc(status.replaceAll("_", " "))}</span><b>${num(count)}</b></div>`).join("");
      const totals = account.lastSevenDays?.[0];
      const insights = totals ? `<p class="hint">${esc(totals.date_start)} – ${esc(totals.date_stop)} · ${esc(money(Number(totals.spend), account.currency))} spent · ${num(Number(totals.clicks))} clicks</p>` : '<p class="hint">No insights returned for the last 7 days.</p>';
      const campaigns = account.campaigns.map(c => `<div class="row"><span class="grow">${esc(c.name)}</span>
        <span>${esc(c.effective_status || "Unknown")}</span>
        ${c.configured_status === "PAUSED" ? `<button class="btn" type="button" data-meta-launch="${esc(c.id)}" data-meta-account="${esc(account.id)}">Review launch</button>` : ""}
        </div>`).join("");
      return `<section class="card"><div class="card-head"><h3>${esc(account.name || account.id)}</h3><small>${num(account.totalAds)} ads</small></div>${insights}${statuses}${campaigns}${metaBilling(account)}</section>`;
    }).join("");
    openDrawer(`Live Meta Ads · ${report.accountCount} accounts`, body || '<p>No ad accounts were granted to this connection.</p>', "", (drawer, close, fail) => {
      drawer.querySelectorAll("[data-meta-launch]").forEach(button => {
        button.addEventListener("click", busy(drawer, fail, async () => {
          const { approval, quote } = await api("POST", "/api/ads/meta/launch", {
            account: button.dataset.metaAccount, campaign: button.dataset.metaLaunch,
          });
          const budget = [["Daily budget", quote.dailyMinor], ["Lifetime budget", quote.lifetimeMinor], ["Campaign spend cap", quote.capMinor]]
            .filter(([, amount]) => amount != null)
            .map(([label, amount]) => `<div class="row"><span class="grow">${label}</span><b>${esc(metaMoney(amount, quote.currency))}</b></div>`).join("");
          openDrawer("Confirm Meta campaign launch",
            `<p><b>${esc(quote.campaignName || quote.campaign)}</b> · ${esc(quote.accountName || quote.account)}</p>
             ${budget}<p>Activating can start delivery and incur charges within the existing campaign settings.</p>`,
            '<button class="btn primary" type="button" data-launch-confirm>Activate campaign</button>',
            (confirmDrawer, done, error) => confirmDrawer.querySelector("[data-launch-confirm]")
              .addEventListener("click", busy(confirmDrawer, error, async () => {
                await api("POST", "/api/ads/meta/launch", { approval });
                done();
                toast("Meta accepted activation. Refresh the report to check delivery status.");
              })));
        }));
      });
    });
  });
  act.adsRefresh = (_, b) => run(b, async () => { const r = await api("POST", "/api/ads/refresh"); toast(`${r.bot || "The bot"} is reading the ad accounts now.`); load(); });
  act.adsDecide = ({ id, d }, b) => run(b, async () => {
    if (d === "approve" && !confirm("Approve this change? The bot then makes exactly this change in the ad account.")) return;
    await api("POST", `/api/ads/requests/${encodeURIComponent(id)}`, { decision: d });
    toast(d === "approve" ? "Approved. The bot makes the change now." : "Declined."); load();
  });
  act.adsBot = (_, b) => run(b, async () => {
    const made = await api("POST", "/api/bots", { name: "Ads", color: "#f0883e", shape: "orb" });
    await api("PATCH", "/api/ads/settings", { bot: made.id }).catch(() => {});
    toast("Ads bot added. It reads your ad accounts from now on."); load();
  });
  act.adsAccount = ({ id }) => accountDrawer(cache.ads?.accounts.find((x) => x.id === id));
  function accountDrawer(x) {
    const body = `<div class="row2"><label class="field"><span>Platform</span><select name="platform" ${x ? "disabled" : ""}><option value="meta" ${x?.platform === "meta" ? "selected" : ""}>Meta (Facebook and Instagram)</option><option value="google" ${x?.platform === "google" ? "selected" : ""}>Google Ads</option></select></label>
      <label class="field"><span>Currency</span><input name="currency" maxlength="3" value="${esc(x?.currency || "USD")}" ${x ? "disabled" : ""}></label></div>
      <label class="field"><span>Name</span><input name="name" maxlength="60" value="${esc(x?.name || "")}" placeholder="Main Meta account"></label>
      <label class="field"><span>Account ID</span><input name="ref" maxlength="60" value="${esc(x?.ref || "")}" placeholder="As shown in the ads manager"></label>
      <label class="field"><span>Monthly budget</span><input name="budget" type="number" min="0" step="1" value="${x?.budget ?? ""}" placeholder="Optional"><small>You get a warning at 90% of it.</small></label>
      <div class="note">Reading only. The bot reads spend and results through the connected ${x?.platform === "google" ? "Google Ads" : "Meta Ads"} app or the ads manager in its browser. Any change waits for your approval on this page.</div>`;
    const foot = `${x ? `<button class="btn danger" data-delete>Remove</button>` : ""}<span class="grow"></span><button class="btn primary" data-save>${x ? "Save" : "Add account"}</button>`;
    openDrawer(x ? x.name : "New ad account", body, foot, (el, close, fail) => {
      el.querySelector("[data-save]").addEventListener("click", busy(el, fail, async () => {
        const budget = val(el, "budget") === "" ? null : Number(val(el, "budget"));
        const v = { name: val(el, "name"), ref: val(el, "ref").trim() || null, budget };
        if (x) await api("PATCH", `/api/ads/accounts/${encodeURIComponent(x.id)}`, v);
        else await api("POST", "/api/ads/accounts", { ...v, platform: val(el, "platform"), currency: val(el, "currency") });
        close(); load();
      }));
      el.querySelector("[data-delete]")?.addEventListener("click", busy(el, fail, async () => {
        if (!confirm(`Remove ${x.name} and its figures?`)) return;
        await api("DELETE", `/api/ads/accounts/${encodeURIComponent(x.id)}`); close(); load();
      }));
    });
  }

  // Start on the view the address names.
  show(wanted());

  // ---- Phase 3, 4, 5 actions & drawers ----
  root.addEventListener("submit", (event) => {
    const form = event.target.closest("[data-prompt-form]");
    if (!form) return;
    event.preventDefault();
    const input = form.querySelector("input[name=q]");
    const q = (input?.value || "").trim();
    if (!q) return;
    input.value = "";
    act.ask({ text: q });
  });

  act.adPlanDecide = async ({ id, decision }) => {
    try {
      await api("POST", `/api/ads/plans/${encodeURIComponent(id)}/decide`, { decision });
      toast(decision === "approve" ? "Approved — campaign will be created PAUSED." : "Ad plan declined.");
      load();
    } catch (e) { toast(e.message); }
  };

  act.webSelectSite = ({ id }) => { ui.websites.siteId = id; load(); };
  act.webConnectGoogle = async () => {
    try {
      const r = await api("POST", "/api/connections/google-sites/connect", {});
      if (r && r.url) { location.href = r.url; return; }
    } catch (e) {
      if (window.openZevSettingsSection) {
        window.openZevSettingsSection("integrations");
        toast(e.message || "Add Google Client ID & Secret in Settings → APIs & Integrations first.");
        return;
      }
      toast(e.message || "Open Settings → APIs & Integrations to configure Google OAuth.");
    }
  };
  act.webSync = async () => {
    toast("Syncing Search Console & GA4…");
    try {
      const result = await api("POST", "/api/websites/sync", {});
      toast(result.coalesced ? "Already synced just now."
        : result.errors?.length ? result.errors.join(" · ")
          : `Synced Search Console: ${result.synced ?? 0} · GA4: ${result.analytics ?? 0}`);
      load();
    } catch (e) { toast(e.message); }
  };
  act.webHealthCheck = async () => {
    const active = cache.websites?.activeSite || cache.websites?.sites?.[0];
    if (!active) return;
    try {
      await api("POST", "/api/websites/health-check", { domain: active.domain });
      toast(`Queued headless-browser health check for ${active.domain}.`);
    } catch (e) { toast(e.message); }
  };
  act.webEnableRoutines = async () => {
    try {
      const r = await api("POST", "/api/websites/routines/setup", {});
      toast(r.created > 0 ? `Enabled ${r.created} morning routine(s).` : "Morning routines are already enabled.");
    } catch (e) { toast(e.message); }
  };
  act.webChooseSites = async () => {
    let discovered = [];
    if (cache.websites?.googleConnected) {
      try { discovered = (await api("GET", "/api/connections/google-sites")).discovered || []; }
      catch (e) { toast(e.message); }
    }
    const picker = (key, title) => {
      const options = discovered.filter(d => d[key]).map(d =>
        `<option value="${esc(d[key])}">${esc(d.label)} · ${esc(d[key])}</option>`).join("");
      return options ? `<label class="field"><span>${title}</span><select name="pick-${key}"><option value="">Choose a property</option>${options}</select></label>` : "";
    };
    const sites = cache.websites?.sites || [];
    const body = picker("gscSiteUrl", "Search Console") + picker("ga4PropertyId", "Analytics") +
      `<label class="field"><span>Add website domain</span><input name="domain" placeholder="e.g. example.com"></label>
      <div class="grid2">
        <label class="field"><span>Search Console property (optional)</span><input name="gscProperty" placeholder="sc-domain:example.com"></label>
        <label class="field"><span>GA4 property ID (optional)</span><input name="ga4Property" placeholder="properties/123456789"></label>
      </div>` +
      (sites.length ? `<div class="field"><span>Tracked sites</span>` + sites.map((s) => `<div class="row"><span class="grow"><b>${esc(s.domain)}</b></span><button type="button" class="btn" data-remove-site="${esc(s.id)}">Remove</button></div>`).join("") + `</div>` : "");
    openDrawer("Choose websites", body, `<span class="grow"></span><button class="btn primary" data-save>Add site</button>`, (el, close, fail) => {
      for (const [key, field] of [["gscSiteUrl", "gscProperty"], ["ga4PropertyId", "ga4Property"]]) {
        el.querySelector(`[name="pick-${key}"]`)?.addEventListener("change", ({target}) => {
          el.querySelector(`[name="${field}"]`).value = target.value;
          if (key === "gscSiteUrl") {
            const site = discovered.find(d => target.value && d.gscSiteUrl === target.value);
            if (site) {
              el.querySelector('[name="domain"]').value = site.domain;
              el.querySelector('[name="ga4Property"]').value = site.ga4PropertyId || "";
              const analytics = el.querySelector('[name="pick-ga4PropertyId"]');
              if (analytics) analytics.value = site.ga4PropertyId || "";
            }
          }
        });
      }
      el.querySelector("[data-save]")?.addEventListener("click", busy(el, fail, async () => {
        await api("POST", "/api/websites/sites", { domain: val(el, "domain"), gscSiteUrl: val(el, "gscProperty"), ga4PropertyId: val(el, "ga4Property") });
        toast("Site added.");
        close(); load();
      }));
      el.querySelectorAll("[data-remove-site]").forEach((b) => b.addEventListener("click", busy(el, fail, async () => {
        await api("DELETE", `/api/websites/sites/${encodeURIComponent(b.dataset.removeSite)}`);
        toast("Site removed.");
        close(); load();
      })));
    });
  };


  // ---- Article Planner view ----
  // The websites connected in Settings, as the server lists them.
  const articleSites = () => cache.articles?.sites || [];
  const articleSite = (id) => articleSites().find((s) => s.id === id) || { id, name: id, domain: "", color: "#4f7cff" };
  act.sitesSettings = () => window.openZevSettingsSection?.("websites");
  function toLocalInputValue(ms) {
    if (!ms) return "";
    const d = new Date(ms);
    if (Number.isNaN(d.getTime())) return "";
    const pad = (n) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }
  function articles(d) {
    const a = ui.articles;
    const posts = d.posts || [];
    const c = d.counts || { total: posts.length, draft: 0, scheduled: 0, published: 0, failed: 0 };
    const siteChips = [
      ["all", "All sites"],
      ...articleSites().map((s) => [s.id, s.name]),
    ].map(([id, label]) => `<button class="chip" data-act="artSite" data-site="${esc(id)}" aria-pressed="${a.site === id}">${id !== "all" ? `<span class="dot" style="background:${esc(articleSite(id).color)}"></span>` : ""}${esc(label)}</button>`).join("");
    const statusChips = [
      ["all", `All (${c.total || 0})`],
      ["scheduled", `Scheduled (${c.scheduled || 0})`],
      ["draft", `Draft (${c.draft || 0})`],
      ["published", `Published (${c.published || 0})`],
      ["failed", `Failed (${c.failed || 0})`],
    ].map(([id, label]) => `<button class="chip" data-act="artStatus" data-status="${id}" aria-pressed="${a.status === id}">${esc(label)}</button>`).join("");
    const seg = `<div class="seg" role="group" aria-label="View">${["list", "calendar"].map((m) => `<button type="button" data-act="artMode" data-mode="${m}" aria-pressed="${a.mode === m}">${m === "list" ? "List" : "Calendar"}</button>`).join("")}</div>`;
    const figures = `<div class="figures">
      <div class="figure"><span>Scheduled</span><b class="num">${c.scheduled || 0}</b><small>Publishes on time</small></div>
      <div class="figure"><span>Published</span><b class="num">${c.published || 0}</b><small>Via safe Content API</small></div>
      <div class="figure"><span>Drafts</span><b class="num">${c.draft || 0}</b><small>Ready to schedule</small></div>
      <div class="figure"><span>Failed</span><b class="num">${c.failed || 0}</b><small>Needs attention</small></div>
    </div>`;
    let body = "";
    if (!articleSites().length) {
      body = `<div class="card empty"><h3>Connect a website first</h3><p class="hint">Articles are written for, scheduled on and published to the websites you connect.</p><div class="row-actions" style="justify-content:center;margin-top:12px"><button class="btn primary" data-act="sitesSettings">Connect a website</button></div></div>`;
    } else if (!posts.length) {
      body = `<div class="card empty"><h3>No articles in planner yet</h3><p class="hint">Ask ZevBot or Writer to build a 30-day SEO article calendar, or create one now.</p><div class="row-actions" style="justify-content:center;margin-top:12px"><button class="btn" data-act="ask" data-text="Make a 30-day SEO article plan for my websites and schedule it in the Article Planner">Ask ZevBot for 30-day plan</button><button class="btn primary" data-act="artNew">${ICON.plus}New article</button></div></div>`;
    } else if (a.mode === "calendar") {
      const base = new Date(a.anchor);
      const y = base.getFullYear(), m = base.getMonth();
      const first = new Date(y, m, 1);
      const start = addDays(first.getTime(), -((first.getDay() + 6) % 7));
      const days = Array.from({ length: 42 }, (_, i) => addDays(start, i));
      const byDay = {};
      for (const p of posts) {
        const k = dayKey(p.scheduledAt || p.publishedAt || p.createdAt);
        (byDay[k] ||= []).push(p);
      }
      const label = first.toLocaleDateString([], { month: "long", year: "numeric" });
      body = `<div class="ws-toolbar"><div class="plan-range"><button class="btn icon" data-act="artMove" data-by="-1" aria-label="Previous month">${ICON.left}</button><button class="btn" data-act="artToday">Today</button><button class="btn icon" data-act="artMove" data-by="1" aria-label="Next month">${ICON.right}</button><strong>${esc(label)}</strong></div></div>
      <div class="plan-month"><div class="plan-dow">${["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].map((w) => `<span>${w}</span>`).join("")}</div><div class="plan-grid">${days.map((ms) => {
        const dt = new Date(ms);
        const list = byDay[dayKey(ms)] || [];
        const off = dt.getMonth() !== m ? " off" : "";
        const tod = dayKey(ms) === dayKey(Date.now()) ? " today" : "";
        return `<div class="plan-cell${off}${tod}"><div class="plan-day">${dt.getDate()}</div>${list.slice(0, 3).map((p) => `<button class="plan-pill" data-act="artOpen" data-id="${esc(p.id)}" style="border-left:3px solid ${esc(articleSite(p.site).color)}"><span>${esc(p.title)}</span><small>${esc(p.status)}</small></button>`).join("")}${list.length > 3 ? `<small class="faint">+${list.length - 3} more</small>` : ""}</div>`;
      }).join("")}</div></div>`;
    } else {
      body = `<section class="card"><div class="rows">${posts.map((p) => {
        const when = p.publishedAt ? `Published ${dateShort(p.publishedAt)} ${timeOf(p.publishedAt)}` : p.scheduledAt ? `Scheduled ${dateShort(p.scheduledAt)} ${timeOf(p.scheduledAt)}` : "Unscheduled draft";
        const err = p.lastError ? `<div class="hint" style="color:var(--danger,#ef4444);margin-top:4px">${esc(p.lastError)}</div>` : "";
        const live = p.remoteUrl ? `<a class="btn" href="${esc(p.remoteUrl)}" target="_blank" rel="noopener">Live ↗</a>` : "";
        return `<div class="row article-row">
          <span class="dot" style="background:${esc(articleSite(p.site).color)}"></span>
          <span class="grow">
            <b>${esc(p.title)}</b>
            <small>${esc(articleSite(p.site).name)}${p.onSite ? "" : " · planned here"} · ${esc(when)}${p.primaryKeyword ? ` · KW: "${esc(p.primaryKeyword)}"` : ""}${p.wordCount ? ` · ${p.wordCount} words` : ""}</small>
            ${err}
          </span>
          <span class="status ${esc(p.status)}">${esc(STATUS[p.status] || p.status)}</span>
          <div class="row-actions">
            ${live}
            <button class="btn" data-act="artOpen" data-id="${esc(p.id)}">Edit</button>
            ${p.status !== "published" ? `<button class="btn primary" data-act="artPublishNow" data-id="${esc(p.id)}">Publish</button>` : ""}
          </div>
        </div>`;
      }).join("")}</div></section>`;
    }
    return `<div class="ws ws-wide">
      <header class="ws-head ws-appbar"><div class="ws-head-left"><h1>Articles</h1><div class="ws-head-switchers">${seg}<div class="chips">${siteChips}</div></div></div>
        <div class="ws-actions"><button class="btn" data-act="ask" data-text="Make a 30-day SEO article plan for my websites">30-day plan</button><button class="btn primary" data-act="artNew">${ICON.plus}New article</button></div></header>
      <div class="ws-toolbar"><div class="chips">${statusChips}</div></div>
      ${d.sync?.error ? `<div class="banner danger">A website could not be read, so its list may be old: ${esc(d.sync.error)}</div>` : ""}
      ${figures}
      ${body}
    </div>`;
  }

  function articleOptions(selected) {
    const sites = articleSites().some((s) => s.id === selected) ? articleSites() : [articleSite(selected), ...articleSites()];
    return sites.map((s) => `<option value="${esc(s.id)}" ${s.id === selected ? "selected" : ""}>${esc(s.name)}${s.domain ? ` (${esc(s.domain)})` : ""}</option>`).join("");
  }
  function openArticleDrawer(post) {
    const isNew = !post;
    if (isNew && !articleSites().length) return act.sitesSettings();
    const p = post || { site: ui.articles.site !== "all" ? ui.articles.site : articleSites()[0].id, status: "draft", title: "", slug: "", primaryKeyword: "", excerpt: "", metaTitle: "", metaDescription: "", featuredImageUrl: "", featuredAlt: "", category: "", tags: [], author: "", contentHtml: "", scheduledAt: null };
    const tagsStr = Array.isArray(p.tags) ? p.tags.join(", ") : "";
    const body = `<div class="form-grid">
      <label>Site<select name="site" ${p.onSite ? "disabled" : ""}>${articleOptions(p.site)}</select></label>
      <label>Status<select name="status">${(p.onSite ? ["draft", "scheduled", "published"] : ["draft", "scheduled", "published", "failed"]).map((s) => `<option value="${s}" ${p.status === s ? "selected" : ""}>${esc(STATUS[s] || s)}</option>`).join("")}</select></label>
      <label class="span2">Title<input name="title" value="${esc(p.title || "")}" placeholder="e.g. Best Free File Transfer Services in 2026"></label>
      <label>Slug<input name="slug" value="${esc(p.slug || "")}" placeholder="auto-from-title"></label>
      <label>Primary keyword<input name="primaryKeyword" value="${esc(p.primaryKeyword || "")}" placeholder="e.g. send large files free"></label>
      <label>Schedule time (auto-publishes)<input type="datetime-local" name="scheduledAt" value="${esc(toLocalInputValue(p.scheduledAt))}"></label>
      <label>Category<input name="category" value="${esc(p.category || "")}" placeholder="e.g. Guides"></label>
      <label class="span2">Meta title<input name="metaTitle" value="${esc(p.metaTitle || "")}" maxlength="191"></label>
      <label class="span2">Meta description<textarea name="metaDescription" rows="2" maxlength="320">${esc(p.metaDescription || "")}</textarea></label>
      <label class="span2">Excerpt<textarea name="excerpt" rows="2" maxlength="320">${esc(p.excerpt || "")}</textarea></label>
      <label>Featured image URL<input name="featuredImageUrl" value="${esc(p.featuredImageUrl || "")}" placeholder="https://.../image.webp"></label>
      <label>Featured image alt<input name="featuredAlt" value="${esc(p.featuredAlt || "")}" maxlength="125"></label>
      <label>Tags (comma separated)<input name="tags" value="${esc(tagsStr)}"></label>
      <label>Author<input name="author" value="${esc(p.author || "")}" placeholder="${esc(articleSite(p.site).author || "Your team")}"></label>
      <label class="span2">Article HTML (intro paragraph first, max 4 lines/p, external links auto-nofollow)<textarea name="contentHtml" rows="10" style="font-family:monospace;font-size:12px">${esc(p.contentHtml || "")}</textarea></label>
      <div class="span2" data-lint-box></div>
    </div>${p.onSite ? `<p class="hint" style="margin-top:8px">This article is on ${esc(articleSite(p.site).name)}: what you save here changes it there${p.status === "published" ? ", live" : ""}.</p>` : ""}${p.lastError ? `<div class="banner danger" style="margin-top:10px">${esc(p.lastError)}</div>` : ""}${p.remoteUrl ? `<p class="hint" style="margin-top:8px">Live URL: <a href="${esc(p.remoteUrl)}" target="_blank" rel="noopener">${esc(p.remoteUrl)}</a></p>` : ""}`;
    const foot = `<div class="row-actions" style="width:100%">
      ${!isNew && !p.onSite ? `<button type="button" class="btn danger" data-art-del>Delete</button>` : ""}
      <button type="button" class="btn" data-art-lint>Check SEO lint</button>
      <span class="grow"></span>
      ${!isNew && p.status !== "published" ? `<button type="button" class="btn" data-art-pub>Publish now</button>` : ""}
      <button type="button" class="btn primary" data-art-save>${isNew ? "Create" : "Save"}</button>
    </div>`;
    openDrawer(isNew ? "New article" : "Edit article", body, foot, (el, close, fail) => {
      const readForm = () => {
        const dt = val(el, "scheduledAt").trim();
        const scheduledAt = dt ? new Date(dt).getTime() : null;
        return {
          site: val(el, "site"),
          status: val(el, "status"),
          title: val(el, "title"),
          slug: val(el, "slug"),
          primaryKeyword: val(el, "primaryKeyword"),
          excerpt: val(el, "excerpt"),
          metaTitle: val(el, "metaTitle"),
          metaDescription: val(el, "metaDescription"),
          featuredImageUrl: val(el, "featuredImageUrl"),
          featuredAlt: val(el, "featuredAlt"),
          category: val(el, "category"),
          tags: val(el, "tags"),
          author: val(el, "author"),
          contentHtml: val(el, "contentHtml"),
          scheduledAt,
        };
      };
      el.querySelector("[data-art-lint]")?.addEventListener("click", busy(el, fail, async () => {
        const f = readForm();
        const res = await api("POST", "/api/article-planner/lint", { site: f.site, primaryKeyword: f.primaryKeyword, contentHtml: f.contentHtml });
        const l = res.lint || {};
        const box = el.querySelector("[data-lint-box]");
        if (box) {
          box.innerHTML = `<div class="banner ${l.pass ? "ok" : "danger"}"><b>${l.pass ? "SEO Lint Passed ✓" : "SEO Lint Failed"}</b> (${l.words || 0} words, ${l.h2 || 0} H2s, ${l.images || 0} images)${(l.hard || []).length ? "<br>Hard: " + esc(l.hard.join(" · ")) : ""}${(l.soft || []).length ? "<br>Soft: " + esc(l.soft.join(" · ")) : ""}</div>`;
        }
      }));
      el.querySelector("[data-art-save]")?.addEventListener("click", busy(el, fail, async () => {
        const f = readForm();
        if (isNew) await api("POST", "/api/article-planner/posts", f);
        else await api("PATCH", `/api/article-planner/posts/${encodeURIComponent(p.id)}`, f);
        toast(isNew ? "Article added to planner." : "Article saved.");
        close(); load();
      }));
      el.querySelector("[data-art-pub]")?.addEventListener("click", busy(el, fail, async () => {
        const f = readForm();
        await api("PATCH", `/api/article-planner/posts/${encodeURIComponent(p.id)}`, f);
        const res = await api("POST", `/api/article-planner/posts/${encodeURIComponent(p.id)}/publish-now`, {});
        toast(res.article?.remoteUrl ? "Published live!" : "Published.");
        close(); load();
      }));
      el.querySelector("[data-art-del]")?.addEventListener("click", busy(el, fail, async () => {
        if (!confirm("Delete this article from the planner?")) return;
        await api("DELETE", `/api/article-planner/posts/${encodeURIComponent(p.id)}`);
        toast("Removed from local planner.");
        close(); load();
      }));
    });
  }
  act.artSite = (d) => { ui.articles.site = d.site || "all"; load(); };
  act.artStatus = (d) => { ui.articles.status = d.status || "all"; load(); };
  act.artMode = (d) => { ui.articles.mode = d.mode || "list"; paint(); };
  act.artMove = (d) => { const dt = new Date(ui.articles.anchor); dt.setMonth(dt.getMonth() + Number(d.by || 0)); ui.articles.anchor = dt.getTime(); paint(); };
  act.artToday = () => { ui.articles.anchor = startOfDay(Date.now()); paint(); };
  act.artNew = () => openArticleDrawer(null);
  act.artOpen = (d, b) => run(b, async () => {
    const post = await api("GET", `/api/article-planner/posts/${encodeURIComponent(d.id)}`);
    openArticleDrawer(post);
  });
  act.artPublishNow = (d, b) => run(b, async () => {
    await api("POST", `/api/article-planner/posts/${encodeURIComponent(d.id)}/publish-now`, {});
    toast("Article published via Content API.");
    load();
  });

  // Bar charts: press (or hover) and drag across the bars to read each day's real figure.
  (() => {
    let tip = null, host = null;
    const hide = () => { tip?.remove(); tip = null; host?.querySelector("i.on")?.classList.remove("on"); host = null; };
    function show(bars, e) {
      const items = [...bars.children];
      if (!items.length) return;
      const rect = bars.getBoundingClientRect();
      const i = Math.max(0, Math.min(items.length - 1, Math.floor((e.clientX - rect.left) / rect.width * items.length)));
      const bar = items[i];
      if (host !== bars) { hide(); host = bars; }
      if (!tip) { tip = document.createElement("div"); tip.className = "bar-tip"; bars.append(tip); }
      bars.querySelector("i.on")?.classList.remove("on");
      bar.classList.add("on");
      tip.innerHTML = `<strong>${esc(bar.dataset.tipDay || "")}</strong><b>${esc(bar.dataset.tipVal || "")}</b>`;
      const x = bar.offsetLeft + bar.offsetWidth / 2;
      tip.style.left = Math.max(0, Math.min(x - tip.offsetWidth / 2, bars.clientWidth - tip.offsetWidth)) + "px";
    }
    document.addEventListener("pointerdown", (e) => {
      const bars = e.target.closest?.("[data-touch-bars]");
      if (!bars) return hide();
      bars.setPointerCapture?.(e.pointerId);
      show(bars, e);
    });
    document.addEventListener("pointermove", (e) => {
      const bars = e.target.closest?.("[data-touch-bars]") || (host && e.buttons ? host : null);
      if (bars) show(bars, e); else if (e.pointerType === "mouse") hide();
    });
    document.addEventListener("pointerup", (e) => { if (e.pointerType !== "mouse") setTimeout(hide, 1500); });
  })();
})();
