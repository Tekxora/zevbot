// Full-duplex Gemini Live Calling UI, animated voice presence, inline visuals panel,
// and per-bot Voice & Calling settings with live WAV audio previews.
(() => {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const safeUrl = (u) => {
    if (!u || typeof u !== "string") return "";
    const t = u.trim();
    if (/^(https?:\/\/|\/api\/|\/)/i.test(t)) return t;
    return "";
  };

  let catalogCache = null;
  let catalogPromise = null;
  const botVoiceCache = new Map();

  // ---- Audio preview player (shared across voice settings) ----
  let previewAudio = null;
  let previewingVoice = null;
  let previewAbort = null;
  const previewListeners = new Set();

  function notifyPreview() {
    previewListeners.forEach((fn) => {
      try { fn(previewingVoice); } catch {}
    });
  }

  function stopPreview() {
    if (previewAbort) { previewAbort.abort(); previewAbort = null; }
    if (previewAudio) {
      try { previewAudio.pause(); previewAudio.src = ""; } catch {}
      previewAudio = null;
    }
    previewingVoice = null;
    notifyPreview();
  }

  async function playVoicePreview(voiceName, styleText, btnEl) {
    if (!voiceName) return;
    if (previewingVoice === voiceName) {
      stopPreview();
      return;
    }
    stopPreview();
    previewingVoice = voiceName;
    if (btnEl) btnEl.classList.add("loading");
    notifyPreview();
    const ctrl = new AbortController();
    previewAbort = ctrl;
    try {
      const r = await fetch("/api/voice/preview", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ voice_name: voiceName, style: styleText || undefined }),
        signal: ctrl.signal,
      });
      const data = await r.json().catch(() => ({}));
      if (!r.ok || !data.audio_base64) {
        throw new Error(data.error || "Preview unavailable (configure Gemini API key in Settings)");
      }
      if (ctrl.signal.aborted) return;
      const mime = data.mime_type || "audio/wav";
      const audio = new Audio("data:" + mime + ";base64," + data.audio_base64);
      previewAudio = audio;
      audio.onended = () => {
        if (previewAudio === audio) {
          previewAudio = null;
          previewingVoice = null;
          notifyPreview();
        }
      };
      audio.onerror = () => {
        if (previewAudio === audio) {
          previewAudio = null;
          previewingVoice = null;
          notifyPreview();
        }
      };
      if (btnEl) btnEl.classList.remove("loading");
      await audio.play();
      notifyPreview();
    } catch (err) {
      if (btnEl) btnEl.classList.remove("loading");
      if (err && err.name === "AbortError") return;
      previewingVoice = null;
      notifyPreview();
      showToast(err && err.message ? err.message : "Could not play voice preview");
    }
  }

  function showToast(msg) {
    const existing = document.querySelector(".lc-toast");
    if (existing) existing.remove();
    const el = document.createElement("div");
    el.className = "lc-toast";
    el.setAttribute("role", "status");
    el.textContent = msg;
    document.body.appendChild(el);
    requestAnimationFrame(() => el.classList.add("show"));
    setTimeout(() => {
      el.classList.remove("show");
      setTimeout(() => el.remove(), 220);
    }, 3400);
  }

  async function loadCatalog() {
    if (catalogCache) return catalogCache;
    if (!catalogPromise) {
      catalogPromise = fetch("/api/voice/catalog")
        .then((r) => (r.ok ? r.json() : Promise.reject(new Error("Catalog unavailable"))))
        .then((d) => {
          catalogCache = d;
          return d;
        })
        .catch(() => {
          catalogPromise = null;
          return {
            models: [
              { id: "gemini-live-1", label: "Gemini Live 1", tier: "primary", free_tier_tpm: 65000 },
              { id: "gemini-4-live", label: "Gemini 4 Live", tier: "fallback", free_tier_tpm: 65000 },
              { id: "gemini-3.8-live", label: "Gemini 3.8 Live", tier: "fallback", free_tier_tpm: 65000 },
              { id: "gemini-3.1-flash-live-preview", label: "Gemini 3.1 Flash Live Preview", tier: "fallback", free_tier_tpm: 65000 },
              { id: "gemini-2.5-flash-native-audio-preview-12-2025", label: "Gemini 2.5 Flash Live (Legacy)", tier: "legacy_fallback", free_tier_tpm: 65000 },
            ],
            voices: [
              { id: "Aoede", name: "Aoede", gender: "female", tone: "Breezy" },
              { id: "Kore", name: "Kore", gender: "female", tone: "Firm" },
              { id: "Leda", name: "Leda", gender: "female", tone: "Youthful" },
              { id: "Zephyr", name: "Zephyr", gender: "female", tone: "Bright" },
              { id: "Puck", name: "Puck", gender: "male", tone: "Upbeat" },
              { id: "Charon", name: "Charon", gender: "male", tone: "Informative" },
              { id: "Fenrir", name: "Fenrir", gender: "male", tone: "Excitable" },
              { id: "Orus", name: "Orus", gender: "male", tone: "Firm" },
            ],
            defaults: { voice_name: "Aoede", voice_gender: "female", voice_style: "", live_models: [] },
          };
        });
    }
    return catalogPromise;
  }

  async function loadBotVoice(botId) {
    try {
      const r = await fetch("/api/bots/" + encodeURIComponent(botId) + "/voice");
      if (r.ok) {
        const d = await r.json();
        botVoiceCache.set(botId, d);
        return d;
      }
    } catch {}
    return botVoiceCache.get(botId) || {
      botId,
      voice: { voice_name: "Aoede", voice_gender: "female", voice_style: "", live_models: [] },
      fallbackChain: [],
    };
  }

  async function saveBotVoice(botId, payload) {
    const r = await fetch("/api/bots/" + encodeURIComponent(botId) + "/voice", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const d = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(d.error || "Failed to save voice settings");
    botVoiceCache.set(botId, d);
    return d;
  }

  // ---- Icons (crisp 1.8px stroke vector SVGs, zero emojis) ----
  const SVG = {
    phone: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72c.127.96.362 1.903.7 2.81a2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45c.907.338 1.85.573 2.81.7A2 2 0 0 1 22 16.92z"/></svg>',
    hangup: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10.68 13.31a16 16 0 0 0 3.41 2.6l1.27-1.27a2 2 0 0 1 2.11-.45c.91.34 1.85.57 2.81.7A2 2 0 0 1 22 16.92v3a2 2 0 0 1-2.18 2 19.8 19.8 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6A19.8 19.8 0 0 1 2.12 4.18 2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72c.13.96.36 1.9.7 2.81a2 2 0 0 1-.45 2.11L8.09 9.91"/><path d="M23 1 1 23"/></svg>',
    mic: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3M8.5 21h7"/></svg>',
    micOff: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 9v2a3 3 0 0 0 5.12 2.12M15 9.34V6a3 3 0 0 0-5.94-.6M17 16.95A7 7 0 0 1 5 11M19 11a7 7 0 0 1-.34 2.15M12 18v3M8.5 21h7M2 2l20 20"/></svg>',
    speaker: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M11 5 6 9H2v6h4l5 4V5z"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07M19.07 4.93a10 10 0 0 1 0 14.14"/></svg>',
    speakerOff: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M11 5 6 9H2v6h4l5 4V5z"/><path d="M22 9l-6 6M16 9l6 6"/></svg>',
    interrupt: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M18 11V6a2 2 0 0 0-4 0v4M14 10V4a2 2 0 0 0-4 0v6M10 10.5V6a2 2 0 0 0-4 0v8l-1.5-1.5a2 2 0 0 0-2.83 2.83l4.66 4.66A4 4 0 0 0 9.16 21H15a5 5 0 0 0 5-5v-3a2 2 0 0 0-2-2h0z"/></svg>',
    captions: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="M7 11h4M13 11h4M7 15h6M15 15h2"/></svg>',
    whisper: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/></svg>',
    play: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 5.5v13l11-6.5z" fill="currentColor" stroke="none"/></svg>',
    stop: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor" stroke="none"/></svg>',
    check: '<svg class="zev-check" viewBox="0 0 16 16" aria-hidden="true"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg>',
    chevron: '<svg class="picker-chevron" viewBox="0 0 12 12" aria-hidden="true"><path d="M2.5 4.25 6 7.75l3.5-3.5"/></svg>',
    copy: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2.5"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>',
    ext: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/></svg>',
    download: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 4v11m-5-5 5 5 5-5M5 19h14"/></svg>',
    close: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg>',
    send: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 19V5m-6 6 6-6 6 6"/></svg>',
    article: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6M8 13h8M8 17h5"/></svg>',
    image: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><circle cx="9" cy="10" r="2"/><path d="m4 18 5-5 4 4 3-3 4 4"/></svg>',
    file: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M14 3H6v18h12V7zM14 3v4h4"/></svg>',
    link: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/></svg>',
    card: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="M3 10h18M7 15h4"/></svg>',
  };

  // =========================================================================
  // 1. LIVE CALL OVERLAY + AUDIO ENGINE + ANIMATED ORB + INLINE VISUALS PANEL
  // =========================================================================
  const call = {
    active: false,
    bot: null,
    ws: null,
    state: "connecting",
    model: "",
    voice: "",
    muted: false,
    speakerMuted: false,
    captionsOn: true,
    whisperOpen: false,
    transcriptRole: "",
    transcriptText: "",
    visuals: [],
    activeVisualId: null,
    visualsCollapsed: false,
    startedAt: 0,
    timerId: null,
    rafId: null,
    // Audio capture & playback
    micStream: null,
    captureCtx: null,
    captureNode: null,
    playCtx: null,
    playGain: null,
    playSources: new Set(),
    nextPlayTime: 0,
    micLevel: 0,
    botLevel: 0,
    smoothLevel: 0,
    phase: 0,
    errorText: "",
  };

  function hexToRgb(hex) {
    const m = /^#?([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex || "");
    if (!m) return [47, 114, 228];
    return [parseInt(m[1], 16), parseInt(m[2], 16), parseInt(m[3], 16)];
  }

  function formatDuration(ms) {
    const sec = Math.max(0, Math.floor(ms / 1000));
    const m = Math.floor(sec / 60);
    const s = sec % 60;
    return m + ":" + String(s).padStart(2, "0");
  }

  function stateLabel(st) {
    switch (st) {
      case "connecting": return "Connecting…";
      case "listening": return "Listening";
      case "thinking": return "Thinking…";
      case "speaking": return "Speaking";
      case "switching_model": return "Switching model…";
      case "ended": return "Call ended";
      default: return "Live";
    }
  }

  function buildOverlayDom() {
    const host = $("live-call");
    if (!host) return null;
    host.innerHTML = `
      <div class="lc-shell" data-state="connecting">
        <div class="lc-top">
          <div class="lc-bot-meta">
            <span class="lc-bot-avatar" id="lc-avatar"></span>
            <div class="lc-bot-titles">
              <strong class="lc-bot-name" id="lc-bot-name"></strong>
              <div class="lc-sub-row">
                <span class="lc-status-dot" aria-hidden="true"></span>
                <span class="lc-status-text" id="lc-status-text">Connecting…</span>
                <span class="lc-sep" aria-hidden="true">·</span>
                <span class="lc-timer" id="lc-timer">0:00</span>
              </div>
            </div>
          </div>
          <div class="lc-top-right">
            <span class="lc-model-pill" id="lc-model-pill" hidden></span>
            <button type="button" class="lc-top-btn" id="lc-minimize" data-tip="Back to chat" aria-label="Back to chat">${SVG.close}</button>
          </div>
        </div>

        <div class="lc-stage" id="lc-stage">
          <div class="lc-orb-wrap">
            <canvas class="lc-canvas" id="lc-canvas" width="440" height="440" aria-hidden="true"></canvas>
            <div class="lc-orb-center" id="lc-orb-center" aria-hidden="true"></div>
          </div>
          <div class="lc-caption" id="lc-caption" aria-live="polite" hidden>
            <span class="lc-caption-role" id="lc-caption-role"></span>
            <span class="lc-caption-text" id="lc-caption-text"></span>
          </div>
          <div class="lc-error-banner" id="lc-error" role="alert" hidden></div>
        </div>

        <section class="lc-visuals" id="lc-visuals" aria-label="Live visuals" hidden>
          <div class="lc-vis-bar">
            <div class="lc-vis-tabs" id="lc-vis-tabs" role="tablist"></div>
            <div class="lc-vis-actions">
              <button type="button" class="lc-vis-btn" id="lc-vis-toggle" data-tip="Collapse" aria-label="Collapse panel">${SVG.chevron}</button>
              <button type="button" class="lc-vis-btn" id="lc-vis-clear" data-tip="Dismiss" aria-label="Dismiss visual">${SVG.close}</button>
            </div>
          </div>
          <div class="lc-vis-body" id="lc-vis-body"></div>
        </section>

        <form class="lc-whisper" id="lc-whisper" hidden>
          <input type="text" id="lc-whisper-input" autocomplete="off" placeholder="Send a quick note to the bot during the call…" aria-label="Quick text note" />
          <button type="submit" class="lc-whisper-send" aria-label="Send note">${SVG.send}</button>
        </form>

        <div class="lc-controls" role="toolbar" aria-label="Call controls">
          <button type="button" class="lc-ctrl" id="lc-mute" data-tip="Mute" aria-label="Mute microphone" aria-pressed="false">${SVG.mic}</button>
          <button type="button" class="lc-ctrl" id="lc-interrupt" data-tip="Interrupt" aria-label="Interrupt bot">${SVG.interrupt}</button>
          <button type="button" class="lc-ctrl" id="lc-whisper-btn" data-tip="Type note" aria-label="Send text note" aria-pressed="false">${SVG.whisper}</button>
          <button type="button" class="lc-ctrl on" id="lc-captions-btn" data-tip="Captions" aria-label="Toggle captions" aria-pressed="true">${SVG.captions}</button>
          <button type="button" class="lc-ctrl" id="lc-speaker" data-tip="Speaker" aria-label="Toggle speaker" aria-pressed="false">${SVG.speaker}</button>
          <button type="button" class="lc-ctrl lc-end" id="lc-end" data-tip="End call" aria-label="End call">${SVG.hangup}</button>
        </div>
      </div>
    `;

    $("lc-minimize").onclick = () => endCall();
    $("lc-end").onclick = () => endCall();
    $("lc-mute").onclick = () => toggleMute();
    $("lc-speaker").onclick = () => toggleSpeaker();
    $("lc-interrupt").onclick = () => sendInterrupt();
    $("lc-captions-btn").onclick = () => toggleCaptions();
    $("lc-whisper-btn").onclick = () => toggleWhisper();
    $("lc-vis-toggle").onclick = () => {
      call.visualsCollapsed = !call.visualsCollapsed;
      renderVisuals();
    };
    $("lc-vis-clear").onclick = () => {
      call.visuals = [];
      call.activeVisualId = null;
      call.visualsCollapsed = false;
      renderVisuals();
    };
    $("lc-whisper").onsubmit = (e) => {
      e.preventDefault();
      const inp = $("lc-whisper-input");
      const text = (inp.value || "").trim();
      if (!text) return;
      inp.value = "";
      sendJson({ type: "text", text });
      updateTranscript("user", text);
    };
    return host;
  }

  function setCallState(nextState, statusText) {
    call.state = nextState;
    const shell = document.querySelector("#live-call .lc-shell");
    if (shell) shell.dataset.state = nextState;
    const st = $("lc-status-text");
    if (st) st.textContent = (statusText && String(statusText).trim()) ? String(statusText).trim() : stateLabel(nextState);
  }

  function updateModelBadge(modelId) {
    call.model = modelId || "";
    const pill = $("lc-model-pill");
    if (!pill) return;
    if (!modelId) {
      pill.hidden = true;
      return;
    }
    const nice = modelId
      .replace(/^gemini-/, "Gemini ")
      .replace(/-preview.*$/, "")
      .replace(/-native-audio.*$/, " Live")
      .replace(/-/g, " ")
      .replace(/w/g, (c) => c.toUpperCase());
    pill.textContent = nice;
    pill.hidden = false;
  }

  function updateTranscript(role, text) {
    call.transcriptRole = role || "";
    call.transcriptText = text || "";
    const cap = $("lc-caption");
    if (!cap) return;
    if (!call.captionsOn || !call.transcriptText) {
      cap.hidden = true;
      return;
    }
    cap.hidden = false;
    $("lc-caption-role").textContent = role === "user" ? "You" : (call.bot ? call.bot.name : "Bot");
    $("lc-caption-text").textContent = call.transcriptText;
  }

  function setCallError(msg) {
    call.errorText = msg || "";
    const el = $("lc-error");
    if (!el) return;
    el.textContent = call.errorText;
    el.hidden = !call.errorText;
  }

  function toggleMute() {
    call.muted = !call.muted;
    const btn = $("lc-mute");
    if (btn) {
      btn.innerHTML = call.muted ? SVG.micOff : SVG.mic;
      btn.classList.toggle("muted", call.muted);
      btn.setAttribute("aria-pressed", String(call.muted));
      btn.dataset.tip = call.muted ? "Unmute" : "Mute";
    }
    if (call.muted) sendJson({ type: "audio_end" });
  }

  function toggleSpeaker() {
    call.speakerMuted = !call.speakerMuted;
    if (call.playGain) {
      call.playGain.gain.value = call.speakerMuted ? 0 : 1;
    }
    const btn = $("lc-speaker");
    if (btn) {
      btn.innerHTML = call.speakerMuted ? SVG.speakerOff : SVG.speaker;
      btn.classList.toggle("muted", call.speakerMuted);
      btn.setAttribute("aria-pressed", String(call.speakerMuted));
      btn.dataset.tip = call.speakerMuted ? "Unmute speaker" : "Speaker";
    }
  }

  function toggleCaptions() {
    call.captionsOn = !call.captionsOn;
    const btn = $("lc-captions-btn");
    if (btn) {
      btn.classList.toggle("on", call.captionsOn);
      btn.setAttribute("aria-pressed", String(call.captionsOn));
    }
    updateTranscript(call.transcriptRole, call.transcriptText);
  }

  function toggleWhisper() {
    call.whisperOpen = !call.whisperOpen;
    const form = $("lc-whisper");
    const btn = $("lc-whisper-btn");
    if (form) form.hidden = !call.whisperOpen;
    if (btn) {
      btn.classList.toggle("on", call.whisperOpen);
      btn.setAttribute("aria-pressed", String(call.whisperOpen));
    }
    if (call.whisperOpen) {
      setTimeout(() => $("lc-whisper-input")?.focus(), 40);
    }
  }

  function flushPlayback() {
    for (const src of call.playSources) {
      try { src.stop(); } catch {}
    }
    call.playSources.clear();
    if (call.playCtx) {
      call.nextPlayTime = call.playCtx.currentTime; call.pcmCarry = null;
    }
    call.botLevel = 0;
  }

  function sendInterrupt() {
    flushPlayback();
    sendJson({ type: "interrupt" });
    setCallState("listening");
  }

  function sendJson(obj) {
    if (call.ws && call.ws.readyState === WebSocket.OPEN) {
      try { call.ws.send(JSON.stringify(obj)); } catch {}
    }
  }

  // ---- Inline Live Visuals Panel (safe DOM rendering) ----
  function visualKindIcon(kind) {
    return SVG[kind] || SVG.card;
  }

  function receiveVisual(vis) {
    if (!vis || typeof vis !== "object") return;
    const item = {
      id: String(vis.id || ("vis-" + Date.now() + "-" + Math.random().toString(36).slice(2, 6))),
      kind: String(vis.kind || "card").toLowerCase(),
      title: String(vis.title || "Shared item"),
      subtitle: String(vis.subtitle || ""),
      content: String(vis.content || ""),
      url: safeUrl(vis.url || ""),
      mimeType: String(vis.mimeType || ""),
      meta: vis.meta && typeof vis.meta === "object" ? vis.meta : null,
    };
    const idx = call.visuals.findIndex((v) => v.id === item.id);
    if (idx >= 0) call.visuals[idx] = item;
    else call.visuals.push(item);
    call.activeVisualId = item.id;
    call.visualsCollapsed = false;
    renderVisuals();
  }

  function renderVisuals() {
    const panel = $("lc-visuals");
    const shell = document.querySelector("#live-call .lc-shell");
    if (!panel || !shell) return;
    if (!call.visuals.length) {
      panel.hidden = true;
      shell.classList.remove("has-visuals");
      return;
    }
    panel.hidden = false;
    panel.classList.toggle("collapsed", call.visualsCollapsed);
    shell.classList.toggle("has-visuals", !call.visualsCollapsed);

    const tabs = $("lc-vis-tabs");
    tabs.replaceChildren();
    call.visuals.forEach((v) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "lc-vis-tab" + (v.id === call.activeVisualId ? " active" : "");
      btn.setAttribute("role", "tab");
      btn.setAttribute("aria-selected", String(v.id === call.activeVisualId));
      const ico = document.createElement("span");
      ico.className = "lc-vis-tab-ico";
      ico.innerHTML = visualKindIcon(v.kind);
      const lbl = document.createElement("span");
      lbl.textContent = v.title;
      btn.append(ico, lbl);
      btn.onclick = () => {
        call.activeVisualId = v.id;
        call.visualsCollapsed = false;
        renderVisuals();
      };
      tabs.appendChild(btn);
    });

    const body = $("lc-vis-body");
    body.replaceChildren();
    const cur = call.visuals.find((v) => v.id === call.activeVisualId) || call.visuals[call.visuals.length - 1];
    if (!cur) return;

    const head = document.createElement("div");
    head.className = "lc-vis-head";
    const titles = document.createElement("div");
    titles.className = "lc-vis-titles";
    const h = document.createElement("h4");
    h.textContent = cur.title;
    titles.appendChild(h);
    if (cur.subtitle) {
      const sub = document.createElement("p");
      sub.className = "lc-vis-sub";
      sub.textContent = cur.subtitle;
      titles.appendChild(sub);
    }
    const tools = document.createElement("div");
    tools.className = "lc-vis-tools";
    if (cur.content) {
      const cp = document.createElement("button");
      cp.type = "button";
      cp.className = "lc-vis-chip";
      cp.innerHTML = SVG.copy + "<span>Copy</span>";
      cp.onclick = () => {
        navigator.clipboard?.writeText(cur.content).then(() => showToast("Copied to clipboard")).catch(() => {});
      };
      tools.appendChild(cp);
    }
    if (cur.url) {
      const openA = document.createElement("a");
      openA.className = "lc-vis-chip";
      openA.href = cur.url;
      openA.target = "_blank";
      openA.rel = "noopener noreferrer";
      openA.innerHTML = SVG.ext + "<span>Open</span>";
      tools.appendChild(openA);
      if (cur.kind === "file" || cur.kind === "image") {
        const dl = document.createElement("a");
        dl.className = "lc-vis-chip";
        dl.href = cur.url;
        dl.setAttribute("download", "");
        dl.innerHTML = SVG.download + "<span>Download</span>";
        tools.appendChild(dl);
      }
    }
    head.append(titles, tools);
    body.appendChild(head);

    if (cur.kind === "image" && cur.url) {
      const fig = document.createElement("div");
      fig.className = "lc-vis-media";
      const img = document.createElement("img");
      img.src = cur.url;
      img.alt = cur.title;
      img.loading = "eager";
      fig.appendChild(img);
      body.appendChild(fig);
    } else if (cur.kind === "article" || cur.content) {
      const art = document.createElement("div");
      art.className = "lc-vis-article";
      const blocks = cur.content.split(/\n\s*\n/);
      blocks.forEach((blk) => {
        const trimmed = blk.trim();
        if (!trimmed) return;
        if (/^#{1,3}\s+/.test(trimmed)) {
          const hh = document.createElement("h5");
          hh.textContent = trimmed.replace(/^#{1,3}\s+/, "");
          art.appendChild(hh);
        } else if (/^[-*]\s+/.test(trimmed)) {
          const ul = document.createElement("ul");
          trimmed.split("\n").forEach((line) => {
            const li = document.createElement("li");
            li.textContent = line.replace(/^[-*]\s+/, "");
            ul.appendChild(li);
          });
          art.appendChild(ul);
        } else {
          const p = document.createElement("p");
          p.textContent = trimmed;
          art.appendChild(p);
        }
      });
      body.appendChild(art);
    }

    if (cur.meta && Object.keys(cur.meta).length) {
      const metaRow = document.createElement("div");
      metaRow.className = "lc-vis-meta";
      Object.entries(cur.meta).slice(0, 6).forEach(([k, val]) => {
        if (val == null || val === "") return;
        const pill = document.createElement("span");
        pill.className = "lc-vis-pill";
        const strong = document.createElement("b");
        strong.textContent = k + ": ";
        const txt = document.createTextNode(typeof val === "object" ? JSON.stringify(val) : String(val));
        pill.append(strong, txt);
        metaRow.appendChild(pill);
      });
      if (metaRow.childNodes.length) body.appendChild(metaRow);
    }
  }

  // ---- Audio Capture (16kHz mono Int16 PCM) & Playback (24kHz mono Int16 PCM) ----
  function downsampleTo16kInt16(float32, inputRate) {
    if (inputRate === 16000) {
      const out = new Int16Array(float32.length);
      for (let i = 0; i < float32.length; i++) {
        const s = Math.max(-1, Math.min(1, float32[i]));
        out[i] = s < 0 ? s * 0x8000 : s * 0x7fff;
      }
      return out;
    }
    const ratio = inputRate / 16000;
    const outLen = Math.max(1, Math.floor(float32.length / ratio));
    const out = new Int16Array(outLen);
    for (let i = 0; i < outLen; i++) {
      const start = Math.floor(i * ratio);
      const end = Math.min(float32.length, Math.floor((i + 1) * ratio));
      let sum = 0;
      let count = 0;
      for (let j = start; j < end; j++) { sum += float32[j]; count++; }
      const s = Math.max(-1, Math.min(1, count ? sum / count : 0));
      out[i] = s < 0 ? s * 0x8000 : s * 0x7fff;
    }
    return out;
  }

  async function startMicCapture() {
    if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
      throw new Error("Microphone access requires HTTPS or localhost");
    }
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
    });
    call.micStream = stream;
    const AudioCtx = window.AudioContext || window.webkitAudioContext;
    const ctx = new AudioCtx();
    call.captureCtx = ctx;
    const src = ctx.createMediaStreamSource(stream);
    const proc = ctx.createScriptProcessor(2048, 1, 1);
    call.captureNode = proc;
    proc.onaudioprocess = (ev) => {
      if (!call.active || call.muted) {
        call.micLevel *= 0.85;
        return;
      }
      const input = ev.inputBuffer.getChannelData(0);
      let sq = 0;
      for (let i = 0; i < input.length; i++) sq += input[i] * input[i];
      const rms = Math.sqrt(sq / input.length);
      call.micLevel = Math.min(1, rms * 5.5);
      if (call.ws && call.ws.readyState === WebSocket.OPEN) {
        const pcm = downsampleTo16kInt16(input, ctx.sampleRate);
        call.ws.send(pcm.buffer);
      }
    };
    const silentGain = ctx.createGain();
    silentGain.gain.value = 0;
    src.connect(proc);
    proc.connect(silentGain);
    silentGain.connect(ctx.destination);
  }

  function ensurePlayContext() {
    if (!call.playCtx) {
      const AudioCtx = window.AudioContext || window.webkitAudioContext;
      call.playCtx = new AudioCtx({ sampleRate: 24000 });
      call.playGain = call.playCtx.createGain();
      call.playGain.gain.value = call.speakerMuted ? 0 : 1;
      call.playGain.connect(call.playCtx.destination);
      call.nextPlayTime = call.playCtx.currentTime; call.pcmCarry = null;
    }
    if (call.playCtx.state === "suspended") {
      call.playCtx.resume().catch(() => {});
    }
  }

  function enqueuePcm24k(arrayBuffer) {
    ensurePlayContext();
    let bytes = new Uint8Array(arrayBuffer);
    if (call.pcmCarry !== null && call.pcmCarry !== undefined) {
      const merged = new Uint8Array(bytes.length + 1);
      merged[0] = call.pcmCarry;
      merged.set(bytes, 1);
      bytes = merged;
      call.pcmCarry = null;
    }
    if (bytes.length % 2 === 1) {
      call.pcmCarry = bytes[bytes.length - 1];
      bytes = bytes.subarray(0, bytes.length - 1);
    }
    if (bytes.length < 2) return;
    const aligned = bytes.byteOffset % 2 === 0 ? bytes : bytes.slice();
    const int16 = new Int16Array(aligned.buffer, aligned.byteOffset, aligned.byteLength / 2);
    if (!int16.length) return;
    const float32 = new Float32Array(int16.length);
    let sq = 0;
    for (let i = 0; i < int16.length; i++) {
      const v = int16[i] / 32768;
      float32[i] = v;
      sq += v * v;
    }
    call.botLevel = Math.min(1, Math.sqrt(sq / int16.length) * 4.5);

    const buf = call.playCtx.createBuffer(1, float32.length, 24000);
    buf.copyToChannel(float32, 0);
    const src = call.playCtx.createBufferSource();
    src.buffer = buf;
    src.connect(call.playGain);
    const now = call.playCtx.currentTime;
    const startAt = Math.max(now + 0.035, call.nextPlayTime);
    src.start(startAt);
    call.nextPlayTime = startAt + buf.duration;
    call.playSources.add(src);
    src.onended = () => {
      call.playSources.delete(src);
      if (!call.playSources.size) call.botLevel *= 0.4;
    };
  }

  // ---- Organic Audio-Reactive Orb Animation (60fps Canvas, reduced-motion safe) ----
  function startOrbLoop() {
    const canvas = $("lc-canvas");
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    const reduced = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const accentRgb = hexToRgb(call.bot && call.bot.color ? call.bot.color : "#2f72e4");

    function frame() {
      if (!call.active) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const size = canvas.clientWidth || 220;
      if (canvas.width !== Math.round(size * dpr)) {
        canvas.width = Math.round(size * dpr);
        canvas.height = Math.round(size * dpr);
      }
      ctx.save();
      ctx.scale(dpr, dpr);
      ctx.clearRect(0, 0, size, size);

      const cx = size / 2;
      const cy = size / 2;
      const targetLevel = call.state === "speaking"
        ? Math.max(0.28, call.botLevel)
        : call.state === "listening"
          ? Math.max(0.08, call.micLevel)
          : call.state === "thinking" || call.state === "switching_model"
            ? 0.22
            : 0.06;
      call.smoothLevel += (targetLevel - call.smoothLevel) * 0.14;
      call.botLevel *= 0.94;
      call.phase += reduced ? 0.008 : (call.state === "speaking" ? 0.055 : call.state === "thinking" ? 0.04 : 0.024);

      const [r, g, b] = accentRgb;
      const baseR = size * 0.26;
      const pulse = baseR * (1 + call.smoothLevel * 0.26);

      // Soft outer halo
      const halo = ctx.createRadialGradient(cx, cy, baseR * 0.5, cx, cy, size * 0.49);
      halo.addColorStop(0, `rgba(${r}, ${g}, ${b}, ${(0.26 + call.smoothLevel * 0.22).toFixed(3)})`);
      halo.addColorStop(0.55, `rgba(${r}, ${g}, ${b}, ${(0.08 + call.smoothLevel * 0.08).toFixed(3)})`);
      halo.addColorStop(1, `rgba(${r}, ${g}, ${b}, 0)`);
      ctx.fillStyle = halo;
      ctx.beginPath();
      ctx.arc(cx, cy, size * 0.49, 0, Math.PI * 2);
      ctx.fill();

      // 3 smooth harmonic rings
      for (let ring = 0; ring < 3; ring++) {
        ctx.beginPath();
        const ringR = pulse + ring * (10 + call.smoothLevel * 12);
        const amp = reduced ? 1.5 : (3.5 + call.smoothLevel * 11) * (1 - ring * 0.2);
        const steps = 72;
        for (let i = 0; i <= steps; i++) {
          const theta = (i / steps) * Math.PI * 2;
          const wave = Math.sin(theta * (3 + ring) + call.phase * (1.2 + ring * 0.35)) * amp
            + Math.cos(theta * 2 - call.phase * 0.9) * (amp * 0.45);
          const rad = ringR + wave;
          const x = cx + Math.cos(theta) * rad;
          const y = cy + Math.sin(theta) * rad;
          if (i === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        }
        ctx.closePath();
        ctx.strokeStyle = `rgba(${r}, ${g}, ${b}, ${(0.42 - ring * 0.11 + call.smoothLevel * 0.18).toFixed(3)})`;
        ctx.lineWidth = ring === 0 ? 2.2 : 1.3;
        ctx.stroke();
      }

      // Inner luminous core
      const core = ctx.createRadialGradient(cx - baseR * 0.24, cy - baseR * 0.24, baseR * 0.08, cx, cy, pulse);
      core.addColorStop(0, "rgba(255, 255, 255, 0.92)");
      core.addColorStop(0.32, `rgba(${r}, ${g}, ${b}, 0.88)`);
      core.addColorStop(1, `rgba(${Math.max(0, r - 35)}, ${Math.max(0, g - 35)}, ${Math.max(0, b - 20)}, 0.96)`);
      ctx.fillStyle = core;
      ctx.beginPath();
      ctx.arc(cx, cy, pulse * 0.92, 0, Math.PI * 2);
      ctx.fill();

      ctx.restore();
      call.rafId = requestAnimationFrame(frame);
    }

    if (call.rafId) cancelAnimationFrame(call.rafId);
    call.rafId = requestAnimationFrame(frame);
  }

  async function startCall(botObj, opts = {}) {
    if (!botObj || !botObj.id) return;
    if (call.active) endCall();
    stopPreview();

    const host = buildOverlayDom();
    if (!host) return;

    call.active = true;
    call.bot = botObj;
    call.muted = false;
    call.speakerMuted = false;
    call.captionsOn = true;
    call.whisperOpen = false;
    call.visuals = [];
    call.activeVisualId = null;
    call.visualsCollapsed = false;
    call.startedAt = Date.now();
    call.micLevel = 0;
    call.botLevel = 0;
    call.smoothLevel = 0;
    call.errorText = "";

    const chatEl = document.querySelector(".chat");
    if (chatEl) chatEl.classList.add("in-call");
    host.hidden = false;

    $("lc-bot-name").textContent = botObj.name || "ZevBot";
    if (window.ZevAvatars && typeof window.ZevAvatars.render === "function") {
      $("lc-avatar").innerHTML = window.ZevAvatars.render(botObj.color || "#2f72e4", botObj.shape || "drop", 34, true);
      $("lc-orb-center").innerHTML = window.ZevAvatars.render(botObj.color || "#2f72e4", botObj.shape || "drop", 68, true);
    }

    setCallState(opts.preview ? "speaking" : "connecting");
    if (opts.model) updateModelBadge(opts.model);
    startOrbLoop();

    if (call.timerId) clearInterval(call.timerId);
    call.timerId = setInterval(() => {
      const t = $("lc-timer");
      if (t) t.textContent = formatDuration(Date.now() - call.startedAt);
    }, 1000);

    if (opts.preview) {
      if (opts.transcript) updateTranscript(opts.transcript.role || "bot", opts.transcript.text || "");
      if (Array.isArray(opts.visuals)) opts.visuals.forEach(receiveVisual);
      return;
    }

    // Open WebSocket to /api/voice/call?bot_id=...
    const proto = location.protocol === "https:" ? "wss:" : "ws:";
    const wsUrl = proto + "//" + location.host + "/api/voice/call?bot_id=" + encodeURIComponent(botObj.id);
    const ws = new WebSocket(wsUrl);
    ws.binaryType = "arraybuffer";
    call.ws = ws;

    ws.onopen = async () => {
      setCallState("connecting");
      try {
        await startMicCapture();
      } catch (err) {
        setCallError(err && err.message ? err.message : "Microphone unavailable — you can still type notes below.");
      }
    };

    ws.onmessage = (ev) => {
      if (ev.data instanceof ArrayBuffer) {
        enqueuePcm24k(ev.data);
        if (call.state !== "speaking" && call.state !== "thinking") setCallState("speaking");
        return;
      }
      let msg;
      try { msg = JSON.parse(ev.data); } catch { return; }
      if (!msg || !msg.type) return;
      switch (msg.type) {
        case "ready":
          setCallError("");
          if (msg.model) updateModelBadge(msg.model);
          setCallState("listening");
          break;
        case "state":
          if (msg.model) updateModelBadge(msg.model);
          setCallState(msg.state || "listening", msg.status_text || "");
          break;
        case "transcript":
          updateTranscript(msg.role || "bot", msg.text || "");
          break;
        case "interrupted":
          flushPlayback();
          setCallState("listening");
          break;
        case "visual":
          receiveVisual(msg);
          break;
        case "error":
          setCallError(msg.message || msg.error || "Live call error");
          break;
      }
    };

    ws.onclose = () => {
      if (call.active) {
        setCallState("ended");
      }
    };

    ws.onerror = () => {
      if (call.active) {
        setCallError("Connection to live voice server interrupted.");
      }
    };
  }

  function endCall() {
    if (!call.active) return;
    call.active = false;
    sendJson({ type: "end" });
    if (call.ws) {
      try { call.ws.close(); } catch {}
      call.ws = null;
    }
    if (call.timerId) { clearInterval(call.timerId); call.timerId = null; }
    if (call.rafId) { cancelAnimationFrame(call.rafId); call.rafId = null; }
    flushPlayback();
    if (call.captureNode) { try { call.captureNode.disconnect(); } catch {} call.captureNode = null; }
    if (call.captureCtx) { try { call.captureCtx.close(); } catch {} call.captureCtx = null; }
    if (call.micStream) {
      call.micStream.getTracks().forEach((t) => { try { t.stop(); } catch {} });
      call.micStream = null;
    }
    if (call.playCtx) { try { call.playCtx.close(); } catch {} call.playCtx = null; call.playGain = null; }

    const host = $("live-call");
    if (host) {
      host.hidden = true;
      host.replaceChildren();
    }
    const chatEl = document.querySelector(".chat");
    if (chatEl) chatEl.classList.remove("in-call");
  }

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && call.active) {
      e.preventDefault();
      endCall();
    }
  });

  // =========================================================================
  // 2. PER-BOT VOICE & CALLING SETTINGS (Inside Bot Details Right Sidebar)
  // =========================================================================
  async function renderVoiceSettings(container, botObj) {
    if (!container || !botObj) return;
    container.dataset.botId = botObj.id;
    container.innerHTML = '<div class="d-item d-empty">Loading voice settings…</div>';

    const [catalog, voiceData] = await Promise.all([loadCatalog(), loadBotVoice(botObj.id)]);
    if (!container.isConnected || container.dataset.botId !== botObj.id) return;

    const voices = catalog.voices || [];
    const models = catalog.models || [];
    const current = Object.assign(
      { voice_name: "Aoede", voice_gender: "female", voice_style: "", live_models: [] },
      voiceData && voiceData.voice ? voiceData.voice : (botObj.voice || {})
    );

    let filterGender = "all";
    let menuOpen = false;
    let activeIdx = -1;

    container.replaceChildren();

    const saveStatus = document.createElement("span");
    saveStatus.className = "d-voice-saved";
    saveStatus.hidden = true;
    saveStatus.textContent = "Saved";

    async function persist(patch) {
      Object.assign(current, patch);
      try {
        await saveBotVoice(botObj.id, {
          voice_name: current.voice_name,
          voice_gender: current.voice_gender,
          voice_style: current.voice_style,
          live_models: current.live_models,
        });
        saveStatus.hidden = false;
        saveStatus.classList.add("show");
        clearTimeout(persist._t);
        persist._t = setTimeout(() => {
          saveStatus.classList.remove("show");
          setTimeout(() => { saveStatus.hidden = true; }, 180);
        }, 1600);
      } catch (err) {
        showToast(err && err.message ? err.message : "Failed to save voice");
      }
    }

    // Row 1: Persona / Gender segmented control
    const genderRow = document.createElement("div");
    genderRow.className = "d-item d-voice-row";
    const gLabel = document.createElement("span");
    gLabel.className = "d-text";
    gLabel.textContent = "Persona";
    const gSeg = document.createElement("div");
    gSeg.className = "d-voice-seg";
    gSeg.setAttribute("role", "group");
    gSeg.setAttribute("aria-label", "Voice persona");

    ["female", "male", "neutral"].forEach((g) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.textContent = g[0].toUpperCase() + g.slice(1);
      btn.setAttribute("aria-pressed", String(current.voice_gender === g));
      btn.className = current.voice_gender === g ? "on" : "";
      btn.onclick = () => {
        gSeg.querySelectorAll("button").forEach((b) => {
          const on = b === btn;
          b.classList.toggle("on", on);
          b.setAttribute("aria-pressed", String(on));
        });
        persist({ voice_gender: g });
      };
      gSeg.appendChild(btn);
    });
    genderRow.append(gLabel, gSeg);
    container.appendChild(genderRow);

    // Row 2: Custom Voice Dropdown + inline Live Audio Preview button
    const voiceRow = document.createElement("div");
    voiceRow.className = "d-item d-voice-row d-voice-picker-row";
    const vLabel = document.createElement("span");
    vLabel.className = "d-text";
    vLabel.textContent = "Voice";

    const vControls = document.createElement("div");
    vControls.className = "d-voice-controls";

    const ddWrap = document.createElement("div");
    ddWrap.className = "zev-cselect d-voice-dd";

    const ddBtn = document.createElement("button");
    ddBtn.type = "button";
    ddBtn.className = "zev-cselect-btn d-voice-dd-btn";
    ddBtn.setAttribute("aria-haspopup", "listbox");
    ddBtn.setAttribute("aria-expanded", "false");

    const ddMenu = document.createElement("div");
    ddMenu.className = "zev-cselect-menu d-voice-menu";
    ddMenu.setAttribute("role", "listbox");
    ddMenu.hidden = true;

    const previewMainBtn = document.createElement("button");
    previewMainBtn.type = "button";
    previewMainBtn.className = "d-voice-play-btn";
    previewMainBtn.dataset.tip = "Listen";
    previewMainBtn.setAttribute("aria-label", "Preview selected voice");
    previewMainBtn.innerHTML = SVG.play;
    previewMainBtn.onclick = (e) => {
      e.stopPropagation();
      playVoicePreview(current.voice_name, current.voice_style, previewMainBtn);
    };

    function syncTrigger() {
      const found = voices.find((v) => v.id === current.voice_name) || voices[0];
      ddBtn.innerHTML = `<span class="zev-cselect-label"><strong>${esc(found ? found.name : current.voice_name)}</strong>${found && found.tone ? `<small class="d-voice-tone">${esc(found.tone)}</small>` : ""}</span>${SVG.chevron}`;
      const isPlaying = previewingVoice === current.voice_name;
      previewMainBtn.innerHTML = isPlaying ? SVG.stop : SVG.play;
      previewMainBtn.classList.toggle("playing", isPlaying);
    }

    function renderMenu() {
      ddMenu.replaceChildren();
      const filterBar = document.createElement("div");
      filterBar.className = "d-voice-filter";
      ["all", "female", "male"].forEach((g) => {
        const fb = document.createElement("button");
        fb.type = "button";
        fb.className = "d-voice-filter-pill" + (filterGender === g ? " on" : "");
        fb.textContent = g === "all" ? "All" : g[0].toUpperCase() + g.slice(1);
        fb.onclick = (e) => {
          e.stopPropagation();
          filterGender = g;
          renderMenu();
        };
        filterBar.appendChild(fb);
      });
      ddMenu.appendChild(filterBar);

      const list = document.createElement("div");
      list.className = "d-voice-list";
      const filtered = voices.filter((v) => filterGender === "all" || v.gender === filterGender);
      filtered.forEach((v, idx) => {
        const row = document.createElement("div");
        row.className = "d-voice-opt-row" + (v.id === current.voice_name ? " selected" : "");
        row.setAttribute("role", "option");
        row.setAttribute("aria-selected", String(v.id === current.voice_name));
        row.dataset.idx = String(idx);

        const selBtn = document.createElement("button");
        selBtn.type = "button";
        selBtn.className = "d-voice-opt-main";
        selBtn.innerHTML = `<span class="d-voice-opt-info"><b>${esc(v.name)}</b><small>${esc(v.tone || "")} · ${esc(v.gender)}</small></span>${v.id === current.voice_name ? SVG.check : ""}`;
        selBtn.onclick = (e) => {
          e.stopPropagation();
          current.voice_name = v.id;
          syncTrigger();
          closeMenu();
          persist({ voice_name: v.id });
        };

        const playBtn = document.createElement("button");
        playBtn.type = "button";
        playBtn.className = "d-voice-opt-play" + (previewingVoice === v.id ? " playing" : "");
        playBtn.setAttribute("aria-label", "Preview " + v.name);
        playBtn.dataset.tip = "Preview";
        playBtn.innerHTML = previewingVoice === v.id ? SVG.stop : SVG.play;
        playBtn.onclick = (e) => {
          e.stopPropagation();
          playVoicePreview(v.id, current.voice_style, playBtn);
        };

        row.append(selBtn, playBtn);
        list.appendChild(row);
      });
      ddMenu.appendChild(list);
    }

    function openMenu() {
      document.querySelectorAll(".zev-cselect.open").forEach((el) => {
        if (el !== ddWrap) {
          el.classList.remove("open", "drop-up");
          const m = el.querySelector(".zev-cselect-menu");
          if (m) m.hidden = true;
        }
      });
      menuOpen = true;
      renderMenu();
      ddMenu.hidden = false;
      ddWrap.classList.add("open");
      ddBtn.setAttribute("aria-expanded", "true");
    }

    function closeMenu() {
      menuOpen = false;
      ddMenu.hidden = true;
      ddWrap.classList.remove("open", "drop-up");
      ddBtn.setAttribute("aria-expanded", "false");
      activeIdx = -1;
    }

    ddBtn.onclick = (e) => {
      e.stopPropagation();
      if (menuOpen) closeMenu(); else openMenu();
    };
    function focusOption(nextIdx) {
      const rows = Array.from(ddMenu.querySelectorAll(".d-voice-opt-row"));
      if (!rows.length) return;
      activeIdx = ((nextIdx % rows.length) + rows.length) % rows.length;
      rows.forEach((r, i) => r.classList.toggle("active", i === activeIdx));
      const targetBtn = rows[activeIdx]?.querySelector(".d-voice-opt-main");
      if (targetBtn) {
        rows[activeIdx].scrollIntoView({ block: "nearest" });
      }
    }
    ddWrap.onkeydown = (e) => {
      if (e.key === "Escape" && menuOpen) {
        e.preventDefault();
        closeMenu();
        ddBtn.focus();
        return;
      }
      if (!menuOpen) {
        if (e.key === "ArrowDown" || e.key === "ArrowUp" || e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          openMenu();
          focusOption(0);
        }
        return;
      }
      if (e.key === "ArrowDown") {
        e.preventDefault();
        focusOption(activeIdx < 0 ? 0 : activeIdx + 1);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        focusOption(activeIdx <= 0 ? ddMenu.querySelectorAll(".d-voice-opt-row").length - 1 : activeIdx - 1);
      } else if (e.key === "Enter" || e.key === " ") {
        const rows = ddMenu.querySelectorAll(".d-voice-opt-row");
        if (activeIdx >= 0 && rows[activeIdx]) {
          e.preventDefault();
          rows[activeIdx].querySelector(".d-voice-opt-main")?.click();
          ddBtn.focus();
        }
      }
    };
    document.addEventListener("click", (e) => {
      if (menuOpen && !ddWrap.contains(e.target)) closeMenu();
    });

    const onPreviewUpdate = () => {
      if (!container.isConnected) {
        previewListeners.delete(onPreviewUpdate);
        return;
      }
      syncTrigger();
      if (menuOpen) renderMenu();
    };
    previewListeners.add(onPreviewUpdate);

    syncTrigger();
    ddWrap.append(ddBtn, ddMenu);
    vControls.append(ddWrap, previewMainBtn);
    voiceRow.append(vLabel, vControls);
    container.appendChild(voiceRow);

    // Row 3: Voice Personality & Style short instruction
    const styleWrap = document.createElement("div");
    styleWrap.className = "d-voice-style-wrap";
    const styleHead = document.createElement("div");
    styleHead.className = "d-voice-style-head";
    const styleLbl = document.createElement("label");
    styleLbl.className = "d-sub-label";
    styleLbl.htmlFor = "d-voice-style-input";
    styleLbl.textContent = "Speaking Style & Personality";
    styleHead.append(styleLbl, saveStatus);

    const styleInput = document.createElement("textarea");
    styleInput.id = "d-voice-style-input";
    styleInput.className = "d-voice-style-input";
    styleInput.rows = 2;
    styleInput.maxLength = 400;
    styleInput.placeholder = "e.g. Warm, concise Roman Urdu, confident and calm";
    styleInput.value = current.voice_style || "";
    styleInput.onblur = () => {
      const next = styleInput.value.trim();
      if (next !== (current.voice_style || "")) {
        persist({ voice_style: next });
      }
    };
    styleWrap.append(styleHead, styleInput);
    container.appendChild(styleWrap);

    // Row 4: Live Model Fallback Chain (compact summary + optional primary override)
    const chainWrap = document.createElement("div");
    chainWrap.className = "d-voice-chain-wrap";
    const chainHead = document.createElement("div");
    chainHead.className = "d-voice-chain-head";
    const chainLbl = document.createElement("span");
    chainLbl.className = "d-sub-label";
    chainLbl.textContent = "Live Model Fallback";
    const chainTag = document.createElement("span");
    chainTag.className = "d-voice-tpm-pill";
    chainTag.textContent = "Auto 65K TPM switch";
    chainHead.append(chainLbl, chainTag);

    const chainList = document.createElement("div");
    chainList.className = "d-voice-chain-list";
    const orderedIds = (current.live_models && current.live_models.length)
      ? current.live_models
      : models.map((m) => m.id);
    const labelFor = (id) => (models.find((m) => m.id === id) || { label: id }).label;

    function renderChainPills() {
      chainList.replaceChildren();
      const ids = (current.live_models && current.live_models.length)
        ? current.live_models
        : models.map((m) => m.id);
      ids.slice(0, 4).forEach((id, i) => {
        const sp = document.createElement("span");
        sp.className = "d-voice-model-chip" + (i === 0 ? " primary" : "");
        sp.textContent = (i + 1) + ". " + labelFor(id);
        chainList.appendChild(sp);
      });
      if (ids.length > 4) {
        const more = document.createElement("span");
        more.className = "d-voice-model-chip";
        more.textContent = "+" + (ids.length - 4) + " fallback";
        chainList.appendChild(more);
      }
    }
    renderChainPills();

    // Primary model override via custom dropdown
    const overrideRow = document.createElement("div");
    overrideRow.className = "d-voice-override-row";
    const ovLbl = document.createElement("span");
    ovLbl.className = "d-sub";
    ovLbl.textContent = "Preferred primary";
    const ovSel = document.createElement("select");
    ovSel.setAttribute("aria-label", "Preferred primary live model");
    const autoOpt = document.createElement("option");
    autoOpt.value = "";
    autoOpt.textContent = "Automatic (Latest)";
    ovSel.appendChild(autoOpt);
    models.forEach((m) => {
      const o = document.createElement("option");
      o.value = m.id;
      o.textContent = m.label;
      if (current.live_models && current.live_models[0] === m.id) o.selected = true;
      ovSel.appendChild(o);
    });
    ovSel.onchange = () => {
      const val = ovSel.value;
      const nextList = val
        ? [val, ...models.map((m) => m.id).filter((id) => id !== val)]
        : [];
      persist({ live_models: nextList }).then(renderChainPills);
    };
    overrideRow.append(ovLbl, ovSel);

    chainWrap.append(chainHead, chainList, overrideRow);
    container.appendChild(chainWrap);
    if (window.ZevSelect && typeof window.ZevSelect.scan === "function") {
      window.ZevSelect.scan(chainWrap);
    }
  }

  window.ZevLiveCall = {
    start: startCall,
    end: endCall,
    receiveVisual,
    renderVoiceSettings,
    playVoicePreview,
    stopPreview,
    isActive: () => call.active,
    _previewCall: (botObj, visuals, transcript) => startCall(botObj, {
      preview: true,
      model: "gemini-live-1",
      visuals: visuals || [],
      transcript: transcript || { role: "bot", text: "Yes, I published the article — opening it below for you now." },
    }),
  };
})();
