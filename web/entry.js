try {
  const mode = localStorage.getItem("zev_theme");
  if (mode === "light" || mode === "dark") document.documentElement.style.colorScheme = mode;
} catch {}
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
const login = document.getElementById("login-form");
const verify = document.getElementById("code-form");
const error = document.getElementById("login-error");
async function request(path, body) {
  const response = await fetch(path, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  const data = await response.json();
  if (!response.ok) throw new Error(data.error || "Login failed");
  return data;
}
login.addEventListener("submit", async (event) => {
  event.preventDefault(); event.submitter.disabled = true; error.textContent = "";
  try {
    const result = await request("/api/auth/login", { identifier: document.getElementById("identifier").value, password: document.getElementById("password").value });
    document.getElementById("password").value = "";
    if (result.setupRequired) location.assign(`/app${location.hash}`);
    else { login.hidden = true; verify.hidden = false; document.getElementById("code").focus(); }
  } catch (e) { error.textContent = e.message; }
  finally { event.submitter.disabled = false; }
});
verify.addEventListener("submit", async (event) => {
  event.preventDefault(); event.submitter.disabled = true; error.textContent = "";
  try { await request("/api/auth/verify", { code: document.getElementById("code").value.replace(/\s+/g, "") }); location.assign(`/app${location.hash}`); }
  catch (e) { error.textContent = e.message; document.getElementById("code").value = ""; }
  finally { event.submitter.disabled = false; }
});
