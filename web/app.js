// The web app of ZevBot. The server knows everything; this page shows it, and hears of every change
// through one event stream (see "Live updates").

// The bots' faces are drawn by web/avatars.js.
const { SHAPES, COLORS } = window.ZevAvatars;
const avatar = (color, shape = "orb", size = 48, ring = false, live = null) => window.ZevAvatars.render(color, shape, size, ring, live);
const botAvatar = (b, size) => avatar(b.color, b.shape, size, false, { id: b.id, working: !!b.working });

const $ = document.getElementById.bind(document);
const ENTITY = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
// Text made safe to stand in HTML, also inside an attribute.
const esc = (text) => `${text}`.replace(/["&'<>]/g, (sign) => ENTITY[sign]);
const progressLabel = (status) => (status || "Making progress").split(":")[0].replace(/^Running$/, "Running commands");
// Live line: a short action label only. Full assistant sentences looked like a finished reply.
const shortLabel = (text) => {
  const s = String(text || "").trim().split("\n")[0];
  if (!s || s.length > 42 || /[.!?]/.test(s) || s.split(/\s+/).length > 6) return "";
  return s;
};
const workLabel = (b) => shortLabel(b.activity) || shortLabel(b.status) || shortLabel(progressLabel(b.status)) || "Working";

// Markdown as people and models write it in a chat. All text is escaped before anything else, so
// the only tags in the result are the ones made here.
const LINK = (href, text) => `<a href="${href}" target="_blank" rel="noopener">${text}</a>`;
const INLINE = [
  [/`([^`]+)`/g, (_, code) => `<code>${code}</code>`],
  [/\*\*([^*]+)\*\*/g, (_, text) => `<strong>${text}</strong>`],
  [/(^|[^*])\*([^*\n]+)\*/g, (_, before, text) => `${before}<em>${text}</em>`],
  [/\[([^\]]+)\]\((\/report\/[0-9a-f]{32})\)/g, (_, text, href) => `<a href="${href}" class="report-link">${text}</a>`],
  [/\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g, (_, text, href) => LINK(href, text)],
  [/(^|[\s(])(https?:\/\/[^\s<)]+)/g, (_, before, href) => before + LINK(href, href)],
];
const inline = (text) => INLINE.reduce((html, [pattern, write]) => html.replace(pattern, write), text);

// What a line can start a block of. The mark is taken off before the line is written.
const BLOCKS = [
  { kind: "fence", mark: /^\u0000/ },
  { kind: "table", mark: /^\s*\|/ },
  { kind: "ul", mark: /^\s*[-*] / },
  { kind: "ol", mark: /^\s*\d+[.)] / },
  { kind: "heading", mark: /^#{1,4} / },
  { kind: "quote", mark: /^&gt; ?/ },
];
const TABLE_RULE = /^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)+\|?\s*$/;

function mdTable(lines) {
  if (lines.length < 2 || !TABLE_RULE.test(lines[1])) return null;
  const rows = lines.filter((_, i) => i !== 1).map((line) => line.trim().replace(/^\||\|$/g, "").split("|"));
  // Models often leave a cell out or add one: the table still shows, never raw | --- | text.
  const width = Math.max(...rows.map((row) => row.length));
  const write = (row, tag) => `<tr>${Array.from({ length: width }, (_, i) => `<${tag}>${inline((row[i] || "").trim())}</${tag}>`).join("")}</tr>`;
  const [head, ...body] = rows;
  return `<div class="md-table"><table><thead>${write(head, "th")}</thead><tbody>${body.map((row) => write(row, "td")).join("")}</tbody></table></div>`;
}

function md(source) {
  // Code is set aside first: nothing in it is Markdown. A mark with its number keeps its place.
  const code = [];
  const text = esc(source)
    .replace(/```([^\n]*)\n([\s\S]*?)```/g, (_, language, body) => {
      const card = language.trim() === "zev-card" ? zevCard(body) : null;
      return `\u0000${code.push(card ?? `<pre><code>${body}</code></pre>`) - 1}\u0000`;
    })
    // Blank lines inside a table do not end it.
    .replace(/(\|[^\n]*\|)\n+(?=\s*\|)/g, "$1\n");

  const groups = [];
  let open = null;
  for (const line of text.split("\n")) {
    if (!line.trim()) { open = null; continue; }
    const block = BLOCKS.find(({ mark }) => mark.test(line)) || { kind: "text" };
    if (open?.kind !== block.kind) groups.push(open = { ...block, lines: [] });
    open.lines.push(line);
  }
  const plain = (lines) => `<p>${lines.map(inline).join("<br>")}</p>`;
  const html = groups.map(({ kind, mark, lines }) => {
    const bare = () => lines.map((line) => inline(line.replace(mark, "")));
    switch (kind) {
      case "fence": return lines.every((line) => /^\u0000\d+\u0000\s*$/.test(line)) ? lines.join("") : plain(lines);
      case "table": return mdTable(lines) ?? plain(lines);
      case "ul": case "ol": return `<${kind}>${bare().map((item) => `<li>${item}</li>`).join("")}</${kind}>`;
      case "heading": return bare().map((title) => `<p><strong>${title}</strong></p>`).join("");
      case "quote": return `<blockquote>${bare().join("<br>")}</blockquote>`;
      default: return plain(lines);
    }
  });
  return html.join("").replace(/\u0000(\d+)\u0000/g, (_, number) => code[number]);
}

// A structured card inside a reply (ADR 0031): a fenced ```zev-card block holding JSON like
// {"title","subtitle","tag","items":[{"title","detail","meta"}],"actions":[{"label","reply","primary"}]}.
// One focused card per reply; its buttons answer in the chat. Bad JSON falls back to a code block.
function numericCard(c, items) {
  if (!["bar","line","pie"].includes(c.chart) || items.length < 2 ||
      !items.every(i => typeof i.title === "string" && Number.isFinite(i.value) && i.value >= 0)) return null;
  const total = items.reduce((sum,i) => sum + i.value, 0);
  if (!Number.isFinite(total) || (!total && c.chart === "pie")) return null;
  const max = Math.max(...items.map(i => i.value)) || 1;
  const colors = items.map((_,i) => `hsl(${(163 + 137*i)%360} 64% 46%)`);
  const unit = typeof c.unit === "string" ? esc(c.unit) : "";
  const values = items.map(i => `${i.value.toLocaleString(undefined,{maximumSignificantDigits:15})} ${unit}`);
  let pct = 0;
  const stops = items.map((item,i) => {
    const from = pct;
    pct += item.value / (total || 1) * 100;
    return `${colors[i]} ${from}% ${pct}%`;
  });
  const points = items.map((item,i) => [8 + 284*i/(items.length-1), 92 - 84*item.value/max]);
  const plot = c.chart === "pie" ? `<div class="card-pie" style="background:conic-gradient(${stops.join(",")})"></div>` :
    c.chart === "line" ? `<svg viewBox="0 0 300 100" class="card-trend"><polyline fill="none" stroke="currentColor" stroke-width="2" points="${points.join(" ")}"/>${points.map(([x,y],i)=>`<circle cx="${x}" cy="${y}" r="4" fill="${colors[i]}"><title>${esc(items[i].title)} · ${values[i]}</title></circle>`).join("")}</svg>` : "";
  return plot + items.map((item,i) => `<div class="zev-card-row"><i style="background:${colors[i]}"></i><div class="grow">${esc(item.title)}${c.chart==="bar" ? `<div style="width:${item.value/max*100}%;height:5px;border-radius:4px;background:${colors[i]}"></div>` : ""}</div><b>${values[i]}${c.chart==="pie" ? " · "+(item.value/total*100).toFixed(1)+"%" : ""}</b></div>`).join("");
}
function zevCard(escaped) {
  let c;
  try { c = JSON.parse(escaped.replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&")); } catch { return null; }
  if (!c || typeof c !== "object" || typeof c.title !== "string") return null;
  const text = (v) => (typeof v === "string" || typeof v === "number" ? esc(String(v)) : "");
  const items = Array.isArray(c.items) ? c.items.filter(i => i && typeof i === "object").slice(0, 12) : [];
  const actions = Array.isArray(c.actions) ? c.actions.slice(0, 3).filter((a) => a && typeof a.label === "string") : [];
  return `<div class="zev-card"><div class="zev-card-head"><div><h4>${text(c.title)}</h4>${c.subtitle ? `<p>${text(c.subtitle)}</p>` : ""}</div>${c.tag ? `<span class="zev-tag">${text(c.tag)}</span>` : ""}</div>` +
    (numericCard(c, items) ?? items.map((i) => `<div class="zev-card-row"><div class="grow"><b>${text(i.title)}</b>${i.detail ? `<small>${text(i.detail)}</small>` : ""}</div>${i.meta ? `<span class="zev-meta">${text(i.meta)}</span>` : ""}</div>`).join("")) +
    (actions.length ? `<div class="zev-card-actions">${actions.map((a) => `<button type="button" class="zev-btn${a.primary ? " primary" : ""}" data-card-reply="${esc(a.reply || a.label)}"${a.fill ? ' data-card-fill="true"' : ""}>${esc(a.label)}</button>`).join("")}</div>` : "") + "</div>";
}

// An ended owner login (a month unused, a password change, signing out) goes back to the sign-in page.
function loginEnded(res) {
  const ended = res.status === 401 && accountLogin;
  if (ended) location.assign("/");
  return ended;
}

// boot.js asked for the first data already; each answer is used once.
function early(path) {
  const answer = window.zevEarly?.[path];
  if (answer) delete window.zevEarly[path];
  return answer?.catch(() => null);
}
async function request(method, path, body, type) {
  const res = (method === "GET" && await early(path)) || await fetch(path, { method, cache: "no-store", headers: type ? { "content-type": type } : {}, body });
  const data = await res.json().catch(() => ({}));
  loginEnded(res);
  if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
  return data;
}
const api = (method, path, body) => request(method, path, body ? JSON.stringify(body) : undefined, body ? "application/json" : "");
// Raw bytes (a photo): sent as they are, with their own type.
const apiBytes = (method, path, blob) => request(method, path, blob, blob.type || "application/octet-stream");

// Phones show one screen at a time: the bot list is home, a chat slides in over it.
const phoneQuery = matchMedia("(max-width: 620px)");
const isPhone = () => phoneQuery.matches;

// State
let me = { name: "" };
let bots = [];
let harnesses = [], defaultHarness = "claude";
const messages = {}; // the chats by bot, each fetched when it is first opened
const drafts = {}; // replies still being written, by bot
// On a phone the app opens on the bot list; a computer reopens the last chat.
let activeId = isPhone() ? null : localStorage.getItem("activeBot");
let filter = "";
let sections = [];
// Work one bot handed to another (ZevBot to a teammate, mostly), newest first. See ADR 0027.
let delegations = [];
const OPEN = new Set(["queued", "paused", "running"]);
const openWork = () => delegations.filter((d) => OPEN.has(d.status));
function upsertDelegation(d) {
  const i = delegations.findIndex((x) => x.id === d.id);
  if (i >= 0) delegations[i] = d; else delegations.unshift(d);
  delegations = delegations.slice(0, 60);
}

const bot = (id) => bots.find((one) => one.id === id);
const primary = () => bots.find((one) => one.primary);

// Takes in news about a bot; what the news leaves out stays as it was.
function upsertBot(news) {
  const known = bot(news.id);
  if (known) Object.assign(known, news);
  else bots.push(news);
}

// Sidebar
// The chat list's time: a clock time today, then Yesterday, a weekday this week, then a date.
function listTime(at) {
  const then = new Date(at), now = new Date();
  const day = (d) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((day(now) - day(then)) / 86400000);
  if (days <= 0) return then.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (days === 1) return "Yesterday";
  if (days < 7) return then.toLocaleDateString([], { weekday: "long" });
  return then.toLocaleDateString([], { day: "numeric", month: "short", ...(then.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }) });
}
function renderSidebar() {
  const q = filter.toLowerCase();
  const matching = bots.filter((b) => !q || b.name.toLowerCase().includes(q) || (b.preview || "").toLowerCase().includes(q));
  // A phone's list is its own screen, so no row there is ever the "current" one.
  const current = (b) => !isPhone() && b.id === activeId;
  const handedOut = openWork().filter((d) => d.fromBot === primary()?.id).length;
  const line = (b) => {
    if (b.working) return workLabel(b);
    if (b.primary && handedOut) return `${handedOut} ${handedOut === 1 ? "task" : "tasks"} with the team`;
    return b.preview || "";
  };
  const swAvatar = $("zev-switcher-avatar");
  if (swAvatar) {
    const leadBot = bot(activeId) || primary() || bots[0];
    const swHtml = leadBot ? botAvatar(leadBot, 40) : avatar("#059669", "orb", 40, false, { id: "zev", working: false });
    if (swAvatar.dataset.key !== (leadBot?.id + ":" + leadBot?.color + ":" + leadBot?.shape + ":" + !!leadBot?.working)) {
      swAvatar.dataset.key = leadBot?.id + ":" + leadBot?.color + ":" + leadBot?.shape + ":" + !!leadBot?.working;
      swAvatar.innerHTML = swHtml;
    }
  }
  const row = (b, lead = false) => `<div class="bot-entry${lead ? " lead" : ""}">
    <button class="bot-row ${current(b) ? "active" : ""}" data-id="${b.id}" aria-label="${esc(b.name)}" ${current(b) ? 'aria-current="true"' : ""}>
      ${botAvatar(b, 28)}
      <span class="meta"><span class="name-line"><span class="name">${esc(b.name)}</span>${b.pinned ? PIN_ICON : ""}${b.working ? '<span class="live-tag">Working</span>' : b.lastAt ? `<time class="when">${listTime(b.lastAt)}</time>` : ""}</span>
      <span class="preview${b.working ? " working" : ""}">${esc(line(b))}</span></span>
      ${b.unread ? '<span class="unread" aria-label="Unread"></span>' : ""}
    </button>
    <button type="button" class="bot-actions" data-actions="${b.id}" aria-label="Actions for ${esc(b.name)}"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="6" cy="12" r="1.5"/><circle cx="12" cy="12" r="1.5"/><circle cx="18" cy="12" r="1.5"/></svg></button>
  </div>`;
  const group = (name, list) => `<div class="bot-group"><h2>${esc(name)}</h2>${list.map((b) => row(b)).join("")}</div>`;
  // ZevBot, the bot the owner talks to most, always leads; the rest of the team folds away.
  const lead = matching.find((b) => b.primary);
  const team = matching.filter((b) => !b.primary);
  const pinned = team.filter((b) => b.pinned);
  const unpinned = team.filter((b) => !b.pinned);
  const teamOpen = !!q || localStorage.getItem("zevTeam") !== "closed";
  const busy = team.filter((b) => b.working).length;
  const teamBody = [
    pinned.length ? `<div class="pinned-bots">${pinned.map((b) => row(b)).join("")}</div>` : "",
    ...sections.map((section) => {
      const members = unpinned.filter((b) => b.sectionId === section.id);
      return q && !members.length ? "" : group(section.name, members);
    }),
    unpinned.filter((b) => !b.sectionId).map((b) => row(b)).join(""),
  ].join("");
  // One flat list, ZevBot first, like the rest of the sidebar; sections keep their own small headers.
  const markup = [
    lead ? `<div class="lead-bot">${row(lead, true)}</div>` : "",
    team.length ? `<div class="team open"><div class="team-body" id="team-body">${teamBody}</div></div>` : "",
  ].join("");
  const list = $("bot-list");
  if (list.dataset.markup !== markup) {
    const focus = list.contains(document.activeElement) ? document.activeElement.dataset : null;
    const toggleFocused = list.contains(document.activeElement) && document.activeElement.classList.contains("team-toggle");
    list.innerHTML = markup;
    list.dataset.markup = markup;
    if (toggleFocused) list.querySelector(".team-toggle")?.focus({ preventScroll: true });
    else if (focus?.id || focus?.actions) {
      [...list.querySelectorAll("button")].find((el) =>
        focus.id ? el.dataset.id === focus.id : el.dataset.actions === focus.actions)?.focus({ preventScroll: true });
    }
  }
  renderMe();
}

// The owner's avatar: their photo when they set one, else their initial.
function meAvatar(photo = me.photo) {
  return photo ? `<img src="${esc(photo)}" alt="" decoding="async">` : esc((me.name || "?")[0].toUpperCase());
}
let meKey = "";
function renderMe() {
  const key = JSON.stringify([me.name, me.photo || ""]);
  if (key === meKey) return;
  meKey = key;
  $("me-name").textContent = me.name;
  $("me-avatar").innerHTML = meAvatar();
  $("me-avatar").classList.toggle("has-photo", !!me.photo);
  renderPhotoSetting();
}

const sidebarMenu = $("sidebar-menu");
const botPreview = $("bot-preview");
let menuAnchor = null;
let sectionBot = null;
let previewId = null;
function hidePreview() {
  previewId = null;
  botPreview.hidden = true;
}
function showPreview(row) {
  const b = bot(row?.dataset.id);
  if (!b || !sidebarMenu.hidden || !document.querySelector(".app").classList.contains("compact")) return;
  previewId = b.id;
  botPreview.innerHTML = `<strong>${botAvatar(b, 21)}${esc(b.name)}</strong>${b.preview ? `<p>${esc(b.preview)}</p>` : ""}`;
  botPreview.hidden = false;
  const rect = row.getBoundingClientRect();
  botPreview.style.left = `${rect.right + 10}px`;
  botPreview.style.top = `${Math.max(8, Math.min(rect.top, innerHeight - botPreview.offsetHeight - 8))}px`;
}

function closeSidebarMenu(restore = false) {
  sidebarMenu.hidden = true;
  $("new-btn")?.setAttribute("aria-expanded", "false");
  if (restore) menuAnchor?.focus();
  menuAnchor = null;
}

function showSidebarMenu(anchor, items, point) {
  hidePreview();
  menuAnchor = anchor;
  sidebarMenu.replaceChildren(...items.map(({ label, run }) => {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.addEventListener("click", async () => {
      closeSidebarMenu();
      try { await run(); } catch (error) { alert(error.message); }
    });
    return button;
  }));
  sidebarMenu.hidden = false;
  const rect = anchor.getBoundingClientRect();
  sidebarMenu.style.left = `${Math.max(8, Math.min(point?.x ?? rect.left, innerWidth - sidebarMenu.offsetWidth - 8))}px`;
  sidebarMenu.style.top = `${Math.max(8, Math.min(point?.y ?? rect.bottom + 6, innerHeight - sidebarMenu.offsetHeight - 8))}px`;
  sidebarMenu.firstElementChild?.focus();
}

async function updateSidebarBot(id, patch) {
  upsertBot(await api("PATCH", `/api/bots/${id}`, patch));
  renderSidebar();
}
function botActions(anchor, id, point) {
  const b = bot(id);
  if (!b) return;
  showSidebarMenu(anchor, [
    { label: b.pinned ? "Unpin" : "Pin", run: () => updateSidebarBot(id, { pinned: !b.pinned }) },
    { label: b.unread ? "Mark as read" : "Mark as unread", run: () => updateSidebarBot(id, { unread: !b.unread }) },
    ...sections.filter((section) => section.id !== b.sectionId).map((section) => ({
      label: `Move to ${section.name}`, run: () => updateSidebarBot(id, { sectionId: section.id })
    })),
    ...(b.sectionId ? [{ label: "Remove from section", run: () => updateSidebarBot(id, { sectionId: null }) }] : []),
    { label: "Move to new section…", run: () => openSection(id) },
  ], point);
}
function openSection(id = null) {
  sectionBot = id;
  $("section-name").value = "";
  $("section-error").textContent = "";
  $("section-dialog").showModal();
}
$("section-cancel").addEventListener("click", () => $("section-dialog").close());
function addSection(section) {
  if (!sections.some((item) => item.id === section.id)) sections.push(section);
}
$("section-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = event.submitter;
  button.disabled = true;
  try {
    const section = await api("POST", "/api/sections", { name: $("section-name").value });
    addSection(section);
    renderSidebar();
    if (sectionBot) await updateSidebarBot(sectionBot, { sectionId: section.id });
    $("section-dialog").close();
  } catch (error) { $("section-error").textContent = error.message; }
  finally { button.disabled = false; }
});
document.addEventListener("pointerdown", (event) => {
  if (!sidebarMenu.hidden && !sidebarMenu.contains(event.target) && !menuAnchor?.contains(event.target)) closeSidebarMenu();
});
document.addEventListener("keydown", (event) => {
  if (sidebarMenu.hidden) { if (event.key === "Escape") hidePreview(); return; }
  if (event.key === "Escape") {
    closeSidebarMenu(true);
    event.preventDefault();
    event.stopImmediatePropagation();
  }
  if (["ArrowDown", "ArrowUp"].includes(event.key) && sidebarMenu.contains(document.activeElement)) {
    const items = [...sidebarMenu.querySelectorAll("button")];
    const step = event.key === "ArrowDown" ? 1 : -1;
    items[(items.indexOf(document.activeElement) + step + items.length) % items.length].focus();
    event.preventDefault();
  }
}, true);
window.addEventListener("resize", () => { hidePreview(); closeSidebarMenu(); });

// Chat
const COPY_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V5a1 1 0 0 0-1-1H5a1 1 0 0 0-1 1v10a1 1 0 0 0 1 1h3"/></svg>';
const COPIED_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>';
const REPLY_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 7 4 12l5 5"/><path d="M4 12h10a6 6 0 0 1 6 6v1"/></svg>';
const SMILE_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M9 9.5v1M15 9.5v1M8 14a4.6 4.6 0 0 0 8 0"/></svg>';
const MORE_ICON = '<svg class="dots" viewBox="0 0 24 24" aria-hidden="true"><circle cx="5.5" cy="12" r="1.6"/><circle cx="12" cy="12" r="1.6"/><circle cx="18.5" cy="12" r="1.6"/></svg>';
const REACTIONS = ["👍", "❤️", "😂", "😮", "🙏", "🔥"];
// Hovering a message shows these beside its bubble: right of a reply, left of the owner's own.
const messageActions = () => `<div class="actions">
  <button type="button" title="React" aria-label="React to this message" data-act="react">${SMILE_ICON}</button>
  <button type="button" title="Reply" aria-label="Reply to this message" data-act="reply">${REPLY_ICON}</button>
  <button type="button" title="More" aria-label="More for this message" data-act="more">${MORE_ICON}</button>
</div>`;
const reactionChip = (m) => m.reaction ? `<button type="button" class="reaction" data-act="react" aria-label="Your reaction ${esc(m.reaction)}">${esc(m.reaction)}</button>` : "";

// A day and time over a stretch of the chat.
function when(at) {
  const date = new Date(at);
  const midnight = new Date().setHours(0, 0, 0, 0);
  const daysAgo = Math.round((midnight - new Date(at).setHours(0, 0, 0, 0)) / 864e5);
  const day = ["Today", "Yesterday"][daysAgo] ?? date.toLocaleDateString([], { month: "short", day: "numeric" });
  return `${day} ${date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;
}

// Files sent in chat: the composer lists them after this line as JSON-quoted Library paths.
const ATTACHED = "Attached workspace files:\n";
const IMAGE = /\.(png|jpe?g|gif|webp)$/i;
const VIDEO = /\.(mp4|m4v|webm|mov)$/i;
const AUDIO = /\.(mp3|m4a|wav|ogg|oga)$/i;
const DELETE_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/></svg>';
const DOWNLOAD_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 4v11m-5-5 5 5 5-5M5 19h14"/></svg>';
const DOC_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5M9 13h6M9 17h6"/></svg>';
// Files the side viewer can show: PDFs in the browser's own viewer, the rest as plain text.
const TEXT_FILE = /\.(txt|md|markdown|csv|tsv|json|log|srt|vtt|ya?ml|xml|html?|css|js|mjs|ts|tsx|jsx|py|rs|go|sh|sql|toml|ini|env\.example)$/i;
const viewable = (name) => /\.pdf$/i.test(name) || TEXT_FILE.test(name);
const fileUrl = (bot, direction, id) => `/api/bots/${encodeURIComponent(bot)}/files/${encodeURIComponent(direction)}/${encodeURIComponent(id)}`;
// An image preview that opens the lightbox; downloading is a separate control.
const thumb = (url, name, cls) => `<button type="button" class="${cls}" data-view="${esc(url)}" data-name="${esc(name)}" title="${esc(name)}"><img src="${esc(url)}?inline=true" alt="${esc(name)}" loading="lazy"></button>`;

// The owner's own text stays plain, except a reply's quote of another message on top.
function plainText(text) {
  const quote = text.match(/^(?:> .*(?:\n|$))+/);
  const rest = quote ? text.slice(quote[0].length) : text;
  const lines = quote ? quote[0].trimEnd().split("\n").map((l) => l.slice(2)).filter((l) => l.trim()) : [];
  return (quote ? `<blockquote>${md(lines.join("\n")).replace(/^<p>|<\/p>$/g, "")}</blockquote>` : "") + esc(rest).replace(/\n/g, "<br>");
}
// A file in a message shows as a card: a coloured type badge, its name and its kind.
const FILE_KINDS = { pdf: ["PDF", "pdf"], md: ["Markdown", "md"], txt: ["Text", "txt"], csv: ["CSV", "csv"], xlsx: ["Spreadsheet", "csv"], xls: ["Spreadsheet", "csv"], docx: ["Document", "md"], doc: ["Document", "md"], json: ["JSON", "txt"], html: ["Web page", "md"], zip: ["Archive", "txt"], mp4: ["Video", "pdf"], mov: ["Video", "pdf"], mp3: ["Audio", "md"], wav: ["Audio", "md"] };
function fileCard(url, name) {
  const ext = (name.match(/\.([a-z0-9]+)$/i)?.[1] || "").toLowerCase();
  const [kind, tone] = FILE_KINDS[ext] || ["File", "txt"];
  const open = viewable(name) ? ` data-open-file="${esc(url)}" data-name="${esc(name)}"` : "";
  return `<a class="attachment-file fcard" href="${esc(url)}" download="${esc(name)}"${open}><span class="ftype ${tone}"><i></i><b>${esc((ext || "file").slice(0, 4).toUpperCase())}</b></span><span class="fmeta"><strong>${esc(name)}</strong><small>${esc(kind)}${viewable(name) ? " · Open here" : " · Download"}</small></span></a>`;
}
// A Bot's message can carry files it made (PDF, xlsx, docx, CSV, charts) in the same format.
const renderBotText = (text) => renderUserText(text, md);
function renderUserText(text, body_ = plainText) {
  const at = text.startsWith(ATTACHED) ? 0 : text.indexOf("\n" + ATTACHED) + 1;
  if (!at && !text.startsWith(ATTACHED)) return body_(text);
  const files = text.slice(at + ATTACHED.length).split("\n").map((line) => {
    try { return JSON.parse(line).match(/^\.zev-files\/([^/]+)\/(sent|received)\/([0-9a-f]{32})\/(.+)$/); } catch { return null; }
  }).filter(Boolean).map(([, bot, direction, id, name]) => {
    const url = fileUrl(bot, direction, id);
    const download = fileCard(url, name);
    if (IMAGE.test(name)) return thumb(url, name, "attachment-thumb");
    // Videos and audio play right in the chat; a still picture shows until the video is played.
    if (VIDEO.test(name)) return `<figure class="attachment-media attachment-video"><video width="640" height="360" controls playsinline preload="none" poster="${esc(url)}?poster=true" src="${esc(url)}?inline=true" aria-label="${esc(name)}"></video>${download}</figure>`;
    if (AUDIO.test(name)) return `<figure class="attachment-media"><audio controls preload="none" src="${esc(url)}?inline=true" aria-label="${esc(name)}"></audio>${download}</figure>`;
    return download;
  });
  const body = text.slice(0, at).trim();
  return (body ? `<div class="msg-text">${body_(body)}</div>` : "") + (files.length ? `<div class="attachments-sent">${files.join("")}</div>` : "");
}

// What the owner reads of a bot's message: file names instead of sandbox paths, checksums and
// commands. The server prepares it (shown.rs) together with the files the message names.
const wordsOf = (m) => m.shown?.report ? `${m.shown.report.title}\n${m.shown.report.intro || ""}`.trim() : m.shown?.text ?? m.text ?? "";
const PLAY_ICON = '<span class="play-badge" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M8 5.5v13l11-6.5z"/></svg></span>';
const mediaTile = (f) => VIDEO.test(f.name)
  ? `<button type="button" class="media-tile" data-view="${esc(f.url)}" data-kind="video" data-name="${esc(f.name)}" title="${esc(f.name)}"><img src="${esc(f.url)}?poster=true" alt="" loading="lazy">${PLAY_ICON}<small>${esc(f.name)}</small></button>`
  : `<button type="button" class="media-tile" data-view="${esc(f.url)}" data-name="${esc(f.name)}" title="${esc(f.name)}"><img src="${esc(f.url)}?inline=true" alt="" loading="lazy"><small>${esc(f.name)}</small></button>`;
// The files a message names, by kind: pictures and videos as a strip of small previews that
// opens the slider, sound with its player, and documents as cards.
function renderPreviews(files) {
  if (!files?.length) return "";
  const of = (test) => files.filter((f) => test.test(f.name));
  const media = files.filter((f) => IMAGE.test(f.name) || VIDEO.test(f.name));
  const audio = of(AUDIO), docs = files.filter((f) => !media.includes(f) && !audio.includes(f));
  const images = of(IMAGE).length, videos = of(VIDEO).length;
  const count = (n, one) => n ? `${n} ${one}${n > 1 ? "s" : ""}` : "";
  const part = (label, body) => `<section><h5>${label}</h5>${body}</section>`;
  const cards = docs.map((f) => fileCard(f.url, f.name));
  return `<div class="previews">${
    media.length ? part([count(videos, "video"), count(images, "image")].filter(Boolean).join(", "), `<div class="media-strip" data-gallery>${[...of(VIDEO), ...of(IMAGE)].map(mediaTile).join("")}</div>`) : ""}${
    audio.length ? part(count(audio.length, "audio file"), audio.map((f) => `<figure class="attachment-media"><audio controls preload="none" src="${esc(f.url)}?inline=true" aria-label="${esc(f.name)}"></audio><small>${esc(f.name)}</small></figure>`).join("")) : ""}${
    docs.length ? part(count(docs.length, "document"), `<div class="doc-cards">${cards.slice(0, 4).join("")}</div>${cards.length > 4 ? `<details><summary>${cards.length - 4} more</summary><div class="doc-cards">${cards.slice(4).join("")}</div></details>` : ""}`) : ""}</div>`;
}

// Pictures a bot sent one after another form one album: uncropped, side by side, each with its
// own title. A tap opens the slider over all of them.
const ALBUM_GAP = 10 * 60000;
function pictureOf(m) {
  if (!m || m.role !== "bot" || m.question || m.error || !m.text?.includes(ATTACHED)) return null;
  const files = m.text.split(ATTACHED)[1].split("\n").filter((l) => l.trim());
  return files.length === 1 && IMAGE.test(files[0].replace(/"$/, "")) && ownWords(m.text).length <= 200 ? files[0] : null;
}
function albumOf(list, i) {
  if (!pictureOf(list[i])) return null;
  const near = (a, b) => pictureOf(a) && pictureOf(b) && Math.abs(b.at - a.at) <= ALBUM_GAP;
  let a = i, z = i;
  while (near(list[a - 1], list[a])) a--;
  while (near(list[z], list[z + 1])) z++;
  return z > a ? list.slice(a, z + 1) : null;
}
function renderAlbum(group, prev) {
  const time = !prev || group[0].at - prev.at > 30 * 60000 ? `<div class="timestamp">${when(group[0].at)}</div>` : "";
  const cards = group.map((m) => {
    const [, b, direction, id, name] = JSON.parse(pictureOf(m)).match(/^\.zev-files\/([^/]+)\/(sent|received)\/([0-9a-f]{32})\/(.+)$/) || [];
    if (!id) return "";
    const url = fileUrl(b, direction, id), title = ownWords(m.text);
    return `<figure class="album-card${m.pinned ? " pinned" : ""}" data-msg="${m.id}"><button type="button" data-view="${esc(url)}" data-name="${esc(name)}" data-title="${esc(title)}" data-from="${m.id}" title="${esc(title || name)}"><img src="${esc(url)}?inline=true" alt="${esc(title || name)}" loading="lazy"></button><figcaption>${esc(title || name)}</figcaption>${reactionChip(m)}</figure>`;
  }).join("");
  return `${time}<div class="msg-row bot album-row"><div class="bubble album"><div class="album-count">${group.length} images</div><div class="album-strip" data-gallery>${cards}</div></div></div>`;
}

// The viewer: one picture or video large, with its title, and the others of the same album,
// message or composer a swipe, an arrow key, a side button or a small preview away.
const gallery = { items: [], at: 0 };
function showGalleryItem(at, from = 0) {
  const item = gallery.items[at];
  if (!item) return;
  gallery.at = at;
  const image = $("lightbox-image"), video = $("lightbox-video");
  const film = item.kind === "video";
  video.pause();
  if (film && video.getAttribute("src") !== item.src) { video.poster = item.small; video.src = item.src; }
  video.hidden = !film;
  image.hidden = film;
  const shown = film ? video : image;
  if (!film) { image.src = item.src; image.alt = item.title || item.name; }
  shown.style.transition = "none";
  shown.style.transform = from ? `translateX(${from * 24}%)` : "";
  shown.style.opacity = from ? "0" : "";
  requestAnimationFrame(() => requestAnimationFrame(() => { shown.style.transition = ""; shown.style.transform = ""; shown.style.opacity = ""; }));
  $("lightbox-title").textContent = item.title || item.name;
  $("lightbox-download").href = item.download;
  $("lightbox-download").download = item.name;
  $("lightbox-reply").hidden = !item.from;
  const many = gallery.items.length > 1;
  $("lightbox-count").textContent = many ? `${at + 1} / ${gallery.items.length}` : "";
  $("lightbox-prev").hidden = !many || at === 0;
  $("lightbox-next").hidden = !many || at === gallery.items.length - 1;
  for (const [i, dot] of [...$("lightbox-strip").children].entries()) {
    dot.classList.toggle("on", i === at);
    dot.setAttribute("aria-current", String(i === at));
    if (i === at) dot.scrollIntoView({ block: "nearest", inline: "center" });
  }
}
function openGallery(items, start) {
  gallery.items = items;
  const strip = $("lightbox-strip");
  strip.hidden = items.length < 2;
  strip.innerHTML = items.length < 2 ? "" : items.map((item, i) => `<button type="button" data-at="${i}" aria-label="${esc(item.title || item.name)}"><img src="${esc(item.small || item.src)}" alt="" loading="lazy">${item.kind === "video" ? PLAY_ICON : ""}</button>`).join("");
  if (!$("lightbox").open) $("lightbox").showModal();
  $("lightbox").focus(); // the arrow keys work at once
  showGalleryItem(Math.max(0, start));
}
const stepGallery = (by) => { const to = gallery.at + by; if (to >= 0 && to < gallery.items.length) showGalleryItem(to, by); };
document.addEventListener("click", (event) => {
  const view = event.target.closest("[data-view]");
  if (!view) return;
  const group = [...(view.closest("[data-gallery], .attachments-sent") || view.parentElement).querySelectorAll("[data-view]")];
  openGallery(group.map((v) => ({
    kind: v.dataset.kind || "image", src: `${v.dataset.view}?inline=true`, name: v.dataset.name, download: v.dataset.view, title: v.dataset.title || "",
    small: v.dataset.kind === "video" ? `${v.dataset.view}?poster=true` : `${v.dataset.view}?inline=true`,
    from: v.dataset.from || v.closest("[data-msg]")?.dataset.msg || (v.closest("#msg-sheet") && sheetMessage?.id) || "",
  })), group.indexOf(view));
});
$("lightbox-strip").addEventListener("click", (event) => { const to = event.target.closest("[data-at]"); if (to) showGalleryItem(Number(to.dataset.at)); });
$("lightbox").addEventListener("close", () => { const video = $("lightbox-video"); video.pause(); video.removeAttribute("src"); video.load(); });
// Reply to exactly this picture: the quote carries its title and file name.
$("lightbox-reply").addEventListener("click", () => {
  const item = gallery.items[gallery.at], m = item && findMessage(item.from);
  if (!m) return;
  const said = item.title || (gallery.items.length === 1 ? ownWords(wordsOf(m)) : "");
  replies.set(m.botId, { id: m.id, name: senderName(m), text: said && said !== item.name ? `${said} (${item.name})` : item.name });
  $("lightbox").close();
  closeMsgSheet();
  renderReply();
  $("input").focus();
});
$("lightbox").addEventListener("click", (event) => { if (event.target === $("lightbox") || event.target === $("lightbox-stage")) $("lightbox").close(); });
$("lightbox-prev").addEventListener("click", () => stepGallery(-1));
$("lightbox-next").addEventListener("click", () => stepGallery(1));
$("lightbox").addEventListener("keydown", (event) => {
  if (event.key === "ArrowLeft") stepGallery(-1);
  if (event.key === "ArrowRight") stepGallery(1);
});
{
  let x0 = null, y0 = 0;
  const stage = $("lightbox-stage");
  stage.addEventListener("touchstart", (e) => { if (e.touches.length === 1) { x0 = e.touches[0].clientX; y0 = e.touches[0].clientY; } }, { passive: true });
  stage.addEventListener("touchend", (e) => {
    if (x0 == null) return;
    const dx = e.changedTouches[0].clientX - x0, dy = e.changedTouches[0].clientY - y0;
    x0 = null;
    if (Math.abs(dx) > 48 && Math.abs(dx) > Math.abs(dy)) stepGallery(dx < 0 ? 1 : -1);
    else if (dy > 90 && Math.abs(dy) > Math.abs(dx)) $("lightbox").close();
  });
}

const PIN_ICON = '<svg class="pin-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 3h6l-1 6 4 4H6l4-4zM12 13v8"/></svg>';
const CALL_ICON = '<svg class="pin-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 4h4l2 5-2.5 1.5a11 11 0 0 0 5 5L15 13l5 2v4a2 2 0 0 1-2 2A16 16 0 0 1 3 6a2 2 0 0 1 2-2"/></svg>';
const clock = (at) => new Date(at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
const senderName = (m) => m.role === "user" ? (me.name || "You") : m.fromBot && m.role !== "peer_reply" ? (bot(m.fromBot)?.name || "another Bot") : (bot(m.botId)?.name || "Bot");
const AGENT_END = { done: "finished", failed: "stopped with a problem", stopped: "was stopped" };
// The first line of a call's message names it: "Voice call, 5 min".
const callTitle = (m) => (m.text || "").split("\n")[0].replace(/\*/g, "") || "Voice call";
const peerLabel = (m) => m.role === "call"
  ? `${callTitle(m)} · ${clock(m.at)}`
  : m.role === "agent"
  ? `Sub-agent ${AGENT_END[m.question?.status] || "finished"}: ${m.question?.title || "task"} · ${clock(m.at)}`
  : m.role === "peer_reply"
  ? `Reply to ${bot(m.fromBot)?.name || "another Bot"} · ${clock(m.at)}`
  : `${m.role === "reply" ? "Reply" : "Message"} from ${senderName(m)} · ${clock(m.at)}`;

// Messages that belong in the chat. Plan records stay on the server for the agent only.
function isChatMessage(m) { return m && m.role !== "plan" && m.role !== "routine"; }

// Permission cards that follow each other. One that waits alone stays a card of its own; the
// ones already answered, and two or more waiting ones, fold into a tag.
const isApproval = (m) => m?.question?.type === "file_approval" && !m.text;
const openApprovals = new Set();
function approvalGroup(list, i) {
  if (!isApproval(list[i])) return null;
  let a = i, z = i;
  while (isApproval(list[a - 1])) a--;
  while (isApproval(list[z + 1])) z++;
  return z > a ? list.slice(a, z + 1) : null;
}
function renderApprovalGroup(group, prev) {
  const count = (s) => group.filter((m) => m.question.state === s).length;
  const waiting = count("pending"), key = group[0].id, open = openApprovals.has(key);
  const said = [waiting && `${waiting} waiting for you`, count("approved") && `${count("approved")} approved`, count("denied") && `${count("denied")} denied`, count("expired") && `${count("expired")} closed`].filter(Boolean).join(", ");
  const time = !prev || group[0].at - prev.at > 30 * 60000 ? `<div class="timestamp">${when(group[0].at)}</div>` : "";
  // The newest waiting one can be answered without opening the tag.
  const next = !open && waiting ? renderMessage(group.findLast((m) => m.question.state === "pending"), group[0]) : "";
  return `${time}<div class="msg-row peer-row"><button type="button" class="peer-tag approvals-tag${waiting ? " waiting" : ""}" data-approvals="${key}" aria-expanded="${open}">
    <span>${group.length} permission requests · ${said}</span><svg class="chev" viewBox="0 0 24 24" aria-hidden="true"><path d="m7 10 5 5 5-5"/></svg></button></div>${open ? group.map((m) => renderMessage(m, m)).join("") : next}`;
}

// A routine run never shows in the chat: only what it found does, as the Bot's own message.
function renderMessage(m, prev) {
  let out = !prev || m.at - prev.at > 30 * 60000 ? `<div class="timestamp">${when(m.at)}</div>` : "";
  if (m.role === "routine") return "";
  // Another Bot's message is a small tag, like the time separators; tapping it opens it.
  // A sub-agent's report is a tag too: the bot itself tells the owner what came of it.
  if (m.role === "peer" || m.role === "peer_reply" || m.role === "reply" || m.role === "agent" || m.role === "call") {
    // No bot icon on it: replies carry no bot icon or name of their own.
    return out + `<div class="msg-row peer-row"><button type="button" class="peer-tag${m.pinned ? " pinned" : ""}" data-peer="${m.id}">
      ${m.role === "call" ? CALL_ICON : ""}<span>${esc(peerLabel(m))}</span>${m.pinned ? PIN_ICON : ""}</button></div>`;
  }
  if (m.role === "task") return out + taskCard(m);
  if (m.role === "user") return out + `<div class="msg-row user" data-msg="${m.id}"><div class="bubble${m.pinned ? " pinned" : ""}">${renderUserText(m.text)}${reactionChip(m)}</div>${messageActions()}</div>`;
  if (m.shown?.report) return out + `<div class="msg-row bot" data-id="${m.id}" data-msg="${m.id}"><div class="bubble report-bubble${m.pinned ? " pinned" : ""}">${reportCard(m.shown.report)}${reactionChip(m)}</div>${messageActions()}</div>`;
  if (m.text) {
    out += `<div class="msg-row bot" data-id="${m.id}" data-msg="${m.id}"><div class="bubble ${m.error ? "error" : ""}${m.pinned ? " pinned" : ""}">${renderBotText(wordsOf(m))}${renderPreviews(m.shown?.files)}${reactionChip(m)}</div>${messageActions()}</div>`;
  }
  if (m.question) {
    const q = m.question;
    const skip=(q.picked == null && (!q.state || q.state === "pending")) ? `<button class="question-skip" data-skip="${m.id}" type="button" aria-label="Skip request" title="Skip request">×</button>` : "";
    if (q.type === "secure_login") {
      const content = q.state === "pending" ? `<form class="login-form" data-login="${m.id}" autocomplete="off">
        <label>Email or username<input name="username" required autocomplete="username" maxlength="1024" /></label>
        <label>Website password<input name="password" type="password" required autocomplete="new-password" maxlength="4096" /></label>
        <label class="save-login" ${q.saveOnly ? "hidden" : ""}><input name="save" type="checkbox" ${q.saveOnly ? "checked disabled" : ""} />Save in Vault</label>
        <button class="nb-btn primary" type="submit">${q.saveOnly ? "Save in Vault" : "Fill securely"}</button><p class="login-result" role="status"></p>
      </form>` : `<p>${q.state === "saved" ? "Saved in Vault" : q.state === "filled" ? "Credentials filled. ZevBot will check the page to confirm sign-in." : "This login request has closed."}</p>`;
      return out + `<div class="msg-row bot"><div class="bubble question">${skip}<span class="approval-label">Secure login</span><h4>${esc(q.title)}</h4><p>${esc(q.origin)}</p>${content}</div></div>`;
    }
    if (q.type === "file_approval") {
      const always = { share: "Always allow sharing", replace: "Always allow editing files", delete: "Always allow deleting files", command: "Always allow commands", app: "Always allow app actions", database: "Always allow database queries", browser: "Always allow browser actions", login: "Always allow saved logins", server: "Always allow server changes" }[q.action] || "Always allow this category";
      // What could not be undone is approved one at a time: no "always allow".
      const remember = q.once ? "" : `<button type="button" data-approval="remember" data-id="${m.id}">${always}</button>`;
      const decisions = q.state === "pending"
        ? `<div class="approval-actions"><button type="button" data-approval="deny" data-id="${m.id}">Deny</button>${remember}<button type="button" data-approval="allow" data-id="${m.id}">Allow once</button></div>`
        : `<p>${esc({approved:"Approved", denied:"Denied", expired:"Expired"}[q.state] || "Closed")}</p>`;
      return out + `<div class="msg-row bot"><div class="bubble question approval-card">${skip}<span class="approval-label">${q.action === "server" ? "Server change (root)" : "Permission request"}</span><h4>${esc(q.title)}</h4>${q.detail ? `<pre class="approval-detail">${esc(q.detail)}</pre>` : ""}${decisions}</div></div>`;
    }
    out += `<div class="msg-row bot"><div class="bubble question ${q.picked != null || q.state ? "answered" : ""}" data-id="${m.id}">
      ${skip}<h4>${esc(q.title)}</h4>
      ${q.state ? `<p>${esc(q.state === "answered" ? "Answered" : q.state === "skipped" ? "Skipped" : "Closed")}</p>` : ""}
      ${q.handoff && q.waiting === false && q.picked == null && !q.state ? `<p>The bot is continuing other work. Open the screen when you can.</p>` : ""}
      ${q.handoff && q.picked == null && !q.state ? `<button class="open-screen">Open screen</button>` : ""}
      ${(q.state ? [] : q.options).map((o, k) => `<button class="option ${q.picked === k ? "picked" : ""}" data-k="${k}">
        <span class="key">${"ABCDEF"[k]}</span>${esc(o)}</button>`).join("")}
      ${!q.state && q.picked == null && !q.handoff ? '<button type="button" class="zev-btn custom-answer">Custom answer</button>' : ""}
    </div></div>`;
  }
  return out;
}

// Work a bot handed to a teammate: one card that follows the task to its end, in place.
const TASK_LABEL = { queued: "Queued", paused: "Paused", running: "Working", done: "Done", failed: "Failed", stopped: "Stopped" };
function taskLine(d, to) {
  if (d.status === "running" && d.waitingForOwner) return `Waiting for you: ${d.waitingForOwner}`;
  if (d.status === "running") return (to?.working && workLabel(to)) || shortLabel(d.activity) || "Started";
  if (d.status === "queued") return to?.working ? `Starts after ${to.name}'s current task` : "Starting";
  return d.summary || "";
}
function taskTime(d) {
  const start = d.startedAt ?? d.at;
  if (!d.finishedAt) return `since ${clock(start)}`;
  const mins = Math.max(1, Math.round((d.finishedAt - start) / 60000));
  return `${clock(d.finishedAt)} · ${mins} min`;
}
function taskCard(m) {
  const q = m.question || {};
  const live = delegations.find((d) => d.id === q.delegation);
  const d = { ...q, ...(live ? { status: live.status, summary: live.summary, finishedAt: live.finishedAt, activity: live.activity, waitingForOwner: live.waitingForOwner } : {}) };
  const to = bot(q.to || m.fromBot);
  const status = TASK_LABEL[d.status] ? d.status : "queued";
  return `<div class="msg-row bot task-row" data-msg="${m.id}"><button type="button" class="task-card ${status}" data-open-bot="${esc(q.to || "")}" aria-label="Open ${esc(to?.name || "teammate")}'s chat">
    <span class="task-head">${to ? botAvatar(to, 24) : ""}<span class="task-who">${esc(to?.name || "Teammate")}</span>
      <span class="task-badge">${TASK_LABEL[status]}</span><time>${esc(taskTime(d))}</time></span>
    <span class="task-what">${esc(d.task || "")}</span>
    ${taskLine(d, to) ? `<span class="task-now">${esc(taskLine(d, to))}</span>` : ""}
  </button></div>`;
}

// The work panel beside ZevBot's chat on a wide screen: what ZevBot handed out, and what the owner
// gave other bots himself (shown, never reported to ZevBot).
const agoShort = (ms) => { const m = Math.round(ms / 60000); return m < 1 ? "now" : m < 60 ? `${m} min` : `${Math.floor(m / 60)}h ${m % 60}m`; };
const workOpen = () => localStorage.getItem("zevWork") === "open";
function renderWork() {
  const panel = $("work");
  const lead = primary();
  const wide = !isPhone() && innerWidth >= 1180;
  const showing = wide && !!lead && activeId === lead.id && workOpen() && !details.open && $("screen").hidden;
  panel.hidden = !showing;
  const count = openWork().length;
  const toggle = $("work-toggle");
  toggle.hidden = !wide || !lead || activeId !== lead.id;
  toggle.setAttribute("aria-expanded", String(showing));
  toggle.querySelector(".work-count").textContent = count ? String(count) : "";
  if (!showing) return;
  // Two short lists: what is running now, and what finished today. One line of text per bot.
  const targets = new Set(openWork().map((d) => d.toBot));
  const recent = Date.now() - 24 * 3600000;
  const mins = (from, to = Date.now()) => agoShort(Math.max(0, to - from));
  const row = ({ to, name, text, state, note }) => `<li><button type="button" class="work-item ${state}" data-open-bot="${esc(to?.id || "")}">
      ${to ? botAvatar(to, 32) : ""}<span class="work-text"><b>${esc(name)}</b><span class="work-task">${esc(text)}</span></span><span class="work-state">${note}</span></button></li>`;
  const open = openWork().map((d) => {
    const to = bot(d.toBot), asks = d.status === "running" && d.waitingForOwner;
    return row({ to, name: d.toName, text: asks ? "Needs your answer" : d.task, state: asks ? "asks" : d.status, note: d.status === "queued" ? "Next" : d.status === "paused" ? "Paused" : mins(d.at) });
  });
  const own = bots.filter((b) => !b.primary && b.working && !targets.has(b.id))
    .map((b) => row({ to: b, name: b.name, text: workLabel(b), state: "running", note: "" }));
  const done = delegations.filter((d) => !OPEN.has(d.status) && (d.finishedAt || d.at) > recent).slice(0, 8)
    .map((d) => row({ to: bot(d.toBot), name: d.toName, text: d.task, state: d.status, note: d.status === "done" ? clock(d.finishedAt || d.at) : TASK_LABEL[d.status] || "" }));
  const now = [...open, ...own];
  const markup = `<header class="work-head"><h2>Work</h2><button type="button" class="icon-btn" id="work-close" aria-label="Hide work panel"><svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg></button></header>
    ${now.length ? `<section><h3>Working now</h3><ul class="work-list">${now.join("")}</ul></section>` : ""}
    ${done.length ? `<section><h3>Finished today</h3><ul class="work-list">${done.join("")}</ul></section>` : ""}
    ${now.length || done.length ? "" : `<p class="work-empty">No one is working right now.</p>`}`;
  if (panel.dataset.markup !== markup) { panel.innerHTML = markup; panel.dataset.markup = markup; }
}

// Sub-agents (ADR 0043): a header button that is always there, with a count while the open bot
// has work running beside its chat (its sub-agents, renders, deploys and builds). Its dropdown
// shows each one's step, progress and time left, and below them the last few that finished.
const agentsByBot = {};
const agentsDone = {};
const AGENT_KIND = { worker: "Sub-agent", helper: "Helper", render: "Render", job: "Job", main: "Bot" };
let agentsTimer = 0;
function agentClock(s) {
  s = Math.max(0, Math.round(s || 0));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  return m < 60 ? `${m}m ${String(s % 60).padStart(2, "0")}s` : `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}
async function loadAgents(id) {
  if (!id) return;
  try {
    const r = await api("GET", `/api/agents?bot=${encodeURIComponent(id)}`);
    agentsByBot[id] = r.running || [];
    agentsDone[id] = (r.recent || []).filter((a) => a.status !== "running").slice(0, 5);
    renderAgents();
  } catch { /* older server: no sub-agents */ }
}
function renderAgents() {
  const list = (activeId && agentsByBot[activeId]) || [];
  const cap = $("agents-cap");
  if (!cap) return;
  $("agents-toggle").classList.toggle("on", !!list.length);
  $("agents-toggle").dataset.tip = list.length ? `${list.length} working beside this chat` : "Sub-agents";
  $("agents-count").textContent = list.length ? String(list.length) : "";
  const pop = $("agents-pop");
  if (pop.hidden) return;
  const seen = Date.now();
  const item = (a) => {
    const pct = a.total ? Math.min(100, Math.round((a.done || 0) / a.total * 100)) : null;
    const count = a.total ? `${(a.done || 0).toLocaleString()} / ${a.total.toLocaleString()} ${esc(a.unit || "")}` : "";
    const left = a.left != null ? `${agentClock(a.left)} left` : "";
    return `<li class="agent ${esc(a.kind)}" data-id="${esc(a.id)}" data-elapsed="${Number(a.elapsed) || 0}" data-seen="${seen}">
      <div class="agent-top"><span class="agent-kind">${AGENT_KIND[a.kind] || "Working"}</span><time class="agent-time">${agentClock(a.elapsed)}</time>
      ${a.canStop ? `<button type="button" class="agent-stop" data-stop-agent="${esc(a.id)}" aria-label="Stop this sub-agent">Stop</button>` : ""}</div>
      <div class="agent-title">${esc(a.title)}</div>
      ${a.step ? `<div class="agent-step">${esc(a.step)}</div>` : ""}
      ${pct != null ? `<div class="agent-bar" role="progressbar" aria-valuenow="${pct}" aria-valuemin="0" aria-valuemax="100"><span style="width:${pct}%"></span></div>` : ""}
      ${count || left ? `<div class="agent-meta"><span>${count}</span><span>${left}</span></div>` : ""}
    </li>`;
  };
  const done = agentsDone[activeId] || [];
  const DONE = { done: "Done", failed: "Failed", stopped: "Stopped" };
  const past = (a) => `<li class="agent past ${esc(a.status)}"><div class="agent-title">${esc(a.title)}</div><div class="agent-meta"><span>${DONE[a.status] || esc(a.status)}</span><span>${a.finishedAt ? listTime(a.finishedAt) : ""}</span></div></li>`;
  pop.innerHTML = `<header class="agents-head"><b>${list.length ? `${list.length} working` : "Nothing running"}</b></header>
    ${list.length ? `<ul class="agents-list">${list.map(item).join("")}</ul>` : `<p class="agents-empty">Sub-agents, renders and deploys of ${esc(bot(activeId)?.name || "this bot")} show here while they work.</p>`}
    ${done.length ? `<h4 class="agents-sub">Finished</h4><ul class="agents-list">${done.map(past).join("")}</ul>` : ""}`;
  placeAgents();
}
function placeAgents() {
  const pop = $("agents-pop"), rect = $("agents-toggle").getBoundingClientRect();
  pop.style.top = `${Math.round(rect.bottom + 8)}px`;
  pop.style.left = `${Math.round(Math.max(8, Math.min(rect.right - pop.offsetWidth, innerWidth - pop.offsetWidth - 8)))}px`;
}
function openAgents() {
  const pop = $("agents-pop");
  pop.hidden = false;
  $("agents-toggle").setAttribute("aria-expanded", "true");
  renderAgents();
  loadAgents(activeId);
  clearInterval(agentsTimer);
  // Between server updates the running clocks still tick.
  agentsTimer = setInterval(() => {
    for (const li of pop.querySelectorAll(".agent")) {
      const t = li.querySelector(".agent-time");
      if (t) t.textContent = agentClock(Number(li.dataset.elapsed) + (Date.now() - Number(li.dataset.seen)) / 1000);
    }
  }, 1000);
}
function closeAgents() {
  const pop = $("agents-pop");
  if (!pop || pop.hidden) return;
  pop.hidden = true;
  $("agents-toggle")?.setAttribute("aria-expanded", "false");
  clearInterval(agentsTimer);
}
$("agents-toggle")?.addEventListener("click", (e) => { e.stopPropagation(); $("agents-pop").hidden ? openAgents() : closeAgents(); });
$("agents-pop")?.addEventListener("click", async (e) => {
  e.stopPropagation();
  const stop = e.target.closest("[data-stop-agent]");
  if (!stop) return;
  stop.disabled = true;
  stop.textContent = "Stopping";
  try { await api("POST", `/api/agents/${encodeURIComponent(stop.dataset.stopAgent)}/stop`); } catch (error) { alert(error.message); }
  loadAgents(activeId);
});
document.addEventListener("click", (e) => { if (!e.target.closest("#agents-pop")) closeAgents(); });
document.addEventListener("keydown", (e) => { if (e.key === "Escape") closeAgents(); });
addEventListener("resize", () => { if (!$("agents-pop").hidden) placeAgents(); });

// The chat is redrawn on every streamed word, so it is patched, not rebuilt: each message is
// one keyed block that is only replaced when its own markup changes.
let pillKey = "";
function luminance(hex) {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((v) => (v <= .03928 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4));
  return .2126 * r + .7152 * g + .0722 * b;
}
function renderChat(keepScroll) {
  const b = bot(activeId);
  const el = $("messages");
  if (!b) { el.replaceChildren(); el._chat = null; renderPinned([]); return; }
  const previousTop = el.scrollTop;
  const atBottom = belowView(el) < 80;
  const accent = /^#[0-9a-f]{6}$/i.test(b.color) ? b.color : "#2f72e4";
  const chat = document.querySelector(".chat");
  chat.style.setProperty("--bot-accent", accent === "#f5f5f5" ? "#2f72e4" : accent);
  // Your messages carry the bot's colour, as in the app; a colour that would hardly show gives way to ZevBot's green.
  const light = luminance(accent);
  const plain = light > .72 || (document.documentElement.dataset.theme === "dark" && light < .03);
  chat.style.setProperty("--bot-fill", plain ? "var(--z-accent)" : accent);
  chat.style.setProperty("--bot-ink", !plain && light > .4 ? "#04210f" : "#fff");
  const key = JSON.stringify([b.id, b.name, b.color, b.shape, !!b.working]);
  if (key !== pillKey) {
    pillKey = key;
    $("bot-pill").innerHTML = `${botAvatar(b, 30)}<span class="bot-pill-name">${esc(b.name)}</span><button type="button" class="bot-pill-call" id="bot-call-btn" data-tip="Call" aria-label="Call ${esc(b.name)}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72c.127.96.362 1.903.7 2.81a2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45c.907.338 1.85.573 2.81.7A2 2 0 0 1 22 16.92z"/></svg></button>`;
    $("input").placeholder = `Message ${b.name}`;
  }
  // Plain chat, like iMessage: the agent's internal plan is never shown as a card.
  const list = (messages[b.id] || []).filter(isChatMessage);
  const parts = [];
  list.forEach((m, i) => {
    // Several approvals in a row are one tag; opening it shows every card.
    const group = approvalGroup(list, i);
    if (group && group[0] !== m) return;
    const album = group ? null : albumOf(list, i);
    if (album && album[0] !== m) return;
    const html = group ? renderApprovalGroup(group, list[i - 1]) : album ? renderAlbum(album, list[i - 1]) : renderMessage(m, list[i - 1]);
    // Bubbles sent one after another from the same side sit close, as one group.
    if (html) parts.push({ key: `m${m.id}`, sig: html, html, side: m.role === "user" ? "user" : m.role === "bot" && m.text && !m.question ? "bot" : "", apart: html.startsWith('<div class="timestamp"') });
  });
  const draft = drafts[b.id];
  // Keep a streamed bubble on screen until the saved message replaces it, even if
  // working flips off a moment earlier.
  if (draft) {
    const html = `<div class="msg-row bot draft-row"><div class="bubble">${md(draft)}</div></div>`;
    parts.push({ key: "draft", sig: html, html, side: "bot" });
  }
  if (b.working) {
    // Only a typing pill: writing "stop" ends the bot's work and its sub-agents' too.
    parts.push({ key: "progress", sig: key, html: `<div class="msg-row bot progress-row" role="status">
      <span class="typing-pill"><span class="typing-dots" aria-hidden="true"><i></i><i></i><i></i></span><span class="progress-label">${esc(workLabel(b))}</span></span>
    </div>` });
  }
  if (!parts.length) {
    const first = (me.name || "").split(" ")[0];
    const ideas = [["Plan this week's content", "Is hafte ka content plan banao"], ["Aaj ka hisaab", "Aaj ka hisaab batao"], ["Check my websites", "Meri websites ka subah wala check chalao"], ["New routine", "Ek nayi routine banao: "]];
    const html = `<div class="welcome"><h2>${first && first !== "You" ? `What should we work on, ${esc(first)}?` : "What should we work on?"}</h2><p>${esc(b.name)} plans, makes and schedules the work. You approve.</p><div class="welcome-ideas">${ideas.map(([label, text]) => `<button type="button" data-card-reply="${esc(text)}" data-card-fill="true">${esc(label)}</button>`).join("")}</div></div>`;
    parts.push({ key: "welcome", sig: html, html });
  }
  patchRows(el, parts, el._chat !== b.id);
  // Update the activity without restarting the working avatar on each status event.
  const progress = el.querySelector(".progress-row .progress-label");
  if (progress && progress.textContent !== workLabel(b)) progress.textContent = workLabel(b);
  renderReportBar();
  el._chat = b.id;
  renderPinned(list);
  if (!keepScroll || atBottom) scrollToBottom();
  else { el.scrollTop = previousTop; updateScrollBtn(); }
}

function patchRows(el, parts, fresh) {
  const old = new Map();
  if (!fresh) for (const node of el.children) if (node.dataset.key) old.set(node.dataset.key, node);
  // The saved reply takes over the streaming bubble's node, so the message never blinks out.
  if (!fresh && old.has("draft") && !parts.some((p) => p.key === "draft")) {
    const last = [...parts].reverse().find((p) => /^m\d+$/.test(p.key));
    if (last && !old.has(last.key)) {
      const node = old.get("draft");
      node.dataset.key = last.key;
      node.dataset.fromDraft = "1";
      old.delete("draft");
      old.set(last.key, node);
    }
  }
  const joined = (a, b) => a?.side && a.side === b?.side && !b.apart;
  const nodes = parts.map((part, i) => {
    const node = rowNode(part);
    node.classList.toggle("join-prev", !!joined(parts[i - 1], part));
    node.classList.toggle("join-next", !!joined(part, parts[i + 1]));
    return node;
  });
  function rowNode({ key, sig, html }) {
    const reuse = old.get(key);
    if (reuse && reuse._sig === sig) return reuse;
    if (reuse && reuse.dataset.fromDraft === "1") {
      reuse.innerHTML = html;
      reuse._sig = sig;
      delete reuse.dataset.fromDraft;
      return reuse;
    }
    const node = document.createElement("div");
    node.className = "m";
    node.dataset.key = key;
    node.innerHTML = html;
    node._sig = sig;
    return node;
  }
  if (fresh) el.replaceChildren(...nodes);
  else {
    nodes.forEach((node, i) => { if (el.children[i] !== node) el.insertBefore(node, el.children[i] || null); });
    while (el.children.length > nodes.length) el.lastElementChild.remove();
  }
}

// Pinned messages: a slim bar under the header with the latest one.
function renderPinned(list) {
  const pinned = list.filter((m) => m.pinned);
  const bar = $("pinned-bar");
  const last = pinned[pinned.length - 1];
  document.querySelector(".chat").classList.toggle("has-pins", !!last);
  bar.hidden = !last;
  if (!last) return;
  const line = wordsOf(last).replace(/^(?:> .*\n)+\n?/, "").split("\n").find((l) => l.trim()) || "";
  bar.dataset.msg = last.id;
  bar.innerHTML = `${PIN_ICON}<span class="pinned-text"><b>Pinned</b>${pinned.length > 1 ? ` <small>${pinned.length}</small>` : ""}: ${esc(line.replace(/[*_`#>]/g, "").slice(0, 160))}</span>`;
}

let followsBottom = true;
$("messages").addEventListener("scroll", () => {
 const el = $("messages");
 followsBottom = belowView(el) < 80;
}, {passive:true});
new ResizeObserver(() => { if (followsBottom) scrollToBottom(); }).observe($("messages"));
$("messages").addEventListener("loadedmetadata", () => { if (followsBottom) scrollToBottom(); }, true);
// How far the end of the chat is below what shows.
const belowView = (el = $("messages")) => el.scrollHeight - el.clientHeight - el.scrollTop;
function scrollToBottom() {
  $("messages").scrollTo(0, $("messages").scrollHeight);
  updateScrollBtn();
}

function updateScrollBtn() {
  $("scroll-down").classList.toggle("show", belowView() > 80);
}

const fetchedAt = {}; // botId -> when its chat was last fetched
async function refreshChat(id) {
  try { await fetchMessages(id); } catch { return; }
  if (id === activeId) { markRead(); render(true); }
}
async function open(id, keepScroll = false, justFetched = false) {
  saveComposer();
  if (!bot(id)) id = primary()?.id;
  if (!id) return;
  activeId = id;
  closeAgents();
  renderAgents();
  loadAgents(id);
  restoreComposer(id);
  renderAttachments();
  renderReply();
  localStorage.setItem("activeBot", id);
  // Show the chat at once (cached messages, or just its header), then always fetch it fresh:
  // a chat opened again (from the list or a notification) must never show only what this page
  // happened to hear.
  const cached = !!messages[id];
  render(keepScroll);
  if (!cached) {
    await fetchMessages(id);
    if (id !== activeId) return;
    render(keepScroll);
  }
  markRead();
  if (cached && !justFetched) refreshChat(id);
  if (details.open) openDetails(); // load the new Bot's routines
  if (!$("screen").hidden) loadScreen();
}

function markRead() {
  const seen = bot(activeId);
  if (!seen?.unread || !chatVisible() || !document.hasFocus()) return;
  seen.unread = false;
  api("POST", `/api/bots/${seen.id}/read`).catch(() => {});
}

async function sendText(text, answer) {
  const to = activeId;
  if (!text || !bot(to)) return false;
  const sent = api("POST", `/api/bots/${to}/messages`, { text, answer });
  return sent.then(() => true, (problem) => (alert(problem.message), false));
}

const attachments = new Map();
let composerSending = false;
const composerText = new Map();
let composerBot = null;
const composerKey = id => "zev.composer." + id;
function saveComposer() {
  if (!composerBot) return;
  const text = $("input").value;
  composerText.set(composerBot, text);
  const files = (attachments.get(composerBot) || []).map(({preview,...file}) => file);
  try {
    if (!text && !files.length) localStorage.removeItem(composerKey(composerBot));
    else localStorage.setItem(composerKey(composerBot), JSON.stringify({text,files}));
  } catch {}
}
function restoreComposer(id) {
  composerBot = id;
  try {
    const value = JSON.parse(localStorage.getItem(composerKey(id)) || "{}");
    if (!attachments.has(id) && Array.isArray(value.files)) attachments.set(id, value.files.map(file => ({
      ...file, preview: IMAGE.test(file.name) ? fileUrl(id, file.direction || "sent", file.id) + "?inline=true" : null
    })));
    $("input").value = composerText.get(id) ?? value.text ?? "";
  } catch { $("input").value = ""; }
  fitInput();
}
window.addEventListener("pagehide", saveComposer);
$("input").addEventListener("input", saveComposer);
const uploads = new Map();
const FILE_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M14 3H6v18h12V7zM14 3v4h4"/></svg>';
const CLOSE_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18"/></svg>';
// Files waiting to go out sit inside the composer as small tiles: photos as thumbnails that
// open large, other files by name, uploads with a progress ring.
function renderAttachments() {
  const files = attachments.get(activeId) || [];
  const sending = uploads.get(activeId) || [];
  const view = $("attachments");
  view.hidden = !files.length && !sending.length;
  const face = (name, preview) => preview ? `<img src="${esc(preview)}" alt="">` : `<span class="att-file">${FILE_ICON}<small>${esc(name)}</small></span>`;
  view.innerHTML = files.map((file, index) => `<div class="att"><button type="button" class="att-face"${file.preview ? ` data-preview="${index}"` : " tabindex=\"-1\""} aria-label="${esc(file.name)}">${face(file.name, file.preview)}</button><button type="button" class="att-x" data-remove-file="${index}" aria-label="Remove ${esc(file.name)}">${CLOSE_ICON}</button></div>`).join("")
    + sending.map((u) => `<div class="att uploading" title="${esc(u.name)} · ${sizeText(u.sent)} / ${sizeText(u.total)}"><span class="att-face">${face(u.name, u.preview)}<span class="att-ring" style="--done:${u.total ? Math.max(2, Math.round(100 * u.sent / u.total)) : 2}%"></span></span></div>`).join("");
}
function sizeText(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes, unit = -1;
  do { value /= 1024; unit++; } while (value >= 1024 && unit < units.length - 1);
  return `${value >= 100 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}
$("attachments").addEventListener("click", (event) => {
  const remove = event.target.closest("[data-remove-file]");
  if (remove) {
    const [file] = attachments.get(activeId)?.splice(Number(remove.dataset.removeFile), 1) || [];
    if (file?.preview) URL.revokeObjectURL(file.preview);
    saveComposer();
    return renderAttachments();
  }
  const open = event.target.closest("[data-preview]");
  if (!open) return;
  const photos = (attachments.get(activeId) || []).filter((f) => f.preview);
  const picked = attachments.get(activeId)[Number(open.dataset.preview)];
  openGallery(photos.map((f) => ({ src: f.preview, name: f.name, download: f.preview })), photos.indexOf(picked));
});

// Files of any size go up in pieces. A dropped connection resumes from what the server has.
const CHUNK = 4 * 1024 * 1024;
const uploadId = () => [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, "0")).join("");
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function uploadFile(id, file, progress) {
  const upload = uploadId();
  const base = `/api/bots/${id}/files/chunks`;
  let offset = 0, failures = 0;
  for (;;) {
    const end = Math.min(offset + CHUNK, file.size);
    const query = `?name=${encodeURIComponent(file.name)}&upload=${upload}&offset=${offset}&total=${file.size}`;
    let response = null;
    try {
      response = await fetch(base + query, { method: "POST", body: file.slice(offset, end), headers: { "Content-Type": "application/octet-stream" } });
    } catch { /* the connection dropped: resume below */ }
    if (response && loginEnded(response)) return null;
    if (response?.ok) {
      const body = await response.json();
      failures = 0;
      offset = body.received;
      progress(offset);
      if (offset >= file.size) return body;
      continue;
    }
    if (response?.status === 413) throw new Error(`The server's upload limit stopped ${file.name}. The web server in front of ZevBot needs a larger client_max_body_size.`);
    if (response && response.status !== 409 && response.status !== 408 && response.status !== 429 && response.status < 500) {
      const body = await response.json().catch(() => ({}));
      throw new Error(body.error || "Could not upload " + file.name);
    }
    if (++failures > 8) throw new Error(`Could not upload ${file.name}: the connection keeps dropping. Try again and it carries on from ${sizeText(offset)}.`);
    if (response?.status !== 409) await pause(Math.min(1000 * 2 ** failures, 15000));
    try {
      const status = response?.status === 409 ? await response.json() : await (await fetch(`${base}?upload=${upload}`)).json();
      if (Number.isFinite(status.received)) offset = status.received;
    } catch { /* still offline: the next try asks again */ }
    progress(offset);
  }
}
// How much taller than one row the composer is, so the messages and the scroll button above
// it move up with it.
new ResizeObserver(([entry]) => {
  const extra = Math.max(0, Math.round(entry.borderBoxSize?.[0]?.blockSize ?? entry.target.offsetHeight) - 56);
  $("composer").parentElement.style.setProperty("--composer-extra", `${extra}px`);
  if (followsBottom) $("messages").scrollTop = $("messages").scrollHeight;
}).observe($("composer"));

// The + opens Photos & videos (the phone's gallery), Camera and Files. Pressing it, or a
// tile, never takes focus from the text box, so an open keyboard stays open.
const attachMenu = $("attach-menu");
function showAttachMenu(open) {
  attachMenu.hidden = !open;
  $("attach").setAttribute("aria-expanded", String(open));
}
for (const el of [$("attach"), attachMenu, $("attachments")]) {
  el.addEventListener("pointerdown", (event) => event.preventDefault());
  el.addEventListener("mousedown", (event) => event.preventDefault());
}
$("attach").addEventListener("click", () => showAttachMenu(attachMenu.hidden));
attachMenu.addEventListener("click", (event) => {
  const item = event.target.closest("[data-pick]");
  if (!item) return;
  showAttachMenu(false);
  $(item.dataset.pick).click();
});
document.addEventListener("pointerdown", (event) => { if (!attachMenu.hidden && !event.target.closest("#attach-menu, #attach")) showAttachMenu(false); });
document.addEventListener("keydown", (event) => { if (event.key === "Escape" && !attachMenu.hidden) { event.preventDefault(); showAttachMenu(false); } });
async function attachFiles(files) {
  const id = activeId;
  if (!id || !files.length) return;
  if (!uploads.has(id)) uploads.set(id, []);
  const sending = uploads.get(id);
  const entries = files.map((file) => ({ name: file.name, sent: 0, total: file.size, preview: IMAGE.test(file.name) || /^image\/(png|jpeg|gif|webp)$/.test(file.type) ? URL.createObjectURL(file) : null }));
  sending.push(...entries);
  renderAttachments();
  try {
    for (const [index, file] of files.entries()) {
      const entry = entries[index];
      const stored = await uploadFile(id, file, (sent) => { entry.sent = sent; if (id === activeId) renderAttachments(); });
      if (!stored) return;
      sending.splice(sending.indexOf(entry), 1);
      if (!attachments.has(id)) attachments.set(id, []);
      attachments.get(id).push({ ...stored, preview: entry.preview });
      if (id === activeId) { saveComposer(); renderAttachments(); }
    }
  } catch (error) { alert(error.message); }
  finally {
    for (const entry of entries) if (sending.includes(entry)) sending.splice(sending.indexOf(entry), 1);
    renderAttachments();
  }
}
$("composer").addEventListener("paste", event => {
  const images = [...(event.clipboardData?.files || [])].filter(file => file.type.startsWith("image/"));
  if (!images.length) {
    const text = event.clipboardData?.getData("text/plain");
    if (typeof text === "string" && text.length) {
      event.preventDefault();
      const input = $("input");
      input.setRangeText(text, input.selectionStart, input.selectionEnd, "end");
      input.dispatchEvent(new Event("input", {bubbles:true}));
    }
    return;
  }
  event.preventDefault();
  attachFiles(images);
});
for (const type of ["dragover", "drop"]) {
  document.querySelector("main.chat").addEventListener(type, event => {
    if (!event.dataTransfer?.types.includes("Files")) return;
    event.preventDefault();
    if (type === "drop") attachFiles([...event.dataTransfer.files]);
  });
}
for (const input of ["gallery-input", "camera-input", "file-input"]) {
  $(input).addEventListener("change", (event) => {
    const files = [...event.target.files];
    event.target.value = "";
    attachFiles(files);
  });
}

function render(keepScroll) {
  renderSidebar();
  renderChat(keepScroll);
  renderWork();
  renderModelBar();
  if (details.open && !$("details").contains(document.activeElement)) renderDetails();
}

const modelLists = {};
const modelsFor = (harness) => modelLists[harness] ??= api("GET", `/api/harnesses/${harness}/models`).catch(() => {
  delete modelLists[harness];
  return [];
});
let defaultModel = null;
let screensAvailable = false;
let enforcedActions = false;

function picker(label, options, value, name) {
  const current = options.find((option) => option.id === value) || options[0];
  return `<details class="picker"><summary aria-label="${esc(label)}: ${esc(current.label)}"><span class="picker-label">${esc(current.label)}</span><svg class="picker-chevron" viewBox="0 0 12 12" aria-hidden="true"><path d="M2.5 4.25 6 7.75l3.5-3.5"/></svg></summary>
    <div class="picker-options">${options.map((option) => `<button type="button" data-picker="${esc(name)}" data-value="${esc(option.id)}" aria-pressed="${option.id === current.id}">${esc(option.label)}</button>`).join("")}</div></details>`;
}

function modelOptions(list, selected) {
  const fallback = { id: "", label: "Provider default", efforts: list[0]?.efforts || [] };
  const options = [fallback, ...list];
  if (selected && !list.some((m) => m.id === selected || m.aliases?.includes(selected))) {
    options.push({ id: selected, label: selected, efforts: [] });
  }
  return options;
}

const harnessOptions = () => (harnesses.length ? harnesses : Object.keys(HARNESS_NAMES))
  .map((h) => ({ id: h, label: enforcedActions && h === "pi" ? "Connected AI" : (HARNESS_NAMES[h] || h) }));

let effortKey = "";
let selectedBotEngine = {};

function engineOfModel(modelId) {
  if (!modelId) return "";
  const slash = modelId.indexOf("/");
  return slash > 0 ? modelId.slice(0, slash) : "";
}

function engineLabelFor(id) {
  if (id === "claude") return "Claude Code";
  if (id === "codex") return "Codex";
  if (id === "all") return "All connected";
  const conn = aiState.connections.find((c) => c.id === id);
  if (conn) return conn.name;
  return HARNESS_NAMES[id] || id;
}

function buildEngineOptions(list) {
  const seen = new Set();
  const opts = [];
  const add = (id, label) => {
    if (!id || seen.has(id)) return;
    seen.add(id);
    opts.push({ id, label });
  };
  const claudeConn = aiState.connections.find((c) => c.kind === "claude" || c.id === "claude");
  const claudeModels = list.filter((m) => m.id.startsWith("claude/"));
  if (claudeConn?.connected || claudeModels.length) {
    add("claude", claudeModels.length ? `Claude Code (${claudeModels.length})` : "Claude Code (Connected)");
  } else {
    add("claude", "Claude Code (Not connected)");
  }
  const codexConn = aiState.connections.find((c) => c.kind === "codex" || c.id === "codex");
  const codexModels = list.filter((m) => m.id.startsWith("codex/"));
  if (codexConn?.connected || codexModels.length) {
    add("codex", codexModels.length ? `Codex (${codexModels.length})` : "Codex");
  }
  for (const c of aiState.connections) {
    if (c.kind === "claude" || c.kind === "codex" || (AI_ACCOUNTS[c.kind] && !c.connected)) continue;
    const count = list.filter((m) => m.id.startsWith(c.id + "/")).length;
    add(c.id, count ? `${c.name} (${count})` : c.name);
  }
  for (const m of list) {
    const prefix = engineOfModel(m.id);
    if (prefix && !seen.has(prefix)) add(prefix, engineLabelFor(prefix));
  }
  add("all", "All connected models");
  return opts;
}

async function renderModelBar() {
  const selected = bot(activeId);
  if (!selected) return;
  if (enforcedActions && !aiState.connections.length) {
    await api("GET", "/api/ai").then((d) => { aiState = d; }).catch(() => {});
  }
  const list = await modelsFor(selected.harness);
  const b = bot(activeId);
  if (!b || b.id !== selected.id || b.harness !== selected.harness) return;
  const allOpts = modelOptions(list, b.model);
  const current = allOpts.find((m) => m.id === (b.model || "") || m.aliases?.includes(b.model)) || allOpts[0];
  const key = JSON.stringify([b.id, b.harness, b.effort, current?.efforts || []]);
  if (key !== effortKey) {
    effortKey = key;
    $("effort-picker").innerHTML = current?.efforts?.length ? picker("Reasoning effort", [
      { id: "", label: "Effort" },
      ...current.efforts.map((id) => ({ id, label: id.charAt(0).toUpperCase() + id.slice(1) }))
    ], b.effort || "", "effort") : "";
  }
  const engineTarget = $("bot-engine-picker");
  let filteredList = list;
  let activeEngine = "";
  if (engineTarget && !engineTarget.querySelector("[open]")) {
    if (enforcedActions) {
      const engOpts = buildEngineOptions(list);
      const inferred = engineOfModel(b.model) || (list.some((m) => m.id.startsWith("claude/")) ? "claude" : (engOpts[0]?.id || "all"));
      activeEngine = selectedBotEngine[b.id] || inferred;
      if (!engOpts.some((o) => o.id === activeEngine)) activeEngine = engOpts[0]?.id || "all";
      engineTarget.innerHTML = picker("Engine", engOpts, activeEngine, "bot-engine");
      if (activeEngine && activeEngine !== "all") {
        filteredList = list.filter((m) => m.id.startsWith(activeEngine + "/"));
      }
    } else {
      engineTarget.innerHTML = picker("Engine", harnessOptions(), b.harness, "bot-harness");
    }
  } else if (enforcedActions) {
    activeEngine = selectedBotEngine[b.id] || engineOfModel(b.model) || "all";
    if (activeEngine && activeEngine !== "all") {
      filteredList = list.filter((m) => m.id.startsWith(activeEngine + "/"));
    }
  }
  const target = $("bot-model-picker");
  if (target && !target.querySelector("[open]")) {
    if (enforcedActions && activeEngine === "claude" && !filteredList.length) {
      target.innerHTML = `<div class="inline-connect-row"><span class="muted-small">No Claude models cached yet</span><button type="button" class="btn-chip" id="bot-refresh-claude">Refresh / Connect Claude</button></div>`;
    } else {
      const opts = filteredList.length
        ? (enforcedActions ? filteredList : modelOptions(filteredList, b.model))
        : modelOptions(list, b.model);
      const curVal = opts.find((m) => m.id === (b.model || "") || m.aliases?.includes(b.model))?.id ?? opts[0]?.id ?? "";
      target.innerHTML = picker("Model", opts, curVal, "bot-model");
    }
  }
}

const profile = $("settings-open").closest("details");
let pendingHarness, pendingModel;
let accountLogin = false;
let accountRestricted = false;
async function renderDefaults() {
  const harness = pendingHarness;
  $("default-harness-picker").innerHTML = picker("Runs on", harnessOptions(), harness, "default-harness");
  const list = await modelsFor(harness);
  if (harness !== pendingHarness) return;
  const options = modelOptions(list, pendingModel);
  $("default-model-picker").innerHTML = picker("Default model", enforcedActions ? options.filter((option) => option.id) : options, pendingModel || "", "default-model");
}
const sectionToggle = $("settings-switch");
function setSectionsOpen(open) {
  sectionToggle.setAttribute("aria-expanded", String(open));
  $("settings-sections").classList.toggle("expanded", open);
}
sectionToggle.addEventListener("click", () => {
  const open = sectionToggle.getAttribute("aria-expanded") !== "true";
  setSectionsOpen(open);
  if (open) $("settings-sections").querySelector('[aria-current="page"]')?.focus();
});
$("settings").addEventListener("cancel", event => {
  if (sectionToggle.getAttribute("aria-expanded") === "true") {
    event.preventDefault();
    setSectionsOpen(false);
    sectionToggle.focus();
  }
});
$("settings").addEventListener("click", event => {
  if (!sectionToggle.contains(event.target)) setSectionsOpen(false);
});
function settingsTab(tab) {
  setSectionsOpen(false);
  $("settings-title").textContent = { general: "General", security: "Account & security", usage: "Usage", provider: "AI connections", storage: "Storage", integrations: "APIs & Integrations", websites: "Websites", media: "Media generation", gpu: "Video rendering", permissions: "Permissions", vault: "Vault" }[tab];
  $("storage-panel").hidden = tab !== "storage";
  $("integrations-panel").hidden = tab !== "integrations";
  $("websites-panel").hidden = tab !== "websites";
  $("media-panel").hidden = tab !== "media";
  $("gpu-panel").hidden = tab !== "gpu";
  $("security-panel").hidden = tab !== "security";
  $("vault-panel").hidden = tab !== "vault";
  $("provider-form").hidden = tab !== "provider";
  $("permissions-panel").hidden = tab !== "permissions";
  $("defaults-form").hidden = tab !== "general";
  $("usage-panel").hidden = tab !== "usage";
  $("settings").querySelectorAll("[data-setting]").forEach((button) => {
    if (button.dataset.setting === tab) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  });
  if (tab === "usage") loadUsage();
  if (tab === "security") loadAccount();
  if (tab === "provider") loadProvider();
  if (tab === "vault") loadVault();
  if (tab === "storage") loadStorage();
  if (tab === "integrations") loadIntegrations();
  if (tab === "websites") loadWebsites();
  if (tab === "media") loadMedia();
  if (tab === "gpu") showColab($("gpu-panel"));
  if (tab === "permissions" || tab === "general") loadPermissions();
}
const permissionChoices = [
  { id: "ask", label: "Always ask" },
  { id: "allow", label: "Always allow" },
  { id: "deny", label: "Always deny" },
];
function renderPermission(policies) {
  for (const [key, id] of Object.entries({commands:"command",apps:"app",database:"database",browser:"browser",savedLogins:"login",server:"server"})) {
    $(`${id}-permission-picker`).innerHTML = picker(key, permissionChoices, policies[key] || "ask", `${key}-permission`);
  }
  $("isolation-status").textContent = policies.enforced ? "Enforced isolation is active. Commands cannot edit project files, read Vault or browser credentials, or connect to the host network. Project edits, database queries, connected-app calls and browser actions use their own approval rules. Always allow applies to the entire selected category." : "Enforced isolation is disabled on this server. These additional rules require the broker runtime; CLI tools remain outside them.";
  $("file-permission-picker").innerHTML = picker("File sharing", permissionChoices, policies.fileSharing, "file-permission");
  $("replace-permission-picker").innerHTML = picker("Replace workspace files", permissionChoices, policies.fileReplace, "replace-permission");
  $("delete-permission-picker").innerHTML = picker("Delete workspace files", permissionChoices, policies.fileDelete, "delete-permission");
  $("shell-permission-picker").innerHTML = picker("Codex shell", [
    { id: "current", label: "Full access" },
    { id: "read-only", label: "Read-only" },
  ], policies.codexShell, "shell-permission");
}
async function loadPermissions() {
  const result = $("permission-result");
  result.textContent = "";
  try { renderPermission(await api("GET", "/api/preferences/permissions")); }
  catch (error) { result.textContent = error.message; }
}
async function loadVault() {
  const result = $("vault-result");
  result.textContent = "";
  try {
    const items = await api("GET", "/api/vault");
    $("vault-items").innerHTML = items.length ? items.map((item) => `<div class="vault-item"><div><b>${esc(item.title)}</b><div class="d-sub">${esc(item.origin || "No website")}</div></div><button type="button" class="app-filter" data-delete-login="${esc(item.id)}">Delete</button></div>`).join("") : '<p class="permission-note">No saved logins yet.</p>';
  } catch (error) { result.textContent = error.message; }
}
$("vault-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const form = event.currentTarget;
  const button = event.submitter; button.disabled = true;
  try {
    await api("POST", "/api/vault", Object.fromEntries(new FormData(form)));
    form.reset(); await loadVault(); $("vault-result").textContent = "Login saved.";
  } catch (error) { $("vault-result").textContent = error.message; }
  finally { form.elements.password.value = ""; form.elements.notes.value = ""; button.disabled = false; }
});
$("vault-items").addEventListener("click", async (event) => {
  const button = event.target.closest("[data-delete-login]");
  if (!button || !confirm("Delete this saved login? Existing browser sessions will stay signed in until you sign out.")) return;
  button.disabled = true;
  try { await api("DELETE", `/api/vault/${button.dataset.deleteLogin}`); await loadVault(); }
  catch (error) { $("vault-result").textContent = error.message; button.disabled = false; }
});
$("messages").addEventListener("submit", async (event) => {
  const form = event.target.closest("form[data-login]"); if (!form) return;
  event.preventDefault();
  const id = activeId, button = form.querySelector("button[type=submit]");
  const saving = form.elements.save.disabled;
  button.disabled = true; form.querySelector(".login-result").textContent = saving ? "Saving…" : "Filling credentials securely…";
  try {
    await api("POST", `/api/bots/${id}/logins/${form.dataset.login}`, { username: form.elements.username.value, password: form.elements.password.value, save: form.elements.save.checked });
    form.reset(); form.querySelector(".login-result").textContent = saving ? "Saved in Vault." : "Credentials filled.";
  } catch (error) { form.querySelector(".login-result").textContent = error.message; button.disabled = false; }
  finally { form.elements.password.value = ""; }
});
async function savePermission(patch) {
  const result = $(patch.codexShell ? "runtime-result" : "permission-result");
  try {
    const saved = await api("PUT", "/api/preferences/permissions", patch);
    renderPermission(saved);
    result.textContent = "Permission saved.";
  } catch (error) { result.textContent = error.message; }
}

const appsDialog = $("apps-dialog");
const nativeApps = [
  { id: "gmail", name: "Gmail", description: "Search, read and optionally send email through your own Google connection.", setup: "direct" },
  { id: "github", name: "GitHub", description: "Use repositories, issues, and pull requests through the GitHub CLI.", setup: "gh auth login -h github.com" },
  { id: "meta", logo: "facebook", name: "Facebook & Instagram", description: "Publish planner posts to your Pages and Instagram accounts and read their stats through Meta's API.", setup: "direct" },
  { id: "youtube", logo: "youtube", name: "YouTube", description: "Upload videos and Shorts and read channel & per-video stats through the YouTube Data API.", setup: "direct" },
  { id: "linkedin", logo: "linkedin", name: "LinkedIn", description: "Publish text, link and media posts and read profile stats through the LinkedIn API.", setup: "direct" },
  { id: "tiktok", logo: "tiktok", name: "TikTok", description: "Publish videos and photos and read creator stats through TikTok Content Posting API v2.", setup: "direct" },
  { id: "google_colab", logo: "google", name: "Google Colab GPU", description: "Render videos and run other heavy work on a cloud GPU instead of your server.", setup: "direct" },
  { id: "google_sites", logo: "google", name: "Google Search Console & Analytics", description: "Read-only Search Console queries, GA4 visitors and site picker for Websites.", setup: "direct" },
];
let appCatalog = [];
let connectionState = {};
let appLimit = 32;
let catalogError = "";
let catalogLoading = false;
let searchResults = [];
let appSearchTimer;
let catalogQuery = 0;
let detailApp = null;
const featuredApps = ["gmail", "meta", "github", "google_sites", "google_colab", "youtube", "linkedin", "tiktok", "googlecalendar", "slack", "notion", "googledrive", "linear", "figma"];
const appRank = (app) => {
  const index = featuredApps.indexOf(app.id);
  return index === -1 ? featuredApps.length : index;
};

function appIsConnected(app) {
  return app.setup ? connectionState[app.id] === true : connectionState.composio?.some(({ toolkit }) => toolkit === app.id);
}
function renderApps() {
  const search = $("apps-search").value.trim().toLowerCase();
  const connectedOnly = $("apps-connected").getAttribute("aria-pressed") === "true";
  const items = new Map([...appCatalog, ...searchResults, ...nativeApps].map((app) => [app.id, app]));
  for (const { toolkit } of connectionState.composio || []) {
    if (!["gmail", "github", "meta", "youtube", "linkedin", "tiktok", "google_sites", "google_colab"].includes(toolkit) && !items.has(toolkit)) {
      items.set(toolkit, { id: toolkit, name: toolkit, description: "" });
    }
  }
  const matches = [...items.values()].filter((app) => (!connectedOnly || appIsConnected(app))
    && (!search || `${app.name} ${app.id} ${app.description}`.toLowerCase().includes(search)));
  matches.sort((a, b) => appRank(a) - appRank(b) || a.name.localeCompare(b.name));
  const count = [...items.values()].filter(appIsConnected).length;
  $("apps-connected").textContent = count ? `Connected · ${count}` : "Connected";
  $("apps-status").textContent = catalogLoading ? "Loading apps…" : catalogError || (matches.length ? "" : "No apps found.");
  $("apps-grid").innerHTML = matches.slice(0, appLimit).map((app) => `<button type="button" class="app-entry" data-app="${esc(app.id)}">
    ${appIcon(app, true)}<span class="app-entry-name"><strong>${esc(app.name)}</strong><small>${app.setup ? "Direct connection" : "Composio"}</small></span>
    <span class="app-entry-status ${appIsConnected(app) ? "connected" : ""}">${appIsConnected(app) ? "Connected" : app.noAuth ? "Available" : "Connect"}</span>
  </button>`).join("");
  $("apps-more").hidden = matches.length <= appLimit;
}
function appIcon(app, lazy = false) {
  const logo = app.logo || app.id;
  if (!/^[a-z0-9_]{1,64}$/.test(logo)) return "";
  return `<span class="app-icon">${esc(app.name.charAt(0))}<img ${lazy ? 'loading="lazy"' : ""} src="/api/connections/logo/${logo}" alt="" /></span>`;
}
appsDialog.addEventListener("load", (event) => {
  if (event.target.matches(".app-icon img")) event.target.classList.add("loaded");
}, true);
appsDialog.addEventListener("error", (event) => {
  if (event.target.matches(".app-icon img")) event.target.hidden = true;
}, true);

async function refreshConnections() {
  const hadGmail = connectionState.gmail === true;
  const hadMeta = connectionState.meta === true;
  const hadColab = connectionState.google_colab === true;
  try { connectionState = await api("GET", "/api/connections"); }
  catch { connectionState = {}; }
  $("apps-key").hidden = connectionState.composioKey !== false;
  if (hadColab !== (connectionState.google_colab === true) && $("settings").open && !$("gpu-panel").hidden) showColab($("gpu-panel"));
  if (!$("apps-catalog").hidden) renderApps();
  else if (detailApp?.id === "gmail") {
    if (hadGmail !== (connectionState.gmail === true)) showGmail($("app-detail"));
  }
  else if (detailApp?.id === "meta") {
    if (hadMeta !== (connectionState.meta === true)) showMeta($("app-detail"));
  }
  else if (detailApp?.id === "google_colab") {
    if (hadColab !== (connectionState.google_colab === true)) showColab($("app-detail"));
  }
  else if (detailApp && appIsConnected(detailApp)) {
    const connect = $("connect-app");
    if (connect) connect.hidden = true;
    if ($("connect-result")) $("connect-result").textContent = "Connected";
  }
}
async function loadApps() {
  catalogLoading = true;
  catalogError = "";
  renderApps();
  try { appCatalog = await api("GET", "/api/connections/catalog"); }
  catch (error) { catalogError = $("apps-key").hidden ? error.message : ""; }
  finally { catalogLoading = false; renderApps(); }
}
function showAppCatalog() {
  detailApp = null;
  $("app-detail").hidden = true;
  $("apps-catalog").hidden = false;
  renderApps();
}
$("apps-open").addEventListener("click", () => {
  showAppCatalog();
  appsDialog.showModal();
  refreshConnections().then(() => {
    if (connectionState.composioKey === false) appCatalog = [];
    else if (!appCatalog.length) loadApps();
    renderApps();
  });
});
$("apps-close").addEventListener("click", () => appsDialog.close());
$("apps-key-open").addEventListener("click", () => { appsDialog.close(); openSettings("integrations"); });
appsDialog.addEventListener("close", () => {
  if ($("gmail-client-secret")) $("gmail-client-secret").value = "";
  if ($("meta-secret")) $("meta-secret").value = "";
});
window.addEventListener("focus", () => {
  if (appsDialog.open || ($("settings").open && !$("gpu-panel").hidden)) refreshConnections();
});
$("apps-connected").addEventListener("click", (event) => {
  event.target.setAttribute("aria-pressed", event.target.getAttribute("aria-pressed") === "true" ? "false" : "true");
  appLimit = 32;
  renderApps();
});
$("apps-search").addEventListener("input", (event) => {
  const query = event.target.value.trim();
  const generation = ++catalogQuery;
  clearTimeout(appSearchTimer);
  searchResults = [];
  appLimit = 32;
  renderApps();
  if (query.length < 2 || appCatalog.length < 990) return;
  appSearchTimer = setTimeout(async () => {
    try {
      const found = await api("GET", `/api/connections/catalog?q=${encodeURIComponent(query)}`);
      if (generation === catalogQuery) { searchResults = found; renderApps(); }
    } catch {}
  }, 300);
});
$("apps-more").addEventListener("click", () => { appLimit += 32; renderApps(); });
$("apps-grid").addEventListener("click", (event) => {
  const entry = event.target.closest("[data-app]");
  if (!entry) return;
  const app = [...nativeApps, ...appCatalog, ...searchResults].find((item) => item.id === entry.dataset.app)
    || { id: entry.dataset.app, name: entry.dataset.app, description: "" };
  detailApp = app;
  const detail = $("app-detail");
  $("apps-catalog").hidden = true;
  detail.hidden = false;
  appsDialog.scrollTop = 0;
  if (app.id === "gmail") { showGmail(detail); return; }
  if (app.id === "meta") { showMeta(detail); return; }
  if (app.id === "youtube") { showYouTube(detail); return; }
  if (app.id === "google_colab") { showColab(detail); return; }
  if (app.id === "linkedin") { showLinkedIn(detail); return; }
  if (app.id === "tiktok") { showTikTok(detail); return; }
  if (app.id === "google_sites") { showGoogleSites(detail); return; }
  detail.innerHTML = `<button type="button" id="apps-back" class="app-filter">← All apps</button>
    <div class="app-detail-heading">${appIcon(app)}<div><h3>${esc(app.name)}</h3><p>${app.setup ? "Direct connection" : "Composio"}</p></div></div>
    <p>${esc(app.description)}</p>
    ${app.setup && !appIsConnected(app) ? `<p>Run this command on the ZevBot server to authorize access:</p><pre>${esc(app.setup)}</pre><button type="button" class="app-filter" id="copy-app-setup">Copy setup command</button>` : ""}
    ${appIsConnected(app) ? '<p class="app-entry-status connected">Connected</p>'
      : app.noAuth ? '<p>This app is available without an account connection.</p>'
      : app.setup ? "" : '<button type="button" class="nb-btn primary" id="connect-app">Connect</button>'}
    <div id="connect-result" role="status"></div>`;
  $("apps-back").addEventListener("click", () => {
    showAppCatalog();
    [...$("apps-grid").querySelectorAll("[data-app]")].find((button) => button.dataset.app === app.id)?.focus();
  });
  $("apps-back").focus();
  $("copy-app-setup")?.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(app.setup);
      $("connect-result").textContent = "Setup command copied.";
    } catch { $("connect-result").textContent = "Select and copy the command above."; }
  });
  $("connect-app")?.addEventListener("click", async (event) => {
    const connect = event.currentTarget;
    connect.disabled = true;
    const result = $("connect-result");
    result.textContent = "Requesting authorization…";
    try {
      const { url } = await api("POST", "/api/connections", { toolkit: app.id });
      const link = document.createElement("a");
      link.href = url;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      link.textContent = "Continue authorization";
      result.replaceChildren(link);
    } catch (error) { result.textContent = error.message; connect.disabled = false; }
  });
});

async function showGmail(detail) {
  detail.innerHTML = '<button type="button" id="gmail-back" class="app-filter">← All apps</button><h3>Gmail</h3><p id="gmail-result">Loading connection…</p>';
  $("gmail-back").addEventListener("click", showAppCatalog);
  try {
    const g = await api("GET", "/api/connections/gmail");
    detail.innerHTML = `<button type="button" id="gmail-back" class="app-filter">← All apps</button>
      <div class="app-detail-heading">${appIcon(nativeApps[0])}<div><h3>Gmail</h3><p>Direct Google connection</p></div></div>
      <p>${g.connected ? `Connected as ${esc(g.email)}. Reading${g.allowSending ? " and sending" : ""} is authorized.` : "Connect your Google account to search and read Gmail. Sending is optional; app permissions still apply to every action."}</p>
      <details ${g.configured ? "" : "open"}><summary>Google OAuth client</summary>
        <p>Use a Web application client in your Google Cloud project. Enable the Gmail API and add this exact Authorized redirect URI:</p><code class="setup-key">${esc(g.redirectUri)}</code>
        <form id="gmail-config" class="account-form gmail-form">
          <label>Client ID<input id="gmail-client-id" value="${esc(g.clientId)}" autocomplete="off" maxlength="256" required></label>
          <label>Client secret<input id="gmail-client-secret" type="password" autocomplete="new-password" maxlength="512" required></label>
          <label><span><input type="checkbox" id="gmail-send" ${g.allowSending ? "checked" : ""}> Allow sending email</span></label>
          <button type="submit" class="nb-btn">${g.connected ? "Save client and disconnect" : "Save client"}</button>
        </form>
      </details>
      ${g.configured ? `<button type="button" class="nb-btn primary" id="gmail-connect">${g.connected ? "Reconnect Google" : "Connect Google"}</button>` : ""}
      ${g.connected ? '<button type="button" class="nb-btn" id="gmail-disconnect">Disconnect</button>' : ""}
      <p id="gmail-result" role="status"></p>`;
    $("gmail-back").addEventListener("click", showAppCatalog);
    $("gmail-config").addEventListener("submit", async (event) => {
      event.preventDefault(); event.submitter.disabled = true;
      try {
        await api("PUT", "/api/connections/gmail", { clientId: $("gmail-client-id").value, clientSecret: $("gmail-client-secret").value, allowSending: $("gmail-send").checked });
        $("gmail-client-secret").value = ""; await showGmail(detail); refreshConnections();
      } catch (e) { $("gmail-result").textContent = e.message; event.submitter.disabled = false; }
    });
    $("gmail-connect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try {
        const { url } = await api("POST", "/api/connections/gmail/connect", {});
        const a = document.createElement("a"); a.href = url; a.target = "_blank"; a.rel = "noopener noreferrer"; a.textContent = "Continue with Google";
        $("gmail-result").replaceChildren(a); a.click();
      } catch (e) { $("gmail-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    $("gmail-disconnect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try {
        const result = await api("DELETE", "/api/connections/gmail"); await showGmail(detail); refreshConnections();
        if (!result.revoked) $("gmail-result").textContent = "Disconnected in ZevBot. Google could not confirm revocation; remove access in your Google Account permissions too.";
      } catch (e) { $("gmail-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
  } catch (e) { $("gmail-result").textContent = e.message; }
}

async function showMeta(detail) {
  const app = nativeApps.find((a) => a.id === "meta");
  const back = '<button type="button" id="meta-back" class="app-filter">← All apps</button>';
  detail.innerHTML = `${back}<h3>${esc(app.name)}</h3><p id="meta-result">Loading connection…</p>`;
  $("meta-back").addEventListener("click", showAppCatalog);
  try {
    const [m, planner] = await Promise.all([api("GET", "/api/connections/meta"), api("GET", "/api/planner").catch(() => ({ brands: [] }))]);
    const brands = planner.brands || [];
    const options = brands.map((b) => `<option value="${esc(b.id)}">${esc(b.name)}</option>`).join("");
    const rows = (m.accounts || []).map((a) => `<li class="meta-account">
        <span class="meta-account-name"><strong>${esc(a.kind === "instagram" ? "@" + a.name : a.name)}</strong><small>${a.kind === "instagram" ? "Instagram" : "Facebook Page"}${a.linked.length ? " · " + a.linked.map((l) => esc(l.brand)).join(", ") : ""}</small></span>
        ${brands.length ? `<span class="meta-link"><select aria-label="Brand for ${esc(a.name)}" data-brand-for="${esc(a.key)}">${options}</select><button type="button" class="nb-btn" data-link="${esc(a.key)}">Add to brand</button></span>` : ""}
      </li>`).join("");
    detail.innerHTML = `${back}
      <div class="app-detail-heading">${appIcon(app)}<div><h3>${esc(app.name)}</h3><p>Direct Meta connection</p></div></div>
      <p>${m.connected ? `Connected as ${esc(m.name || "your Facebook account")}. Planner posts to the accounts you add to a brand go out through Meta's API; the rest still go through the social bot's browser.` : "Connect your Meta app to publish planner posts to your Facebook Pages and Instagram professional accounts, and to read their stats, without the browser. The App secret and tokens stay on this server."}</p>
      ${m.missing?.length ? `<p class="meta-warning">Not granted yet: ${m.missing.map(esc).join(", ")}. Add them under Customise in the app's use cases, then reconnect.</p>` : ""}
      <details ${m.configured ? "" : "open"}><summary>Meta app</summary>
        <p>In your Meta app, add this exact address under Facebook Login for Business &gt; Settings &gt; Valid OAuth Redirect URIs:</p><code class="setup-key">${esc(m.redirectUri || "Set the owner's HTTPS address first")}</code>
        <form id="meta-config" class="account-form gmail-form">
          <label>App ID<input id="meta-app-id" value="${esc(m.appId)}" inputmode="numeric" autocomplete="off" maxlength="30" required></label>
          <label>App secret<input id="meta-secret" type="password" autocomplete="new-password" maxlength="128" ${m.configured ? 'placeholder="Saved; leave empty to keep it"' : "required"}></label>
          <label>Configuration ID (optional)<input id="meta-config-id" value="${esc(m.configId)}" inputmode="numeric" autocomplete="off" maxlength="30"></label>
          <button type="submit" class="nb-btn">Save app</button>
        </form>
      </details>
      ${m.configured ? `<button type="button" class="nb-btn primary" id="meta-connect">${m.connected ? "Reconnect" : "Connect Facebook"}</button>` : ""}
      ${m.connected ? '<button type="button" class="nb-btn" id="meta-refresh">Refresh list</button><button type="button" class="nb-btn" id="meta-disconnect">Disconnect</button>' : ""}
      ${m.connected ? (rows ? `<h4>Pages and Instagram accounts</h4><ul class="meta-accounts">${rows}</ul>` : "<p>No Pages came back. Check that you chose your Pages and Instagram accounts while connecting, then reconnect.</p>") : ""}
      <p id="meta-result" role="status"></p>`;
    $("meta-back").addEventListener("click", showAppCatalog);
    $("meta-config").addEventListener("submit", async (event) => {
      event.preventDefault(); event.submitter.disabled = true;
      try {
        await api("PUT", "/api/connections/meta", { appId: $("meta-app-id").value, appSecret: $("meta-secret").value, configId: $("meta-config-id").value });
        $("meta-secret").value = ""; await showMeta(detail); refreshConnections();
      } catch (e) { $("meta-result").textContent = e.message; event.submitter.disabled = false; }
    });
    $("meta-connect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try {
        const { url } = await api("POST", "/api/connections/meta/connect", {});
        const a = document.createElement("a"); a.href = url; a.target = "_blank"; a.rel = "noopener noreferrer"; a.textContent = "Continue with Facebook";
        $("meta-result").replaceChildren(a); a.click();
      } catch (e) { $("meta-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    $("meta-refresh")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try { await api("POST", "/api/connections/meta/refresh", {}); await showMeta(detail); }
      catch (e) { $("meta-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    $("meta-disconnect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try {
        const result = await api("DELETE", "/api/connections/meta"); await showMeta(detail); refreshConnections();
        if (!result.revoked) $("meta-result").textContent = "Disconnected in ZevBot. Meta could not confirm it; remove ZevBot's app in Facebook Settings > Business integrations too.";
      } catch (e) { $("meta-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    detail.querySelectorAll("[data-link]").forEach((button) => button.addEventListener("click", async () => {
      const key = button.dataset.link;
      const brandId = detail.querySelector(`[data-brand-for="${CSS.escape(key)}"]`).value;
      button.disabled = true;
      try { await api("POST", "/api/connections/meta/link", { account: key, brandId }); await showMeta(detail); $("meta-result").textContent = "Added to the brand. Its posts now go out through the API."; }
      catch (e) { $("meta-result").textContent = e.message; button.disabled = false; }
    }));
  } catch (e) { $("meta-result").textContent = e.message; }
}


async function showGoogleSites(detail) {
  const app = nativeApps.find((a) => a.id === "google_sites");
  const back = '<button type="button" id="gs-back" class="app-filter">← All apps</button>';
  detail.innerHTML = `${back}<h3>${esc(app.name)}</h3><p id="gs-result">Loading connection…</p>`;
  $("gs-back").addEventListener("click", showAppCatalog);
  try {
    const g = await api("GET", "/api/connections/google-sites");
    detail.innerHTML = `${back}
      <div class="app-detail-heading">${appIcon(app)}<div><h3>${esc(app.name)}</h3><p>Direct Google OAuth (read-only GSC + GA4)</p></div></div>
      <details ${g.configured ? "" : "open"}><summary>Google OAuth credentials</summary>
        <p class="hint">Redirect URI: <code>${esc(g.redirectUri || "")}</code></p>
        <form id="gs-config" class="account-form gmail-form">
          <label>Client ID<input id="gs-client-id" value="${esc(g.clientId || "")}" autocomplete="off" maxlength="256" required></label>
          <label>Client secret<input id="gs-client-secret" type="password" autocomplete="new-password" maxlength="512" required></label>
          <button type="submit" class="nb-btn primary">Save credentials</button>
        </form>
      </details>
      <div class="row-actions" style="margin-top:12px">
        ${g.configured ? `<button type="button" class="nb-btn primary" id="gs-connect">${g.connected ? "Reconnect Google" : "Connect Google"}</button>` : ""}
        ${g.connected ? '<button type="button" class="nb-btn" id="gs-refresh">Discover sites</button><button type="button" class="nb-btn" id="gs-disconnect">Disconnect</button>' : ""}
      </div>
      <p id="gs-result" role="status">${g.connected ? `Connected as ${esc(g.email || "Google account")}.` : ""}</p>`;
    $("gs-back").addEventListener("click", showAppCatalog);
    $("gs-config").addEventListener("submit", async (event) => {
      event.preventDefault(); event.submitter.disabled = true;
      try {
        await api("PUT", "/api/connections/google-sites", { clientId: $("gs-client-id").value, clientSecret: $("gs-client-secret").value });
        $("gs-client-secret").value = ""; await showGoogleSites(detail); refreshConnections();
      } catch (e) { $("gs-result").textContent = e.message; event.submitter.disabled = false; }
    });
    $("gs-connect")?.addEventListener("click", async (event) => {
      const button = event.currentTarget; button.disabled = true;
      try {
        const { url } = await api("POST", "/api/connections/google-sites/connect", {});
        window.open(url, "_blank", "noopener");
        $("gs-result").textContent = "Opened Google sign-in in a new tab.";
      } catch (e) { $("gs-result").textContent = e.message; }
      finally { button.disabled = false; }
    });
    $("gs-refresh")?.addEventListener("click", async (event) => {
      const button = event.currentTarget; button.disabled = true;
      try {
        const r = await api("POST", "/api/connections/google-sites/refresh", {});
        $("gs-result").textContent = `Found ${r.discovered} entries. Open Websites → Choose sites.`;
      } catch (e) { $("gs-result").textContent = e.message; }
      finally { button.disabled = false; }
    });
    $("gs-disconnect")?.addEventListener("click", async (event) => {
      const button = event.currentTarget; button.disabled = true;
      try { await api("DELETE", "/api/connections/google-sites"); await showGoogleSites(detail); refreshConnections(); }
      catch (e) { $("gs-result").textContent = e.message; button.disabled = false; }
    });
  } catch (e) { $("gs-result").textContent = e.message; }
}

async function showColab(detail) {
  const app = nativeApps.find((a) => a.id === "google_colab");
  // Shown in Apps and in Settings → Video rendering, one of them at a time.
  const inSettings = detail.id === "gpu-panel";
  if (!inSettings) $("gpu-panel").replaceChildren();
  const back = inSettings ? "" : '<button type="button" id="gc-back" class="app-filter">← All apps</button>';
  detail.innerHTML = `${back}<h3>${esc(app.name)}</h3><p id="gc-result">Loading connection…</p>`;
  $("gc-back")?.addEventListener("click", showAppCatalog);
  try {
    const c = await api("GET", "/api/connections/colab");
    const gpus = c.gpus.map((g) => `<option value="${esc(g.id)}" ${g.id === c.gpu ? "selected" : ""}>${esc(g.id)} · about ${g.unitsPerHour} units an hour</option>`).join("");
    detail.innerHTML = `${back}
      ${inSettings ? `<h3 class="settings-group">Google Colab GPU · ${c.connected ? (c.plan ? `connected, Colab ${esc(c.plan)}` : "connected") : "not connected"}</h3>` : `<div class="app-detail-heading">${appIcon(app)}<div><h3>${esc(app.name)}</h3><p>${c.connected ? (c.plan ? `Connected · Colab ${esc(c.plan)}` : "Connected") : "Direct Google connection"}</p></div></div>`}
      <p>${c.connected ? "Bots send heavy renders to the GPU by themselves and bring the files back. The machine turns off a few minutes after the last job." : "Connect your Google account that has Colab Pro. Bots then render videos on its GPU, many times faster than on your server. Without a free GPU they use the server as before."}</p>
      ${c.error ? `<p role="alert">${esc(c.error)}</p>` : ""}
      ${c.connected ? `<label class="gc-on"><input type="checkbox" id="gc-on" ${c.enabled ? "checked" : ""}> Use the GPU for heavy work</label>
      <form class="account-form gmail-form"><label>GPU<select id="gc-gpu">${gpus}</select></label></form>
      <p>Used this month: about ${c.usedUnits} units. ZevBot stops at ${c.monthlyUnits}.${c.machineOn ? " A GPU machine is on now." : ""}</p>` : ""}
      ${c.configured ? `<button type="button" class="nb-btn ${c.connected ? "" : "primary"}" id="gc-connect">${c.connected ? "Reconnect" : "Connect Google Colab"}</button>` : `<ol class="gc-steps"><li>Get a Colab plan or units at <a href="https://colab.research.google.com/signup" target="_blank" rel="noopener">colab.research.google.com</a>. The machine is paid from them.</li><li>Save your own Google OAuth client. The <b>?</b> there shows each step.</li><li>Come back here and connect.</li></ol><button type="button" class="nb-btn primary" id="gc-keys">Add Google OAuth client</button>`}
      ${c.connected ? '<button type="button" class="nb-btn" id="gc-disconnect">Disconnect</button>' : ""}
      ${c.connected ? "" : `<details><summary>If Google shows redirect_uri_mismatch</summary><p>Add this Authorized Redirect URI to your OAuth client in Google Cloud Console:</p><code class="setup-key">${esc(c.redirectUri || "Set the owner's HTTPS address first")}</code></details>`}
      <p id="gc-result" role="status"></p>`;
    $("gc-back")?.addEventListener("click", showAppCatalog);
    $("gc-keys")?.addEventListener("click", () => { document.querySelectorAll("dialog[open]").forEach((d) => { if (d.id !== "settings") d.close(); }); openZevSettingsSection("integrations"); });
    const save = async (body) => {
      try { await api("PUT", "/api/connections/colab", body); $("gc-result").textContent = "Saved."; }
      catch (e) { $("gc-result").textContent = e.message; }
    };
    $("gc-on")?.addEventListener("change", (event) => save({ enabled: event.target.checked }));
    $("gc-gpu")?.addEventListener("change", (event) => save({ gpu: event.target.value }));
    $("gc-connect")?.addEventListener("click", async (event) => {
      const button = event.currentTarget; button.disabled = true;
      try {
        const { url } = await api("POST", "/api/connections/colab/connect", {});
        const a = document.createElement("a"); a.href = url; a.target = "_blank"; a.rel = "noopener noreferrer"; a.textContent = "Continue with Google";
        $("gc-result").replaceChildren(a); a.click();
      } catch (e) { $("gc-result").textContent = e.message; }
      finally { button.disabled = false; }
    });
    $("gc-disconnect")?.addEventListener("click", async (event) => {
      const button = event.currentTarget; button.disabled = true;
      try { await api("DELETE", "/api/connections/colab"); await showColab(detail); refreshConnections(); }
      catch (e) { $("gc-result").textContent = e.message; button.disabled = false; }
    });
  } catch (e) { $("gc-result").textContent = e.message; }
}

async function showYouTube(detail) {
  const app = nativeApps.find((a) => a.id === "youtube");
  const back = '<button type="button" id="yt-back" class="app-filter">← All apps</button>';
  detail.innerHTML = `${back}<h3>${esc(app.name)}</h3><p id="yt-result">Loading connection…</p>`;
  $("yt-back").addEventListener("click", showAppCatalog);
  try {
    const [yt, planner] = await Promise.all([api("GET", "/api/connections/youtube"), api("GET", "/api/planner").catch(() => ({ brands: [] }))]);
    const brands = planner.brands || [];
    const options = brands.map((b) => `<option value="${esc(b.id)}">${esc(b.name)}</option>`).join("");
    const rows = (yt.channels || []).map((ch) => `<li class="meta-account">
      <span class="meta-account-name"><strong>${esc(ch.title)}</strong><small>${esc(ch.handle)}${ch.linked.length ? " · " + ch.linked.map((l) => esc(l.brand)).join(", ") : ""}</small></span>
      ${brands.length ? `<span class="meta-link"><select aria-label="Brand for ${esc(ch.title)}" data-yt-brand-for="${esc(ch.key)}">${options}</select><button type="button" class="nb-btn" data-yt-link="${esc(ch.key)}">Add to brand</button></span>` : ""}
    </li>`).join("");
    detail.innerHTML = `${back}
      <div class="app-detail-heading">${appIcon(app)}<div><h3>${esc(app.name)}</h3><p>Direct YouTube Data API v3 connection</p></div></div>
      <p>${yt.connected ? "Connected. Linked YouTube channels upload videos & Shorts directly via the YouTube API and sync channel + per-video stats." : "Connect a Google OAuth client with YouTube Data API v3 enabled to upload videos & Shorts and fetch stats automatically."}</p>
      <details ${yt.configured ? "" : "open"}><summary>Google OAuth client</summary>
        <p>Add this Authorized Redirect URI in Google Cloud Console:</p><code class="setup-key">${esc(yt.redirectUri || "Set the owner's HTTPS address first")}</code>
        <form id="yt-config" class="account-form gmail-form">
          <label>Client ID<input id="yt-client-id" value="${esc(yt.clientId || "")}" autocomplete="off" maxlength="256" required></label>
          <label>Client secret<input id="yt-client-secret" type="password" autocomplete="new-password" maxlength="256" ${yt.configured ? 'placeholder="Saved; leave empty to keep it"' : "required"}></label>
          <button type="submit" class="nb-btn">Save client</button>
        </form>
      </details>
      ${yt.configured ? `<button type="button" class="nb-btn primary" id="yt-connect">${yt.connected ? "Reconnect Google" : "Connect YouTube"}</button>` : ""}
      ${yt.connected ? '<button type="button" class="nb-btn" id="yt-refresh">Refresh channels</button><button type="button" class="nb-btn" id="yt-disconnect">Disconnect</button>' : ""}
      ${yt.connected ? (rows ? `<h4>YouTube channels</h4><ul class="meta-accounts">${rows}</ul>` : "<p>No channels found on this Google account.</p>") : ""}
      <p id="yt-result" role="status"></p>`;
    $("yt-back").addEventListener("click", showAppCatalog);
    $("yt-config").addEventListener("submit", async (event) => {
      event.preventDefault(); event.submitter.disabled = true;
      try {
        await api("PUT", "/api/connections/youtube", { clientId: $("yt-client-id").value, clientSecret: $("yt-client-secret").value });
        $("yt-client-secret").value = ""; await showYouTube(detail); refreshConnections();
      } catch (e) { $("yt-result").textContent = e.message; event.submitter.disabled = false; }
    });
    $("yt-connect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try {
        const { url } = await api("POST", "/api/connections/youtube/connect", {});
        const a = document.createElement("a"); a.href = url; a.target = "_blank"; a.rel = "noopener noreferrer"; a.textContent = "Continue with Google";
        $("yt-result").replaceChildren(a); a.click();
      } catch (e) { $("yt-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    $("yt-refresh")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try { await api("POST", "/api/connections/youtube/refresh", {}); await showYouTube(detail); }
      catch (e) { $("yt-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    $("yt-disconnect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try { await api("DELETE", "/api/connections/youtube"); await showYouTube(detail); refreshConnections(); }
      catch (e) { $("yt-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    detail.querySelectorAll("[data-yt-link]").forEach((button) => button.addEventListener("click", async () => {
      const key = button.dataset.ytLink;
      const brandId = detail.querySelector(`[data-yt-brand-for="${CSS.escape(key)}"]`).value;
      button.disabled = true;
      try { await api("POST", "/api/connections/youtube/link", { key, brandId }); await showYouTube(detail); $("yt-result").textContent = "Linked YouTube channel to brand."; }
      catch (e) { $("yt-result").textContent = e.message; button.disabled = false; }
    }));
  } catch (e) { $("yt-result").textContent = e.message; }
}

async function showLinkedIn(detail) {
  const app = nativeApps.find((a) => a.id === "linkedin");
  const back = '<button type="button" id="li-back" class="app-filter">← All apps</button>';
  detail.innerHTML = `${back}<h3>${esc(app.name)}</h3><p id="li-result">Loading connection…</p>`;
  $("li-back").addEventListener("click", showAppCatalog);
  try {
    const [li, planner] = await Promise.all([api("GET", "/api/connections/linkedin"), api("GET", "/api/planner").catch(() => ({ brands: [] }))]);
    const brands = planner.brands || [];
    const options = brands.map((b) => `<option value="${esc(b.id)}">${esc(b.name)}</option>`).join("");
    const rows = (li.accounts || []).map((a) => `<li class="meta-account">
      <span class="meta-account-name"><strong>${esc(a.name)}</strong><small>${esc(a.handle || a.kind)}${a.linked.length ? " · " + a.linked.map((l) => esc(l.brand)).join(", ") : ""}</small></span>
      ${brands.length ? `<span class="meta-link"><select aria-label="Brand for ${esc(a.name)}" data-li-brand-for="${esc(a.key)}">${options}</select><button type="button" class="nb-btn" data-li-link="${esc(a.key)}">Add to brand</button></span>` : ""}
    </li>`).join("");
    const who = li.profile?.name || "your LinkedIn account";
    detail.innerHTML = `${back}
      <div class="app-detail-heading">${appIcon(app)}<div><h3>${esc(app.name)}</h3><p>Direct LinkedIn API connection</p></div></div>
      <p>${li.connected ? `Connected as ${esc(who)}. Linked profiles publish text, link and media posts through the LinkedIn API.` : "Connect a LinkedIn app to publish posts and read profile stats without the browser. The Client Secret and tokens stay on this server."}</p>
      <details ${li.configured ? "" : "open"}><summary>LinkedIn app</summary>
        <p>Add this exact Authorized Redirect URL in the LinkedIn developer app:</p><code class="setup-key">${esc(li.redirectUri || "Set the owner's HTTPS address first")}</code>
        <form id="li-config" class="account-form gmail-form">
          <label>Client ID<input id="li-client-id" value="${esc(li.clientId || "")}" autocomplete="off" maxlength="128" required></label>
          <label>Client secret<input id="li-client-secret" type="password" autocomplete="new-password" maxlength="256" ${li.configured ? 'placeholder="Saved; leave empty to keep it"' : "required"}></label>
          <label>Organization ID (optional)<input id="li-org-id" value="${esc(li.orgId || "")}" inputmode="numeric" autocomplete="off" maxlength="32"></label>
          <button type="submit" class="nb-btn">Save app</button>
        </form>
      </details>
      ${li.configured ? `<button type="button" class="nb-btn primary" id="li-connect">${li.connected ? "Reconnect LinkedIn" : "Connect LinkedIn"}</button>` : ""}
      ${li.connected ? '<button type="button" class="nb-btn" id="li-refresh">Refresh profile</button><button type="button" class="nb-btn" id="li-disconnect">Disconnect</button>' : ""}
      ${li.connected ? (rows ? `<h4>LinkedIn accounts</h4><ul class="meta-accounts">${rows}</ul>` : "<p>No LinkedIn profile came back. Reconnect and grant posting access.</p>") : ""}
      <p id="li-result" role="status"></p>`;
    $("li-back").addEventListener("click", showAppCatalog);
    $("li-config").addEventListener("submit", async (event) => {
      event.preventDefault(); event.submitter.disabled = true;
      try {
        await api("PUT", "/api/connections/linkedin", { clientId: $("li-client-id").value, clientSecret: $("li-client-secret").value, orgId: $("li-org-id").value });
        $("li-client-secret").value = ""; await showLinkedIn(detail); refreshConnections();
      } catch (e) { $("li-result").textContent = e.message; event.submitter.disabled = false; }
    });
    $("li-connect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try {
        const { url } = await api("POST", "/api/connections/linkedin/connect", {});
        const a = document.createElement("a"); a.href = url; a.target = "_blank"; a.rel = "noopener noreferrer"; a.textContent = "Continue with LinkedIn";
        $("li-result").replaceChildren(a); a.click();
      } catch (e) { $("li-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    $("li-refresh")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try { await api("POST", "/api/connections/linkedin/refresh", {}); await showLinkedIn(detail); }
      catch (e) { $("li-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    $("li-disconnect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try { await api("DELETE", "/api/connections/linkedin"); await showLinkedIn(detail); refreshConnections(); }
      catch (e) { $("li-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    detail.querySelectorAll("[data-li-link]").forEach((button) => button.addEventListener("click", async () => {
      const key = button.dataset.liLink;
      const brandId = detail.querySelector(`[data-li-brand-for="${CSS.escape(key)}"]`).value;
      button.disabled = true;
      try { await api("POST", "/api/connections/linkedin/link", { key, brandId }); await showLinkedIn(detail); $("li-result").textContent = "Linked LinkedIn account to brand."; }
      catch (e) { $("li-result").textContent = e.message; button.disabled = false; }
    }));
  } catch (e) { $("li-result").textContent = e.message; }
}

async function showTikTok(detail) {
  const app = nativeApps.find((a) => a.id === "tiktok");
  const back = '<button type="button" id="tt-back" class="app-filter">← All apps</button>';
  detail.innerHTML = `${back}<h3>${esc(app.name)}</h3><p id="tt-result">Loading connection…</p>`;
  $("tt-back").addEventListener("click", showAppCatalog);
  try {
    const [tt, planner] = await Promise.all([api("GET", "/api/connections/tiktok"), api("GET", "/api/planner").catch(() => ({ brands: [] }))]);
    const brands = planner.brands || [];
    const options = brands.map((b) => `<option value="${esc(b.id)}">${esc(b.name)}</option>`).join("");
    const rows = (tt.accounts || []).map((a) => `<li class="meta-account">
      <span class="meta-account-name"><strong>${esc(a.name)}</strong><small>${esc(a.handle ? "@" + String(a.handle).replace(/^@/, "") : a.id)}${a.linked.length ? " · " + a.linked.map((l) => esc(l.brand)).join(", ") : ""}</small></span>
      ${brands.length ? `<span class="meta-link"><select aria-label="Brand for ${esc(a.name)}" data-tt-brand-for="${esc(a.key)}">${options}</select><button type="button" class="nb-btn" data-tt-link="${esc(a.key)}">Add to brand</button></span>` : ""}
    </li>`).join("");
    const who = tt.profile?.displayName || tt.profile?.username || "your TikTok account";
    detail.innerHTML = `${back}
      <div class="app-detail-heading">${appIcon(app)}<div><h3>${esc(app.name)}</h3><p>Direct TikTok Content Posting API v2 connection</p></div></div>
      <p>${tt.connected ? `Connected as ${esc(who)}. Linked accounts publish videos and photos through TikTok's API.` : "Connect a TikTok app with Login Kit and Content Posting API to publish videos and photos and read creator stats."}</p>
      <details ${tt.configured ? "" : "open"}><summary>TikTok app</summary>
        <p>Add this exact Redirect URI in the TikTok developer app:</p><code class="setup-key">${esc(tt.redirectUri || "Set the owner's HTTPS address first")}</code>
        <form id="tt-config" class="account-form gmail-form">
          <label>Client Key<input id="tt-client-key" value="${esc(tt.clientKey || "")}" autocomplete="off" maxlength="128" required></label>
          <label>Client secret<input id="tt-client-secret" type="password" autocomplete="new-password" maxlength="256" ${tt.configured ? 'placeholder="Saved; leave empty to keep it"' : "required"}></label>
          <button type="submit" class="nb-btn">Save app</button>
        </form>
      </details>
      ${tt.configured ? `<button type="button" class="nb-btn primary" id="tt-connect">${tt.connected ? "Reconnect TikTok" : "Connect TikTok"}</button>` : ""}
      ${tt.connected ? '<button type="button" class="nb-btn" id="tt-refresh">Refresh profile</button><button type="button" class="nb-btn" id="tt-disconnect">Disconnect</button>' : ""}
      ${tt.connected ? (rows ? `<h4>TikTok account</h4><ul class="meta-accounts">${rows}</ul>` : "<p>No TikTok creator came back. Reconnect and grant posting access.</p>") : ""}
      <p id="tt-result" role="status"></p>`;
    $("tt-back").addEventListener("click", showAppCatalog);
    $("tt-config").addEventListener("submit", async (event) => {
      event.preventDefault(); event.submitter.disabled = true;
      try {
        await api("PUT", "/api/connections/tiktok", { clientKey: $("tt-client-key").value, clientSecret: $("tt-client-secret").value });
        $("tt-client-secret").value = ""; await showTikTok(detail); refreshConnections();
      } catch (e) { $("tt-result").textContent = e.message; event.submitter.disabled = false; }
    });
    $("tt-connect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try {
        const { url } = await api("POST", "/api/connections/tiktok/connect", {});
        const a = document.createElement("a"); a.href = url; a.target = "_blank"; a.rel = "noopener noreferrer"; a.textContent = "Continue with TikTok";
        $("tt-result").replaceChildren(a); a.click();
      } catch (e) { $("tt-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    $("tt-refresh")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try { await api("POST", "/api/connections/tiktok/refresh", {}); await showTikTok(detail); }
      catch (e) { $("tt-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    $("tt-disconnect")?.addEventListener("click", async (event) => {
      event.currentTarget.disabled = true;
      try { await api("DELETE", "/api/connections/tiktok"); await showTikTok(detail); refreshConnections(); }
      catch (e) { $("tt-result").textContent = e.message; event.currentTarget.disabled = false; }
    });
    detail.querySelectorAll("[data-tt-link]").forEach((button) => button.addEventListener("click", async () => {
      const key = button.dataset.ttLink;
      const brandId = detail.querySelector(`[data-tt-brand-for="${CSS.escape(key)}"]`).value;
      button.disabled = true;
      try { await api("POST", "/api/connections/tiktok/link", { key, brandId }); await showTikTok(detail); $("tt-result").textContent = "Linked TikTok account to brand."; }
      catch (e) { $("tt-result").textContent = e.message; button.disabled = false; }
    }));
  } catch (e) { $("tt-result").textContent = e.message; }
}

function openSettings(tab) {
  profile.open = false;
  pendingHarness = defaultHarness;
  pendingModel = defaultModel;
  $("settings-status").textContent = "";
  $("settings").showModal();
  settingsTab(tab);
  if (!accountRestricted) renderDefaults();
}
let usageRequest;
let usageFetchedAt = 0;
function codexUsage() {
  if (!usageRequest || Date.now() - usageFetchedAt > 60_000) {
    usageFetchedAt = Date.now();
    usageRequest = api("GET", "/api/harnesses/codex/usage").catch((error) => {
      usageRequest = null;
      throw error;
    });
  }
  return usageRequest;
}
profile.addEventListener("toggle", async () => {
  const item = $("profile-usage");
  if (!profile.open || item.hidden) return;
  try {
    if(enforcedActions){item.textContent="Usage";return;}
    const weekly = (await codexUsage()).find((window) => window.windowDurationMins === 10080);
    item.textContent = weekly ? `Weekly usage · ${weekly.usedPercent}% used` : "Usage";
  } catch { item.textContent = "Usage"; }
});

async function loadUsage() {
  const panel = $("usage-panel");
  if(enforcedActions){
    panel.textContent="Loading connected AI usage…";
    try{const state=await api("GET","/api/ai");panel.innerHTML=state.connections.map(c=>{
      const windows=c.usage?.rateLimits ? Object.values(c.usage.rateLimits).filter(w=>w&&typeof w==="object"&&typeof w.usedPercent==="number") : [];
      const quota=windows.map(w=>`<p>${Math.round(w.windowDurationMins/60*10)/10}h limit: ${Math.round(w.usedPercent)}% used${w.resetsAt ? ` · resets ${esc(new Date(w.resetsAt*1000).toLocaleString())}` : ""}</p>`).join("");
      const tokens=Object.entries(state.tokens||{}).filter(([id])=>id.startsWith(`${c.id}/`)).map(([id,u])=>`<p>${esc(aiModelName(id))}: ${(u.input||0).toLocaleString()} input / ${(u.output||0).toLocaleString()} output tokens</p>`).join("");
      const limits=c.usage?.rate_limit_info;const observed=limits ? `<p>Last reported account limit: ${esc(limits.status||"unknown")}${limits.resetsAt ? ` · resets ${esc(new Date(limits.resetsAt*1000).toLocaleString())}` : ""}</p>` : "";
      return `<div class="usage-row"><b>${esc(c.name)}</b>${c.connected ? quota+observed+tokens+(!quota&&!observed ? "<p>Quota percentages are not reported by this connection. Token counts start when ZevBot records usage; provider billing remains authoritative.</p>" : "") : "<p>Not connected</p>"}</div>`;
    }).join("");}catch(e){panel.textContent=e.message;}return;
  }
  panel.textContent = "Loading Codex usage…";
  try {
    const windows = await codexUsage();
    panel.innerHTML = windows.map((window) => {
      const label = window.windowDurationMins === 10080 ? "Weekly usage" : `${window.windowDurationMins / 60}-hour usage`;
      const percent = Math.min(100, Math.max(0, window.usedPercent));
      const reset = window.resetsAt ? new Date(window.resetsAt * 1000).toLocaleString() : "";
      return `<div class="usage-row"><div><b>${esc(label)}</b><span>${percent}% used</span></div><progress value="${percent}" max="100" aria-label="${esc(label)}"></progress>${reset ? `<small>Resets ${esc(reset)}</small>` : ""}</div>`;
    }).join("");
  } catch (error) { panel.textContent = error.message; }
  if (harnesses.includes("claude")) {
    const row = document.createElement("div");
    row.className = "usage-row";
    row.innerHTML = '<b>Claude Code</b><p>Checking usage…</p>';
    panel.append(row);
    try {
      const { report } = await api("GET", "/api/harnesses/claude/usage");
      row.querySelector("p").textContent = report;
    } catch {
      row.querySelector("p").textContent = "No report available. Sign in to Claude Code on the ZevBot server.";
    }
    const link = document.createElement("a");
    link.href = "https://claude.ai/settings/usage";
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    link.textContent = "Open Claude usage";
    row.append(link);
  }
}
$("settings-open").addEventListener("click", () => openSettings("general"));
$("profile-usage").addEventListener("click", () => openSettings("usage"));
$("settings").querySelector("nav").addEventListener("click", (event) => {
  const button = event.target.closest("[data-setting]");
  if (button) settingsTab(button.dataset.setting);
});
$("settings-close").addEventListener("click", () => $("settings").close());
$("defaults-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = event.submitter;
  button.disabled = true;
  try {
    const saved = await api("PATCH", "/api/preferences/default-model", { harness: pendingHarness, model: pendingModel });
    defaultHarness = saved.harness;
    defaultModel = saved.model;
    $("settings-status").textContent = "Defaults saved.";
  } catch (error) { $("settings-status").textContent = error.message; }
  finally { button.disabled = false; }
});

document.addEventListener("click", (event) => {
  document.querySelectorAll(".picker[open]").forEach((p) => { if (!p.contains(event.target)) p.open = false; });
  const option = event.target.closest("[data-picker]");
  if (!option) return;
  const { picker: name, value } = option.dataset;
  const disclosure = option.closest("details");
  disclosure.open = false;
  disclosure.querySelector("summary").focus();
  if (name === "storage-provider") { storageDraft.provider = value; renderStoragePanel(); }
  if (name === "storage-evict") { storageDraft.evictionEnabled = value === "on"; renderStoragePanel(); }
  if (name === "file-permission") savePermission({ fileSharing: value });
  if (name === "replace-permission") savePermission({ fileReplace: value });
  if (name === "delete-permission") savePermission({ fileDelete: value });
  if (name === "shell-permission") savePermission({ codexShell: value });
  for (const key of ["commands", "apps", "database", "browser", "savedLogins", "server"]) {
    if (name === `${key}-permission`) savePermission({ [key]: value });
  }
  if (name === "effort") patchBot({ effort: value || null });
  if (name === "bot-model") patchBot({ model: value || null, effort: null });
  if (name === "bot-harness") patchBot({ harness: value, model: null, effort: null });
  if (name === "bot-engine") {
    selectedBotEngine[activeId] = value;
    if (value && value !== "all") {
      modelsFor(bot(activeId)?.harness || "pi").then((list) => {
        const match = list.find((m) => m.id.startsWith(value + "/"));
        if (match) patchBot({ model: match.id, effort: null });
        else renderModelBar();
      });
    } else {
      renderModelBar();
    }
  }
  if (name === "default-harness") {
    pendingHarness = value;
    pendingModel = null;
  }
  if (name === "default-model") pendingModel = value || null;
  if (name.startsWith("default-")) renderDefaults();
});
document.addEventListener("keydown", (event) => {
  const disclosure = event.target.closest(".picker[open]");
  if (event.key !== "Escape" || !disclosure) return;
  disclosure.open = false;
  disclosure.querySelector("summary").focus();
  event.preventDefault();
}, true);

// The rail scrolls on short screens. Keep its labels outside the scrollport.
(() => {
  const rail = $("sidebar");
  const tip = document.createElement("div");
  tip.className = "rail-tooltip";
  tip.setAttribute("aria-hidden", "true");
  tip.hidden = true;
  document.body.append(tip);
  const hide = () => { tip.hidden = true; };
  for (const item of rail.querySelectorAll(".rail-btn[data-tip], summary[data-tip]")) {
    function show() {
      if (isPhone()) return;
      const rect = item.getBoundingClientRect();
      tip.textContent = item.dataset.tip;
      tip.hidden = false;
      tip.style.left = Math.min(rect.right + 10, innerWidth - tip.offsetWidth - 8) + "px";
      tip.style.top = Math.max(6, Math.min(rect.top + (rect.height - tip.offsetHeight) / 2, innerHeight - tip.offsetHeight - 6)) + "px";
    }
    item.addEventListener("mouseenter", show);
    item.addEventListener("focus", () => { if (item.matches(":focus-visible")) show(); });
    item.addEventListener("mouseleave", hide);
    item.addEventListener("blur", hide);
    item.addEventListener("click", hide);
  }
  rail.addEventListener("scroll", hide, true);
  window.addEventListener("resize", hide);
  document.addEventListener("keydown", event => { if (event.key === "Escape") hide(); });
})();

const sidebarToggle = $("sidebar-toggle");
const appEl = document.querySelector(".app");
function applyLayout() {
  hidePreview();
  if (!isPhone()) appEl.classList.remove("chat-open");
}
applyLayout();
if (isPhone()) history.replaceState({ ...history.state, zev: "list" }, "");
phoneQuery.addEventListener("change", () => {
  // A chat that was on screen stays on screen across the change.
  const showing = !!activeId && (isPhone() ? true : appEl.classList.contains("chat-open"));
  applyLayout();
  if (isPhone() && showing) appEl.classList.add("chat-open");
  if (!isPhone() && !activeId && bots.length) open(primary()?.id);
  else render(true);
});
sidebarToggle.addEventListener("click", goBack);

const chatVisible = () => !isPhone() || appEl.classList.contains("chat-open");
// Opens a chat: on a phone it slides in over the list, as a step the Back button undoes.
function openChat(id) {
  if (!bot(id)) return;
  if (!isPhone()) return open(id);
  const shown = appEl.classList.contains("chat-open");
  const state = { zev: "chat", bot: id };
  if (history.state?.zev === "chat") history.replaceState(state, "");
  else if (history.state?.zev !== "panel") history.pushState(state, "");
  const opening = open(id);
  // The chat is drawn first, then slides in on the next frame, so the slide never stutters.
  if (!shown) requestAnimationFrame(() => { appEl.classList.add("chat-open"); markRead(); renderSidebar(); });
  return opening;
}
function hideChat() {
  if (!appEl.classList.contains("chat-open")) return;
  closePanels();
  closeMsgSheet();
  if (appEl.contains(document.activeElement)) document.activeElement.blur();
  appEl.classList.remove("chat-open");
  renderSidebar();
}
function goBack() {
  if (history.state?.zev === "chat") history.back();
  else hideChat();
}
// The phone's Back (gesture, button or browser) steps back: panel, then chat, then the list.
window.addEventListener("popstate", (event) => {
  if (!isPhone()) return;
  const state = event.state || {};
  if (state.zev !== "panel") closePanels();
  if (state.zev === "chat" && bot(state.bot)) {
    if (!appEl.classList.contains("chat-open") || activeId !== state.bot) openChatFromHistory(state.bot);
  } else if (state.zev !== "panel") hideChat();
});
function openChatFromHistory(id) {
  open(id);
  requestAnimationFrame(() => { appEl.classList.add("chat-open"); markRead(); renderSidebar(); });
}
// A side panel (details or the screen) on a phone is one more Back step.
function pushPanel() {
  if (isPhone() && history.state?.zev === "chat") history.pushState({ zev: "panel", bot: activeId }, "");
}
function settlePanels() {
  setTimeout(() => {
    if (isPhone() && history.state?.zev === "panel" && !details.open && $("screen").hidden) history.back();
  });
}
function closePanels() {
  if (details.open) { details.open = false; renderDetails(); }
  if (!$("screen").hidden) closeScreen();
  closeViewer();
}

// Live screen: the Bot's own desktop, streamed by voxl. View only until you take over.
let screenTimer = null;
const grip = $("screen-resize");
function screenWidth(width) {
  const max = Math.max(320, innerWidth - 490);
  width = Math.round(Math.min(max, Math.max(320, width || innerWidth * .46)));
  $("screen").style.setProperty("--panel-width", width + "px");
  grip.setAttribute("aria-valuemin", 320);
  grip.setAttribute("aria-valuemax", max);
  grip.setAttribute("aria-valuenow", width);
}
function restoreWidth() { screenWidth(Number(localStorage.getItem("zev.screenWidth"))); }
restoreWidth();
window.addEventListener("resize", restoreWidth);
grip.onpointerdown = e => { grip.setPointerCapture(e.pointerId); };
grip.onpointermove = e => {
  if (grip.hasPointerCapture(e.pointerId)) screenWidth($("screen").getBoundingClientRect().right - e.clientX);
};
grip.onlostpointercapture = () => localStorage.setItem("zev.screenWidth", grip.getAttribute("aria-valuenow"));
grip.onkeydown = e => {
  if (["ArrowRight","ArrowLeft"].includes(e.key)) {
    e.preventDefault();
    screenWidth($("screen").offsetWidth + (e.key === "ArrowLeft" ? 32 : -32));
    grip.onlostpointercapture();
  }
};
// Side panels (bot details, team work, the file viewer) can be dragged wider or narrower from
// their left edge; each remembers its own width.
function resizablePanel(panel, key, fallback) {
  if (!panel || panel.querySelector(":scope > .panel-grip")) return;
  const grip = document.createElement("div");
  grip.className = "panel-grip";
  grip.setAttribute("role", "separator");
  grip.setAttribute("aria-orientation", "vertical");
  grip.setAttribute("aria-label", "Panel width");
  grip.tabIndex = 0;
  panel.prepend(grip);
  const set = (width) => {
    const max = Math.max(300, innerWidth - 520);
    width = Math.round(Math.min(max, Math.max(300, width || fallback)));
    panel.style.setProperty("--panel-width", width + "px");
    grip.setAttribute("aria-valuemin", 300);
    grip.setAttribute("aria-valuemax", max);
    grip.setAttribute("aria-valuenow", width);
  };
  const save = () => { try { localStorage.setItem(key, grip.getAttribute("aria-valuenow")); } catch {} };
  set(Number(localStorage.getItem(key)));
  window.addEventListener("resize", () => set(Number(localStorage.getItem(key))));
  grip.onpointerdown = (e) => { e.preventDefault(); grip.setPointerCapture(e.pointerId); document.body.classList.add("resizing"); };
  grip.onpointermove = (e) => { if (grip.hasPointerCapture(e.pointerId)) set(panel.getBoundingClientRect().right - e.clientX); };
  grip.onlostpointercapture = () => { document.body.classList.remove("resizing"); save(); };
  grip.onkeydown = (e) => {
    if (!["ArrowRight", "ArrowLeft"].includes(e.key)) return;
    e.preventDefault();
    set(panel.offsetWidth + (e.key === "ArrowLeft" ? 32 : -32));
    save();
  };
  // A panel redrawn from scratch keeps its grip.
  new MutationObserver(() => { if (!panel.contains(grip)) panel.prepend(grip); }).observe(panel, { childList: true });
}
resizablePanel($("details"), "zev.detailsWidth", 400);
resizablePanel($("work"), "zev.workWidth", 340);
resizablePanel($("viewer"), "zev.viewerWidth", Math.round(innerWidth * .42));

// The file viewer: a PDF in the browser's own viewer; text, Markdown and tables as safe text.
let viewerAt = 0;
function closeViewer() {
  const panel = $("viewer");
  if (!panel || panel.hidden) return;
  panel.hidden = true;
  viewerAt++;
  $("viewer-body").replaceChildren();
}
async function openViewer(url, name) {
  const panel = $("viewer"), body = $("viewer-body");
  if (details.open) closeDetails();
  if (!$("screen").hidden) closeScreen();
  if (panel.hidden) pushPanel();
  panel.hidden = false;
  const at = ++viewerAt;
  const ext = (name.split(".").pop() || "").toLowerCase();
  $("viewer-title").textContent = name;
  $("viewer-kind").textContent = ext.slice(0, 4).toUpperCase();
  $("viewer-download").href = url;
  $("viewer-download").download = name;
  $("viewer-newtab").href = ext === "pdf" ? `${url}?inline=true` : url;
  $("viewer-newtab").hidden = ext !== "pdf";
  if (ext === "pdf") {
    const frame = document.createElement("iframe");
    frame.title = name;
    frame.src = `${url}?inline=true`;
    body.replaceChildren(frame);
    return;
  }
  body.innerHTML = '<div class="viewer-note">Opening…</div>';
  try {
    const response = await fetch(url, { credentials: "same-origin" });
    if (!response.ok) throw new Error(response.status === 404 ? "This file is no longer there." : "Couldn't open this file.");
    const size = Number(response.headers.get("content-length") || 0);
    if (size > 3_000_000) throw new Error("This file is too big to show here. Download it instead.");
    let text = await response.text();
    if (at !== viewerAt) return;
    if (text.length > 600_000) text = text.slice(0, 600_000) + "\n\n…";
    if (/^(md|markdown)$/.test(ext)) {
      body.innerHTML = `<div class="viewer-md bubble">${md(text.replace(/```zev-card/g, "```text"))}</div>`;
    } else if (/^(csv|tsv)$/.test(ext)) {
      const rows = text.split(/\r?\n/).filter((line) => line.trim()).slice(0, 2000).map((line) => line.split(ext === "tsv" ? "\t" : /,(?=(?:[^"]*"[^"]*")*[^"]*$)/).map((cell) => cell.replace(/^"|"$/g, "").replace(/""/g, '"')));
      body.innerHTML = rows.length ? `<table><thead><tr>${rows[0].map((c) => `<th>${esc(c)}</th>`).join("")}</tr></thead><tbody>${rows.slice(1).map((r) => `<tr>${r.map((c) => `<td>${esc(c)}</td>`).join("")}</tr>`).join("")}</tbody></table>` : '<div class="viewer-note">This file is empty.</div>';
    } else {
      const pre = document.createElement("pre");
      pre.textContent = text || "This file is empty.";
      body.replaceChildren(pre);
    }
  } catch (error) {
    if (at === viewerAt) body.innerHTML = `<div class="viewer-note">${esc(error.message || "Couldn't open this file.")}</div>`;
  }
}
document.addEventListener("click", (event) => {
  const link = event.target.closest("[data-open-file]");
  if (!link || event.metaKey || event.ctrlKey || event.shiftKey) return;
  event.preventDefault();
  openViewer(link.dataset.openFile, link.dataset.name || "File");
});
$("viewer-close").addEventListener("click", () => { if (isPhone() && history.state?.zev === "panel") history.back(); else closeViewer(); });
document.addEventListener("keydown", (event) => { if (event.key === "Escape" && !$("viewer").hidden && !document.querySelector("dialog[open]")) closeViewer(); });

// A bot's report (ADR 0056): a card in the chat; it opens over the whole window with a line to
// write to the bot at the bottom. The page is drawn in a frame without rights of its own.
const REPORT_ICON = '<svg class="report-icon" viewBox="0 0 40 48" aria-hidden="true"><rect x=".5" y=".5" width="39" height="47" rx="8"/><path d="M8 11h24M8 19h12" stroke="#8b8b8b"/><path d="M9 40v-6M17 40v-10" stroke="#0aac23"/><path d="M25 40V27" stroke="#e76624"/><path d="M32 40V22" stroke="#338ced"/></svg>';
function reportCard(r) {
  const list = r.contents || [];
  return `<button type="button" class="report-card" data-report="${esc(r.id)}">
    <span class="report-peek"><b>${esc(r.title)}</b>${r.intro ? `<span>${esc(r.intro.replace(/[*`]/g, ""))}</span>` : ""}
      ${list.length > 1 ? `<span class="report-toc"><small>On this page</small>${list.map((t, i) => `<span${i ? "" : ' class="on"'}>${esc(t)}</span>`).join("")}</span>` : ""}</span>
    <span class="report-foot">${REPORT_ICON}<span><b>${esc(r.title)}</b><small>Report</small></span></span></button>`;
}
let reportOpen = null; // { id, botId, msg, section, picked, since }
const reportTheme = () => document.documentElement.dataset.theme === "light" ? "light" : "dark";
function loadReport() {
  $("report-frame").src = `/report/${reportOpen.id}?theme=${reportTheme()}`;
}
async function openReport(id) {
  const m = Object.values(messages).flat().find((x) => x.shown?.report?.id === id);
  let title = m?.shown.report.title, botId = m?.botId;
  if (!m) { try { const r = await api("GET", `/api/reports/${id}`); title = r.title; botId = activeId; } catch (error) { return void alert(error.message); } }
  reportOpen = { id, botId, msg: m?.id, section: "", picked: "", quote: "", since: Date.now() };
  $("report-title").textContent = title;
  $("report-pin").hidden = !m;
  $("report-say").value = "";
  $("report-say").placeholder = `Message ${bot(botId)?.name || "the bot"}`;
  loadReport();
  renderReportQuote();
  renderReportBar();
  if (!$("report-view").open) $("report-view").showModal();
}
function renderReportQuote() {
  $("report-quote").hidden = !reportOpen?.quote;
  $("report-quote").querySelector("span").textContent = reportOpen?.quote || "";
}
// What the bot does or says since the report was opened, above the line to write in.
function renderReportBar() {
  if (!reportOpen || !$("report-view").open) return;
  const b = bot(reportOpen.botId);
  const said = (messages[reportOpen.botId] || []).filter((m) => m.role === "bot" && m.at >= reportOpen.since).at(-1);
  const m = (messages[reportOpen.botId] || []).find((x) => x.id === reportOpen.msg);
  $("report-pin").classList.toggle("on", !!m?.pinned);
  $("report-pin").setAttribute("aria-pressed", String(!!m?.pinned));
  const line = b?.working ? workLabel(b) : said ? wordsOf(said).replace(/[*_`#>]/g, "").replace(/\s+/g, " ") : "";
  $("report-status").hidden = !line;
  $("report-status").innerHTML = line ? `${botAvatar(b, 20)}<span>${esc(line)}</span>` : "";
}
document.addEventListener("click", (event) => {
  const card = event.target.closest("[data-report], a.report-link");
  if (!card) return;
  event.preventDefault();
  if (sheet.open) closeMsgSheet();
  openReport(card.dataset.report || card.getAttribute("href").split("/").pop());
});
addEventListener("message", (event) => {
  const d = event.data;
  if (!reportOpen || event.source !== $("report-frame").contentWindow || d?.zevReport !== reportOpen.id) return;
  if (d.type === "section") reportOpen.section = String(d.title || "");
  if (d.type === "selection") reportOpen.picked = String(d.text || "").slice(0, 400);
  if (d.type === "close") $("report-view").close();
});
// A comment is about the selected words, or the section on screen.
$("report-comment").addEventListener("click", () => {
  reportOpen.quote = reportOpen.picked || reportOpen.section || "";
  renderReportQuote();
  $("report-say").focus();
});
$("report-quote").querySelector("button").addEventListener("click", () => { reportOpen.quote = ""; renderReportQuote(); });
$("report-pin").addEventListener("click", async () => {
  const m = (messages[reportOpen.botId] || []).find((x) => x.id === reportOpen.msg);
  if (!m) return;
  try { await saveMessage(m, "pin", { pinned: !m.pinned }); renderReportBar(); } catch (error) { alert(error.message); }
});
$("report-share").addEventListener("click", () => { $("report-menu").hidden = !$("report-menu").hidden; });
$("report-menu").addEventListener("click", async (event) => {
  const act = event.target.closest("[data-share]")?.dataset.share;
  if (!act) return;
  if (act === "link") {
    const button = event.target.closest("button"), ok = await copyText(`${location.origin}/report/${reportOpen.id}`);
    button.textContent = ok ? "Copied" : "Copy failed";
    setTimeout(() => { button.textContent = "Copy link"; $("report-menu").hidden = true; }, 900);
    return;
  }
  const a = document.createElement("a");
  a.href = `/report/${reportOpen.id}?download=true`;
  a.download = "";
  a.click();
  $("report-menu").hidden = true;
});
$("report-view").addEventListener("click", (event) => { if (!event.target.closest("#report-menu, #report-share")) $("report-menu").hidden = true; });
$("report-view").addEventListener("close", () => { reportOpen = null; $("report-frame").src = "about:blank"; $("report-menu").hidden = true; });
$("report-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const input = $("report-say"), text = input.value.trim(), send = $("report-send");
  if (!text || send.disabled) return;
  const about = `> **Report: ${$("report-title").textContent}**${reportOpen.quote ? `\n> ${reportOpen.quote.replace(/\s+/g, " ")}` : ""}`;
  send.disabled = true;
  try {
    await api("POST", `/api/bots/${reportOpen.botId}/messages`, { text: `${about}\n\n${text}` });
    input.value = "";
    reportOpen.quote = "";
    reportOpen.since = Date.now();
    renderReportQuote();
  } catch (error) { alert(error.message); } finally { send.disabled = false; }
});

$("screen-files").onclick = async () => {
  const panel = $("screen-storage"), id = activeId;
  panel.hidden = !panel.hidden;
  $("screen-files").setAttribute("aria-expanded", !panel.hidden);
  if (panel.hidden) return;
  panel.textContent = "Loading…";
  try {
    const path = `/api/bots/${id}/browser-files`;
    const files = await api("GET",path);
    if (activeId !== id || panel.hidden) return;
    panel.innerHTML = '<button type="button" class="zev-btn">Shared library ↗</button>' +
      ["downloads","screenshots"].map(kind => `<h4>/outputs/${kind}</h4>` +
        (files.filter(f => f.kind === kind).map(f => `<a download href="${path}/${kind}/${encodeURIComponent(f.name)}"><span>${esc(f.name)}</span> ${sizeText(f.size)} ↓</a>`).join("") || "No files")).join("");
    panel.querySelector("button").onclick = () => { details.tab = "library"; openDetails(); };
  } catch (e) { if (id === activeId) panel.textContent = e.message; }
};
// Either the bot has the mouse and the owner looks on, or the other way round.
function setTakeover(mine) {
  const button = $("screen-take");
  button.textContent = mine ? "Give back" : "Take over";
  button.classList.toggle("on", mine);
  $("screen").classList.toggle("mine", mine);
  $("screen-shield").hidden = mine;
  screenState();
}
function screenState() {
  const b = bot(activeId), at = $("screen-state");
  if (!b || $("screen").hidden) return;
  at.textContent = !$("screen-msg").hidden ? "Not connected" : !$("screen-shield").hidden
    ? (b.working ? "Bot is working" : "Watching") : "You are in control";
}
async function loadScreen() {
  const id = activeId, b = bot(id);
  $("screen-title").textContent = isPhone() ? b?.name || "Bot" : `${b?.name || "Bot"}'s computer`;
  $("screen-face").innerHTML = b ? botAvatar(b, 30) : "";
  const frame = $("screen-frame");
  try {
    const { url, size } = await api("GET", `/api/bots/${id}/screen`); // also keeps it running while you watch
    if (id !== activeId || $("screen").hidden) return;
    const [w,h] = (size || "").split("x").map(Number);
    if (w && h) frame.style.setProperty("--ratio", w/h);
    $("screen-msg").hidden = true;
    if (frame.dataset.url !== url) { frame.dataset.url = url; frame.src = url; setTakeover(false); }
  } catch (err) {
    if (id !== activeId || $("screen").hidden) return;
    frame.removeAttribute("src"); delete frame.dataset.url;
    $("screen-msg").innerHTML = `<div><p>${esc(err.message)}</p><button type="button" class="screen-take" id="screen-retry">Try again</button></div>`;
    $("screen-msg").hidden = false;
  }
  screenState();
}
// A short notice at the bottom of the window; it leaves by itself.
let toastTimer = 0;
function showToast(text) {
  let el = $("app-toast");
  if (!el) { el = document.createElement("div"); el.id = "app-toast"; el.setAttribute("role", "status"); }
  (document.fullscreenElement || document.body).append(el);
  el.textContent = text;
  el.classList.add("on");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove("on"), 3500);
}
// The bot's browser tabs and address bar, for the owner: they work while the bot rests, too.
let screenTabs = [], browserBusy = false;
async function browserDo(action, extra = {}) {
  const id = activeId;
  if (browserBusy && action === "list") return;
  browserBusy = true;
  $("screen-nav").classList.toggle("busy", action !== "list");
  try {
    const { tabs } = await api("POST", `/api/bots/${id}/browser`, { action, ...extra });
    if (id !== activeId || $("screen").hidden) return;
    screenTabs = tabs || [];
    drawTabs();
  } catch (err) {
    if (action !== "list" && action !== "start" && id === activeId) showToast(err.message);
  } finally { browserBusy = false; $("screen-nav").classList.remove("busy"); }
}
const tabHost = (url) => { try { return new URL(url).host.replace(/^www\./, ""); } catch { return ""; } };
function drawTabs() {
  const strip = $("screen-tabs"), input = $("screen-url");
  $("screen-nav").hidden = strip.hidden = false;
  const html = screenTabs.map((t) => `<span class="screen-tab${t.active ? " on" : ""}"><button type="button" role="tab" aria-selected="${!!t.active}" data-btab="${t.index}" title="${esc(t.title || t.url)}">${esc(t.title || tabHost(t.url) || "New tab")}</button><button type="button" data-close-tab="${t.index}" aria-label="Close tab">${CLOSE_ICON}</button></span>`).join("")
    + '<button type="button" class="screen-ico screen-new" data-browser="new" title="New tab" aria-label="New tab"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg></button>';
  if (strip.dataset.html !== html) { strip.innerHTML = html; strip.dataset.html = html; }
  if (document.activeElement !== input) {
    const url = screenTabs.find((t) => t.active)?.url || "";
    input.value = /^https?:/.test(url) ? url.replace(/^https?:\/\/(www\.)?/, "").replace(/\/$/, "") : "";
  }
}
// Using the tabs or the address bar is taking over: the page then takes clicks and keys at once.
function ownerBrowser(action, extra) { setTakeover(true); return browserDo(action, extra); }
$("screen-nav").addEventListener("submit", (e) => {
  e.preventDefault();
  const url = $("screen-url").value.trim();
  if (!url) return;
  const typed = urlTyped === $("screen-url").value;
  urlTyped = null;
  $("screen-url").blur();
  if (!typed) return void ownerBrowser("go", { url });
  screenKey("Enter", "Enter"); // it already reads there
  setTimeout(() => browserDo("list"), 1200);
});
// The address bar is live: each letter also goes into the browser's own bar, which answers with
// its suggestions. Anything but adding at the end types it all again, as the browser may have
// completed the address itself.
let urlTyped = null;
function screenKbd() {
  try { return $("screen-msg").hidden ? $("screen-frame").contentDocument.getElementById("kbd") : null; } catch { return null; }
}
function screenKey(key, code, ctrlKey = false) {
  const kbd = screenKbd(), view = $("screen-frame").contentWindow;
  if (!kbd) return;
  const send = (type, k, c, ctrl) => kbd.dispatchEvent(new view.KeyboardEvent(type, { key: k, code: c, ctrlKey: ctrl, bubbles: true, cancelable: true }));
  if (ctrlKey) send("keydown", "Control", "ControlLeft", true);
  send("keydown", key, code, ctrlKey);
  send("keyup", key, code, ctrlKey);
  if (ctrlKey) send("keyup", "Control", "ControlLeft", false);
}
$("screen-url").addEventListener("input", (e) => {
  const kbd = screenKbd(), now = e.target.value, before = urlTyped;
  if (!kbd || now === before) return;
  setTakeover(true);
  let text = now;
  if (before !== null && now.startsWith(before)) text = now.slice(before.length);
  else screenKey("l", "KeyL", true);
  if (text) kbd.dispatchEvent(new ($("screen-frame").contentWindow.CompositionEvent)("compositionend", { data: text }));
  else screenKey("Backspace", "Backspace");
  urlTyped = now;
});
$("screen-url").addEventListener("blur", () => {
  if (urlTyped === null) return;
  urlTyped = null; // left without Enter: the browser's bar shows its page's address again
  screenKey("Escape", "Escape");
  screenKey("Escape", "Escape");
});
$("screen-url").addEventListener("focus", (e) => { e.target.value = screenTabs.find((t) => t.active && /^https?:/.test(t.url))?.url || e.target.value; e.target.select(); });
$("screen").addEventListener("click", (e) => {
  const at = (key) => e.target.closest(`[data-${key}]`);
  if (at("browser")) return void ownerBrowser(at("browser").dataset.browser);
  if (at("close-tab")) return void ownerBrowser("close", { index: Number(at("close-tab").dataset.closeTab) });
  if (at("btab")) return void ownerBrowser("tab", { index: Number(at("btab").dataset.btab) });
  if (e.target.closest("#screen-retry")) { loadScreen(); browserDo("start"); }
});
// Full screen; on a phone it turns to landscape, where a desktop page is readable.
$("screen-full").addEventListener("click", async () => {
  const el = $("screen");
  if (document.fullscreenElement) return void document.exitFullscreen();
  if (!el.requestFullscreen) return void el.classList.toggle("filled");
  try { await el.requestFullscreen(); if (isPhone()) await screen.orientation?.lock?.("landscape"); } catch { /* not allowed here */ }
});
// A preview a bot started lives inside its computer, so its link opens there, full screen.
const isPreview = (url) => { try { return new URL(url).hostname.endsWith(".zev-preview.invalid"); } catch { return false; } };
document.addEventListener("click", (event) => {
  const link = event.target.closest("a[href]");
  if (!link || !isPreview(link.href)) return;
  event.preventDefault();
  event.stopPropagation();
  openPreview(link.href);
}, true);
async function openPreview(url) {
  if ($("screen").hidden) openScreen(false);
  $("screen").classList.add("filled");
  await ownerBrowser("go", { url });
}
let browserProfilesState = { active: "default", profiles: [] };
async function loadBrowserProfiles() {
  const chip = $("screen-profile");
  try {
    const data = await api("GET", "/api/browser/profiles");
    browserProfilesState = data;
    const active = activeProfile();
    chip.title = active ? `Browser profile: ${active.name}` : "Browser profile";
    chip.hidden = false;
    renderProfilesPanel();
  } catch { chip.hidden = true; }
}
const activeProfile = () => (browserProfilesState.profiles || []).find((p) => p.active || p.id === browserProfilesState.active);

// One small menu under the button that opened it: the profiles, or the bookmarks.
function screenMenu(button, items) {
  const menu = $("screen-menu");
  closeScreenMenu();
  menu.innerHTML = items.map((item, i) => `<div class="screen-menu-row"><button type="button" role="menuitem" data-item="${i}"${item.on ? ' class="on"' : ""}><b>${esc(item.label)}</b>${item.sub ? `<small>${esc(item.sub)}</small>` : ""}</button>${item.remove ? `<button type="button" class="screen-ico" data-remove-item="${i}" title="Remove" aria-label="Remove ${esc(item.label)}">${CLOSE_ICON}</button>` : ""}</div>`).join("");
  menu.onclick = (e) => {
    const go = e.target.closest("[data-item]"), gone = e.target.closest("[data-remove-item]");
    if (go) { closeScreenMenu(); items[go.dataset.item].run?.(); }
    if (gone) items[gone.dataset.removeItem].remove();
  };
  const box = $("screen").getBoundingClientRect(), at = button.getBoundingClientRect();
  menu.hidden = false;
  menu.style.top = `${at.bottom - box.top + 6}px`;
  menu.style.right = `${Math.max(8, Math.min(box.right - at.right, box.width - menu.offsetWidth - 8))}px`;
  button.setAttribute("aria-expanded", true);
  menu.dataset.for = button.id;
}
function closeScreenMenu() {
  $("screen-menu").hidden = true;
  $(`${$("screen-menu").dataset.for || "screen-marks"}`).setAttribute("aria-expanded", false);
}
document.addEventListener("pointerdown", (e) => {
  if (!$("screen-menu").hidden && !e.target.closest("#screen-menu, #screen-marks, #screen-profile")) closeScreenMenu();
});
// The live picture is a page of its own, so a click there only shows as this one losing focus.
window.addEventListener("blur", () => { if (!$("screen-menu").hidden) closeScreenMenu(); });
$("screen").addEventListener("keydown", (e) => { if (e.key === "Escape" && !$("screen-menu").hidden) { e.stopPropagation(); closeScreenMenu(); } });

async function openBookmarks() {
  const { bookmarks } = await api("GET", "/api/browser/bookmarks");
  const page = screenTabs.find((t) => t.active && /^https?:/.test(t.url));
  const saved = page && bookmarks.find((b) => b.url === page.url);
  const drop = (b) => api("DELETE", `/api/browser/bookmarks/${encodeURIComponent(b.id)}`).then(openBookmarks).catch((e) => showToast(e.message));
  screenMenu($("screen-marks"), [
    ...(page ? [{
      label: saved ? "Remove this page" : "Bookmark this page", sub: saved ? "" : page.title,
      run: () => (saved ? drop(saved) : api("POST", "/api/browser/bookmarks", { url: page.url, title: page.title }).then(() => showToast("Bookmarked")).catch((e) => showToast(e.message))),
    }] : []),
    ...(bookmarks.length ? bookmarks.map((b) => ({ label: b.title, sub: tabHost(b.url), on: b === saved, run: () => ownerBrowser("go", { url: b.url }), remove: () => drop(b) })) : [{ label: "No bookmarks yet" }]),
  ]);
}
$("screen-marks").onclick = () => ($("screen-menu").hidden || $("screen-menu").dataset.for !== "screen-marks" ? openBookmarks().catch((e) => showToast(e.message)) : closeScreenMenu());

function renderProfilesPanel() {
  const panel = $("screen-profiles-panel");
  if (!panel || panel.hidden) return;
  const list = browserProfilesState.profiles || [];
  const rows = list.map((p) => {
    const sub = [p.accounts, p.description].filter(Boolean).join(" · ");
    const delBtn = (!p.isDefault && !p.active)
      ? `<button type="button" class="screen-take sp-del" data-id="${esc(p.id)}">Remove</button>`
      : "";
    const useBtn = !p.active
      ? `<button type="button" class="screen-take sp-use" data-id="${esc(p.id)}">Use</button>`
      : `<span class="sp-on">In use</span>`;
    return `<div class="sp-item ${p.active ? "active" : ""}">
      <div class="sp-meta">
        <div class="sp-name">${esc(p.name)}</div>
        ${sub ? `<div class="sp-desc">${esc(sub)}</div>` : ""}
      </div>
      <div class="sp-btns">${useBtn}${delBtn}</div>
    </div>`;
  }).join("");
  panel.innerHTML = `
    <div class="sp-head"><b>Browser profiles</b><small>Each keeps its own sign-ins.</small></div>
    <div class="sp-list">${rows}</div>
    <form class="sp-form" id="sp-create-form">
      <input id="sp-name" placeholder="New profile name" required />
      <input id="sp-accounts" placeholder="Signed-in accounts (e.g. name@example.com)" />
      <input id="sp-desc" placeholder="What it is for" />
      <div class="sp-actions">
        <button type="submit" class="screen-take on">Add profile</button>
      </div>
    </form>`;
  panel.querySelectorAll(".sp-use").forEach((btn) => {
    btn.onclick = () => switchBrowserProfile(btn.dataset.id, true);
  });
  panel.querySelectorAll(".sp-del").forEach((btn) => {
    btn.onclick = async () => {
      try {
        await api("DELETE", `/api/browser/profiles/${encodeURIComponent(btn.dataset.id)}`);
        await loadBrowserProfiles();
      } catch (err) { alert(err.message); }
    };
  });
  const form = $("sp-create-form");
  if (form) {
    form.onsubmit = async (ev) => {
      ev.preventDefault();
      const name = $("sp-name").value.trim();
      if (!name) return;
      try {
        await api("POST", "/api/browser/profiles", {
          name,
          accounts: $("sp-accounts").value.trim(),
          description: $("sp-desc").value.trim(),
        });
        await loadBrowserProfiles();
      } catch (err) { alert(err.message); }
    };
  }
}
async function switchBrowserProfile(profileId, launch) {
  const chip = $("screen-profile");
  chip.disabled = true;
  showToast("Switching profile…");
  try {
    await api("POST", `/api/browser/profiles/${encodeURIComponent(profileId)}/switch`, {
      launch: !!launch,
      url: "https://www.google.com",
    });
    await loadBrowserProfiles();
    await loadScreen();
    browserDo("list");
  } catch (err) {
    showToast("Could not switch profile: " + err.message);
    await loadBrowserProfiles();
  } finally {
    chip.disabled = false;
  }
}
async function manageProfiles() {
  $("screen-profiles-panel").hidden = false;
  $("screen-storage").hidden = true;
  $("screen-files").setAttribute("aria-expanded", false);
  await loadBrowserProfiles();
}
$("screen-profile").onclick = async () => {
  if (!$("screen-menu").hidden && $("screen-menu").dataset.for === "screen-profile") return closeScreenMenu();
  if (!$("screen-profiles-panel").hidden) return void ($("screen-profiles-panel").hidden = true);
  await loadBrowserProfiles();
  screenMenu($("screen-profile"), [
    ...(browserProfilesState.profiles || []).map((p) => ({ label: p.name, sub: p.accounts, on: p === activeProfile(), run: () => p !== activeProfile() && switchBrowserProfile(p.id, true) })),
    { label: "Add or remove profiles", run: manageProfiles },
  ]);
};

let screenTick = 0;
function openScreen(start = true) {
  if (details.open) closeDetails(); // one right-hand panel at a time
  closeViewer();
  pushPanel();
  $("screen").hidden = false;
  screenTabs = [];
  $("screen-nav").hidden = $("screen-tabs").hidden = true;
  setTakeover(false);
  loadScreen().then(() => { if (start) browserDo("start"); });
  loadBrowserProfiles();
  clearInterval(screenTimer);
  // The tabs follow the bot; the stream itself is only checked once a minute.
  screenTimer = setInterval(() => {
    if (document.hidden) return;
    if (++screenTick % 12 === 0) loadScreen();
    if ($("screen-msg").hidden) browserDo("list");
    screenState();
  }, 5000);
}
function closeScreen() {
  $("screen-storage").hidden = true;
  $("screen-files").setAttribute("aria-expanded", false);
  $("screen-profiles-panel").hidden = true;
  closeScreenMenu();
  $("screen").classList.remove("filled");
  if (document.fullscreenElement === $("screen")) document.exitFullscreen();
  $("screen").hidden = true;
  clearInterval(screenTimer);
  $("screen-frame").removeAttribute("src");
  delete $("screen-frame").dataset.url;
  settlePanels();
}
$("screen-close").addEventListener("click", () => ($("screen").classList.contains("filled") && !isPhone() ? $("screen").classList.remove("filled") : closeScreen()));
$("screen-take").addEventListener("click", () => {
  const watching = !$("screen-shield").hidden;
  setTakeover(watching);
  if (watching) $("screen-frame").focus();
});

// Live updates. One event stream carries messages, approvals and status. It can die
// without an error (a phone app frozen in the background, a network change, a half-open
// connection, a stream that opens but never delivers), so nothing relies on it alone:
// - the server says hello at once and pings a quiet stream every 15 s;
// - while the stream has said nothing for 20 s (8 s for a new one that never said hello), the
//   open chat and the state are polled every 5 s;
// - after 35 s of silence, on coming back into view, focus or online, the stream is replaced;
// - every reconnect, return to view and notification tap refetches the state and the chats.
// There is no refresh button: the page keeps itself current.
const STREAM_STALE_MS = 35000;
const STREAM_QUIET_MS = 20000;
const FALLBACK_POLL_MS = 5000;
const STREAM_HELLO_MS = 8000; // a new stream says hello at once; one that has not by now is not delivering
const live = { stream: null, lastEvent: 0, heard: false, delay: 1000, timer: 0, hiddenAt: 0, build: "", lastPoll: 0 };
const syncing = {}; // botId -> events that arrived while its messages were being fetched

function upsertMessage(list, message) {
  const index = list.findIndex((m) => m.id === message.id);
  if (index !== -1) list[index] = message;
  else if (!list.length || list[list.length - 1].id < message.id) list.push(message);
  else { list.push(message); list.sort((a, b) => a.id - b.id); }
}

const fetching = {}; // botId -> in-flight load; a second fetch must not replace the list with a stale copy

// Loads a chat; messages that arrive during the request are applied on top of it.
async function fetchMessages(id) {
  if (fetching[id]) return fetching[id];
  const pending = syncing[id] = [];
  fetching[id] = (async () => {
    try {
      const list = await api("GET", `/api/bots/${id}/messages`);
      for (const m of pending) upsertMessage(list, m);
      messages[id] = list;
      fetchedAt[id] = Date.now();
    } finally {
      if (syncing[id] === pending) delete syncing[id];
      delete fetching[id];
    }
  })();
  return fetching[id];
}

function handleEvent(e) {
  if (e.type === "resync") { window.dispatchEvent(new CustomEvent("zev:workspace", { detail: { area: "all" } })); return void resync(); }
  // The planner, stats, projects and ads views (workspace.js) redraw themselves.
  if (e.type === "report") { if (reportOpen?.id === e.id) loadReport(); return void refreshChat(e.botId); }
  if (e.type === "workspace") return void window.dispatchEvent(new CustomEvent("zev:workspace", { detail: e }));
  if (e.type === "message") {
    if (!isChatMessage(e.message)) return; // plan records never reach the chat
    const { botId, role } = e.message;
    if (messages[botId]) upsertMessage(messages[botId], e.message);
    syncing[botId]?.push(e.message);
    if (role === "bot") delete drafts[botId]; // the finished reply takes the place of the growing one
    if (e.bot) upsertBot(e.bot);
    else if (bot(e.message.botId) && e.message.role !== "routine" && e.message.role !== "agent") bot(e.message.botId).preview = e.message.text.slice(0, 180);
    if (previewId === e.message.botId) showPreview([...$("bot-list").querySelectorAll(".bot-row")].find((row) => row.dataset.id === previewId));
    if (e.message.botId === activeId) markRead();
  } else if (e.type === "agents") {
    agentsByBot[e.botId] = e.agents || [];
    return void renderAgents();
  } else if (e.type === "delegation") {
    upsertDelegation(e.delegation);
  } else if (e.type === "section") {
    addSection(e.section);
  } else if (e.type === "library") {
    if (details.open && e.botId === activeId) loadLibrary();
    return;
  } else if (e.type === "bot") {
    upsertBot(e.bot);
  } else if (e.type === "me") {
    me = e.me;
    return void renderMe();
  } else if (e.type === "botDeleted") {
    const watched = activeId === e.botId;
    bots = bots.filter(({ id }) => id !== e.botId);
    if (watched && isPhone()) { hideChat(); activeId = null; return void render(true); }
    if (watched) return void open(primary()?.id);
  } else if (e.type === "draft") {
    if (!e.text) delete drafts[e.botId];
    else drafts[e.botId] = e.text;
  } else if (e.type === "status") {
    const b = bot(e.botId);
    if (b) { b.working = e.working; b.status = e.status; b.activity = e.working ? e.activity || "" : ""; }
    // Do not drop the draft here: the saved message may still be in flight, and clearing
    // first is what made a bubble appear, vanish, then come back.
  }
  scheduleRender();
}

// Streamed words arrive many times a second: draw at most once per frame.
let renderFrame = 0;
function scheduleRender() {
  if (renderFrame) return;
  renderFrame = requestAnimationFrame(() => { renderFrame = 0; render(true); });
}

let resyncing = null;
function resync() {
  resyncing ||= load(true).catch(() => {}).finally(() => { resyncing = null; });
  return resyncing;
}

// A page left open across a deploy would run the old code forever; reload it into the new one,
// but never while the owner is typing or has files waiting to send.
let reloadPending = false;
function noteBuild(build) {
  if (!build) return;
  if (!live.build) { live.build = build; return; }
  if (build !== live.build) reloadPending = true;
  reloadIfIdle();
}
function reloadIfIdle() {
  if (!reloadPending) return;
  const typing = $("input").value.trim() || [...attachments.values()].some((files) => files.length);
  if (!typing) location.reload();
}

function connect(refetch = false) {
  clearTimeout(live.timer);
  live.timer = 0;
  live.stream?.close();
  const es = live.stream = new EventSource("/api/events");
  live.lastEvent = Date.now();
  live.heard = false;
  const alive = () => { if (es === live.stream) { live.lastEvent = Date.now(); live.heard = true; } };
  es.addEventListener("ping", alive);
  es.addEventListener("hello", (ev) => {
    if (es !== live.stream) return;
    alive();
    try { noteBuild(JSON.parse(ev.data).build); } catch {}
  });
  es.onmessage = (ev) => {
    if (es !== live.stream) return;
    alive();
    let event;
    try { event = JSON.parse(ev.data); } catch { return; }
    try { handleEvent(event); } catch (error) { console.error("live update", error); resync(); }
  };
  es.onopen = () => {
    if (es !== live.stream) return;
    alive();
    live.delay = 1000;
    if (refetch) resync();
    refetch = true; // the browser's own reconnects refetch too
  };
  // The browser gives up when the stream answers with an error, as during a restart or after
  // the login ended: go to sign-in if the login ended, otherwise retry with a growing delay.
  es.onerror = () => {
    if (es !== live.stream || es.readyState !== EventSource.CLOSED) return;
    live.timer = setTimeout(async () => {
      const res = await fetch("/api/auth/status", { cache: "no-store" }).catch(() => null);
      if (!res || !loginEnded(res)) connect(true);
    }, live.delay);
    live.delay = Math.min(live.delay * 2, 30000);
  };
}

function reconnectIfStale() {
  const es = live.stream;
  if (!es) return;
  const stale = Date.now() - live.lastEvent > STREAM_STALE_MS;
  if (stale || (es.readyState === EventSource.CLOSED && !live.timer)) connect(true);
}

// The safety net: while the stream is quiet for longer than its pings allow, fetch what it
// should have brought. A healthy stream speaks every 15 s, so this costs nothing normally.
async function pollIfQuiet() {
  if (!live.stream || document.visibilityState !== "visible" || resyncing) return;
  const quiet = Date.now() - live.lastEvent > (live.heard ? STREAM_QUIET_MS : STREAM_HELLO_MS);
  if (!quiet || Date.now() - live.lastPoll < FALLBACK_POLL_MS - 500) return;
  live.lastPoll = Date.now();
  await resync();
}
setInterval(() => {
  if (document.visibilityState !== "visible") return;
  reconnectIfStale();
  pollIfQuiet();
  reloadIfIdle();
}, FALLBACK_POLL_MS);

// Back in view: fetch at once (a stream reconnect can take many seconds on a phone) and replace
// a stream that may have frozen with the page.
function returned() {
  if (!live.stream) return;
  resync();
  if (live.hiddenAt && Date.now() - live.hiddenAt > 5000) connect(false);
  else reconnectIfStale();
  live.hiddenAt = 0;
  navigator.serviceWorker?.getRegistration().then((r) => r?.update()).catch(() => {});
}
document.addEventListener("visibilitychange", () => {
  if (!live.stream) return;
  if (document.visibilityState === "hidden") return void (live.hiddenAt = Date.now());
  returned();
});
window.addEventListener("focus", () => { if (live.stream && Date.now() - (fetchedAt[activeId] || 0) > 3000) returned(); });
window.addEventListener("online", () => { if (live.stream) { connect(true); resync(); } });
window.addEventListener("pageshow", (e) => { if (e.persisted && live.stream) { connect(true); resync(); } });

// A notification tap: open that Bot's chat with fresh messages, without reloading the page.
async function openFromNotification(id) {
  if (!live.stream) return;
  await resync();
  if (id && bot(id)) await openChat(id);
  connect(false);
}
navigator.serviceWorker?.addEventListener("message", (event) => {
  if (event.data?.type !== "zev-open") return;
  event.ports[0]?.postMessage("ok");
  openFromNotification(event.data.bot);
});
window.addEventListener("hashchange", () => {
  const target = new URLSearchParams(location.hash.slice(1)).get("bot");
  if (target) openFromNotification(target);
});

async function load(refresh) {
  const [state, handed] = await Promise.all([api("GET", "/api/state"), api("GET", "/api/delegations").catch(() => delegations)]);
  noteBuild(state.build);
  me = state.me;
  harnesses = state.harnesses;
  $("profile-usage").hidden = $("nav-usage").hidden = !(state.enforcedActions || harnesses.includes("codex") || harnesses.includes("claude"));
  defaultHarness = state.defaultHarness;
  defaultModel = state.defaultModel;
  screensAvailable = state.screensAvailable;
  enforcedActions = !!state.enforcedActions;
  $("default-harness-picker").closest(".settings-field").hidden = enforcedActions;
  document.querySelector(".runtime-options").hidden = enforcedActions;
  bots = state.bots;
  sections = state.sections || [];
  delegations = handed;
  if (primary()) localStorage.setItem("zevPrimary", primary().id);
  // A computer opens on ZevBot, the bot the owner talks to most.
  if (!refresh && !isPhone() && primary()) activeId = primary().id;
  if (refresh) await Promise.all(Object.keys(messages).map((id) => fetchMessages(id)));
  // AI-first (ADR 0031): a phone opens on ZevBot's chat; the bot list is the drawer behind it
  // (Back shows it). A workspace link in the address keeps that page instead.
  const wsView = new URLSearchParams(location.hash.slice(1)).get("view");
  if (!refresh && isPhone() && primary() && !chatVisible() && (!wsView || wsView === "chat")) return void openChat(primary().id);
  if (isPhone() && !chatVisible()) return void render(true);
  await open(activeId, refresh, refresh);
}

// Events
const sidebarList = $("bot-list");
sidebarList.addEventListener("click", (event) => {
  if (event.target.closest(".team-toggle")) {
    localStorage.setItem("zevTeam", localStorage.getItem("zevTeam") === "closed" ? "open" : "closed");
    return renderSidebar();
  }
  const actions = event.target.closest("[data-actions]");
  if (actions) return botActions(actions, actions.dataset.actions);
  const row = event.target.closest(".bot-row");
  if (row) {
    hidePreview();
    // A finger that scrolled or slid the list did not mean to open a chat.
    const press = listPress;
    listPress = null;
    if (press && event.pointerType !== "mouse" && (press.moved || Math.abs(sidebarList.scrollTop - press.top) > 2)) return;
    openChat(row.dataset.id);
  }
});
let listPress = null;
sidebarList.addEventListener("pointerdown", (event) => {
  listPress = { x: event.clientX, y: event.clientY, top: sidebarList.scrollTop, moved: false };
});
sidebarList.addEventListener("pointermove", (event) => {
  if (listPress && Math.hypot(event.clientX - listPress.x, event.clientY - listPress.y) > 10) listPress.moved = true;
});
sidebarList.addEventListener("pointercancel", () => { if (listPress) listPress.moved = true; });
sidebarList.addEventListener("contextmenu", (event) => {
  const row = event.target.closest(".bot-row");
  if (!row) return;
  event.preventDefault();
  botActions(row, row.dataset.id, event.clientX || event.clientY ? { x: event.clientX, y: event.clientY } : undefined);
});
sidebarList.addEventListener("keydown", (event) => {
  const row = event.target.closest(".bot-row");
  if (row && (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10"))) {
    event.preventDefault();
    botActions(row, row.dataset.id);
  }
});
sidebarList.addEventListener("pointerover", (event) => {
  const row = event.target.closest(".bot-row");
  if (event.pointerType === "mouse" && row && !row.contains(event.relatedTarget)) showPreview(row);
});
sidebarList.addEventListener("pointerout", (event) => {
  const row = event.target.closest(".bot-row");
  if (row && !row.contains(event.relatedTarget)) hidePreview();
});
sidebarList.addEventListener("focusin", (event) => showPreview(event.target.closest(".bot-row")));
sidebarList.addEventListener("focusout", hidePreview);
sidebarList.addEventListener("scroll", hidePreview);

$("messages").addEventListener("click", (e) => {
  const skip=e.target.closest("[data-skip]");
  if(skip){skip.disabled=true;api("POST",`/api/bots/${activeId}/questions/${skip.dataset.skip}/skip`,{}).catch(error=>{skip.disabled=false;alert(error.message);});return;}
  const approval = e.target.closest("[data-approval]");
  if (approval) {
    const id = activeId;
    for (const button of approval.parentElement.querySelectorAll("button")) button.disabled = true;
    api("POST", `/api/bots/${id}/approvals/${approval.dataset.id}`, { allow: approval.dataset.approval !== "deny", remember: approval.dataset.approval === "remember" })
      .catch((error) => { alert(error.message); renderChat(true); });
    return;
  }
  const cards = e.target.closest("[data-approvals]");
  if (cards) {
    const key = Number(cards.dataset.approvals);
    if (!openApprovals.delete(key)) openApprovals.add(key);
    return void renderChat();
  }
  const peer = e.target.closest("[data-peer]");
  if (peer) return void openMsgSheet(findMessage(peer.dataset.peer));
  const pop = e.target.closest('[data-act="react"], [data-act="more"]');
  if (pop) return void openMsgPop(pop, findMessage(pop.closest(".msg-row").dataset.msg));
  const replyTo = e.target.closest('[data-act="reply"]');
  if (replyTo) {
    const m = findMessage(replyTo.closest(".msg-row").dataset.msg);
    if (m) {
      replies.set(m.botId, { id: m.id, name: senderName(m), text: wordsOf(m) });
      renderReply();
      $("input").focus();
    }
    return;
  }
  if (e.target.closest(".open-screen")) return void openScreen();
  const custom = e.target.closest(".custom-answer");
  if (custom) {
    const m = findMessage(custom.closest(".question").dataset.id);
    if (m) { replies.set(activeId, { ...m, name:bot(activeId)?.name, text:m.question.title }); renderReply(); $("input").focus(); }
    return;
  }
  const button = e.target.closest(".option");
  const id = button && +button.closest(".question").dataset.id;
  const asked = button && messages[activeId]?.find((message) => message.id === id);
  if (!asked || asked.question.picked != null) return;
  const option = +button.dataset.k;
  asked.question.picked = option; // shown at once; the server confirms it
  render(true);
  sendText(asked.question.options[option], { messageId: id, option });
});

// The composer grows with its text; Enter sends and Shift+Enter starts a new line. Touch
// keyboards have no Shift, so there Enter starts a new line and the send button sends.
// A prompt about to wrap gets the whole width: the text box moves up to its own row and the
// buttons go to a row below, before the text reaches a second line.
const measure = document.createElement("canvas").getContext("2d");
let lineWidth = 0;
function fitInput() {
  const input = $("input"), composer = $("composer");
  const text = input.value, tall = composer.classList.contains("tall");
  let grow = false;
  if (text.includes("\n")) grow = true;
  else if (text) {
    if (!tall) lineWidth = input.clientWidth;
    const style = getComputedStyle(input);
    measure.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
    const width = measure.measureText(text).width;
    grow = tall ? width > lineWidth * .7 : width > lineWidth - 18;
  }
  composer.classList.toggle("tall", grow);
  // Past one line the + goes inside the field, at the bottom left, across from the mic and send.
  const plus = $("attach"), tools = composer.querySelector(".field-tools");
  if (grow && plus.parentElement !== tools) tools.prepend(plus);
  else if (!grow && plus.parentElement === tools) composer.insertBefore(plus, $("attach-menu"));
  input.style.height = "";
  input.style.height = `${input.scrollHeight}px`;
  // Measure again once the new layout has settled, so the last line is never cut off.
  requestAnimationFrame(() => {
    input.style.height = "";
    input.style.height = `${input.scrollHeight}px`;
  });
}
$("input").addEventListener("input", fitInput);
// The owner began to write: the server gets this bot's model ready, so its reply comes sooner.
const readied = new Map();
function getReady() {
  if (!activeId || Date.now() - (readied.get(activeId) || 0) < 120000) return;
  readied.set(activeId, Date.now());
  api("POST", `/api/bots/${activeId}/ready`).catch(() => {});
}
$("input").addEventListener("focus", getReady);
$("input").addEventListener("input", getReady);
$("input").addEventListener("keydown", (e) => {
  if (e.key !== "Enter" || e.shiftKey || e.isComposing || matchMedia("(pointer: coarse)").matches) return;
  e.preventDefault();
  $("composer").requestSubmit();
});
$("composer").addEventListener("submit", async (e) => {
  e.preventDefault();
  const text = $("input").value.trim();
  const files = attachments.get(activeId) || [];
  if (!text && !files.length) return;
  if (uploads.get(activeId)?.length) {
    alert("Files are still uploading. Send once they finish.");
    return;
  }
  if (composerSending) return;
  composerSending = true;
  const sendingId = activeId;
  const paths = files.map((file) => JSON.stringify(file.path)).join("\n");
  // A reply carries a short quote of the message it answers, above the owner's own words.
  const reply = replies.get(activeId);
  const answer = reply?.question?.options && !reply.question.handoff && reply.question.picked == null && !reply.question.state ? { messageId: reply.id } : undefined;
  const body = reply && !answer ? [quoteOf(reply), text].filter(Boolean).join("\n\n") : text;
  const accepted = await sendText(paths ? [body, "Attached workspace files:", paths].filter(Boolean).join("\n") : body, answer);
  composerSending = false;
  if (!accepted) return;
  attachments.delete(sendingId);
  composerText.delete(sendingId);
  localStorage.removeItem(composerKey(sendingId));
  replies.delete(sendingId);
  if (activeId === sendingId) {
    $("input").value = "";
    renderAttachments();
    renderReply();
    fitInput();
  }
});

// Message sheet: another Bot's message (or any bubble, held or right-clicked) opens here with
// Reply, Pin and Copy.
const findMessage = (id) => messages[activeId]?.find((m) => m.id === +id);
const COPY_DONE = 1400;
async function copyText(text) {
  try { await navigator.clipboard.writeText(text); return true; }
  catch {
    // Plain-HTTP pages have no clipboard API: fall back to a hidden field.
    const field = document.createElement("textarea");
    field.value = text;
    field.setAttribute("readonly", "");
    field.style.cssText = "position:fixed;opacity:0;top:0;left:0";
    document.body.append(field);
    field.select();
    const ok = document.execCommand("copy");
    field.remove();
    return ok;
  }
}
const sheet = $("msg-sheet");
let sheetMessage = null;
let sheetOpenedAt = 0;
// The small popover beside a message: its emoji, or Copy, Pin and when it was sent.
const msgPop = document.createElement("div");
msgPop.className = "msg-pop";
msgPop.hidden = true;
document.body.append(msgPop);
let popFor = null;
function closeMsgPop() {
  if (msgPop.hidden) return;
  msgPop.hidden = true;
  popFor?.row.classList.remove("acting");
  popFor = null;
}
const reactionRow = (m) => `<div class="react-row">${REACTIONS.map((r) => `<button type="button" data-react="${r}" class="${m.reaction === r ? "on" : ""}" aria-label="${r}" aria-pressed="${m.reaction === r}">${r}</button>`).join("")}</div>`;
function openMsgPop(button, m) {
  const again = popFor?.button === button;
  closeMsgPop();
  if (again || !m) return;
  const row = button.closest(".msg-row");
  popFor = { button, row, id: m.id };
  row.classList.add("acting");
  const kind = button.dataset.act;
  msgPop.innerHTML = kind === "react" ? reactionRow(m) : `<time>${esc(when(m.at))}</time>
    <button type="button" data-pop="copy">${COPY_ICON}<span>Copy</span></button>
    <button type="button" data-pop="pin">${PIN_ICON}<span>${m.pinned ? "Unpin" : "Pin"}</span></button>`;
  msgPop.hidden = false;
  const b = button.getBoundingClientRect(), w = msgPop.offsetWidth, h = msgPop.offsetHeight;
  msgPop.style.left = `${Math.round(Math.max(8, Math.min(b.left + b.width / 2 - w / 2, innerWidth - w - 8)))}px`;
  msgPop.style.top = `${Math.round(b.top - h - 8 < 8 ? b.bottom + 8 : b.top - h - 8)}px`;
}
async function saveMessage(m, path, body) {
  const saved = await api("POST", `/api/bots/${m.botId}/messages/${m.id}/${path}`, body);
  if (messages[m.botId]) upsertMessage(messages[m.botId], saved);
  render(true);
  return saved;
}
const react = (m, emoji) => saveMessage(m, "react", { reaction: m.reaction === emoji ? null : emoji });
msgPop.addEventListener("click", async (event) => {
  const m = popFor && findMessage(popFor.id);
  const emoji = event.target.closest("[data-react]")?.dataset.react;
  const act = event.target.closest("[data-pop]");
  if (!m || (!emoji && !act)) return;
  if (act?.dataset.pop === "copy") {
    // A short green tick says it worked, then the menu closes.
    const ok = await copyText(wordsOf(m));
    act.classList.toggle("copied", ok);
    act.innerHTML = `${ok ? COPIED_ICON : COPY_ICON}<span>${ok ? "Copied" : "Copy failed"}</span>`;
    setTimeout(closeMsgPop, 700);
    return;
  }
  closeMsgPop();
  try { await (emoji ? react(m, emoji) : saveMessage(m, "pin", { pinned: !m.pinned })); } catch (error) { alert(error.message); }
});
document.addEventListener("pointerdown", (event) => { if (!event.target.closest('.msg-pop, [data-act="react"], [data-act="more"]')) closeMsgPop(); });
document.addEventListener("keydown", (event) => { if (event.key === "Escape") closeMsgPop(); });
$("messages").addEventListener("scroll", closeMsgPop, { passive: true });
window.addEventListener("resize", closeMsgPop);

const messageBody = (m) => m.shown?.report ? reportCard(m.shown.report) : m.role === "user" ? renderUserText(m.text) : renderBotText(wordsOf(m)) + renderPreviews(m.shown?.files);
function openMsgSheet(m) {
  if (!m || sheet.open) return;
  sheetMessage = m;
  sheetOpenedAt = performance.now();
  const from = m.role === "user" ? null : bot((m.role !== "peer_reply" && m.fromBot) || m.botId);
  $("msg-sheet-avatar").innerHTML = from ? avatar(from.color, from.shape, 38) : `<span class="me-avatar">${meAvatar()}</span>`;
  $("msg-sheet-title").textContent = senderName(m);
  $("msg-sheet-kind").textContent = m.role === "peer" ? "Message" : m.role === "peer_reply" ? `Reply to ${bot(m.fromBot)?.name || "another Bot"}` : m.role === "reply" ? "Reply" : m.role === "agent" ? "Sub-agent report" : m.role === "call" ? "Voice call" : "";
  $("msg-sheet-time").textContent = when(m.at);
  $("msg-sheet-body").innerHTML = messageBody(m);
  $("msg-sheet-body").scrollTop = 0;
  renderSheetActions();
  sheet.showModal();
}
function closeMsgSheet() { if (sheet.open) sheet.close(); }
function renderSheetActions() {
  const m = sheetMessage;
  if (!m) return;
  $("msg-sheet-react").innerHTML = ["user", "bot", "quick_reply"].includes(m.role) ? reactionRow(m) : "";
  sheet.querySelector('[data-sheet="pin"] span').textContent = m.pinned ? "Unpin" : "Pin";
  sheet.querySelector('[data-sheet="pin"]').classList.toggle("on", !!m.pinned);
}
sheet.addEventListener("click", async (event) => {
  // A tap outside the card closes it (but not the tap that finished the long press opening it).
  if (event.target === sheet) {
    const r = sheet.getBoundingClientRect();
    const outside = event.clientX < r.left || event.clientX > r.right || event.clientY < r.top || event.clientY > r.bottom;
    if (outside && performance.now() - sheetOpenedAt > 450) closeMsgSheet();
    return;
  }
  const action = event.target.closest("[data-sheet]");
  const m = sheetMessage;
  const emoji = event.target.closest("[data-react]")?.dataset.react;
  if (emoji && m) {
    closeMsgSheet();
    return void react(m, emoji).catch((error) => alert(error.message));
  }
  if (!action || !m) return;
  const kind = action.dataset.sheet;
  if (kind === "copy") {
    const label = action.querySelector("span");
    label.textContent = (await copyText(wordsOf(m))) ? "Copied" : "Copy failed";
    setTimeout(() => { label.textContent = "Copy"; }, COPY_DONE);
  }
  if (kind === "reply") {
    replies.set(m.botId, { id: m.id, name: senderName(m), text: wordsOf(m) });
    closeMsgSheet();
    renderReply();
    $("input").focus();
  }
  if (kind === "pin") {
    action.disabled = true;
    try {
      const saved = await saveMessage(m, "pin", { pinned: !m.pinned });
      if (sheetMessage?.id === saved.id) { sheetMessage = saved; renderSheetActions(); }
    } catch (error) { alert(error.message); }
    finally { action.disabled = false; }
  }
});
sheet.addEventListener("close", () => { sheetMessage = null; });
$("pinned-bar").addEventListener("click", () => openMsgSheet(findMessage($("pinned-bar").dataset.msg)));

// Hold a bubble (touch) or right-click it to open the sheet. Links, media and forms keep
// their own menus, and a right-click with text selected keeps the browser's.
const holdable = (target) => !target.closest("a, button, input, textarea, video, audio, img, form") && target.closest(".msg-row[data-msg], .album-card[data-msg]");
$("messages").addEventListener("contextmenu", (event) => {
  const row = holdable(event.target);
  if (!row || (event.pointerType !== "touch" && String(getSelection()))) return;
  event.preventDefault();
  if (event.pointerType === "touch") heldOpen = true;
  openMsgSheet(findMessage(row.dataset.msg));
});
let hold = null;
// The finger that held a bubble is still down when the sheet opens; its release must not count
// as a tap outside the sheet.
let heldOpen = false;
document.addEventListener("pointerup", () => {
  if (heldOpen) { heldOpen = false; sheetOpenedAt = performance.now(); }
}, true);
$("messages").addEventListener("pointerdown", (event) => {
  if (event.pointerType !== "touch") return;
  const row = holdable(event.target);
  if (!row) return;
  clearTimeout(hold?.timer);
  hold = { x: event.clientX, y: event.clientY, timer: setTimeout(() => { hold = null; heldOpen = true; openMsgSheet(findMessage(row.dataset.msg)); }, 480) };
});
const cancelHold = () => { clearTimeout(hold?.timer); hold = null; };
$("messages").addEventListener("pointermove", (event) => {
  if (hold && Math.hypot(event.clientX - hold.x, event.clientY - hold.y) > 8) cancelHold();
});
for (const type of ["pointerup", "pointercancel", "scroll"]) $("messages").addEventListener(type, cancelHold, { passive: true });

// Replying: a chip above the composer, per chat, until sent or cancelled.
const replies = new Map();
// A message's own words: without the files list and without a quote it carries itself.
const ownWords = (text) => (text.startsWith(ATTACHED) ? "" : text.split("\n" + ATTACHED)[0]).replace(/^(?:> .*\n)+\n?/, "").trim();
const snippet = (text) => ownWords(text).replace(/\s+/g, " ") || "Files";
function quoteOf(reply) {
  const text = ownWords(reply.text) || "(files)";
  const cut = text.length > 400 ? `${text.slice(0, 400).trimEnd()}…` : text;
  return cut.split("\n").filter((line) => line.trim()).map((line, i) => i ? `> ${line}` : `> **${reply.name}:** ${line}`).join("\n");
}
function renderReply() {
  const reply = replies.get(activeId);
  const chip = $("reply-chip");
  chip.hidden = !reply;
  if (!reply) return void chip.replaceChildren();
  chip.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 7 4 12l5 5M4 12h11a5 5 0 0 1 5 5v1"/></svg>
    <span class="reply-what"><b>Replying to ${esc(reply.name)}</b><span>${esc(snippet(reply.text).slice(0, 140))}</span></span>
    <button type="button" class="reply-cancel" aria-label="Cancel reply" title="Cancel reply"><svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg></button>`;
}
$("reply-chip").addEventListener("click", (event) => {
  if (!event.target.closest(".reply-cancel")) return;
  replies.delete(activeId);
  renderReply();
});

// Profile photo: picked, cut to a square and made small here, then stored on the server.
function renderPhotoSetting() {
  $("photo-preview").innerHTML = meAvatar();
  $("photo-preview").classList.toggle("has-photo", !!me.photo);
  $("photo-remove").hidden = !me.photo;
}
async function squarePhoto(file) {
  // GIFs go up as they are, so an animated one keeps moving.
  if (file.type === "image/gif" && file.size <= 8 * 1024 * 1024) return file;
  const image = await createImageBitmap(file);
  const side = Math.min(image.width, image.height);
  const size = Math.min(512, side);
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const draw = (fill) => {
    const ctx = canvas.getContext("2d");
    if (fill) { ctx.fillStyle = "#1c1c1f"; ctx.fillRect(0, 0, size, size); }
    ctx.imageSmoothingQuality = "high";
    ctx.drawImage(image, (image.width - side) / 2, (image.height - side) / 2, side, side, 0, 0, size, size);
  };
  draw(false);
  const encode = (type) => new Promise((resolve) => canvas.toBlob(resolve, type, 0.9));
  let blob = await encode("image/webp");
  if (blob?.type !== "image/webp") { draw(true); blob = await encode("image/jpeg"); }
  image.close?.();
  if (!blob) throw new Error("This photo could not be read. Try a JPEG or PNG.");
  return blob;
}
$("photo-input").addEventListener("change", async (event) => {
  const file = event.target.files[0];
  event.target.value = "";
  if (!file) return;
  const status = $("photo-status");
  status.textContent = "Uploading…";
  try {
    me = await apiBytes("PUT", "/api/me/photo", await squarePhoto(file));
    renderMe();
    status.textContent = "Photo updated.";
  } catch (error) { status.textContent = error.message; }
});
$("photo-change").addEventListener("click", () => $("photo-input").click());
$("photo-remove").addEventListener("click", async () => {
  const status = $("photo-status");
  try { me = await api("DELETE", "/api/me/photo"); renderMe(); status.textContent = "Photo removed."; }
  catch (error) { status.textContent = error.message; }
});

// ---- The window for a new bot ----
const AI_ACCOUNTS = { claude: "Claude", codex: "Codex", antigravity: "Google Antigravity" };
const HARNESS_NAMES = { claude: "Claude Code", codex: "Codex", pi: "Pi" };
const draftBot = { template: null, shape: "orb", color: COLORS[0] };
let botTemplates = null;
const anyOf = (list) => list[Math.floor(Math.random() * list.length)];

function readyBots() {
  if (!botTemplates?.length) return "";
  const blank = { ...draftBot, id: "", name: "Blank bot", about: "Starts empty. You teach it in chat." };
  const button = (t) => `<button type="button" class="nb-ready-item" data-template="${esc(t.id)}" aria-pressed="${(draftBot.template || "") === t.id}">${avatar(t.color, t.shape, 34)}<b>${esc(t.name)}</b><small>${esc(t.about)}</small></button>`;
  const needs = botTemplates.find((t) => t.id === draftBot.template)?.needs || [];
  return `<div class="nb-ready-list" role="group" aria-label="Ready-made bots">${[blank, ...botTemplates].map(button).join("")}</div>` +
    (needs.length ? `<p class="nb-needs">Works best with: ${esc(needs.join("; "))}.</p>` : "");
}

const nameNeeded = () => { $("nb-create").disabled = !$("nb-name").value.trim(); };

function renderNewBot() {
  const { color, shape } = draftBot;
  const ready = readyBots();
  $("nb-ready").innerHTML = ready;
  $("nb-ready").hidden = !ready;
  $("nb-preview").innerHTML = avatar(color, shape, 150);
  $("nb-colors").innerHTML = COLORS.map((one) => `<button type="button" class="nb-color${one === color ? " on" : ""}" title="${one}" data-color="${one}" style="background:${one}"></button>`).join("");
  $("nb-shapes").innerHTML = Object.keys(SHAPES).map((one) => `<button type="button" class="nb-shape" title="${one}" data-shape="${one}">${avatar(color, one, 60, one === shape)}</button>`).join("");
  nameNeeded();
}

function newBotProblem(problem) {
  $("nb-error").hidden = !problem;
  $("nb-error").textContent = problem?.message || "";
}

function openNewBot() {
  Object.assign(draftBot, { template: null, shape: anyOf(Object.keys(SHAPES)), color: anyOf(COLORS) });
  $("nb-name").value = "";
  newBotProblem(null);
  renderNewBot();
  $("nb").hidden = false;
  $("nb-name").focus();
  if (botTemplates) return;
  api("GET", "/api/bot-templates").then(({ templates }) => {
    botTemplates = templates;
    if (!$("nb").hidden) renderNewBot();
  }, () => {}); // without the list, a blank bot can still be made
}
const closeNewBot = () => { $("nb").hidden = true; };
function welcomeBot(made) {
  upsertBot(made);
  closeNewBot();
  openChat(made.id);
}

$("new-btn")?.addEventListener("click", () => {
  const sub = $("bot-submenu");
  if (sub) { sub.hidden = true; $("zev-switcher")?.setAttribute("aria-expanded", "false"); }
  openNewBot();
});
for (const id of ["nb-close", "nb-cancel"]) $(id).addEventListener("click", closeNewBot);
$("nb").addEventListener("mousedown", (e) => { if (e.target.id === "nb") closeNewBot(); }); // beside the window
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !$("nb").hidden && !e.defaultPrevented) closeNewBot();
});
$("nb-name").addEventListener("input", nameNeeded);
$("nb-form").addEventListener("click", (e) => {
  const choice = e.target.closest("[data-shape], [data-color], [data-template]")?.dataset;
  if (!choice) return;
  if (choice.template != null) {
    const template = (id) => botTemplates.find((t) => t.id === id);
    const next = template(choice.template), name = $("nb-name");
    // A name the owner typed stays; one that came from a template goes with it.
    if (["", template(draftBot.template)?.name].includes(name.value.trim())) name.value = next?.name || "";
    draftBot.template = next?.id || null;
    if (next) Object.assign(draftBot, { color: next.color, shape: next.shape });
  }
  draftBot.color = choice.color || draftBot.color;
  draftBot.shape = choice.shape || draftBot.shape;
  renderNewBot();
});
$("nb-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const name = $("nb-name").value.trim();
  if (!name) return;
  const { template, ...look } = draftBot;
  $("nb-create").disabled = true;
  api("POST", "/api/bots", { name, ...look, ...(template && { template }) }).then(welcomeBot, (problem) => { newBotProblem(problem); nameNeeded(); });
});

// A bot as a file: its role, skills and routines; never its memory, chats or logins.
$("nb-import").addEventListener("change", async (e) => {
  const file = e.target.files[0];
  e.target.value = "";
  if (!file) return;
  try {
    let data;
    try { data = JSON.parse(await file.text()); } catch { throw new Error("This is not a ZevBot bot file"); }
    const list = (key) => (Array.isArray(data?.[key]) ? data[key] : []).map((x) => String(x?.name || "")).join(", ") || "none";
    if (!confirm(`Import "${data?.name || "bot"}"?\n\nSkills: ${list("skills")}\nRoutines (added switched off): ${list("routines")}\n\nA bot file tells the bot how to act. Import only files from people you trust.`)) return;
    welcomeBot(await api("POST", "/api/bots/import", data));
  } catch (problem) {
    newBotProblem(problem);
  }
});

// ---- A bot's details, beside the chat; its name at the top opens them ----
const icon = (path) => `<svg viewBox="0 0 24 24" aria-hidden="true">${path}</svg>`;
const ICONS = {
  chevron: icon('<path d="m9 6 6 6-6 6"/>'),
  clock: icon('<circle cx="12" cy="12" r="9"/><path d="M12 7v5.2l3.2 1.8"/>'),
  job: icon('<rect x="3.5" y="7.5" width="17" height="12" rx="2.5"/><path d="M8.5 7.5V6a2 2 0 0 1 2-2h3a2 2 0 0 1 2 2v1.5M3.5 12.5h17"/>'),
  trash: icon('<path d="M4.5 7h15M9.5 7V4.5h5V7M6.5 7l.8 11a2 2 0 0 0 2 1.9h5.4a2 2 0 0 0 2-1.9l.8-11"/>'),
};
const details = { open: false, tab: "activity", routines: [], files: [], direction: "sent", fileError: "", loadingFiles: false };
async function loadLibrary() {
  const id = activeId;
  details.loadingFiles = true;
  details.fileError = "";
  try {
    const files = await api("GET", `/api/bots/${id}/files`);
    if (id !== activeId) return;
    details.files = files;
  } catch (error) {
    if (id === activeId) details.fileError = error.message;
  } finally {
    if (id === activeId) {
      details.loadingFiles = false;
      if (details.tab === "library") renderDetails();
    }
  }
}

async function openDetails() {
  const id = activeId;
  if (!bot(id)) return;
  if (!details.open) pushPanel();
  // There is room for one panel beside the chat.
  if (!$("screen").hidden) closeScreen();
  closeViewer();
  Object.assign(details, { open: true, files: [], routines: [] });
  if (details.tab === "library") loadLibrary();
  renderDetails();
  const routines = await api("GET", `/api/bots/${id}/routines`).catch(() => null);
  if (routines && id === activeId) details.routines = routines;
  renderDetails();
}
function closeDetails() {
  details.open = false;
  renderDetails();
  settlePanels();
}

const routineRow = (r) => `<div class="d-item"><div class="d-text"><div>${esc(r.name)}</div><div class="d-sub">${esc(r.cron)}</div></div>
  <button type="button" class="switch${r.enabled ? " on" : ""}" role="switch" aria-checked="${!!r.enabled}" aria-label="${esc(r.name)}" title="${r.enabled ? "On" : "Off"}" data-routine="${esc(r.id)}"><span></span></button></div>`;

// What a bot does: ideas to start with, its routines and its computer.
function activityTab(b) {
  const section = (title, body) => `<div class="d-section"><span>${title}</span></div><div class="d-card">${body}</div>`;
  const idea = (icon, label, words) => `<button class="d-item d-link" data-prefill="${words}">${icon}<span>${label}</span>${ICONS.chevron}</button>`;
  const now = !screensAvailable ? "Screen unavailable on this server" : b.working ? esc(workLabel(b)) : "Open screen";
  const computer = `<button class="d-item d-computer" id="d-computer"${screensAvailable ? "" : " disabled"}>
      <div class="d-text"><div>Bot's computer</div><div class="d-sub">${now}</div></div>
      <div class="d-screen${b.working ? " awake" : ""}">${botAvatar(b, 40)}${b.working ? "" : "<i>z</i>"}</div></button>`;
  return section("Suggested", idea(ICONS.clock, "Create a routine", "Set up a routine to ") + idea(ICONS.job, "Give it a job", "Your job: ")) +
    section("Routines", details.routines.map(routineRow).join("") || '<div class="d-item d-empty">No routines yet.</div>') +
    section("Computer", computer);
}

function renderDetails() {
  const el = $("details");
  const b = bot(activeId);
  const shows = details.open && !!b;
  el.hidden = !shows;
  if (!shows) { el._key = null; return; }
  const activity = activityTab(b);
  const shapeKey = window.ZevAvatars ? window.ZevAvatars.resolveShape(b.shape) : b.shape;
  const settings = `
    <div class="d-section"><span>Bot Engine &amp; Model</span></div>
    <div class="d-card d-card-open">
      <div class="d-item"><span class="d-text">Engine</span><div id="bot-engine-picker"></div></div>
      <div class="d-item"><span class="d-text">Model</span><div id="bot-model-picker"></div></div>${b.working && b.activeModel ? `<p class="permission-note">Currently using ${esc(aiModelName(b.activeModel))}</p>` : ""}
    </div>
    <div class="d-section"><span>Voice &amp; Calling</span></div>
    <div class="d-card d-card-open d-voice-card" id="bot-voice-settings"></div>
    <div class="d-section"><span>Character Style</span></div>
    <div class="d-card">
      <div class="d-appearance">
        <div class="d-sub-label">Shape</div>
        <div class="d-shape-grid">${Object.keys(SHAPES).map((s) => `<button type="button" class="d-shape-btn ${s === shapeKey ? "on" : ""}" data-bot-shape="${s}" title="${s}">${avatar(b.color, s, 40, s === shapeKey)}</button>`).join("")}</div>
        <div class="d-sub-label">Primary Color</div>
        <div class="d-color-grid">${COLORS.map((c) => `<button type="button" class="d-color-btn ${c.toLowerCase() === (b.color || "").toLowerCase() ? "on" : ""}" data-bot-color="${c}" style="--sw:${c}" title="${c}"></button>`).join("")}</div>
      </div>
    </div>
    <div class="d-section"><span>Share</span></div>
    <div class="d-card"><button class="d-item d-link" id="d-export">${ICONS.job}<span>Export as a file</span>${ICONS.chevron}</button></div>
    <p class="permission-note">The file holds the role, skills and routines. Memory, chats, files and logins stay here.</p>
    ${b.primary ? "" : `<div class="d-card"><button class="d-item d-link d-danger" id="d-delete">${ICONS.trash}<span>Delete Bot</span></button></div>`}`;
  const groups = new Map();
  for (const file of details.files.filter((file) => file.direction === details.direction)) {
    const ext = file.name.split(".").pop().toLowerCase();
    const category = /^(png|jpe?g|gif|webp|svg|avif)$/.test(ext) ? "Images"
      : /^(mp4|webm|mov|mkv)$/.test(ext) ? "Videos"
      : /^(mp3|wav|ogg|flac|m4a)$/.test(ext) ? "Audio"
      : /^(pdf|docx?|md|txt|xlsx?|csv|pptx?)$/.test(ext) ? "Documents" : "Other files";
    if (!groups.has(category)) groups.set(category, []);
    groups.get(category).push(file);
  }
  const fileRows = [...groups].map(([category, files]) => `<h3 class="library-group">${category}</h3>` + files.map((file) => {
    const url = fileUrl(b.id, file.direction, file.id);
    const size = `<span class="d-sub">${sizeText(file.bytes)}</span>`;
    const remove = `<button type="button" class="library-delete" data-delete-file="${esc(file.direction)}/${esc(file.id)}" data-name="${esc(file.name)}" aria-label="Delete ${esc(file.name)}" title="Delete">${DELETE_ICON}</button>`;
    return IMAGE.test(file.name)
      ? `<div class="d-item library-file">${thumb(url, file.name, "library-thumb")}<span class="d-text">${esc(file.name)}</span>${size}<a class="library-download" href="${esc(url)}" download="${esc(file.name)}" aria-label="Download ${esc(file.name)}" title="Download">${DOWNLOAD_ICON}</a>${remove}</div>`
      : `<div class="d-item library-file"><span class="library-thumb file-kind" aria-hidden="true">${esc((file.name.split(".").pop() || "").slice(0, 4).toUpperCase())}</span>${viewable(file.name) ? `<button type="button" class="d-text library-open" data-open-file="${esc(url)}" data-name="${esc(file.name)}">${esc(file.name)}</button>` : `<span class="d-text">${esc(file.name)}</span>`}${size}<a class="library-download" href="${esc(url)}" download="${esc(file.name)}" aria-label="Download ${esc(file.name)}" title="Download">${DOWNLOAD_ICON}</a>${remove}</div>`;
  }).join("")).join("");
  const library = `<div class="d-tabs library-tabs">${["sent", "received"].map((dir) =>
    `<button type="button" data-direction="${dir}" aria-pressed="${dir === details.direction}">${dir === "sent" ? "Sent" : "Received"}</button>`).join("")}</div>
    <div class="d-card">${fileRows || `<div class="d-item d-empty">${esc(details.fileError || (details.loadingFiles ? "Loading files…" : "No " + details.direction + " files yet."))}</div>`}</div>`;
  const tabs = { activity, library, settings };
  const tab = (name) => `<button data-tab="${name}" class="${name === details.tab ? "on" : ""}">${name[0].toUpperCase()}${name.slice(1)}</button>`;
  const html = `<button class="d-close" id="d-close" title="Close">${icon('<path d="m6 6 12 12M18 6 6 18"/>')}</button>
    <div class="d-hero">${botAvatar(b, 120)}<input id="d-name" class="d-name" title="Rename" maxlength="60" spellcheck="false" value="${esc(b.name)}"></div>
    <div class="d-tabs">${Object.keys(tabs).map(tab).join("")}</div>
    ${tabs[details.tab]}`;
  // Live updates redraw on every streamed word; the panel only changes when what it shows does
  // (avatar motion comes from the clock, so it is left out of the comparison).
  const key = html.replace(/--(?:hop|look|blink)(?:-delay)?:[-\d.]+s;?/g, "");
  if (el._key === key) return;
  el._key = key;
  el.innerHTML = html;
  if (details.tab === "settings") {
    renderModelBar();
    if (window.ZevLiveCall) window.ZevLiveCall.renderVoiceSettings($("bot-voice-settings"), b);
  }
}

async function patchBot(changes) {
  try { upsertBot(await api("PATCH", `/api/bots/${activeId}`, changes)); }
  catch (problem) { return alert(problem.message); }
  render(true);
  renderDetails();
}

$("bot-pill").onclick = (e) => {
  if (e.target && e.target.closest && e.target.closest(".bot-pill-call")) {
    e.stopPropagation();
    const b = bot(activeId);
    if (b && window.ZevLiveCall) window.ZevLiveCall.start(b);
    return;
  }
  void (details.open ? closeDetails() : openDetails());
};
$("bot-pill").onkeydown = (e) => {
  if (e.target === $("bot-pill") && (e.key === "Enter" || e.key === " ")) {
    e.preventDefault();
    void (details.open ? closeDetails() : openDetails());
  }
};
$("details").addEventListener("click", async (e) => {
  const t = e.target.closest("button");
  if (!t) return;
  const direct = { "d-close": closeDetails, "d-computer": openScreen }[t.id];
  if (direct) return direct();
  if (t.id === "d-export") {
    try {
      const data = await api("GET", `/api/bots/${encodeURIComponent(activeId)}/export`);
      const link = document.createElement("a");
      link.href = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], { type: "application/json" }));
      link.download = (data.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "bot") + ".zevbot.json";
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 10000);
    } catch (err) { alert(err.message); }
    return;
  }
  if (t.dataset.tab) {
    details.tab = t.dataset.tab;
    if (details.tab === "library") loadLibrary();
    return renderDetails();
  }
  if (t.dataset.direction) { details.direction = t.dataset.direction; return renderDetails(); }
  if (t.dataset.deleteFile) {
    if (!confirm(`Delete ${t.dataset.name} from the Library? This frees its disk space and cannot be undone.`)) return;
    t.disabled = true;
    try { await api("DELETE", `/api/bots/${activeId}/files/${t.dataset.deleteFile}`); } catch (err) { t.disabled = false; return alert(err.message); }
    return loadLibrary();
  }
  if (t.dataset.prefill) {
    const input = $("input");
    input.value = t.dataset.prefill;
    fitInput();
    return input.focus();
  }
  if (t.dataset.routine) {
    const routine = details.routines.find(({ id }) => id === t.dataset.routine);
    await api("PATCH", `/api/routines/${routine.id}`, { enabled: !routine.enabled }).then((saved) => Object.assign(routine, saved), (problem) => alert(problem.message));
    return renderDetails();
  }
  if (t.id === "d-delete") {
    const { id, name } = bot(activeId);
    if (!confirm(`Delete ${name}? Its chat, memory and routines are erased. Files on the computer stay.`)) return;
    api("DELETE", `/api/bots/${id}`).then(closeDetails, (problem) => alert(problem.message));
  }
});
// The name is saved when the owner leaves the field; Enter leaves it.
$("details").addEventListener("keydown", (e) => { if (e.key === "Enter" && e.target.id === "d-name") e.target.blur(); });
$("details").addEventListener("focusout", ({ target }) => {
  if (target.id !== "d-name") return;
  const old = bot(activeId)?.name ?? "", name = target.value.trim();
  if (!name) target.value = old;
  else if (name !== old) patchBot({ name });
});
document.addEventListener("keydown", (e) => { if (!e.defaultPrevented && e.key === "Escape" && details.open && $("nb").hidden) closeDetails(); });

// Search lives in the pill under the list. On the narrow rail, the search button opens it.
function closeSearch(restoreFocus = false) {
  document.querySelector(".sidebar").classList.remove("searching");
  $("search-btn")?.setAttribute("aria-expanded", "false");
  if ($("search")) $("search").value = "";
  filter = "";
  renderSidebar();
  if (restoreFocus && document.querySelector(".app").classList.contains("compact")) $("search-btn")?.focus();
  else if (restoreFocus) $("search")?.blur();
}
$("search-btn")?.addEventListener("click", () => {
  const sidebar = document.querySelector(".sidebar");
  if (sidebar.classList.contains("searching")) return closeSearch(true);
  sidebar.classList.add("searching");
  $("search-btn")?.setAttribute("aria-expanded", "true");
  $("search")?.focus();
});
$("search")?.addEventListener("blur", () => {
  if (!$("search").value) document.querySelector(".sidebar").classList.remove("searching");
});
$("search")?.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    event.preventDefault();
    closeSearch(true);
  }
});
$("search")?.addEventListener("input", (e) => { filter = e.target.value; renderSidebar(); });
$("messages").addEventListener("scroll", updateScrollBtn);
$("scroll-down").addEventListener("click", () => $("messages").scrollTo({ top: $("messages").scrollHeight }));


// An eye in every password field, also in forms that are drawn later.
function addEyes(root = document) {
  for (const input of root.querySelectorAll('input[type="password"]:not([data-eye])')) {
    input.dataset.eye = "";
    const focused = document.activeElement === input;
    const wrap = document.createElement("span");
    wrap.className = "pw-wrap";
    const eye = document.createElement("button");
    eye.type = "button"; eye.className = "pw-eye"; eye.ariaPressed = "false"; eye.title = eye.ariaLabel = "Show password";
    eye.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M2 12s3.6-6.5 10-6.5S22 12 22 12s-3.6 6.5-10 6.5S2 12 2 12z"/><circle cx="12" cy="12" r="2.8"/><path class="slash" d="M4 4l16 16"/></svg>';
    const show = (on) => { input.type = on ? "text" : "password"; eye.ariaPressed = String(on); eye.title = eye.ariaLabel = on ? "Hide password" : "Show password"; };
    eye.addEventListener("click", (event) => { event.preventDefault(); event.stopPropagation(); show(input.type === "password"); });
    // Sent or cleared forms never leave a password readable.
    input.form?.addEventListener("submit", () => show(false));
    input.form?.addEventListener("reset", () => show(false));
    input.replaceWith(wrap);
    wrap.append(input, eye);
    if (focused) input.focus();
  }
}
addEyes();
new MutationObserver(() => addEyes()).observe(document.body, { childList: true, subtree: true });
// Authenticator shows its code as "123 456".
const digits = (id) => $(id).value.replace(/\s+/g, "");
async function loadAccount() {
  try {
    const a = await api("GET", "/api/auth/status");
    $("account-username").value = a.username;
    $("account-email").value = a.email;
    $("account-form").hidden = !a.totpEnabled;
    $("authenticator-current-label").hidden = !a.totpEnabled;
    $("authenticator-current").required = a.totpEnabled;
    $("authenticator-start").textContent = a.totpEnabled ? "Replace Authenticator" : "Set up Authenticator";
    $("account-security-note").textContent = a.totpEnabled ? `Authenticator is enabled. ${a.recoveryCodesRemaining} recovery codes remain. Account changes require your current password and a fresh Authenticator code. Saving logs out every session.` : "Set up Google Authenticator to unlock your private workspace. Your password alone cannot access chats, apps or the computer.";
  } catch (e) { $("security-result").textContent = e.message; }
}
async function securitySubmit(event, path, body, success) {
  event.preventDefault(); event.submitter.disabled = true; $("security-result").textContent = "";
  try { await success(await api("POST", path, body)); }
  catch (e) { $("security-result").textContent = e.message; }
  finally { event.submitter.disabled = false; }
}
$("authenticator-form").addEventListener("submit", (event) => securitySubmit(event, "/api/auth/setup", {
  password: $("authenticator-password").value, code: digits("authenticator-current"),
}, async (data) => {
  $("authenticator-form").reset();
  const qr = $("authenticator-qr");
  qr.src = data.qr; $("authenticator-secret").textContent = data.secret;
  $("authenticator-confirm").hidden = false; $("authenticator-code").focus();
  try { await qr.decode(); }
  catch { $("security-result").textContent = "The QR image could not load. Enter the setup key above manually in Google Authenticator."; }
}));
$("authenticator-confirm").addEventListener("submit", (event) => securitySubmit(event, "/api/auth/confirm", { code: digits("authenticator-code") }, async (data) => {
  $("authenticator-confirm").reset(); $("authenticator-confirm").hidden = true;
  $("authenticator-qr").removeAttribute("src"); $("authenticator-secret").textContent = "";
  $("authenticator-form").hidden = true; $("account-form").hidden = true;
  $("recovery-codes").textContent = data.recoveryCodes.join("\n"); $("recovery-panel").hidden = false;
}));
$("security-continue").addEventListener("click", () => location.reload());
$("account-form").addEventListener("submit", async (event) => {
  event.preventDefault(); event.submitter.disabled = true; $("security-result").textContent = "";
  try {
    await api("PATCH", "/api/auth/account", { username: $("account-username").value, email: $("account-email").value, password: $("account-password").value, currentPassword: $("account-current-password").value, code: digits("account-code") });
    $("account-form").reset(); location.assign("/");
  } catch (e) { $("security-result").textContent = e.message; }
  finally { event.submitter.disabled = false; }
});
$("logout").addEventListener("click", async () => {
  try { await disablePush(); await api("POST", "/api/auth/logout", {}); Object.keys(localStorage).filter(k => k.startsWith("zev.composer.")).forEach(k => localStorage.removeItem(k)); $("screen-frame").src = "about:blank"; location.assign("/"); }
  catch (e) { alert(e.message); }
});
$("settings").addEventListener("cancel", (event) => { if (accountRestricted) event.preventDefault(); });
$("settings").addEventListener("close", () => {
  $("authenticator-form").reset(); $("authenticator-confirm").reset(); $("account-form").reset();
  $("authenticator-qr").removeAttribute("src"); $("authenticator-secret").textContent = ""; $("recovery-codes").textContent = "";
  $("authenticator-confirm").hidden = true; $("recovery-panel").hidden = true; $("authenticator-form").hidden = false;
});
let aiState = { connections: [], models: [], fallback: { enabled: false, models: [] } };
let apiEditing = null, apiProtocol = "openai", loginKind = null, loginTimer;
let fallbackOrder = [], draggingModel = null;
const protocolOptions = [{id:"openai",label:"OpenAI compatible"},{id:"anthropic",label:"Anthropic API"}];
function aiModelName(id) { return aiState.models.find(m => m.id === id)?.label || id; }
async function loadProvider() {
  $("provider-result").textContent = "Loading connections…";
  try {
    aiState = await api("GET", "/api/ai");
    $("ai-connections").innerHTML = aiState.connections.map(c => `<div class="ai-connection"><div><strong>${esc(c.name)}</strong><small>${c.connected ? `${c.modelCount} models connected` : c.installed === false ? "CLI is not installed" : "Not connected"}</small>${c.usage?.rateLimits ? `<small>${["primary","secondary"].map(k => c.usage.rateLimits[k]).filter(Boolean).map(w => `${Math.round(w.usedPercent)}% used · ${Math.round(w.windowDurationMins / 60 * 10) / 10}h window`).join(" · ")}</small>` : ""}</div><div class="ai-actions">${AI_ACCOUNTS[c.kind] ? `<button class="app-filter" data-ai-login="${c.kind}" ${c.installed === false ? "disabled" : ""}>${c.connected ? "Reconnect" : "Connect"}</button>${c.connected ? `<button class="app-filter" data-ai-refresh="${c.kind}">Refresh models</button>` : ""}` : `<button class="app-filter" data-ai-edit="${esc(c.id)}">Edit</button><button class="app-filter" data-ai-refresh="${esc(c.id)}">Refresh models</button>`}${c.connected ? `<button class="app-filter" data-ai-remove="${esc(c.id)}">Disconnect</button>` : ""}</div></div>`).join("");
    $("provider-result").textContent = "";
    delete modelLists.pi; delete modelLists.claude; delete modelLists.codex; delete modelLists.antigravity; renderModelBar();
  } catch (e) { $("provider-result").textContent = e.message; }
}
function apiProtocolPicker() { $("api-protocol-picker").innerHTML = picker("Protocol", protocolOptions, apiProtocol, "api-protocol"); }
function openApi(connection) {
  apiEditing = connection?.id || null; apiProtocol = connection?.kind || "openai";
  $("api-form").reset(); $("api-name").value = connection?.name || ""; $("api-base").value = connection?.baseUrl || ""; $("api-extra").value = (connection?.extraModels || []).join(", ");
  $("api-key").required = !connection; $("api-key-note").textContent = connection ? "Leave the key blank to keep it. Re-enter it when changing the endpoint or protocol." : "Your key stays encrypted on the server.";
  $("api-result").textContent = ""; apiProtocolPicker(); $("api-dialog").showModal();
}
$("add-ai").addEventListener("click", () => openApi());
$("api-form").addEventListener("submit", async event => {
  event.preventDefault(); event.submitter.disabled = true; $("api-result").textContent = "Checking the key and fetching models…";
  try {
    await api("POST", "/api/ai", {id:apiEditing,name:$("api-name").value,kind:apiProtocol,baseUrl:$("api-base").value,key:$("api-key").value,extraModels:$("api-extra").value});
    $("api-key").value = ""; $("api-dialog").close(); await loadProvider();
  } catch (e) { $("api-result").textContent = e.message; }
  finally { event.submitter.disabled = false; }
});
$("api-dialog").addEventListener("close", () => $("api-form").reset());
document.addEventListener("click", event => { const b=event.target.closest("[data-close]"); if(b?.dataset.close) $(b.dataset.close)?.close(); });
$("ai-connections").addEventListener("click", async event => {
  const b=event.target.closest("button"); if(!b) return;
  if(b.dataset.aiEdit) return openApi(aiState.connections.find(c => c.id === b.dataset.aiEdit));
  if(b.dataset.aiLogin) return startAiLogin(b.dataset.aiLogin);
  b.disabled=true;
  try {
    if(b.dataset.aiRefresh) { $("provider-result").textContent="Fetching the latest models…"; await api("POST",`/api/ai/${encodeURIComponent(b.dataset.aiRefresh)}/refresh`,{}); }
    if(b.dataset.aiRemove) await api("DELETE",`/api/ai/${encodeURIComponent(b.dataset.aiRemove)}`);
    await loadProvider();
  } catch(e) { $("provider-result").textContent=e.message; b.disabled=false; }
});
async function pollAiLogin() {
  if(!$("ai-login-dialog").open || !loginKind) return;
  try {
    const state=await api("GET",`/api/ai/${loginKind}/login`);
    $("ai-login-status").textContent = state.status === "connected" ? "Connected. Your models are ready." : state.status === "error" ? state.message : state.message || "Finish sign-in in the provider's browser page.";
    $("ai-login-link").hidden = !state.url; if(state.url) $("ai-login-link").href=state.url;
    $("ai-device-code").hidden = !state.code; $("ai-device-code").textContent=state.code || "";
    $("ai-code-form").hidden = loginKind === "codex" || !state.url || ["connected","error"].includes(state.status);
    if(["connected","error"].includes(state.status)) { clearInterval(loginTimer); await loadProvider(); }
  } catch(e) { $("ai-login-status").textContent=e.message; clearInterval(loginTimer); }
}
async function startAiLogin(kind) {
  clearInterval(loginTimer); loginKind=kind; $("ai-code-form").reset(); $("ai-code-form").hidden=true; $("ai-login-link").hidden=true; $("ai-device-code").hidden=true;
  $("ai-login-title").textContent=`Connect ${AI_ACCOUNTS[kind]}`; $("ai-code-label").textContent=`Authorization code from ${kind === "antigravity" ? "Google" : "Claude"}`; $("ai-login-note").hidden=kind!=="antigravity"; $("ai-token-box").hidden=kind!=="claude"; $("ai-token-form").reset();
  $("ai-login-status").textContent="Starting secure sign-in…"; $("ai-login-dialog").showModal();
  try { await api("POST",`/api/ai/${kind}/login`,{}); await pollAiLogin(); loginTimer=setInterval(pollAiLogin,2000); }
  catch(e) { $("ai-login-status").textContent=e.message; }
}
$("ai-login-dialog").addEventListener("close",()=>{clearInterval(loginTimer);$("ai-code-form").reset();});
$("ai-code-form").addEventListener("submit",async event=>{
  event.preventDefault();event.submitter.disabled=true;
  try{await api("POST",`/api/ai/${loginKind}/code`,{code:$("ai-code").value.trim()});$("ai-code").value="";$("ai-login-status").textContent="Verifying the account…";}
  catch(e){$("ai-login-status").textContent=e.message;}
  finally{event.submitter.disabled=false;}
});
$("ai-token-form").addEventListener("submit",async event=>{
  event.preventDefault();event.submitter.disabled=true;
  try{await api("POST","/api/ai/claude/token",{token:$("ai-token").value.trim()});$("ai-token").value="";clearInterval(loginTimer);$("ai-login-status").textContent="Connected. Your models are ready.";$("ai-code-form").hidden=true;$("ai-login-link").hidden=true;await loadProvider();}
  catch(e){$("ai-login-status").textContent=e.message;}
  finally{event.submitter.disabled=false;}
});
function renderFallback() {
  const options=aiState.models.filter(m=>!fallbackOrder.includes(m.id));
  $("fallback-add-picker").innerHTML = options.length ? picker("Add model",[{id:"",label:"Add a fallback model"},...options],"","fallback-add") : '<p class="permission-note">Connect another model to add it here.</p>';
  $("fallback-list").innerHTML=fallbackOrder.map((id,index)=>`<div class="fallback-row ${draggingModel===id ? "dragging" : ""}" data-model="${esc(id)}"><button type="button" class="fallback-grip" data-drag="${esc(id)}" aria-label="Drag ${esc(aiModelName(id))} or use arrow keys">⠿</button><span>${esc(aiModelName(id))}</span><button type="button" class="fallback-arrow" data-move="-1" data-index="${index}" aria-label="Move up" ${index===0 ? "disabled" : ""}>↑</button><button type="button" class="fallback-arrow" data-move="1" data-index="${index}" aria-label="Move down" ${index===fallbackOrder.length-1 ? "disabled" : ""}>↓</button><button type="button" class="fallback-arrow" data-remove-fallback="${index}" aria-label="Remove model">×</button></div>`).join("");
}
$("fallback-open").addEventListener("click",()=>{fallbackOrder=[...aiState.fallback.models];$("fallback-enabled").checked=aiState.fallback.enabled;$("fallback-result").textContent="";renderFallback();$("fallback-dialog").showModal();});
function moveFallback(from,to) { if(to<0||to>=fallbackOrder.length||from===to)return;const [id]=fallbackOrder.splice(from,1);fallbackOrder.splice(to,0,id);renderFallback(); }
$("fallback-list").addEventListener("click",event=>{const b=event.target.closest("button");if(!b)return;if(b.dataset.move)moveFallback(+b.dataset.index,+b.dataset.index+ +b.dataset.move);if(b.dataset.removeFallback!=null){fallbackOrder.splice(+b.dataset.removeFallback,1);renderFallback();}});
$("fallback-list").addEventListener("pointerdown",event=>{const grip=event.target.closest("[data-drag]");if(!grip)return;draggingModel=grip.dataset.drag;$("fallback-list").setPointerCapture(event.pointerId);event.preventDefault();});
$("fallback-list").addEventListener("pointermove",event=>{if(!draggingModel)return;const row=document.elementFromPoint(event.clientX,event.clientY)?.closest(".fallback-row");if(row)moveFallback(fallbackOrder.indexOf(draggingModel),fallbackOrder.indexOf(row.dataset.model));});
function finishFallbackDrag(){if(!draggingModel)return;draggingModel=null;renderFallback();}
$("fallback-list").addEventListener("pointerup",finishFallbackDrag);$("fallback-list").addEventListener("pointercancel",finishFallbackDrag);
$("fallback-list").addEventListener("keydown",event=>{const grip=event.target.closest("[data-drag]");if(!grip||!["ArrowUp","ArrowDown"].includes(event.key))return;event.preventDefault();const id=grip.dataset.drag;const i=fallbackOrder.indexOf(id);moveFallback(i,i+(event.key==="ArrowUp"?-1:1));[...$("fallback-list").children].find(r=>r.dataset.model===id)?.querySelector("[data-drag]").focus();});
$("fallback-save").addEventListener("click",async event=>{event.target.disabled=true;try{aiState.fallback=await api("PUT","/api/ai/fallback",{enabled:$("fallback-enabled").checked,models:fallbackOrder});$("fallback-dialog").close();}catch(e){$("fallback-result").textContent=e.message;}finally{event.target.disabled=false;}});
document.addEventListener("click",event=>{const option=event.target.closest("[data-picker]");if(!option)return;if(option.dataset.picker==="api-protocol"){apiProtocol=option.dataset.value;apiProtocolPicker();}if(option.dataset.picker==="fallback-add"&&option.dataset.value&&!fallbackOrder.includes(option.dataset.value)){fallbackOrder.push(option.dataset.value);renderFallback();}});

async function start() {
  const response = (await early("/api/auth/status")) || await fetch("/api/auth/status");
  if (response.status !== 404) {
    if (!response.ok) { location.assign("/"); return; }
    const a = await response.json(); accountLogin = true; accountRestricted = a.setupRequired;
    $("nav-security").hidden = false; $("logout").hidden = false;
    if (accountRestricted) {
      document.querySelector(".app").inert = true;
      $("settings-close").hidden = true;
      $("settings").querySelectorAll("[data-setting]").forEach((b) => { b.disabled = b.dataset.setting !== "security"; });
      openSettings("security"); return;
    }
  }
  await load();
  // The first answers were asked for before the stream opened: opening it checks for anything
  // that happened in between.
  connect(true); await initPwa();
  const target=new URLSearchParams(location.hash.slice(1)).get("bot");if(target&&bot(target))await openChat(target);
}
start().catch((err) => { $("messages").innerHTML = `<div class="timestamp">Can't reach the server: ${esc(err.message)}</div>`; });

// Installation and notifications are explicit device preferences.
let installPrompt=null;
window.addEventListener("beforeinstallprompt",event=>{event.preventDefault();installPrompt=event;$("install-app").hidden=false;});
window.addEventListener("appinstalled",()=>{$("install-app").hidden=true;installPrompt=null;});
// Size the app to the visible viewport so the on-screen keyboard and installed-app
// system bars never push the header or composer off screen.
// The keyboard is open when the view is much shorter than the tallest one seen at this width.
let fullViewport = { width: 0, height: 0 };
function fitViewport() {
  const view = visualViewport, root = document.documentElement;
  if (innerWidth !== fullViewport.width) fullViewport = { width: innerWidth, height: 0 };
  fullViewport.height = Math.max(fullViewport.height, view.height);
  root.style.setProperty("--app-height", `${view.height}px`);
  root.style.setProperty("--viewport-top", `${view.offsetTop}px`);
  root.classList.toggle("keyboard-open", view.height < fullViewport.height * 0.75);
}
if (window.visualViewport) {
  visualViewport.addEventListener("resize", fitViewport);
  visualViewport.addEventListener("scroll", fitViewport);
  fitViewport();
}
async function initPwa(){
  if(!("serviceWorker" in navigator)||!window.isSecureContext)return;
  try{await navigator.serviceWorker.register("/sw.js");}catch{return;}
  $("install-app").hidden=matchMedia("(display-mode: standalone)").matches||navigator.standalone===true;
  $("notifications-open").hidden=!("PushManager" in window&&"Notification" in window);
}
$("install-app").addEventListener("click",async()=>{
  document.querySelector(".profile").open=false;
  if(installPrompt){const prompt=installPrompt;installPrompt=null;await prompt.prompt();await prompt.userChoice;return;}
  $("install-help").textContent=/iPhone|iPad|iPod/.test(navigator.userAgent)?"In Safari, tap Share, then Add to Home Screen. Open the installed app to enable notifications.":"Open your browser menu and choose Install app or Add to Home Screen. Your browser decides whether installation is available.";
  $("install-dialog").showModal();
});
async function pushState(){
  const registration=await navigator.serviceWorker.ready;const subscription=await registration.pushManager.getSubscription();
  $("notification-status").textContent=subscription?"Enabled on this device.":Notification.permission==="denied"?"Blocked in browser settings. Allow notifications for ZevBot, then try again.":"Not enabled on this device.";
  $("push-test").disabled=!subscription;$("push-disable").disabled=!subscription;return {registration,subscription};
}
$("notifications-open").addEventListener("click",()=>{document.querySelector(".profile").open=false;$("notifications-dialog").showModal();pushState().catch(e=>{$("notification-status").textContent=e.message;});});
$("push-enable").addEventListener("click",async event=>{
  event.target.disabled=true;
  try{
    if(await Notification.requestPermission()!=="granted")throw new Error("Notifications were not allowed. On iPhone, install ZevBot first and open it from the Home Screen.");
    const {publicKey}=await api("GET","/api/push");const {registration}=await pushState();
    const encoded=publicKey.replace(/-/g,"+").replace(/_/g,"/");const bytes=Uint8Array.from(atob(encoded),c=>c.charCodeAt(0));
    const subscription=await registration.pushManager.getSubscription()||await registration.pushManager.subscribe({userVisibleOnly:true,applicationServerKey:bytes});
    await api("POST","/api/push",subscription.toJSON());await pushState();
  }catch(e){$("notification-status").textContent=e.message;}finally{event.target.disabled=false;}
});
async function disablePush(){
  if(!("serviceWorker" in navigator))return;
  const registration=await navigator.serviceWorker.getRegistration();const subscription=await registration?.pushManager.getSubscription();
  if(subscription){await api("DELETE","/api/push",{endpoint:subscription.endpoint});await subscription.unsubscribe();}
}
$("push-disable").addEventListener("click",()=>disablePush().then(pushState).catch(e=>{$("notification-status").textContent=e.message;}));
$("push-test").addEventListener("click",async event=>{event.target.disabled=true;try{await api("POST","/api/push/test",{});$("notification-status").textContent="Test accepted by the push service. Check this device.";}catch(e){$("notification-status").textContent=e.message;}finally{event.target.disabled=false;}});

// Work cards and the work panel open the teammate's chat.
document.addEventListener("click", (event) => {
  const open = event.target.closest("[data-open-bot]");
  if (open && open.dataset.openBot && bot(open.dataset.openBot)) return void openChat(open.dataset.openBot);
  if (event.target.closest("#work-close") || event.target.closest("#work-toggle")) {
    localStorage.setItem("zevWork", workOpen() && !$("work").hidden ? "closed" : "open");
    renderWork();
  }
});
addEventListener("resize", () => renderWork());


// ---- Phase 0: chat-first shell (ADR 0031) ----
// "New chat" opens ZevBot's chat with an empty composer; the gear opens Settings.
$("new-chat")?.addEventListener("click", () => {
  const lead = primary();
  history.replaceState(history.state, "", "#view=chat");
  window.dispatchEvent(new HashChangeEvent("hashchange"));
  if (lead) openChat(lead.id);
  const input = $("input");
  input.value = "";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  setTimeout(() => input.focus(), 60);
});
$("settings-gear")?.addEventListener("click", () => $("settings-open").click());
// Card buttons and welcome suggestions reply in the chat, as if typed.
$("messages").addEventListener("click", (event) => {
  const reply = event.target.closest("[data-card-reply]");
  if (reply) {
    event.preventDefault();
    const text = reply.dataset.cardReply;
    if (reply.dataset.cardFill === "true") {
      const input = $("input");
      input.value = text;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.focus();
    } else sendText(text);
  }
});


// Settings -> Media generation: which service makes AI images and videos (ADR 0031).
async function loadMedia() {
  const panel = $("media-panel");
  try {
    const m = await api("GET", "/api/preferences/media");
    panel.querySelector(".media-options").innerHTML = m.options.map((o) => '<label class="media-option"><input type="radio" name="media-provider" value="' + esc(o.id) + '"' + (o.id === m.provider ? " checked" : "") + (o.id === "gemini_api" && !m.geminiMedia ? " disabled" : "") + '><span><b>' + esc(o.label) + (o.id === m.options[0].id ? ' <span class="faint">· default</span>' : "") + '</b><small>' + esc(o.id === "gemini_api" && !m.geminiMedia ? "Off. Turn it on under APIs & Integrations, Gemini API." : o.description) + '</small></span></label>').join("");
    $("media-status").textContent = "";
  } catch (e) {
    $("media-status").textContent = e.message;
  }
}
$("media-panel").addEventListener("change", async (event) => {
  const radio = event.target.closest('input[name="media-provider"]');
  if (!radio) return;
  $("media-status").textContent = "Saving…";
  try {
    await api("PUT", "/api/preferences/media", { provider: radio.value });
    $("media-status").textContent = "Saved.";
  } catch (e) {
    $("media-status").textContent = e.message;
    loadMedia();
  }
});


// ---- ZevBot top bot-switcher submenu ----
(function () {
  const btn = $("zev-switcher");
  const menu = $("bot-submenu");
  if (!btn || !menu) return;
  const close = () => { menu.hidden = true; btn.setAttribute("aria-expanded", "false"); };
  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    const next = menu.hidden;
    menu.hidden = !next;
    btn.setAttribute("aria-expanded", String(next));
  });
  window.addEventListener("hashchange", close);
  menu.addEventListener("click", (e) => {
    if (e.target.closest(".bot-row")) close();
  });
  document.addEventListener("click", (e) => {
    if (!menu.hidden && !menu.contains(e.target) && !btn.contains(e.target)) close();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !menu.hidden) { close(); btn.focus(); }
  });
})();

// Keep the saved preference separate from the currently resolved palette.
// The sidebar switch has three parts: light, dark and "same as device".
(() => {
  const root = document.documentElement;
  const toggle = $("theme-toggle");
  const device = matchMedia("(prefers-color-scheme: dark)");
  let saved;
  try { saved = localStorage.getItem("zev_theme"); } catch {}
  root.dataset.mode = saved === "light" || saved === "dark" ? saved : "device";
  function apply() {
    const mode = root.dataset.mode;
    const dark = mode === "device" ? device.matches : mode === "dark";
    root.dataset.theme = dark ? "dark" : "light";
    $("meta-theme-color").content = getComputedStyle(root).getPropertyValue("--z-bg").trim();
    for (const b of toggle.querySelectorAll("[data-set]")) b.setAttribute("aria-pressed", String(b.dataset.set === mode));
  }
  window.zevSetTheme = (mode) => {
    root.dataset.mode = mode;
    try { localStorage.setItem("zev_theme", mode); } catch {}
    apply();
  };
  apply();
  device.addEventListener("change", apply);
  toggle.addEventListener("click", (e) => {
    const b = e.target.closest("[data-set]");
    if (b) window.zevSetTheme(b.dataset.set);
  });
})();

// ---- Sidebar hide/show (computer) and the header buttons ----
(() => {
  const app = document.querySelector(".app");
  const set = (hidden) => {
    app.classList.toggle("sb-hidden", hidden);
    try { localStorage.setItem("zev_sb", hidden ? "hidden" : "shown"); } catch {}
  };
  try { if (localStorage.getItem("zev_sb") === "hidden") app.classList.add("sb-hidden"); } catch {}
  $("sb-collapse")?.addEventListener("click", () => set(true));
  $("sb-expand")?.addEventListener("click", () => set(false));
  $("hdr-computer")?.addEventListener("click", () => ($("screen").hidden ? openScreen() : closeScreen()));
})();

// A page rises in softly when the owner opens it; live refreshes of the same page don't replay it.
{
  const viewOf = () => new URLSearchParams(location.hash.slice(1)).get("view") || "chat";
  let shown = viewOf();
  window.addEventListener("hashchange", () => {
    const view = viewOf();
    if (view === shown) return;
    shown = view;
    const page = view === "chat" ? $("messages") : $("workspace");
    page?.animate([{ opacity: 0, transform: "translateY(8px)" }, { opacity: 1, transform: "none" }], { duration: 220, easing: "cubic-bezier(.32,.72,0,1)" });
  });
}

// ---- Bot Settings: character shape, primary color, and Claude quick-refresh ----
$("details")?.addEventListener("click", async (e) => {
  const shapeBtn = e.target.closest("[data-bot-shape]");
  if (shapeBtn) {
    patchBot({ shape: shapeBtn.dataset.botShape });
    return;
  }
  const colorBtn = e.target.closest("[data-bot-color]");
  if (colorBtn) {
    patchBot({ color: colorBtn.dataset.botColor });
    return;
  }
  if (e.target.closest("#bot-refresh-claude")) {
    const btn = e.target.closest("#bot-refresh-claude");
    btn.disabled = true;
    btn.textContent = "Refreshing…";
    try {
      await api("POST", "/api/ai/claude/refresh", {});
      delete modelLists.pi;
      delete modelLists.claude;
      await loadProvider();
      renderModelBar();
    } catch (_) {
      openSettings("provider");
    }
  }
});


// ---- Universal Custom Dropdown Enhancer (replaces 100% of native <select> elements) ----
(function () {
  function buildCustomSelect(sel) {
    if (!sel || sel.dataset.zevSelect === "1" || sel.multiple) return;
    sel.dataset.zevSelect = "1";
    sel.classList.add("zev-native-select-hidden");

    const wrap = document.createElement("div");
    wrap.className = "zev-cselect";
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "zev-cselect-btn";
    btn.setAttribute("aria-haspopup", "listbox");
    btn.setAttribute("aria-expanded", "false");
    if (sel.getAttribute("aria-label")) btn.setAttribute("aria-label", sel.getAttribute("aria-label"));

    const menu = document.createElement("div");
    menu.className = "zev-cselect-menu";
    menu.setAttribute("role", "listbox");
    menu.hidden = true;

    let focusIdx = -1;

    function syncLabel() {
      const opt = sel.options[sel.selectedIndex] || sel.options[0];
      btn.disabled = !!sel.disabled;
      wrap.classList.toggle("disabled", !!sel.disabled);
      btn.innerHTML = `<span class="zev-cselect-label">${esc(opt ? opt.textContent : "")}</span><svg class="picker-chevron" viewBox="0 0 12 12" aria-hidden="true"><path d="M2.5 4.25 6 7.75l3.5-3.5"/></svg>`;
    }

    function renderMenu() {
      menu.innerHTML = [...sel.options].map((o, idx) =>
        `<button type="button" class="zev-cselect-opt" role="option" data-idx="${idx}" aria-selected="${idx === sel.selectedIndex}" ${o.disabled ? "disabled" : ""}><span>${esc(o.textContent)}</span>${idx === sel.selectedIndex ? '<svg class="zev-check" viewBox="0 0 16 16" aria-hidden="true"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg>' : ""}</button>`
      ).join("");
    }

    function highlight(idx) {
      const opts = [...menu.querySelectorAll(".zev-cselect-opt:not(:disabled)")];
      if (!opts.length) return;
      focusIdx = ((idx % opts.length) + opts.length) % opts.length;
      opts.forEach((o, i) => o.classList.toggle("focused", i === focusIdx));
      opts[focusIdx].scrollIntoView({ block: "nearest" });
    }

    function close() {
      menu.hidden = true;
      wrap.classList.remove("open", "drop-up");
      btn.setAttribute("aria-expanded", "false");
      focusIdx = -1;
    }

    function open() {
      if (sel.disabled) return;
      document.querySelectorAll(".zev-cselect.open").forEach((el) => {
        if (el !== wrap) {
          el.classList.remove("open", "drop-up");
          const m = el.querySelector(".zev-cselect-menu");
          if (m) m.hidden = true;
          const b = el.querySelector(".zev-cselect-btn");
          if (b) b.setAttribute("aria-expanded", "false");
        }
      });
      renderMenu();
      menu.hidden = false;
      wrap.classList.add("open");
      btn.setAttribute("aria-expanded", "true");
      const rect = btn.getBoundingClientRect();
      if (window.innerHeight - rect.bottom < 250 && rect.top > 200) {
        wrap.classList.add("drop-up");
      }
      const selIdx = Math.max(0, sel.selectedIndex);
      highlight(selIdx);
    }

    function choose(idx) {
      if (idx < 0 || idx >= sel.options.length || sel.options[idx].disabled) return;
      sel.selectedIndex = idx;
      syncLabel();
      close();
      sel.dispatchEvent(new Event("change", { bubbles: true }));
      btn.focus();
    }

    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      if (menu.hidden) open(); else close();
    });
    btn.addEventListener("keydown", (e) => {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        if (menu.hidden) open();
        else highlight(focusIdx + (e.key === "ArrowDown" ? 1 : -1));
      } else if (e.key === "Home" && !menu.hidden) {
        e.preventDefault(); highlight(0);
      } else if (e.key === "End" && !menu.hidden) {
        e.preventDefault(); highlight(sel.options.length - 1);
      } else if (e.key === "Enter" || e.key === " ") {
        if (!menu.hidden && focusIdx >= 0) {
          e.preventDefault();
          const opts = [...menu.querySelectorAll(".zev-cselect-opt:not(:disabled)")];
          if (opts[focusIdx]) choose(Number(opts[focusIdx].dataset.idx));
        }
      } else if (e.key === "Escape" && !menu.hidden) {
        e.preventDefault(); close();
      }
    });
    menu.addEventListener("click", (e) => {
      const opt = e.target.closest(".zev-cselect-opt");
      if (!opt || opt.disabled) return;
      choose(Number(opt.dataset.idx));
    });
    document.addEventListener("click", (e) => {
      if (!menu.hidden && !wrap.contains(e.target)) close();
    });
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !menu.hidden) { close(); btn.focus(); }
    });
    sel.addEventListener("change", syncLabel);
    new MutationObserver(syncLabel).observe(sel, { childList: true, subtree: true, attributes: true, attributeFilter: ["disabled"] });

    syncLabel();
    sel.parentNode.insertBefore(wrap, sel);
    wrap.appendChild(sel);
    wrap.appendChild(btn);
    wrap.appendChild(menu);
  }

  function scanSelects(root = document) {
    root.querySelectorAll("select:not([data-zev-select='1'])").forEach(buildCustomSelect);
  }

  window.ZevSelect = { scan: scanSelects };
  scanSelects();
  new MutationObserver(() => scanSelects()).observe(document.body, { childList: true, subtree: true });
})();

// === APIs & Integrations Settings Panel with ? Step-by-Step Help Popovers ===
window.openZevSettingsSection = function (tab) {
  const dlg = $("settings");
  if (!dlg) return;
  if (!dlg.open) dlg.showModal();
  settingsTab(tab || "integrations");
};

const API_HELP_GUIDES = {
  google: {
    title: "How to get Google OAuth Client ID & Secret",
    links: [
      { label: "Google Cloud Credentials", url: "https://console.cloud.google.com/apis/credentials" },
      { label: "Enable Google APIs Library", url: "https://console.cloud.google.com/apis/library" },
      { label: "OAuth Consent Screen", url: "https://console.cloud.google.com/apis/consent" },
    ],
    steps: [
      "Open Google Cloud Console and select or create a project (e.g. ZevBot).",
      "In APIs & Services -> Library, enable: Gmail API, YouTube Data API v3, Google Search Console API, and Google Analytics Data API.",
      "Open OAuth Consent Screen -> External -> add your Gmail as a Test User.",
      "Open Credentials -> + Create Credentials -> OAuth Client ID -> Web application.",
      "Under Authorized redirect URIs, paste ALL the Redirect URIs shown below (Gmail, YouTube, Search Console, Colab).",
      "Copy Client ID (*.apps.googleusercontent.com) and Client Secret, paste them here, and click Save.",
    ],
  },
  meta: {
    title: "How to get Meta App ID & App Secret (Facebook, Instagram & Meta Ads)",
    links: [
      { label: "Meta for Developers Apps", url: "https://developers.facebook.com/apps/" },
      { label: "Meta Business Settings", url: "https://business.facebook.com/settings/" },
    ],
    steps: [
      "Open Meta for Developers -> Create App -> select Business type.",
      "Add Facebook Login for Business, Instagram Graph API, and Marketing API.",
      "In Facebook Login Settings -> Valid OAuth Redirect URIs, paste the Meta Redirect URI shown below.",
      "Go to App Settings -> Basic and copy your App ID and App Secret.",
      "Optional: copy your Meta Ad Account ID (act_...) from Ads Manager / Business Settings.",
    ],
  },
  googleAds: {
    title: "How to get Google Ads Developer Token & Customer ID",
    links: [{ label: "Google Ads API Center", url: "https://ads.google.com/aw/apicenter" }],
    steps: [
      "Sign in to your Google Ads Manager (MCC) account -> Tools & Settings -> Setup -> API Center.",
      "Copy your Developer Token (apply for Basic Access if still on Test Access).",
      "Copy your 10-digit Customer ID (e.g. 123-456-7890) from top-right of Google Ads.",
      "Google Ads uses the same Google OAuth credentials saved above.",
    ],
  },
  elevenlabs: {
    title: "How to get ElevenLabs API Key (Voiceover)",
    links: [{ label: "ElevenLabs API Keys", url: "https://elevenlabs.io/app/settings/api-keys" }],
    steps: [
      "Open ElevenLabs -> Profile -> API Keys -> Create API Key.",
      "Copy the key and paste it here. ZevBot uses it for voiceovers and word timings.",
    ],
  },
  composio: {
    title: "How to get your Composio API key",
    links: [{ label: "Composio", url: "https://dashboard.composio.dev" }],
    steps: [
      "Sign in to your own Composio account (there is a free plan) and open your project.",
      "Open Settings -> Project Settings -> API Keys and copy the project API key (it starts with ak_).",
      "Paste it here and save. Then open Connect apps and connect Slack, Notion, Google Sheets and others.",
      "Your apps are connected in your own Composio account. ZevBot has no shared key.",
    ],
  },
  gemini: {
    title: "How to get a Gemini API key",
    links: [{ label: "Google AI Studio API Keys", url: "https://aistudio.google.com/app/apikey" }],
    steps: [
      "Open Google AI Studio -> Get API key -> Create API key.",
      "Paste it here and press Save, then Test. Voice typing starts using it at once.",
      "Voice typing has a free tier. Google may use free-tier audio to improve its products; a paid key keeps it out.",
    ],
  },
  linkedin: {
    title: "How to get LinkedIn Client ID & Secret",
    links: [{ label: "LinkedIn Developers", url: "https://www.linkedin.com/developers/apps" }],
    steps: [
      "Open LinkedIn Developers -> Create app, then add Sign In with LinkedIn using OpenID Connect and Share on LinkedIn.",
      "Under Auth, paste the LinkedIn Redirect URI shown below.",
      "Request openid, profile, email and w_member_social. Add Community Management API if you also post as a Company Page.",
      "Copy Client ID and Client Secret, paste them here, click Save, then Connect LinkedIn.",
    ],
  },
  tiktok: {
    title: "How to get TikTok Client Key & Secret",
    links: [{ label: "TikTok for Developers", url: "https://developers.tiktok.com/apps" }],
    steps: [
      "Open TikTok for Developers -> Manage apps -> create or select an app.",
      "Add Login Kit and Content Posting API, and turn on Direct Post.",
      "Paste the TikTok Redirect URI shown below. Request user.info.basic, user.info.profile, user.info.stats, video.upload, video.publish and video.list.",
      "Copy Client Key and Client Secret, paste them here, click Save, then Connect TikTok.",
    ],
  },
  github: {
    title: "How to get GitHub Personal Access Token",
    links: [{ label: "GitHub Personal Access Tokens", url: "https://github.com/settings/tokens" }],
    steps: [
      "Open GitHub -> Settings -> Developer settings -> Personal access tokens.",
      "Generate a token with repo & workflow scopes and paste it here (or keep server GH_TOKEN).",
    ],
  },
};

function renderApiHelp(key) {
  const g = API_HELP_GUIDES[key];
  if (!g) return "";
  return '<div class="api-help-box" id="api-help-' + key + '" hidden>' +
    '<div class="api-help-title">' + esc(g.title) + '</div>' +
    '<ol class="api-help-steps">' + g.steps.map((s) => '<li>' + esc(s) + '</li>').join("") + '</ol>' +
    '<div class="api-help-links">' + g.links.map((l) => '<a href="' + esc(l.url) + '" target="_blank" rel="noopener noreferrer" class="api-help-link">' + esc(l.label) + ' ↗</a>').join("") + '</div>' +
    '</div>';
}

function apiStatusPill(configured, source) {
  if (!configured) return '<span class="api-pill off">Not configured</span>';
  return '<span class="api-pill on">Configured' + (source === "env" ? ' · Server env' : '') + '</span>';
}

function apiCopyRow(label, uri) {
  return '<div class="api-copy-row"><span>' + esc(label) + '</span><code>' + esc(uri) + '</code><button type="button" class="nb-btn sm" data-copy-uri="' + esc(uri) + '">Copy</button></div>';
}

// ---- Websites: the owner's own sites, each with its Content API (docs/content-api.md) ----
let contentSites = [];
function siteCard(s, another = false) {
  const field = (label, name, value, hint, attrs = "") => `<label><span>${label}</span><input name="${name}" value="${esc(value || "")}" placeholder="${esc(hint)}" autocomplete="off" ${attrs}></label>`;
  return `<form class="api-card" data-site-form="${esc(s?.id || "")}">
    <div class="api-card-head"><div><b>${esc(s?.name || (another ? "Add another website" : "Add a website"))}</b><small>${esc(s ? s.domain : "Bots write, schedule and publish articles on it")}</small></div></div>
    <div class="api-fields">
      ${field("Name", "name", s?.name, "My Shop", "required maxlength=60")}
      ${field("Domain", "domain", s?.domain, "example.com", "required maxlength=180")}
      ${field("Content API address", "api", s?.api, "https://example.com/api/content/v1", 'required type="url" maxlength=300')}
      <label><span>API token</span><input name="token" type="password" autocomplete="new-password" maxlength="2000" placeholder="${s ? "Leave blank to keep the saved token" : "Paste the token"}" ${s ? "" : "required"}></label>
      ${field("Author shown on articles", "author", s?.author, "Example Team", "maxlength=80")}
      <label><span>Color</span><input name="color" type="color" value="${esc(s?.color || "#4f7cff")}"></label>
    </div>
    <label class="gemini-media"><input type="checkbox" name="scheduling" ${s?.scheduling ? "checked" : ""}><span><b>The website schedules posts itself</b><small>On: drafts and scheduled posts live on the website. Off: ZevBot keeps them and publishes at the set time.</small></span></label>
    <div class="api-foot"><button type="submit" class="nb-btn primary">${s ? "Save" : "Connect website"}</button>${s ? `<button type="button" class="nb-btn" data-site-remove="${esc(s.id)}">Remove</button>` : ""}</div>
  </form>`;
}
function showWebsites(sites) {
  contentSites = sites;
  $("websites-body").innerHTML = '<p class="permission-note" style="margin-bottom:14px">Connect as many websites as you like, each with its own Content API and token. Tokens stay on the server and are never shown again or given to a model.</p>' + sites.map((s) => siteCard(s)).join("") + siteCard(null, sites.length > 0);
}
async function loadWebsites() {
  $("websites-status").textContent = "";
  try { showWebsites((await api("GET", "/api/content-sites")).sites); }
  catch (e) { $("websites-body").innerHTML = '<p class="permission-note">' + esc(e.message) + "</p>"; }
}
$("websites-panel").addEventListener("submit", async (event) => {
  const form = event.target.closest("[data-site-form]");
  if (!form) return;
  event.preventDefault();
  const v = Object.fromEntries(["name", "domain", "api", "token", "author", "color"].map((k) => [k, form.elements[k].value.trim()]));
  const slug = v.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 40);
  const id = form.dataset.siteForm || slug;
  const st = $("websites-status"), button = form.querySelector('[type="submit"]');
  if (!id) { st.textContent = "Give the website a name with letters or digits."; return; }
  if (!form.dataset.siteForm && contentSites.some((s) => s.id === id)) { st.textContent = "A website with this name is already connected."; return; }
  button.disabled = true;
  try {
    showWebsites((await api("PUT", `/api/content-sites/${encodeURIComponent(id)}`, { ...v, scheduling: form.elements.scheduling.checked })).sites);
    st.textContent = "Saved.";
  } catch (e) { st.textContent = e.message; button.disabled = false; }
});
$("websites-panel").addEventListener("click", async (event) => {
  const id = event.target.closest("[data-site-remove]")?.dataset.siteRemove;
  if (!id || !confirm("Disconnect this website from ZevBot? Nothing changes on the website itself.")) return;
  try { showWebsites((await api("DELETE", `/api/content-sites/${encodeURIComponent(id)}`)).sites); $("websites-status").textContent = "Removed."; }
  catch (e) { $("websites-status").textContent = e.message; }
});

async function loadIntegrations() {
  const body = $("integrations-body");
  const st = $("integrations-status");
  if (!body) return;
  st.textContent = "";
  body.innerHTML = '<p class="permission-note">Loading API settings…</p>';
  try {
    const d = await api("GET", "/api/settings/integrations");
    d.linkedin = d.linkedin || {};
    d.tiktok = d.tiktok || {};
    d.composio = d.composio || {};
    const r = d.redirectUris || {};
    body.innerHTML = [
      '<p class="permission-note" style="margin-bottom:14px">Add your API keys once here. Secrets are encrypted on the server and never shown back in plain text. Click <b>?</b> beside any API for step-by-step instructions and direct links.</p>',

      '<form class="api-card" data-api-form="google">',
        '<div class="api-card-head"><div><b>Google OAuth</b><small>Gmail, YouTube, Search Console &amp; GA4</small></div><div class="api-card-actions">' + apiStatusPill(d.google.configured, d.google.source) + '<button type="button" class="api-help-btn" data-toggle-help="google" title="Step-by-step setup guide">?</button></div></div>',
        renderApiHelp("google"),
        '<div class="api-copy-group">' + apiCopyRow("Gmail URI", r.gmail || "") + apiCopyRow("YouTube URI", r.youtube || "") + apiCopyRow("Websites URI", r.googleSites || "") + apiCopyRow("Colab URI", r.colab || "") + '</div>',
        '<div class="api-fields">',
          '<label><span>Client ID</span><input name="googleClientId" value="' + esc(d.google.clientId || "") + '" placeholder="123456.apps.googleusercontent.com" autocomplete="off" /></label>',
          '<label><span>Client Secret ' + (d.google.clientSecretHint ? '<small>(' + esc(d.google.clientSecretHint) + ')</small>' : '') + '</span><input name="googleClientSecret" type="password" placeholder="' + (d.google.clientSecretConfigured ? 'Leave blank to keep saved secret' : 'GOCSPX-...') + '" autocomplete="new-password" /></label>',
        '</div>',
        '<div class="api-foot"><button type="submit" class="nb-btn primary">Save Google OAuth</button>' +
          (d.google.configured ? '<button type="button" class="nb-btn" data-connect-direct="/api/connections/gmail/connect">' + (d.google.gmailConnected ? 'Reconnect Gmail' : 'Connect Gmail') + '</button><button type="button" class="nb-btn" data-connect-direct="/api/connections/google-sites/connect">' + (d.google.sitesConnected ? 'Reconnect Websites' : 'Connect Websites') + '</button><button type="button" class="nb-btn" data-connect-direct="/api/connections/youtube/connect">' + (d.google.youtubeConnected ? 'Reconnect YouTube' : 'Connect YouTube') + '</button>' : '') +
        '</div>',
      '</form>',

      '<form class="api-card" data-api-form="meta">',
        '<div class="api-card-head"><div><b>Meta (Facebook, Instagram &amp; Meta Ads)</b><small>Auto-publishing, Page stats &amp; paused ad plans</small></div><div class="api-card-actions">' + apiStatusPill(d.meta.configured, d.meta.source) + '<button type="button" class="api-help-btn" data-toggle-help="meta" title="Step-by-step setup guide">?</button></div></div>',
        renderApiHelp("meta"),
        '<div class="api-copy-group">' + apiCopyRow("Meta Redirect URI", r.meta || "") + '</div>',
        '<div class="api-fields">',
          '<label><span>App ID</span><input name="metaAppId" value="' + esc(d.meta.appId || "") + '" placeholder="123456789012345" autocomplete="off" /></label>',
          '<label><span>App Secret ' + (d.meta.appSecretHint ? '<small>(' + esc(d.meta.appSecretHint) + ')</small>' : '') + '</span><input name="metaAppSecret" type="password" placeholder="' + (d.meta.appSecretConfigured ? 'Leave blank to keep saved secret' : 'Paste Meta App Secret') + '" autocomplete="new-password" /></label>',
          '<label><span>Ad Account ID (optional)</span><input name="metaAdAccountId" value="' + esc(d.meta.adAccountId || "") + '" placeholder="act_123456789" autocomplete="off" /></label>',
          '<label><span>System User Token (optional) ' + (d.meta.systemTokenHint ? '<small>(' + esc(d.meta.systemTokenHint) + ')</small>' : '') + '</span><input name="metaSystemToken" type="password" placeholder="' + (d.meta.systemTokenConfigured ? 'Leave blank to keep saved token' : 'EAAB...') + '" autocomplete="new-password" /></label>',
        '</div>',
        '<div class="api-foot"><button type="submit" class="nb-btn primary">Save Meta</button>' +
          (d.meta.configured ? '<button type="button" class="nb-btn" data-connect-direct="/api/connections/meta/connect">' + (d.meta.connected ? 'Reconnect Meta' : 'Connect Meta') + '</button>' : '') +
        '</div>',
      '</form>',

      '<form class="api-card" data-api-form="linkedin">',
        '<div class="api-card-head"><div><b>LinkedIn</b><small>Member and optional Company Page posting &amp; stats</small></div><div class="api-card-actions">' + apiStatusPill(d.linkedin.configured, d.linkedin.source) + '<button type="button" class="api-help-btn" data-toggle-help="linkedin" title="Step-by-step setup guide">?</button></div></div>',
        renderApiHelp("linkedin"),
        '<div class="api-copy-group">' + apiCopyRow("LinkedIn URI", r.linkedin || "") + '</div>',
        '<div class="api-fields">',
          '<label><span>Client ID</span><input name="linkedinClientId" value="' + esc(d.linkedin.clientId || "") + '" placeholder="LinkedIn Client ID" autocomplete="off" /></label>',
          '<label><span>Client Secret ' + (d.linkedin.clientSecretHint ? '<small>(' + esc(d.linkedin.clientSecretHint) + ')</small>' : '') + '</span><input name="linkedinClientSecret" type="password" placeholder="' + (d.linkedin.clientSecretConfigured ? 'Leave blank to keep saved secret' : 'Paste LinkedIn Client Secret') + '" autocomplete="new-password" /></label>',
          '<label><span>Organization ID (optional)</span><input name="linkedinOrgId" value="' + esc(d.linkedin.orgId || "") + '" placeholder="Company Page numeric ID" autocomplete="off" /></label>',
        '</div>',
        (d.linkedin.connected ? '<p class="permission-note">Connected' + (d.linkedin.account ? ' as ' + esc(d.linkedin.account) : '') + '. Planner posts to a linked LinkedIn profile go out through the API.</p>' : '') +
        '<div class="api-foot"><button type="submit" class="nb-btn primary">Save LinkedIn</button>' +
          (d.linkedin.configured ? '<button type="button" class="nb-btn" data-connect-direct="/api/connections/linkedin/connect">' + (d.linkedin.connected ? 'Reconnect LinkedIn' : 'Connect LinkedIn') + '</button>' : '') +
          (d.linkedin.connected ? '<button type="button" class="nb-btn" data-disconnect-direct="/api/connections/linkedin">Disconnect</button>' : '') +
        '</div>',
      '</form>',

      '<form class="api-card" data-api-form="tiktok">',
        '<div class="api-card-head"><div><b>TikTok</b><small>Content Posting API v2 videos, photos &amp; creator stats</small></div><div class="api-card-actions">' + apiStatusPill(d.tiktok.configured, d.tiktok.source) + '<button type="button" class="api-help-btn" data-toggle-help="tiktok" title="Step-by-step setup guide">?</button></div></div>',
        renderApiHelp("tiktok"),
        '<div class="api-copy-group">' + apiCopyRow("TikTok URI", r.tiktok || "") + '</div>',
        '<div class="api-fields">',
          '<label><span>Client Key</span><input name="tiktokClientKey" value="' + esc(d.tiktok.clientKey || "") + '" placeholder="TikTok Client Key" autocomplete="off" /></label>',
          '<label><span>Client Secret ' + (d.tiktok.clientSecretHint ? '<small>(' + esc(d.tiktok.clientSecretHint) + ')</small>' : '') + '</span><input name="tiktokClientSecret" type="password" placeholder="' + (d.tiktok.clientSecretConfigured ? 'Leave blank to keep saved secret' : 'Paste TikTok Client Secret') + '" autocomplete="new-password" /></label>',
        '</div>',
        (d.tiktok.connected ? '<p class="permission-note">Connected' + (d.tiktok.account ? ' as ' + esc(d.tiktok.account) : '') + '. Planner posts to a linked TikTok account go out through the API.</p>' : '') +
        '<div class="api-foot"><button type="submit" class="nb-btn primary">Save TikTok</button>' +
          (d.tiktok.configured ? '<button type="button" class="nb-btn" data-connect-direct="/api/connections/tiktok/connect">' + (d.tiktok.connected ? 'Reconnect TikTok' : 'Connect TikTok') + '</button>' : '') +
          (d.tiktok.connected ? '<button type="button" class="nb-btn" data-disconnect-direct="/api/connections/tiktok">Disconnect</button>' : '') +
        '</div>',
      '</form>',

      '<form class="api-card" data-api-form="googleAds">',
        '<div class="api-card-head"><div><b>Google Ads</b><small>Paused-only Google Ads campaign planning</small></div><div class="api-card-actions">' + apiStatusPill(d.googleAds.configured, d.googleAds.source) + '<button type="button" class="api-help-btn" data-toggle-help="googleAds" title="Step-by-step setup guide">?</button></div></div>',
        renderApiHelp("googleAds"),
        '<div class="api-fields">',
          '<label><span>Developer Token ' + (d.googleAds.developerTokenHint ? '<small>(' + esc(d.googleAds.developerTokenHint) + ')</small>' : '') + '</span><input name="googleAdsDeveloperToken" type="password" placeholder="' + (d.googleAds.developerTokenConfigured ? 'Leave blank to keep saved token' : 'Paste Developer Token') + '" autocomplete="new-password" /></label>',
          '<label><span>Customer ID</span><input name="googleAdsCustomerId" value="' + esc(d.googleAds.customerId || "") + '" placeholder="123-456-7890" autocomplete="off" /></label>',
        '</div>',
        '<div class="api-foot"><button type="submit" class="nb-btn primary">Save Google Ads</button></div>',
      '</form>',

      '<form class="api-card" data-api-form="elevenlabs">',
        '<div class="api-card-head"><div><b>ElevenLabs (Voiceover)</b><small>Voices for videos, and the time of every word</small></div><div class="api-card-actions">' + apiStatusPill(d.elevenlabs.configured, d.elevenlabs.source) + '<button type="button" class="api-help-btn" data-toggle-help="elevenlabs" title="Step-by-step setup guide">?</button></div></div>',
        renderApiHelp("elevenlabs"),
        '<div class="api-fields">',
          '<label><span>API Key ' + (d.elevenlabs.apiKeyHint ? '<small>(' + esc(d.elevenlabs.apiKeyHint) + ')</small>' : '') + '</span><input name="elevenlabsApiKey" type="password" placeholder="' + (d.elevenlabs.configured ? 'Leave blank to keep saved key' : 'sk_...') + '" autocomplete="new-password" /></label>',
        '</div>',
        '<div class="api-foot"><button type="submit" class="nb-btn primary">Save ElevenLabs</button></div>',
      '</form>',

      '<form class="api-card" data-api-form="gemini">',
        '<div class="api-card-head"><div><b>Gemini API (Voice typing)</b><small>Live voice typing in the languages you speak</small></div><div class="api-card-actions">' + apiStatusPill(d.gemini.configured, d.gemini.source) + '<button type="button" class="api-help-btn" data-toggle-help="gemini" title="Step-by-step setup guide">?</button></div></div>',
        renderApiHelp("gemini"),
        '<div class="api-fields">',
          '<label><span>API Key ' + (d.gemini.apiKeyHint ? '<small>(' + esc(d.gemini.apiKeyHint) + ')</small>' : '') + '</span><input name="geminiApiKey" type="password" placeholder="' + (d.gemini.configured ? 'Leave blank to keep saved key' : 'AIza...') + '" autocomplete="new-password" /></label>',
        '</div>',
        '<label class="gemini-media"><input type="checkbox" data-gemini-media' + (d.gemini.media ? ' checked' : '') + '><span><b>Also use it for AI images and videos</b><small>Off: this key is only for voice typing, and no bot can make a paid image or video with it.</small></span></label>',
        '<div class="api-foot"><button type="button" class="nb-btn" data-test-voice' + (d.gemini.configured ? '' : ' disabled') + '>Test voice typing</button><button type="submit" class="nb-btn primary">Save Gemini</button></div>',
        '<p class="media-note" data-voice-result role="status"></p>',
      '</form>',

      '<form class="api-card" data-api-form="composio">',
        '<div class="api-card-head"><div><b>Composio</b><small>Slack, Notion, Google Sheets and hundreds of other apps, through your own account</small></div><div class="api-card-actions">' + apiStatusPill(d.composio.configured, d.composio.source) + '<button type="button" class="api-help-btn" data-toggle-help="composio" title="Step-by-step setup guide">?</button></div></div>',
        renderApiHelp("composio"),
        '<div class="api-fields">',
          '<label><span>API Key ' + (d.composio.apiKeyHint ? '<small>(' + esc(d.composio.apiKeyHint) + ')</small>' : '') + '</span><input name="composioApiKey" type="password" placeholder="' + (d.composio.configured ? 'Leave blank to keep saved key' : 'ak_...') + '" autocomplete="new-password" /></label>',
        '</div>',
        '<div class="api-foot">' + (d.composio.source === "settings" ? '<button type="button" class="nb-btn" data-clear-api="composio">Remove key</button>' : '') + '<button type="submit" class="nb-btn primary">Save Composio</button></div>',
      '</form>',

      '<form class="api-card" data-api-form="github">',
        '<div class="api-card-head"><div><b>GitHub Token</b><small>Repository access, PRs &amp; APK build checks</small></div><div class="api-card-actions">' + apiStatusPill(d.github.configured, d.github.source) + '<button type="button" class="api-help-btn" data-toggle-help="github" title="Step-by-step setup guide">?</button></div></div>',
        renderApiHelp("github"),
        '<div class="api-fields">',
          '<label><span>Personal Access Token ' + (d.github.tokenHint ? '<small>(' + esc(d.github.tokenHint) + ')</small>' : '') + '</span><input name="githubToken" type="password" placeholder="' + (d.github.configured ? 'Leave blank to keep active token' : 'ghp_...') + '" autocomplete="new-password" /></label>',
        '</div>',
        '<div class="api-foot"><button type="submit" class="nb-btn primary">Save GitHub</button></div>',
      '</form>',
    ].join("");
  } catch (e) {
    body.innerHTML = '<p class="permission-note">' + esc(e.message || "Could not load API settings.") + '</p>';
  }
}

document.addEventListener("click", async (event) => {
  const helpBtn = event.target.closest("[data-toggle-help]");
  if (helpBtn) {
    const box = $("api-help-" + helpBtn.dataset.toggleHelp);
    if (box) box.hidden = !box.hidden;
    return;
  }
  const copyBtn = event.target.closest("[data-copy-uri]");
  if (copyBtn) {
    try {
      await navigator.clipboard.writeText(copyBtn.dataset.copyUri || "");
      const old = copyBtn.textContent;
      copyBtn.textContent = "Copied!";
      setTimeout(() => { copyBtn.textContent = old; }, 1400);
    } catch {}
    return;
  }
  const connBtn = event.target.closest("[data-connect-direct]");
  if (connBtn) {
    const st = $("integrations-status");
    connBtn.disabled = true;
    try {
      const r = await api("POST", connBtn.dataset.connectDirect, {});
      if (r && r.url) location.href = r.url;
    } catch (e) {
      if (st) st.textContent = e.message || "Could not start OAuth connection.";
      connBtn.disabled = false;
    }
    return;
  }
  const discBtn = event.target.closest("[data-disconnect-direct]");
  if (discBtn) {
    const st = $("integrations-status");
    discBtn.disabled = true;
    try {
      await api("DELETE", discBtn.dataset.disconnectDirect);
      await loadIntegrations();
      if (st) st.textContent = "Disconnected.";
    } catch (e) {
      if (st) st.textContent = e.message || "Could not disconnect.";
      discBtn.disabled = false;
    }
    return;
  }
  const clearKey = event.target.closest("[data-clear-api]");
  if (clearKey) {
    if (!confirm("Remove this key from ZevBot?")) return;
    try {
      await api("PUT", "/api/settings/integrations", { clear: clearKey.dataset.clearApi });
      appCatalog = [];
      await loadIntegrations();
      $("integrations-status").textContent = "Removed.";
    } catch (e) { $("integrations-status").textContent = e.message; }
    return;
  }
  const pvMode = event.target.closest("[data-preview-mode]");
  if (pvMode) {
    const card = pvMode.closest(".zev-preview-card");
    if (!card) return;
    card.dataset.mode = pvMode.dataset.previewMode;
    card.querySelectorAll("[data-preview-mode]").forEach((b) => b.classList.toggle("on", b === pvMode));
    return;
  }
  const pvToggle = event.target.closest("[data-preview-toggle]");
  if (pvToggle) {
    const card = pvToggle.closest(".zev-preview-card");
    if (!card) return;
    const body = card.querySelector(".zev-preview-body");
    if (body) {
      body.hidden = !body.hidden;
      pvToggle.textContent = body.hidden ? "Expand" : "Collapse";
    }
    return;
  }
  const pvOpen = event.target.closest("[data-preview-open]");
  if (pvOpen) {
    const card = pvOpen.closest(".zev-preview-card");
    const frame = card && card.querySelector("iframe");
    if (frame && frame.srcdoc) {
      const blob = new Blob([frame.srcdoc], { type: "text/html" });
      window.open(URL.createObjectURL(blob), "_blank", "noopener,noreferrer");
    }
  }
});

document.addEventListener("click", async (event) => {
  const test = event.target.closest("[data-test-voice]");
  if (!test) return;
  const note = test.closest("form").querySelector("[data-voice-result]");
  test.disabled = true;
  note.textContent = "Asking Gemini…";
  try { note.textContent = (await api("GET", "/api/voice-live/check")).message; }
  catch (e) { note.textContent = e.message; }
  test.disabled = false;
});

document.addEventListener("change", async (event) => {
  const box = event.target.closest("[data-gemini-media]");
  if (!box) return;
  try { await api("PUT", "/api/preferences/media", { geminiMedia: box.checked }); }
  catch (e) {
    box.checked = !box.checked;
    const st = $("integrations-status");
    if (st) st.textContent = e.message;
  }
});

document.addEventListener("submit", async (event) => {
  const form = event.target.closest("form[data-api-form]");
  if (!form) return;
  event.preventDefault();
  const st = $("integrations-status");
  const btn = form.querySelector('button[type="submit"]');
  if (btn) btn.disabled = true;
  if (st) st.textContent = "Saving…";
  try {
    const payload = {};
    for (const [k, v] of new FormData(form).entries()) {
      if (String(v).trim()) payload[k] = String(v).trim();
    }
    await api("PUT", "/api/settings/integrations", payload);
    await loadIntegrations();
    if (st) st.textContent = "Saved securely.";
  } catch (e) {
    if (st) st.textContent = e.message || "Could not save.";
  } finally {
    if (btn) btn.disabled = false;
  }
});

// === Inline Sandboxed Live Preview for html-preview / preview fenced code blocks ===
(function attachLivePreviewObserver() {
  function upgradePreviews(root) {
    if (!root || !root.querySelectorAll) return;
    root.querySelectorAll("pre > code").forEach((code) => {
      if (code.dataset.previewUpgraded) return;
      const cls = code.className || "";
      const raw = code.textContent || "";
      const isPreview = /language-(html-preview|preview)/i.test(cls) ||
        (/language-html/i.test(cls) && /<!doctypes+html|<html[s>]/i.test(raw));
      if (!isPreview || !raw.trim()) return;
      code.dataset.previewUpgraded = "1";
      const pre = code.parentElement;
      if (!pre || !pre.parentElement) return;
      const card = document.createElement("div");
      card.className = "zev-preview-card";
      card.dataset.mode = "desktop";
      card.innerHTML =
        '<div class="zev-preview-head">' +
          '<span class="zev-preview-title">Live Preview</span>' +
          '<div class="zev-preview-actions">' +
            '<button type="button" class="nb-btn sm on" data-preview-mode="desktop">Desktop</button>' +
            '<button type="button" class="nb-btn sm" data-preview-mode="mobile">Mobile</button>' +
            '<button type="button" class="nb-btn sm" data-preview-open="1">Open tab ↗</button>' +
            '<button type="button" class="nb-btn sm" data-preview-toggle="1">Collapse</button>' +
          '</div>' +
        '</div>' +
        '<div class="zev-preview-body"><iframe class="zev-preview-frame" sandbox="allow-scripts allow-forms" referrerpolicy="no-referrer"></iframe></div>';
      const iframe = card.querySelector("iframe");
      iframe.srcdoc = raw;
      pre.parentElement.insertBefore(card, pre);
    });
  }
  const msgEl = document.getElementById("messages");
  if (msgEl && typeof MutationObserver !== "undefined") {
    upgradePreviews(msgEl);
    new MutationObserver(() => upgradePreviews(msgEl)).observe(msgEl, { childList: true, subtree: true });
  }
})();

// Voice typing: Gemini Live through the server (live Roman Urdu or English), with MediaRecorder
// + SpeechRecognition + cleanup kept as the fallback when there is no Gemini key or Live fails.
(() => {
  const btn = $("voice-btn");
  const overlay = $("voice-overlay");
  const labelEl = $("voice-label");
  const timerEl = $("voice-timer");
  const previewEl = $("voice-preview");
  const barsEl = $("voice-bars");
  const cancelBtn = $("voice-cancel");
  const doneBtn = $("voice-done");
  const toastEl = $("voice-toast");
  if (!btn || !overlay || !barsEl) return;

  const BAR_COUNT = 20;
  const bars = [];
  for (let i = 0; i < BAR_COUNT; i++) {
    const b = document.createElement("span");
    b.className = "voice-bar";
    b.style.setProperty("--i", String(i));
    barsEl.appendChild(b);
    bars.push(b);
  }

  let state = "idle";
  let stream = null;
  let recorder = null;
  let chunks = [];
  let audioCtx = null;
  let analyser = null;
  let rafId = 0;
  let timerId = 0;
  let startedAt = 0;
  let abortCtrl = null;
  let toastTimer = 0;
  let speechRec = null;
  let finalSegments = [];
  let interimTranscript = "";
  let speechStopping = false;
  let speechEndResolve = null;
  let live = null;
  let liveBroke = false;

  // ---- Gemini Live: 16 kHz PCM to /api/voice-live, phrases come back cleaned ----
  function liveOn() {
    return !!(live && live.ready && !live.failed);
  }

  function liveText() {
    if (!live) return "";
    const parts = [...live.segs.keys()].sort((a, b) => a - b).map((k) => {
      const seg = live.segs.get(k);
      return (seg.clean || seg.raw || "").trim();
    });
    if (live.interim.trim()) parts.push(live.interim.trim());
    return parts.filter(Boolean).join(" ");
  }

  // What was understood so far; the newest words stay in view.
  function showHeard(text) {
    if (!previewEl) return;
    previewEl.textContent = text;
    previewEl.hidden = !text;
    previewEl.scrollTop = previewEl.scrollHeight;
  }

  function renderLive() {
    if (!previewEl || !liveOn()) return;
    const text = liveText();
    showHeard(text);
  }

  function closeLive() {
    const L = live;
    live = null;
    if (!L) return;
    try { L.proc && L.proc.disconnect(); } catch {}
    try { L.src && L.src.disconnect(); } catch {}
    try { L.mute && L.mute.disconnect(); } catch {}
    if (L.proc) L.proc.onaudioprocess = null;
    if (L.doneResolve) L.doneResolve();
    L.ws.onmessage = L.ws.onclose = L.ws.onerror = null;
    try { L.ws.close(); } catch {}
  }

  function liveFailed(L) {
    if (live !== L || L.failed) return;
    L.failed = true;
    if (L.ready) liveBroke = true;
    if (L.doneResolve) L.doneResolve();
    // Hand back to the browser's own recognition for the preview; the recording continues.
    if (state === "recording" && !speechRec) startSpeechRec();
  }

  function startLive() {
    if (!audioCtx || !stream || typeof WebSocket === "undefined" || !audioCtx.createScriptProcessor) return;
    let ws;
    try {
      ws = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/api/voice-live");
    } catch {
      return;
    }
    ws.binaryType = "arraybuffer";
    const L = { ws, ready: false, failed: false, segs: new Map(), interim: "", doneText: null, doneResolve: null, queue: [], buf: [], pos: 0 };
    live = L;
    const ratio = audioCtx.sampleRate / 16000;
    const send = (pcm) => {
      if (L.failed) return;
      if (L.ready && ws.readyState === 1) ws.send(pcm);
      else if (L.queue.length < 300) L.queue.push(pcm);
    };
    try {
      L.src = audioCtx.createMediaStreamSource(stream);
      L.proc = audioCtx.createScriptProcessor(4096, 1, 1);
      L.mute = audioCtx.createGain();
      L.mute.gain.value = 0;
      L.src.connect(L.proc);
      L.proc.connect(L.mute);
      L.mute.connect(audioCtx.destination);
    } catch {
      closeLive();
      return;
    }
    L.proc.onaudioprocess = (ev) => {
      if (live !== L || L.failed || state !== "recording") return;
      const input = ev.inputBuffer.getChannelData(0);
      let t = L.pos;
      for (; t + ratio <= input.length; t += ratio) {
        const a = Math.floor(t);
        const b = Math.max(a + 1, Math.floor(t + ratio));
        let sum = 0;
        for (let k = a; k < b; k++) sum += input[k];
        L.buf.push(sum / (b - a));
      }
      L.pos = Math.max(0, t - input.length);
      while (L.buf.length >= 1600) {
        const chunk = L.buf.splice(0, 1600);
        const pcm = new Int16Array(chunk.length);
        for (let i = 0; i < chunk.length; i++) {
          const v = Math.max(-1, Math.min(1, chunk[i]));
          pcm[i] = v < 0 ? v * 0x8000 : v * 0x7fff;
        }
        send(pcm.buffer);
      }
    };
    ws.onmessage = (ev) => {
      if (live !== L) return;
      let m = null;
      try { m = JSON.parse(ev.data); } catch { return; }
      if (m.type === "ready") {
        L.ready = true;
        for (const pcm of L.queue.splice(0)) ws.send(pcm);
        abortSpeechRec();
        renderLive();
      } else if (m.type === "interim") {
        L.interim = m.text || "";
        renderLive();
      } else if (m.type === "final") {
        L.segs.set(m.seq, { raw: m.text || "", clean: "" });
        L.interim = "";
        renderLive();
      } else if (m.type === "clean") {
        const seg = L.segs.get(m.seq);
        if (seg) seg.clean = m.text || "";
        renderLive();
      } else if (m.type === "done") {
        L.doneText = (m.text || "").trim();
        if (L.doneResolve) L.doneResolve();
      } else if (m.type === "error") {
        if (m.code === "limit") {
          if (state === "recording") finishRecording();
          return;
        }
        liveFailed(L);
      }
    };
    ws.onerror = () => liveFailed(L);
    ws.onclose = () => {
      if (L.doneText === null) liveFailed(L);
    };
  }

  function finishLive() {
    const L = live;
    return new Promise((resolve) => {
      if (!L || !liveOn() || L.ws.readyState !== 1) return resolve(null);
      const timer = setTimeout(() => resolve(L.doneText || liveText() || null), 18000);
      L.doneResolve = () => {
        clearTimeout(timer);
        resolve(L.failed ? null : (L.doneText || liveText() || null));
      };
      if (L.buf.length) {
        const pcm = new Int16Array(L.buf.splice(0).map((v) => Math.max(-1, Math.min(1, v)) * 0x7fff));
        L.ws.send(pcm.buffer);
      }
      L.ws.send(JSON.stringify({ type: "stop" }));
    });
  }

  function appendWebSegmentDedup(seg) {
    const clean = (seg || "").trim();
    if (!clean) return;
    if (!finalSegments.length) {
      finalSegments.push(clean);
      return;
    }
    const prev = finalSegments[finalSegments.length - 1];
    if (prev.toLowerCase() === clean.toLowerCase()) return;
    if (clean.toLowerCase().startsWith(prev.toLowerCase())) {
      finalSegments[finalSegments.length - 1] = clean;
      return;
    }
    if (prev.toLowerCase().endsWith(clean.toLowerCase())) return;
    const prevWords = prev.split(/\s+/);
    const newWords = clean.split(/\s+/);
    const maxOverlap = Math.min(6, prevWords.length, newWords.length);
    let overlap = 0;
    for (let k = maxOverlap; k >= 1; k--) {
      if (prevWords.slice(-k).join(" ").toLowerCase() === newWords.slice(0, k).join(" ").toLowerCase()) {
        overlap = k;
        break;
      }
    }
    if (overlap > 0) {
      const rem = newWords.slice(overlap).join(" ").trim();
      if (rem) finalSegments.push(rem);
    } else {
      finalSegments.push(clean);
    }
  }

  function combinedWebTranscript() {
    const base = finalSegments.join(" ").trim();
    const part = interimTranscript.trim();
    if (!base) return part;
    if (!part) return base;
    if (base.toLowerCase().endsWith(part.toLowerCase())) return base;
    if (part.toLowerCase().startsWith(base.toLowerCase())) return part;
    return (base + " " + part).trim();
  }

  function showVoiceToast(msg) {
    if (!toastEl) return;
    toastEl.textContent = msg;
    toastEl.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { toastEl.hidden = true; }, 3400);
  }

  function formatElapsed(ms) {
    const s = Math.max(0, Math.floor(ms / 1000));
    const m = Math.floor(s / 60);
    return m + ":" + String(s % 60).padStart(2, "0");
  }

  function abortSpeechRec() {
    speechStopping = false;
    if (speechEndResolve) {
      const r = speechEndResolve;
      speechEndResolve = null;
      r();
    }
    if (!speechRec) return;
    const rec = speechRec;
    speechRec = null;
    rec.onresult = null;
    rec.onerror = null;
    rec.onend = null;
    try { rec.abort(); } catch { try { rec.stop(); } catch {} }
  }

  function flushSpeechRec() {
    if (!speechRec) {
      if (interimTranscript.trim()) {
        appendWebSegmentDedup(interimTranscript);
        interimTranscript = "";
      }
      return Promise.resolve();
    }
    speechStopping = true;
    const rec = speechRec;
    return new Promise((resolve) => {
      let done = false;
      const finish = () => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        if (speechEndResolve === finish) speechEndResolve = null;
        if (interimTranscript.trim()) {
          appendWebSegmentDedup(interimTranscript);
          interimTranscript = "";
        }
        if (speechRec === rec) speechRec = null;
        speechStopping = false;
        resolve();
      };
      speechEndResolve = finish;
      const timer = setTimeout(() => {
        try { rec.abort(); } catch {}
        finish();
      }, 1500);
      try {
        rec.stop();
      } catch {
        finish();
      }
    });
  }

  function startSpeechRec() {
    const SR = window.SpeechRecognition || window.webkitSpeechRecognition;
    if (!SR) return;
    try {
      const rec = new SR();
      rec.lang = "ur-PK";
      rec.continuous = true;
      rec.interimResults = true;
      rec.maxAlternatives = 1;
      rec.onresult = (ev) => {
        if (state !== "recording" && !speechStopping) return;
        let finalizedThisEvent = "";
        let interimThisEvent = "";
        for (let i = ev.resultIndex; i < ev.results.length; i++) {
          const r = ev.results[i];
          const part = r && r[0] ? r[0].transcript : "";
          if (!part) continue;
          if (r.isFinal) finalizedThisEvent += part + " ";
          else interimThisEvent += part;
        }
        if (finalizedThisEvent.trim()) {
          appendWebSegmentDedup(finalizedThisEvent);
        }
        interimTranscript = interimThisEvent.trim();
        const combined = combinedWebTranscript();
        if (previewEl && combined && !liveOn()) {
          showHeard(combined);
        }
      };
      rec.onerror = () => {};
      rec.onend = () => {
        if (interimTranscript.trim()) {
          appendWebSegmentDedup(interimTranscript);
          interimTranscript = "";
        }
        if (speechRec === rec) speechRec = null;
        if (speechEndResolve) {
          const r = speechEndResolve;
          speechEndResolve = null;
          r();
          return;
        }
        if (state === "recording" && !speechStopping) {
          setTimeout(() => {
            if (state === "recording" && !speechStopping && !speechRec) startSpeechRec();
          }, 80);
        }
      };
      speechRec = rec;
      rec.start();
    } catch {
      speechRec = null;
    }
  }

  function stopAudioGraph() {
    closeLive();
    abortSpeechRec();
    cancelAnimationFrame(rafId);
    rafId = 0;
    clearInterval(timerId);
    timerId = 0;
    if (audioCtx) {
      audioCtx.close().catch(() => {});
      audioCtx = null;
    }
    analyser = null;
    if (stream) {
      stream.getTracks().forEach((t) => t.stop());
      stream = null;
    }
  }

  function resetUi() {
    stopAudioGraph();
    state = "idle";
    finalSegments = [];
    interimTranscript = "";
    overlay.hidden = true;
    overlay.classList.remove("cleaning");
    if (previewEl) {
      previewEl.textContent = "";
      previewEl.hidden = true;
    }
    for (const b of bars) b.style.height = "6px";
  }

  function drawWaveform() {
    if (state !== "recording" || !analyser) return;
    const data = new Uint8Array(analyser.frequencyBinCount);
    analyser.getByteFrequencyData(data);
    const step = Math.max(1, Math.floor((data.length * 0.65) / BAR_COUNT));
    for (let i = 0; i < BAR_COUNT; i++) {
      let sum = 0;
      for (let j = 0; j < step; j++) sum += data[i * step + j] || 0;
      const avg = sum / step / 255;
      const centerBoost = 1 - Math.abs((i - (BAR_COUNT - 1) / 2) / ((BAR_COUNT - 1) / 2)) * 0.25;
      const h = Math.round(5 + Math.min(1, avg * 1.65 * centerBoost) * 23);
      bars[i].style.height = h + "px";
    }
    rafId = requestAnimationFrame(drawWaveform);
  }

  function pickMimeType() {
    const candidates = [
      "audio/webm;codecs=opus",
      "audio/webm",
      "audio/mp4",
      "audio/ogg;codecs=opus",
    ];
    if (typeof MediaRecorder === "undefined") return "";
    return candidates.find((m) => MediaRecorder.isTypeSupported && MediaRecorder.isTypeSupported(m)) || "";
  }

  function insertPromptText(cleaned) {
    const input = $("input");
    if (!input || !cleaned) return;
    const existing = input.value;
    const sep = existing && !/\s$/.test(existing) ? " " : "";
    input.value = existing + sep + cleaned;
    input.selectionStart = input.selectionEnd = input.value.length;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    if (typeof fitInput === "function") fitInput();
    input.focus();
  }

  async function startRecording() {
    if (state !== "idle") return;
    if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
      showVoiceToast("Microphone is not supported in this browser.");
      return;
    }
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    } catch (err) {
      showVoiceToast(err && err.name === "NotAllowedError" ? "Microphone permission denied." : "Could not access microphone.");
      return;
    }

    chunks = [];
    finalSegments = [];
    interimTranscript = "";
    const mime = pickMimeType();
    try {
      recorder = mime ? new MediaRecorder(stream, { mimeType: mime }) : new MediaRecorder(stream);
    } catch {
      stopAudioGraph();
      showVoiceToast("Audio recording failed to start.");
      return;
    }

    recorder.ondataavailable = (ev) => {
      if (ev.data && ev.data.size > 0) chunks.push(ev.data);
    };

    try {
      const Ctx = window.AudioContext || window.webkitAudioContext;
      if (Ctx) {
        audioCtx = new Ctx();
        if (audioCtx.state === "suspended") audioCtx.resume().catch(() => {});
        const src = audioCtx.createMediaStreamSource(stream);
        analyser = audioCtx.createAnalyser();
        analyser.fftSize = 128;
        analyser.smoothingTimeConstant = 0.72;
        src.connect(analyser);
      }
    } catch {}

    state = "recording";
    startedAt = Date.now();
    labelEl.textContent = "Listening...";
    timerEl.textContent = "0:00";
    if (previewEl) {
      previewEl.textContent = "";
      previewEl.hidden = true;
    }
    overlay.classList.remove("cleaning");
    overlay.hidden = false;
    recorder.start(150);
    liveBroke = false;
    startSpeechRec();
    startLive();
    timerId = setInterval(() => {
      timerEl.textContent = formatElapsed(Date.now() - startedAt);
    }, 250);
    drawWaveform();
  }

  function cancelRecording() {
    if (state === "idle") return;
    if (abortCtrl) {
      abortCtrl.abort();
      abortCtrl = null;
    }
    if (recorder && recorder.state !== "inactive") {
      recorder.onstop = null;
      try { recorder.stop(); } catch {}
    }
    recorder = null;
    chunks = [];
    resetUi();
  }

  async function finishRecording() {
    if (state !== "recording" || !recorder) return;
    state = "cleaning";
    labelEl.textContent = "Writing…";
    overlay.classList.add("cleaning");
    // The wave belongs to the voice: it lies flat once the user stops speaking.
    cancelAnimationFrame(rafId);
    for (const b of bars) b.style.height = "4px";

    const heard = liveText();
    const liveResult = await finishLive();
    if (liveResult && state === "cleaning") {
      const activeRec = recorder;
      recorder = null;
      chunks = [];
      if (activeRec && activeRec.state !== "inactive") {
        activeRec.onstop = null;
        try { activeRec.stop(); } catch {}
      }
      resetUi();
      insertPromptText(liveResult);
      return;
    }
    if (state !== "cleaning") return;
    closeLive();

    await flushSpeechRec();
    const capturedLive = combinedWebTranscript().trim();
    stopAudioGraph();
    const activeRec = recorder;
    const mime = activeRec.mimeType || "audio/webm";
    const blob = await new Promise((resolve) => {
      activeRec.onstop = () => resolve(new Blob(chunks, { type: mime }));
      try {
        if (activeRec.state !== "inactive") activeRec.stop();
        else resolve(new Blob(chunks, { type: mime }));
      } catch {
        resolve(new Blob(chunks, { type: mime }));
      }
    });
    recorder = null;
    chunks = [];

    if (!capturedLive && (!blob || blob.size < 400)) {
      resetUi();
      showVoiceToast("No speech detected.");
      return;
    }

    abortCtrl = new AbortController();
    const timeoutId = setTimeout(() => {
      if (abortCtrl) abortCtrl.abort();
    }, 150000);
    // Whatever goes wrong with the polishing, a long dictation is never thrown away.
    const giveUp = (why) => {
      const words = heard.length > capturedLive.length ? heard : capturedLive;
      resetUi();
      if (words) insertPromptText(words);
      showVoiceToast(words ? "Could not polish the text, so it is as it was heard." : why);
    };
    try {
      // If Gemini Live dropped halfway, the browser's own text misses the start: send the recording.
      const res = capturedLive.length >= 2 && !liveBroke
        ? await fetch("/api/voice-typing/clean", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ text: capturedLive }),
            signal: abortCtrl.signal,
          })
        : await fetch("/api/voice-typing", {
            method: "POST",
            headers: { "Content-Type": mime },
            body: blob,
            signal: abortCtrl.signal,
          });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        throw new Error(data.error || ("Voice typing failed (" + res.status + ")"));
      }
      const text = (data.text || "").trim();
      resetUi();
      if (text) insertPromptText(text);
      else showVoiceToast("No speech detected.");
    } catch (err) {
      if (err && err.name === "AbortError") {
        if (state === "cleaning") giveUp("Voice typing timed out. Please try again.");
        return;
      }
      giveUp((err && err.message) || "Voice typing failed.");
    } finally {
      clearTimeout(timeoutId);
      abortCtrl = null;
    }
  }

  btn.addEventListener("click", startRecording);
  cancelBtn.addEventListener("click", cancelRecording);
  doneBtn.addEventListener("click", finishRecording);
  window.addEventListener("pagehide", cancelRecording);
  document.addEventListener("keydown", (ev) => {
    if (state === "idle") return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      cancelRecording();
    } else if (ev.key === "Enter" && state === "recording" && !ev.shiftKey) {
      ev.preventDefault();
      finishRecording();
    }
  });
})();

// ---- Search palette (Ctrl K or "/"): jump to a page, a bot or an action ----
(() => {
  const PAGES = [["chat", "Chats"], ["content", "Content Studio"], ["planner", "Planner"], ["articles", "Articles"], ["ads", "Ads"], ["websites", "Websites"], ["routines", "Routines"]];
  const ACTIONS = [
    { label: "New bot", run: () => $("new-btn").click() },
    { label: "Settings", run: () => $("settings-open").click() },
    { label: "Connected apps", run: () => $("apps-open").click() },
    { label: "Bot's computer", run: () => openScreen() },
    { label: "Light theme", run: () => window.zevSetTheme?.("light") },
    { label: "Dark theme", run: () => window.zevSetTheme?.("dark") },
    { label: "Theme same as device", run: () => window.zevSetTheme?.("device") },
  ];
  const box = document.createElement("dialog");
  box.className = "spot";
  box.setAttribute("aria-label", "Search");
  box.innerHTML = '<div class="spot-in"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="m20 20-4.2-4.2"/></svg><input id="spot-q" placeholder="Search pages, bots and actions" autocomplete="off" aria-label="Search"><kbd>Esc</kbd></div><div class="spot-list" id="spot-list" role="listbox"></div>';
  document.body.append(box);
  const q = box.querySelector("#spot-q");
  const list = box.querySelector("#spot-list");
  let items = [];
  let sel = 0;
  function paint() {
    const t = q.value.trim().toLowerCase();
    const has = (s) => !t || s.toLowerCase().includes(t);
    items = [
      ...PAGES.filter(([, l]) => has(l)).map(([id, l]) => ({ group: "Pages", label: l, run: () => { location.hash = `#view=${id}`; } })),
      ...[...bots].sort((a, b) => (b.primary ? 1 : 0) - (a.primary ? 1 : 0)).filter((b) => has(b.name)).map((b) => ({ group: "Bots", label: b.name, bot: b, run: () => document.querySelector(`.bot-row[data-id="${CSS.escape(b.id)}"]`)?.click() })),
      ...ACTIONS.filter((a) => has(a.label)).map((a) => ({ group: "Actions", ...a })),
    ];
    sel = Math.min(sel, Math.max(0, items.length - 1));
    let last = "";
    list.innerHTML = items.length ? items.map((it, i) => {
      const head = it.group !== last ? `<div class="spot-gh">${it.group}</div>` : "";
      last = it.group;
      return `${head}<button type="button" role="option" data-i="${i}" aria-selected="${i === sel}">${it.bot ? botAvatar(it.bot, 22) : ""}<span>${esc(it.label)}</span></button>`;
    }).join("") : '<p class="spot-empty">Nothing found</p>';
  }
  function open() {
    if (box.open) return;
    q.value = "";
    sel = 0;
    paint();
    box.showModal();
    q.focus();
  }
  function run(i) {
    const it = items[i];
    if (!it) return;
    box.close();
    it.run();
  }
  $("spot-open")?.addEventListener("click", open);
  q.addEventListener("input", () => { sel = 0; paint(); });
  q.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      sel = (sel + (e.key === "ArrowDown" ? 1 : -1) + items.length) % Math.max(1, items.length);
      paint();
      list.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter") { e.preventDefault(); run(sel); }
  });
  list.addEventListener("click", (e) => { const b = e.target.closest("[data-i]"); if (b) run(+b.dataset.i); });
  box.addEventListener("click", (e) => { if (e.target === box) box.close(); });
  document.addEventListener("keydown", (e) => {
    const typing = e.target.closest?.("input, textarea, select, [contenteditable=true]");
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") { e.preventDefault(); open(); }
    else if (e.key === "/" && !typing && !document.querySelector("dialog[open]")) { e.preventDefault(); open(); }
  });
})();

// ---- External Object Storage Settings (Backblaze B2 & Wasabi) ----
let storageState = null;
let storageDraft = { provider: "local", keyId: "", secretKey: "", bucket: "", region: "", endpoint: "", prefix: "", evictionEnabled: false, evictAfterDays: 14, localCacheMaxGb: 10 };
let storagePollTimer = null;

function fmtStorageBytes(n) {
  const v = Number(n || 0);
  if (v >= 1073741824) return (v / 1073741824).toFixed(2) + " GB";
  if (v >= 1048576) return (v / 1048576).toFixed(1) + " MB";
  if (v >= 1024) return (v / 1024).toFixed(0) + " KB";
  return v + " B";
}

function captureStorageInputs() {
  const g = (id) => { const el = $(id); return el ? el.value : undefined; };
  if (g("st-key-id") !== undefined) storageDraft.keyId = g("st-key-id").trim();
  if (g("st-secret") !== undefined) storageDraft.secretKey = g("st-secret");
  if (g("st-bucket") !== undefined) storageDraft.bucket = g("st-bucket").trim();
  if (g("st-region") !== undefined) storageDraft.region = g("st-region").trim();
  if (g("st-endpoint") !== undefined) storageDraft.endpoint = g("st-endpoint").trim();
  if (g("st-prefix") !== undefined) storageDraft.prefix = g("st-prefix").trim();
  if (g("st-evict-days") !== undefined) storageDraft.evictAfterDays = Math.max(0, parseInt(g("st-evict-days"), 10) || 0);
  if (g("st-cache-gb") !== undefined) storageDraft.localCacheMaxGb = Math.max(0, parseFloat(g("st-cache-gb")) || 0);
}

async function loadStorage(silent = false) {
  const st = $("storage-status");
  if (!silent && st) st.textContent = "";
  try {
    const data = await api("GET", "/api/settings/storage");
    const firstLoad = !storageState;
    storageState = data;
    if (firstLoad || !silent) {
      storageDraft = {
        provider: data.provider || "local",
        keyId: data.keyId || "",
        secretKey: "",
        bucket: data.bucket || "",
        region: data.region || "",
        endpoint: data.endpoint || "",
        prefix: data.prefix || "",
        evictionEnabled: !!data.evictionEnabled,
        evictAfterDays: data.evictAfterDays ?? 14,
        localCacheMaxGb: data.localCacheMaxGb ?? 10,
      };
    }
    renderStoragePanel();
    if (data.job && data.job.state === "running") {
      clearTimeout(storagePollTimer);
      storagePollTimer = setTimeout(() => {
        if (!$("storage-panel").hidden) loadStorage(true);
      }, 1500);
    } else {
      clearTimeout(storagePollTimer);
    }
  } catch (error) {
    if (st) st.textContent = error.message;
  }
}

function renderStoragePanel() {
  const body = $("storage-body");
  if (!body || !storageState) return;
  const p = storageDraft.provider || "local";
  const isRemote = p === "backblaze" || p === "wasabi";
  const u = storageState.usage || {};
  const job = storageState.job || { state: "idle" };
  const regionPh = p === "backblaze" ? "us-west-004" : "us-east-1";
  const epPh = p === "backblaze"
    ? (storageDraft.region ? `Auto: https://s3.${storageDraft.region}.backblazeb2.com` : "Auto from region")
    : (storageDraft.region ? `Auto: https://s3.${storageDraft.region}.wasabisys.com` : "Auto from region");
  const secretPh = storageState.secretConfigured ? `Saved (${storageState.secretHint || "••••"})` : "Enter secret key";
  const lastSync = storageState.lastSyncAt ? new Date(storageState.lastSyncAt * 1000).toLocaleString() : "Never";

  let html = `
    <h3 class="settings-group">Object storage</h3>
    <div class="settings-card">
      <div class="settings-field">
        <span title="Store attachments, recordings, and bot outputs locally or in Backblaze B2 / Wasabi">Provider</span>
        <div>${picker("Storage provider", [
          { id: "local", label: "Local server" },
          { id: "backblaze", label: "Backblaze B2" },
          { id: "wasabi", label: "Wasabi" },
        ], p, "storage-provider")}</div>
      </div>
    </div>`;

  if (isRemote) {
    html += `
    <h3 class="settings-group">${p === "backblaze" ? "Backblaze B2" : "Wasabi"} credentials</h3>
    <div class="settings-card">
      <div class="settings-field">
        <span title="S3-compatible Application Key ID or Access Key ID">Access Key ID</span>
        <input id="st-key-id" class="storage-input" type="text" autocomplete="off" spellcheck="false" value="${esc(storageDraft.keyId)}" placeholder="${p === "backblaze" ? "004a1b2c3d..." : "AKIA..."}" />
      </div>
      <div class="settings-field">
        <span title="Stored encrypted at rest (AES-256-GCM) and never returned. Re-enter if changing provider, endpoint, region, or key ID.">Secret Key</span>
        <input id="st-secret" class="storage-input" type="password" autocomplete="new-password" value="${esc(storageDraft.secretKey)}" placeholder="${esc(secretPh)}" />
      </div>
      <div class="settings-field">
        <span title="Target bucket name (Backblaze B2: 6–50 letters/numbers/hyphens; Wasabi: 3–63 lowercase letters/numbers/hyphens/dots)">Bucket</span>
        <input id="st-bucket" class="storage-input" type="text" autocomplete="off" spellcheck="false" value="${esc(storageDraft.bucket)}" placeholder="my-zevbot-bucket" />
      </div>
      <div class="settings-field">
        <span title="Bucket region; used to derive the S3 endpoint automatically">Region</span>
        <input id="st-region" class="storage-input" type="text" autocomplete="off" spellcheck="false" value="${esc(storageDraft.region)}" placeholder="${regionPh}" />
      </div>
      <div class="settings-field">
        <span title="Optional custom HTTPS S3 endpoint (leave blank to auto-derive from region)">Endpoint</span>
        <input id="st-endpoint" class="storage-input" type="text" autocomplete="off" spellcheck="false" value="${esc(storageDraft.endpoint)}" placeholder="${esc(epPh)}" />
      </div>
      <div class="settings-field">
        <span title="Optional folder prefix inside the bucket">Prefix</span>
        <input id="st-prefix" class="storage-input" type="text" autocomplete="off" spellcheck="false" value="${esc(storageDraft.prefix)}" placeholder="zevbot (optional)" />
      </div>
    </div>

    <h3 class="settings-group">Local cache &amp; offload</h3>
    <div class="settings-card">
      <div class="settings-field">
        <span title="Off by default. Offloads only Library files, Studio media, and finished bot deliverables (>=256 KiB) after ETag &amp; SHA-256 verification — never tools, models, git repos, or source trees.">Auto-evict local copies</span>
        <div>${picker("Auto-evict", [
          { id: "off", label: "Off (keep local)" },
          { id: "on", label: "On (offload old files)" },
        ], storageDraft.evictionEnabled ? "on" : "off", "storage-evict")}</div>
      </div>`;
    if (storageDraft.evictionEnabled) {
      html += `
      <div class="settings-field">
        <span title="Evict synced local files not accessed for this many days (0 = disable age rule)">Evict after (days)</span>
        <input id="st-evict-days" class="storage-input num" type="number" min="0" max="3650" value="${esc(String(storageDraft.evictAfterDays))}" />
      </div>
      <div class="settings-field">
        <span title="Keep local synced cache under this size in GB (0 = unlimited)">Local cache max (GB)</span>
        <input id="st-cache-gb" class="storage-input num" type="number" min="0" step="0.5" value="${esc(String(storageDraft.localCacheMaxGb))}" />
      </div>`;
    }
    html += `</div>`;
  }

  html += `
    <div class="storage-actions">
      ${isRemote ? '<button type="button" class="nb-btn" id="st-test-btn">Test connection</button>' : ""}
      <button type="button" class="nb-btn primary" id="st-save-btn">Save</button>
      <span id="st-probe-badge"></span>
    </div>`;

  html += `
    <h3 class="settings-group">Usage &amp; sync</h3>
    <div class="storage-stats">
      <div class="storage-stat"><small>Synced in bucket</small><b>${u.syncedCount || 0} files · ${fmtStorageBytes(u.remoteBytes)}</b></div>
      <div class="storage-stat"><small>Local cache</small><b>${u.localCachedCount || 0} files · ${fmtStorageBytes(u.localCachedBytes)}</b></div>
      <div class="storage-stat"><small>Remote only (offloaded)</small><b>${u.remoteOnlyCount || 0} files · ${fmtStorageBytes(u.remoteOnlyBytes)}</b></div>
      <div class="storage-stat"><small>Last sync</small><b>${esc(lastSync)}</b></div>
    </div>`;

  if (storageState.lastError) {
    html += `<div style="margin-top:10px"><span class="storage-badge err" title="${esc(storageState.lastError)}">Sync error: ${esc(storageState.lastError.slice(0, 90))}</span></div>`;
  }

  if (job.state === "running" || job.state === "completed" || job.state === "failed" || job.state === "cancelled") {
    const pct = job.scanned > 0 ? Math.min(100, Math.round(((job.processed + job.skipped + job.failed) / job.scanned) * 100)) : 0;
    const label = job.kind === "recall" ? "Restoring to server" : "Migrating to bucket";
    html += `
    <div class="storage-progress">
      <div class="row">
        <b>${label}: ${esc(job.state)}</b>
        <span>${job.processed || 0} moved · ${job.skipped || 0} skipped · ${job.failed || 0} failed</span>
      </div>
      <progress max="100" value="${pct}"></progress>
      <div class="row">
        <span>${fmtStorageBytes(job.bytesTransferred)} / ${fmtStorageBytes(job.totalBytes)}</span>
        ${job.state === "running" ? '<button type="button" class="nb-btn" id="st-cancel-btn">Cancel</button>' : ""}
      </div>
    </div>`;
  }

  if (storageState.provider && storageState.provider !== "local") {
    html += `
    <div class="storage-actions">
      <button type="button" class="nb-btn" id="st-migrate-btn" ${job.state === "running" ? "disabled" : ""}>Migrate existing files</button>
      ${(u.remoteOnlyCount || 0) > 0 ? `<button type="button" class="nb-btn" id="st-recall-btn" ${job.state === "running" ? "disabled" : ""}>Restore all to server</button>` : ""}
      ${storageState.evictionEnabled ? `<button type="button" class="nb-btn" id="st-evict-btn" ${job.state === "running" ? "disabled" : ""}>Run eviction now</button>` : ""}
    </div>`;
  }

  body.innerHTML = html;

  const wire = (id, fn) => { const el = $(id); if (el) el.addEventListener("click", fn); };
  wire("st-test-btn", async () => {
    captureStorageInputs();
    const btn = $("st-test-btn"); const badge = $("st-probe-badge"); const st = $("storage-status");
    btn.disabled = true; badge.innerHTML = ""; st.textContent = "Running write/read/delete probe…";
    try {
      const r = await api("POST", "/api/settings/storage/test", storageDraft);
      badge.innerHTML = `<span class="storage-badge ok">Connected · ${r.latencyMs ?? 0} ms</span>`;
      st.textContent = `Verified write, read, and delete on ${r.bucket} (${r.region}).`;
    } catch (e) {
      badge.innerHTML = '<span class="storage-badge err">Failed</span>';
      st.textContent = e.message;
    } finally { btn.disabled = false; }
  });
  wire("st-save-btn", async () => {
    captureStorageInputs();
    const btn = $("st-save-btn"); const st = $("storage-status");
    btn.disabled = true; st.textContent = storageDraft.provider === "local" ? "Saving…" : "Validating & testing connection…";
    try {
      storageState = await api("PUT", "/api/settings/storage", storageDraft);
      storageDraft.secretKey = "";
      renderStoragePanel();
      st.textContent = "Storage settings saved.";
    } catch (e) {
      st.textContent = e.message;
    } finally { btn.disabled = false; }
  });
  wire("st-migrate-btn", async () => {
    const st = $("storage-status"); st.textContent = "Starting background migration…";
    try { await api("POST", "/api/settings/storage/migrate"); await loadStorage(true); }
    catch (e) { st.textContent = e.message; }
  });
  wire("st-recall-btn", async () => {
    const st = $("storage-status"); st.textContent = "Starting restore to server…";
    try { await api("POST", "/api/settings/storage/recall"); await loadStorage(true); }
    catch (e) { st.textContent = e.message; }
  });
  wire("st-evict-btn", async () => {
    const st = $("storage-status"); st.textContent = "Running eviction pass…";
    try {
      const r = await api("POST", "/api/settings/storage/evict", { dryRun: false });
      st.textContent = `Evicted ${r.evictedCount} file(s) (${fmtStorageBytes(r.evictedBytes)}).`;
      await loadStorage(true);
    } catch (e) { st.textContent = e.message; }
  });
  wire("st-cancel-btn", async () => {
    try { await api("POST", "/api/settings/storage/cancel"); await loadStorage(true); } catch (_) {}
  });
}
