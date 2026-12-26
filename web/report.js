// Draws a bot's report (server/src/reports.rs) from its data. Everything a bot wrote goes in as
// text, never as markup. The page knows nothing of ZevBot around it: it only tells its parent (the
// web app's frame, or the phone app) which section is being read and what is selected.
(() => {
  const data = JSON.parse(document.getElementById("data").textContent);
  const root = document.getElementById("report"), tip = document.getElementById("tip");
  const say = (message) => {
    if (window.ZevReport) window.ZevReport.postMessage(JSON.stringify(message));
    else if (parent !== window) parent.postMessage({ zevReport: data.id, ...message }, "*");
  };
  const el = (tag, cls, ...kids) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    node.append(...kids.filter((k) => k != null && k !== ""));
    return node;
  };
  const NS = "http://www.w3.org/2000/svg";
  const svg = (tag, attrs, text) => {
    const node = document.createElementNS(NS, tag);
    for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
    if (text != null) node.textContent = text;
    return node;
  };
  const colour = (i) => `var(--s${(i % 8) + 1})`;
  const say$ = (n, unit = "") => n == null ? "–" : `${unit && /^[$£€₨]|^Rs/.test(unit) ? unit : ""}${Number(n).toLocaleString("en", { maximumFractionDigits: 2 })}${unit && !/^[$£€₨]|^Rs/.test(unit) ? (unit === "%" ? "%" : ` ${unit}`) : ""}`;

  // Bold, italics, code and links inside a line.
  function inline(text) {
    const out = [];
    const rule = /\*\*([^*]+)\*\*|\*([^*\n]+)\*|`([^`]+)`|\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)|(https?:\/\/[^\s<)]+)/g;
    let at = 0;
    for (const m of text.matchAll(rule)) {
      out.push(text.slice(at, m.index));
      at = m.index + m[0].length;
      if (m[1]) out.push(el("strong", "", m[1]));
      else if (m[2]) out.push(el("em", "", m[2]));
      else if (m[3]) out.push(el("code", "", m[3]));
      else {
        const a = el("a", "", m[4] || m[6]);
        a.href = m[5] || m[6];
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        out.push(a);
      }
    }
    out.push(text.slice(at));
    return out.filter((x) => x !== "");
  }
  function markdown(text) {
    const box = el("div");
    let list = null, words = [];
    const flush = () => {
      if (words.length) box.append(el("p", "", ...words.flatMap((w, i) => [i ? document.createElement("br") : "", ...inline(w)])));
      words = [];
    };
    for (const line of String(text).split("\n")) {
      const item = line.match(/^\s*(?:([-*])|\d+[.)])\s+(.*)$/), head = line.match(/^#{1,6}\s+(.*)$/);
      if (item) {
        flush();
        const tag = item[1] ? "UL" : "OL";
        if (list?.tagName !== tag) box.append(list = document.createElement(tag));
        list.append(el("li", "", ...inline(item[2])));
        continue;
      }
      if (!line.trim() || head) { flush(); list = null; }
      if (head) box.append(el("h3", "", ...inline(head[1])));
      else if (line.trim()) { list = null; words.push(line.trim()); }
    }
    flush();
    return box;
  }

  function tabs(labels, show) {
    const bar = el("div", "tabs");
    bar.setAttribute("role", "tablist");
    labels.forEach(([label, count], i) => {
      const b = el("button", "", label, count != null ? el("i", "", String(count)) : null);
      b.type = "button";
      b.setAttribute("role", "tab");
      b.onclick = () => {
        [...bar.children].forEach((x) => x.setAttribute("aria-selected", String(x === b)));
        show(i);
      };
      b.setAttribute("aria-selected", String(i === 0));
      bar.append(b);
    });
    return bar;
  }

  function showTip(x, y, title, rows) {
    tip.replaceChildren(el("b", "", title), ...rows.map(([name, value, c]) => {
      const mark = el("i");
      if (c) mark.style.background = c;
      return el("span", "", c ? mark : null, name, el("em", "", value));
    }));
    tip.hidden = false;
    const w = tip.offsetWidth, h = tip.offsetHeight;
    tip.style.left = `${Math.max(8, Math.min(innerWidth - w - 8, x + 14 + w > innerWidth ? x - w - 14 : x + 14))}px`;
    tip.style.top = `${Math.max(8, y - h - 14)}px`;
  }
  const hideTip = () => { tip.hidden = true; };
  addEventListener("scroll", hideTip, { passive: true });

  function niceMax(max) {
    if (!(max > 0)) return 1;
    const p = 10 ** Math.floor(Math.log10(max));
    return [1, 2, 2.5, 5, 10].map((k) => k * p).find((k) => k >= max);
  }
  function linePlot(c) {
    const box = el("div", "plot");
    const draw = () => {
      const W = Math.max(280, box.clientWidth || 760), H = W < 520 ? 230 : 270;
      const all = c.series.flatMap((s) => s.values).filter((v) => v != null);
      const top = niceMax(Math.max(...all, 0)), low = Math.min(...all, 0) < 0 ? -niceMax(-Math.min(...all)) : 0;
      const wide = Math.max(...[low, top, top / 2].map((v) => say$(v, c.unit).length)) * 7 + 12;
      const L = wide, R = 12, T = 26, B = 28;
      const x = (i) => L + (c.x.length < 2 ? .5 : i / (c.x.length - 1)) * (W - L - R);
      const y = (v) => T + (1 - (v - low) / (top - low)) * (H - T - B);
      const g = svg("svg", { viewBox: `0 0 ${W} ${H}`, role: "img", "aria-label": `${c.label || "Line chart"}: ${c.series.map((s) => s.name).join(", ")}` });
      for (const v of low < 0 ? [low, 0, top] : [0, top / 2, top]) {
        g.append(svg("line", { class: "grid", x1: L, x2: W - R, y1: y(v), y2: y(v) }), svg("text", { x: L - 8, y: y(v) + 4, "text-anchor": "end" }, say$(v, c.unit)));
      }
      const fit = Math.max(1, Math.ceil(c.x.length / Math.floor((W - L) / Math.max(56, Math.max(...c.x.map((t) => t.length)) * 7 + 16))));
      c.x.forEach((label, i) => {
        const last = i === c.x.length - 1;
        if ((i % fit === 0 && (last || c.x.length - 1 - i >= fit)) || last) g.append(svg("text", { x: x(i), y: H - 8, "text-anchor": i === 0 && c.x.length > 1 ? "start" : last && c.x.length > 1 ? "end" : "middle" }, label));
      });
      let used = -99, high = false;
      for (const n of [...c.notes].sort((a, b) => c.x.indexOf(a.x) - c.x.indexOf(b.x))) {
        const i = c.x.indexOf(n.x), at = x(i);
        g.append(svg("line", { class: "cross", x1: at, x2: at, y1: T, y2: H - B }));
        high = at - used < 110 ? !high : false;
        used = at;
        g.append(svg("text", { class: "note", x: at, y: high ? 24 : 12, "text-anchor": at > W - 90 ? "end" : at < L + 60 ? "start" : "middle" }, `${n.x} ${n.text}`));
      }
      c.series.forEach((s, k) => {
        let d = "", pen = false;
        s.values.forEach((v, i) => { if (v == null) { pen = false; return; } d += `${pen ? "L" : "M"}${x(i).toFixed(1)} ${y(v).toFixed(1)}`; pen = true; });
        g.append(svg("path", { d, fill: "none", stroke: colour(k), "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round" }));
        // A lone point between gaps has no line, so it gets a dot.
        s.values.forEach((v, i) => { if (v != null && s.values[i - 1] == null && s.values[i + 1] == null) g.append(svg("circle", { cx: x(i), cy: y(v), r: 4, fill: colour(k) })); });
      });
      const cross = svg("g", { visibility: "hidden" });
      g.append(cross);
      const at = (event) => {
        const r = g.getBoundingClientRect();
        const i = Math.max(0, Math.min(c.x.length - 1, Math.round(((event.clientX - r.left) / r.width * W - L) / (W - L - R) * (c.x.length - 1))));
        cross.replaceChildren(svg("line", { class: "cross", x1: x(i), x2: x(i), y1: T, y2: H - B }));
        c.series.forEach((s, k) => { if (s.values[i] != null) cross.append(svg("circle", { cx: x(i), cy: y(s.values[i]), r: 4.5, fill: "var(--surface)", stroke: colour(k), "stroke-width": 2 })); });
        cross.setAttribute("visibility", "visible");
        showTip(r.left + x(i) / W * r.width, event.clientY, c.x[i], c.series.map((s, k) => [s.name, say$(s.values[i], c.unit), colour(k)]));
      };
      g.addEventListener("pointermove", at);
      g.addEventListener("pointerdown", at);
      g.addEventListener("pointerleave", () => { cross.setAttribute("visibility", "hidden"); hideTip(); });
      box.replaceChildren(g);
    };
    let last = 0;
    new ResizeObserver(() => { if (box.clientWidth && Math.abs(box.clientWidth - last) > 1) { last = box.clientWidth; draw(); } }).observe(box);
    return box;
  }
  const legend = (names, dots) => names.length < 2 ? null : el("div", dots ? "legend dots" : "legend", ...names.map((name, i) => {
    const mark = el("i");
    mark.style.background = colour(i);
    return el("span", "", mark, name);
  }));

  const numeric = (t) => /^[–—-]$|^[-+]?[$£€₨]?\s?\d[\d,]*(\.\d+)?\s?[%kKmMx]?$/.test(t.trim());
  const cellText = (c) => typeof c === "object" && c ? c.text : c;
  const asNumber = (t) => { const n = parseFloat(t.replace(/[^\d.eE+-]/g, "")); return Number.isFinite(n) ? n : -Infinity; };
  function table(t) {
    const box = el("div");
    const right = t.columns.map((_, i) => t.rows.length > 0 && t.rows.every((r) => !cellText(r[i]) || numeric(cellText(r[i]))) && t.rows.some((r) => cellText(r[i])));
    const state = { tab: null, filter: null, find: "", sort: -1, down: true, shown: 50 };
    const values = (i) => [...new Set(t.rows.map((r) => cellText(r[i])))];
    const controls = el("div", "controls");
    if (t.tabs != null) {
      const names = values(t.tabs);
      box.append(tabs([["All", t.rows.length], ...names.map((n) => [n || "None", t.rows.filter((r) => cellText(r[t.tabs]) === n).length])], (i) => { state.tab = i ? names[i - 1] : null; state.shown = 50; draw(); }));
    }
    if (t.search) {
      const input = el("input");
      input.type = "search";
      input.oninput = () => { state.find = input.value.trim().toLowerCase(); state.shown = 50; draw(); };
      controls.append(el("label", t.filter == null ? "wide" : "", t.search, input));
    }
    if (t.filter != null) {
      const select = el("select");
      select.append(new Option("All", ""), ...values(t.filter).map((v, i) => new Option(v || "None", String(i + 1))));
      select.onchange = () => { state.filter = select.value ? values(t.filter)[select.value - 1] : null; state.shown = 50; draw(); };
      controls.append(el("label", t.search ? "" : "wide", t.columns[t.filter], select));
    }
    if (controls.children.length) box.append(controls);
    const count = el("p", "count"), body = el("tbody"), more = el("button", "more", "Show more");
    more.type = "button";
    more.onclick = () => { state.shown += 200; draw(); };
    const heads = t.columns.map((name, i) => {
      const b = el("button", "", name);
      b.type = "button";
      b.title = `Sort by ${name}`;
      b.onclick = () => { state.down = state.sort === i ? !state.down : right[i]; state.sort = i; draw(); };
      return el("th", right[i] ? "num" : "", b);
    });
    function draw() {
      let rows = t.rows.filter((r) => (state.tab == null || cellText(r[t.tabs]) === state.tab) && (state.filter == null || cellText(r[t.filter]) === state.filter) && (!state.find || r.some((c) => cellText(c).toLowerCase().includes(state.find))));
      if (state.sort >= 0) {
        const i = state.sort, sign = state.down ? -1 : 1;
        rows = [...rows].sort((a, b) => sign * (right[i] ? asNumber(cellText(a[i])) - asNumber(cellText(b[i])) : cellText(a[i]).localeCompare(cellText(b[i]))));
      }
      heads.forEach((th, i) => {
        th.setAttribute("aria-sort", state.sort === i ? (state.down ? "descending" : "ascending") : "none");
        th.firstChild.textContent = t.columns[i] + (state.sort === i ? (state.down ? " ↓" : " ↑") : "");
      });
      count.textContent = rows.length === t.rows.length ? `${t.rows.length} rows` : `${rows.length} of ${t.rows.length} rows shown`;
      count.hidden = t.tabs == null && t.filter == null && !t.search && t.rows.length <= 50;
      body.replaceChildren(...rows.slice(0, state.shown).map((r) => el("tr", "", ...r.map((c, i) => el("td", [right[i] ? "num" : "", c?.tone || ""].join(" ").trim(), ...inline(cellText(c)))))));
      if (!rows.length) { const td = el("td", "", "Nothing matches."); td.colSpan = t.columns.length; body.append(el("tr", "", td)); }
      more.hidden = rows.length <= state.shown;
    }
    draw();
    box.append(count, el("div", "scroll", el("table", "", el("thead", "", el("tr", "", ...heads)), body)), more);
    return box;
  }

  function switcher(list, draw, name) {
    const holder = el("div");
    const show = (i) => holder.replaceChildren(draw(list[i]));
    show(0);
    return list.length > 1 ? [tabs(list.map((x, i) => [x.label || `${name} ${i + 1}`]), show), holder] : [holder];
  }
  const DRAW = {
    text: (b) => [markdown(b.markdown)],
    stats: (b) => [el("div", "stats", ...b.items.map((i) => el("div", "stat", el("b", "", i.value), el("span", "", i.label), i.note ? el("small", i.tone || "", i.note) : null)))],
    line: (b) => {
      const chart = (c) => el("div", "card", legend(c.series.map((s) => s.name)), linePlot(c), b.caption ? el("p", "caption", ...inline(b.caption)) : null);
      return switcher(b.tabs, chart, "Chart");
    },
    bars: (b) => {
      const top = Math.max(...b.items.map((i) => i.value || 0), 0) || 1;
      return [el("div", "card", b.title ? el("h3", "", b.title) : null, el("div", "bars", ...b.items.map((i) => {
        const fill = el("div", "fill");
        fill.style.width = `${(i.value || 0) / top * 100}%`;
        if (!i.value) fill.style.minWidth = "0";
        const row = el("div", "row", el("span", "label", i.label), el("div", "track", fill), el("span", "value", say$(i.value, b.unit), i.note ? el("small", "", ` · ${i.note}`) : null));
        hover(row, () => [i.label, [[b.title || "Value", say$(i.value, b.unit), "var(--s1)"]]]);
        return row;
      })), b.caption ? el("p", "caption", ...inline(b.caption)) : null)];
    },
    stacked: (b) => {
      const total = (r) => r.values.reduce((a, v) => a + (v || 0), 0);
      const top = Math.max(...b.rows.map(total)) || 1;
      return [el("div", "card", b.title ? el("h3", "", b.title) : null, legend(b.series, true), el("div", "bars", ...b.rows.map((r) => {
        const stack = el("div", "stack", ...r.values.map((v, i) => {
          if (!v) return null;
          const part = el("i");
          part.style.cssText = `background:${colour(i)};width:${v / top * 100}%`;
          return part;
        }));
        const row = el("div", "row", el("span", "label", r.label), stack, el("span", "value", r.note || say$(total(r))));
        hover(row, () => [r.label, b.series.map((s, i) => [s, say$(r.values[i]), colour(i)])]);
        return row;
      })), b.caption ? el("p", "caption", ...inline(b.caption)) : null)];
    },
    table: (b) => [...switcher(b.tables, table, "Table"), b.caption ? el("p", "caption", ...inline(b.caption)) : null],
    steps: (b) => [el("ol", "steps", ...b.items.map((i) => el("li", "", el("b", "", ...inline(i.title)), i.tag ? el("span", `tag ${i.tone || ""}`, i.tag) : el("span"), i.detail ? el("p", "", ...inline(i.detail)) : null)))],
    callout: (b) => { const box = el("div", "callout", b.title ? el("b", b.tone || "", b.title) : null); box.append(...markdown(b.text).childNodes); return [box]; },
    columns: (b) => [el("div", "columns", ...b.blocks.map(draw))],
  };
  function hover(row, what) {
    for (const part of row.children) {
      part.addEventListener("pointermove", (e) => showTip(e.clientX, e.clientY, ...what()));
      part.addEventListener("pointerdown", (e) => showTip(e.clientX, e.clientY, ...what()));
      part.addEventListener("pointerleave", hideTip);
    }
  }
  function draw(b) {
    const own = ["bars", "stacked", "callout"].includes(b.type); // these place their own title
    return el("div", "block", b.title && !own ? el("h3", "", b.title) : null, ...(DRAW[b.type]?.(b) || []));
  }

  root.append(el("h1", "", data.title));
  if (data.intro) root.append(markdown(data.intro));
  const heads = data.sections.map((s) => el("h2", "", s.title));
  if (heads.length > 1) {
    const contents = el("nav", "contents", el("span", "", "On this page"), ...data.sections.map((s, i) => {
      const b = el("button", i ? "" : "on", s.title);
      b.type = "button";
      b.onclick = () => heads[i].scrollIntoView({ block: "start" });
      return b;
    }));
    root.append(contents);
  }
  data.sections.forEach((s, i) => root.append(heads[i], ...s.blocks.map(draw)));

  // Which section is on screen, and what is selected, so a comment can say what it is about.
  let section = -1, timer = 0;
  const look = () => {
    timer = 0;
    let at = 0;
    heads.forEach((h, i) => { if (h.getBoundingClientRect().top < innerHeight * .35) at = i; });
    if (at === section) return;
    section = at;
    document.querySelectorAll(".contents button").forEach((b, i) => b.classList.toggle("on", i === at));
    say({ type: "section", title: data.sections[at]?.title || "" });
  };
  addEventListener("scroll", () => { timer ||= setTimeout(look, 120); }, { passive: true });
  document.addEventListener("selectionchange", () => {
    clearTimeout(document._picked);
    document._picked = setTimeout(() => say({ type: "selection", text: String(getSelection()).trim().slice(0, 400) }), 200);
  });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape") say({ type: "close" }); });
  addEventListener("message", (e) => { if (e.data?.zevTheme) document.documentElement.dataset.theme = e.data.zevTheme; });
  look();
  say({ type: "ready" });
})();
