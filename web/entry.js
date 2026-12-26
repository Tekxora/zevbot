try {
  const mode = localStorage.getItem("zev_theme");
  if (mode === "light" || mode === "dark") document.documentElement.style.colorScheme = mode;
} catch {}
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
  try { await request("/api/auth/verify", { code: document.getElementById("code").value.trim() }); location.assign(`/app${location.hash}`); }
  catch (e) { error.textContent = e.message; document.getElementById("code").value = ""; }
  finally { event.submitter.disabled = false; }
});
