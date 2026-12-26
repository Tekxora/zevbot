// About ZevBot itself, in the profile menu: an update to install, the maker's other products, and
// one friendly question about a star on GitHub. The server decides when; nothing here is tracked.
{
  // Other products by the maker of ZevBot. A new one needs only another entry.
  const PRODUCTS = [
    {
      name: "Bizlif", line: "Build a website and online store, free",
      about: "Build your own website and online store free with Bizlif. Sell online and in person with 0% platform commission, send invoices and manage customers in one panel.",
      open: "https://bizlif.com", signIn: "https://app.bizlif.com",
    },
  ];
  const HIDDEN = "zevHideProducts";
  let about = null, timer = 0, askedNow = false;

  const menu = () => $("settings-open").closest("details");
  const busy = () => ["working", "restarting"].includes(about?.progress.state);

  async function refresh() {
    try { about = await api("GET", "/api/about"); } catch { return; }
    show();
    if (about.askForStar && !askedNow) askForStar();
  }

  function show() {
    const update = about.update;
    $("update-open").hidden = !update;
    menu().classList.toggle("has-update", !!update);
    if (update) $("update-open-version").textContent = busy() ? "Updating…" : `Version ${update.version}`;
    $("about-open").textContent = `ZevBot ${about.version}`;
    const products = about.products && !localStorage.getItem(HIDDEN);
    $("maker-products").hidden = !products;
    $("maker-products").innerHTML = products ? `<small>From the maker of ZevBot</small>${PRODUCTS.map((p, i) => `<button type="button" data-product="${i}"><span class="menu-two"><b>${esc(p.name)}</b><small>${esc(p.line)}</small></span></button>`).join("")}` : "";
    if ($("update-dialog").open) showUpdate();
  }

  // ---- Update ----

  function showUpdate() {
    const { update, progress, byHand } = about;
    $("update-title").textContent = update ? `ZevBot ${update.version}` : "ZevBot is up to date";
    $("update-now-version").textContent = `You have version ${about.version}.`;
    const notes = update?.notes.trim() || (update ? "No notes came with this version." : "");
    if ($("update-notes").dataset.version !== (update?.version || "")) {
      $("update-notes").dataset.version = update?.version || "";
      $("update-notes").innerHTML = notes ? md(notes) : "";
    }
    $("update-notes").hidden = !notes;
    $("update-link").hidden = !update;
    if (update) $("update-link").href = update.url;
    $("update-hand").hidden = !update || !byHand;
    $("update-hand-why").textContent = byHand ? `One click does not work on this server: ${byHand} Update by hand in ZevBot's folder:` : "";
    if (update) $("update-hand-code").textContent = `git fetch --tags && git merge --ff-only v${update.version}\ncargo build --release --locked`;
    $("update-start").hidden = !update || !!byHand;
    $("update-start").disabled = busy();
    $("update-check").hidden = !!update || !about.repository;
    $("update-state").textContent = progress.text || "";
    $("update-state").classList.toggle("busy", busy());
  }

  async function openUpdate() {
    menu().open = false;
    if (!about) await refresh();
    if (!about) return showToast("ZevBot did not answer. Try again.");
    $("update-state").textContent = "";
    showUpdate();
    if (!$("update-dialog").open) $("update-dialog").showModal();
    if (busy()) follow();
  }

  // While it installs, ask how far it is. The server is away for a moment when it restarts.
  function follow() {
    clearInterval(timer);
    const from = about.version;
    timer = setInterval(async () => {
      let now;
      try { now = await api("GET", "/api/about"); } catch { return; }
      if (now.version !== from) { clearInterval(timer); return location.reload(); }
      const restarted = about.progress.state === "restarting" && !now.progress.state;
      about = now;
      if (!busy()) clearInterval(timer);
      show();
      if (restarted) $("update-state").textContent = "The server restarted with the old version. Look at its log.";
    }, 2000);
  }

  $("update-open").addEventListener("click", openUpdate);
  $("about-open").addEventListener("click", openUpdate);
  $("update-check").addEventListener("click", async (event) => {
    event.target.disabled = true;
    $("update-state").textContent = "Checking…";
    try {
      about = await api("POST", "/api/about/check", {});
      show();
      if (!about.update) $("update-state").textContent = "You have the newest version.";
    } catch (e) { $("update-state").textContent = e.message; }
    finally { event.target.disabled = false; }
  });
  $("update-start").addEventListener("click", async (event) => {
    event.target.disabled = true;
    try {
      await api("POST", "/api/about/update", { version: about.update.version });
      about.progress = { state: "working", text: "Starting…" };
      show();
      follow();
    } catch (e) { $("update-state").textContent = e.message; event.target.disabled = false; }
  });

  // ---- Products ----

  $("maker-products").addEventListener("click", (event) => {
    const product = PRODUCTS[event.target.closest("[data-product]")?.dataset.product];
    if (!product) return;
    menu().open = false;
    $("product-title").textContent = product.name;
    $("product-about").textContent = product.about;
    $("product-open").href = product.open;
    $("product-open").textContent = `Visit ${product.name}`;
    $("product-sign-in").hidden = !product.signIn;
    if (product.signIn) $("product-sign-in").href = product.signIn;
    $("product-dialog").showModal();
  });
  $("product-hide").addEventListener("click", () => {
    localStorage.setItem(HIDDEN, "1");
    $("product-dialog").close();
    show();
  });

  // ---- A star on GitHub ----

  // The server counts each showing and allows two in all.
  async function askForStar() {
    // Never over another window or while the owner is writing.
    if (document.querySelector("dialog[open]") || $("input").value.trim()) return;
    askedNow = true;
    try { await api("POST", "/api/about/star", { answer: "shown" }); } catch { return; }
    $("star-link").href = about.repository;
    $("star-dialog").showModal();
  }
  let answer = "later";
  const answered = (what) => { answer = what; $("star-dialog").close(); };
  $("star-link").addEventListener("click", () => answered("opened"));
  $("star-never").addEventListener("click", () => answered("never"));
  $("star-later").addEventListener("click", () => answered("later"));
  $("star-dialog").addEventListener("close", () => { api("POST", "/api/about/star", { answer }).catch(() => {}); });

  menu().addEventListener("toggle", () => { if (menu().open && !about) refresh(); });
  // After the chat is there; then now and then, for an app that stays open.
  setTimeout(refresh, 4000);
  setInterval(() => { if (!document.hidden && !busy()) refresh(); }, 30 * 60 * 1000);
}
