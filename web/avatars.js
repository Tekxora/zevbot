// Reusable glossy 3D-gradient glowing AI character SVGs with 2 cute rounded-triangle eyes.
// Primary color dominates the character body with harmonious multi-stop glowing gradients + working animation.
(function (global) {
  const DEFAULT_COLORS = [
    "#059669", // Emerald (signature)
    "#10b981", // Jade
    "#84cc16", // Lime
    "#0d9488", // Teal
    "#06b6d4", // Cyan
    "#0ea5e9", // Sky
    "#2563eb", // Royal Blue
    "#4f46e5", // Indigo
    "#7c3aed", // Violet
    "#d946ef", // Fuchsia
    "#ec4899", // Pink
    "#fb7185", // Coral
    "#e11d48", // Rose
    "#ef4444", // Red
    "#f97316", // Orange
    "#f59e0b", // Amber
    "#eab308", // Yellow
    "#475569", // Slate
  ];

  // 8 distinct glossy character shapes (viewBox 0 0 64 64)
  const SHAPE_DEFS = {
    orb: {
      label: "Orb",
      path: "M32 6 C46.4 6 58 17.6 58 32 C58 46.4 46.4 58 32 58 C17.6 58 6 46.4 6 32 C6 17.6 17.6 6 32 6 Z",
      eyeY: 30,
      eyeGap: 8.5,
      shine: { cx: 23, cy: 19, rx: 10, ry: 6, rot: -26 },
    },
    squircle: {
      label: "Squircle",
      path: "M32 6 C49 6 58 15 58 32 C58 49 49 58 32 58 C15 58 6 49 6 32 C6 15 15 6 32 6 Z",
      eyeY: 31,
      eyeGap: 9,
      shine: { cx: 22, cy: 18, rx: 10, ry: 5.5, rot: -22 },
    },
    cloud: {
      label: "Cloud",
      path: "M22 52 C12.5 52 6 45.8 6 37.5 C6 31.2 10.2 26 16 24.4 C17.8 14.8 25.6 8 35 8 C45.2 8 53.2 15.8 53.8 25.8 C56.8 28.4 58.5 32.4 58.5 36.8 C58.5 45.5 51.5 52 42.5 52 Z",
      eyeY: 33,
      eyeGap: 8.5,
      shine: { cx: 29, cy: 18, rx: 10, ry: 5, rot: -15 },
    },
    droplet: {
      label: "Droplet",
      path: "M32 5 C35 5 55 24 55 37.5 C55 49.4 44.8 58 32 58 C19.2 58 9 49.4 9 37.5 C9 24 29 5 32 5 Z",
      eyeY: 36,
      eyeGap: 8.2,
      shine: { cx: 25, cy: 25, rx: 7.5, ry: 4.5, rot: -38 },
    },
    gem: {
      label: "Gem",
      path: "M32 5 C35 5 55 23 56.5 29 C58 35 45 58 32 58 C19 58 6 35 7.5 29 C9 23 29 5 32 5 Z",
      eyeY: 32,
      eyeGap: 8.5,
      shine: { cx: 25, cy: 20, rx: 8.5, ry: 4.5, rot: -32 },
    },
    capsule: {
      label: "Capsule",
      path: "M32 5 C45 5 52 13 52 25 L52 39 C52 51 45 59 32 59 C19 59 12 51 12 39 L12 25 C12 13 19 5 32 5 Z",
      eyeY: 29,
      eyeGap: 8,
      shine: { cx: 24, cy: 17, rx: 8.5, ry: 5, rot: -20 },
    },
    clover: {
      label: "Clover",
      path: "M32 14 C37 5 52 8 52 20 C52 24 50 28 47 31 C54 34 57 46 47 53 C39 58 32 54 32 50 C32 54 25 58 17 53 C7 46 10 34 17 31 C14 28 12 24 12 20 C12 8 27 5 32 14 Z",
      eyeY: 33,
      eyeGap: 8,
      shine: { cx: 24, cy: 20, rx: 8, ry: 4.5, rot: -24 },
    },
    hex: {
      label: "Hex",
      path: "M32 5 C35.5 5 52 14.2 54 17.8 C56 21.4 56 42.6 54 46.2 C52 49.8 35.5 59 32 59 C28.5 59 12 49.8 10 46.2 C8 42.6 8 21.4 10 17.8 C12 14.2 28.5 5 32 5 Z",
      eyeY: 32,
      eyeGap: 8.5,
      shine: { cx: 24, cy: 18, rx: 9, ry: 4.8, rot: -26 },
    },
  };

  const LEGACY_MAP = {
    waddle: "orb",
    round: "orb",
    drop: "droplet",
    egg: "droplet",
    bean: "capsule",
    wide: "capsule",
    peanut: "capsule",
    onigiri: "gem",
    triangle: "gem",
    pentagon: "hex",
    hexagon: "hex",
    pebble: "squircle",
    blob: "squircle",
    square: "squircle",
    jelly: "cloud",
    gear: "clover",
    star: "clover",
    flower: "clover",
    scallop: "clover",
    splat: "clover",
    heart: "clover",
  };

  function resolveShape(shape) {
    if (SHAPE_DEFS[shape]) return shape;
    if (LEGACY_MAP[shape]) return LEGACY_MAP[shape];
    return "orb";
  }

  function hexToHsl(hex) {
    let h = String(hex || "#059669").replace("#", "").trim();
    if (h.length === 3) h = h[0] + h[0] + h[1] + h[1] + h[2] + h[2];
    if (!/^[0-9a-fA-F]{6}$/.test(h)) h = "059669";
    const r = parseInt(h.slice(0, 2), 16) / 255;
    const g = parseInt(h.slice(2, 4), 16) / 255;
    const b = parseInt(h.slice(4, 6), 16) / 255;
    const max = Math.max(r, g, b), min = Math.min(r, g, b);
    let hue = 0, sat = 0, light = (max + min) / 2;
    if (max !== min) {
      const d = max - min;
      sat = light > 0.5 ? d / (2 - max - min) : d / (max + min);
      switch (max) {
        case r: hue = (g - b) / d + (g < b ? 6 : 0); break;
        case g: hue = (b - r) / d + 2; break;
        case b: hue = (r - g) / d + 4; break;
      }
      hue *= 60;
    }
    return { h: Math.round(hue), s: Math.round(sat * 100), l: Math.round(light * 100) };
  }

  function hsl(h, s, l, a) {
    const H = ((h % 360) + 360) % 360;
    const S = Math.max(0, Math.min(100, Math.round(s)));
    const L = Math.max(0, Math.min(100, Math.round(l)));
    return a === undefined ? `hsl(${H} ${S}% ${L}%)` : `hsl(${H} ${S}% ${L}% / ${a})`;
  }

  // Build harmonious luminous palette where the bot's primary color is unmistakably dominant
  function paletteFor(hex) {
    const c = hexToHsl(hex);
    // Keep neutral/white colors stylishly pearlescent indigo-tinted if too washed out
    const isNeutral = c.s < 12;
    const baseH = isNeutral ? 235 : c.h;
    // Greys such as Slate stay grey; every real colour is made vivid.
    const baseS = isNeutral ? 45 : c.s < 30 ? c.s : Math.max(c.s, 68);
    const baseL = isNeutral ? 56 : Math.max(42, Math.min(60, c.l));
    // Yellows lean to gold instead of orange and green, so they still look yellow.
    const yellow = baseH >= 43 && baseH <= 70;
    return {
      core: hsl(baseH, baseS, baseL),
      bright: hsl(baseH + (yellow ? 6 : -12), Math.min(100, baseS + 10), Math.min(82, baseL + 22)),
      deep: hsl(baseH + (yellow ? -8 : 14), Math.min(95, baseS + 6), Math.max(24, baseL - 20)),
      rimWarm: hsl(baseH + (yellow ? -14 : 42), Math.min(100, baseS + 12), Math.min(72, baseL + 12)),
      rimCool: hsl(baseH + (yellow ? 10 : -34), Math.min(100, baseS + 8), Math.min(76, baseL + 16)),
      glow: hsl(baseH, Math.min(100, baseS + 8), Math.min(64, baseL + 6), 0.45),
      glowStrong: hsl(baseH, Math.min(100, baseS + 10), Math.min(66, baseL + 8), 0.65),
    };
  }

  let uidCounter = 0;

  // Length of the working routine in styles.css (zevMove, zevEyes, zevGround).
  const ROUTINE = 14;
  // Live updates draw the avatar again; starting it at the clock's place keeps the motion going
  // instead of restarting it. Each bot has its own offset, so a team does not move in step.
  function routineDelay(id) {
    let n = 0;
    for (const ch of String(id || "")) n = (n * 31 + ch.charCodeAt(0)) % 1400;
    return -((Date.now() / 1000 + n / 100) % (ROUTINE * 3)).toFixed(2);
  }

  // Cute rounded-triangle glowing white eye path centered at (cx, cy)
  function triangleEye(cx, cy, tiltDeg) {
    // Soft rounded upward triangle like reference Image 4
    const d = `M ${cx} ${cy - 5.2} Q ${cx + 1.3} ${cy - 5.2} ${cx + 2.1} ${cy - 3.6} L ${cx + 4.9} ${cy + 2.8} Q ${cx + 5.6} ${cy + 4.5} ${cx + 3.6} ${cy + 4.5} L ${cx - 3.6} ${cy + 4.5} Q ${cx - 5.6} ${cy + 4.5} ${cx - 4.9} ${cy + 2.8} L ${cx - 2.1} ${cy - 3.6} Q ${cx - 1.3} ${cy - 5.2} ${cx} ${cy - 5.2} Z`;
    return `<path d="${d}" fill="#ffffff" transform="rotate(${tiltDeg} ${cx} ${cy})"/>`;
  }

  function renderAvatar(color, shape = "orb", size = 48, ring = false, live = null) {
    const key = resolveShape(shape);
    const def = SHAPE_DEFS[key];
    const pal = paletteFor(color);
    const uid = "zav" + (++uidCounter);
    const working = !!(live && live.working);
    const stateCls = live ? (working ? " working" : " idle") : "";
    const ringCls = ring ? " selected-ring" : "";

    const leftX = 32 - def.eyeGap;
    const rightX = 32 + def.eyeGap;
    const eyeY = def.eyeY;
    const s = def.shine;

    return `<svg class="avatar zev-char${stateCls}${ringCls}" viewBox="0 0 64 64" width="${size}" height="${size}" style="width:${size}px;height:${size}px;--bot-glow:${pal.glow};--bot-glow-strong:${pal.glowStrong};--bot-core:${pal.core};${working ? `--av-delay:${routineDelay(live.id)}s;` : ""}overflow:visible" aria-hidden="true">
      <defs>
        <radialGradient id="${uid}-base" cx="38%" cy="32%" r="72%" fx="30%" fy="25%">
          <stop offset="0%" stop-color="${pal.bright}"/>
          <stop offset="46%" stop-color="${pal.core}"/>
          <stop offset="84%" stop-color="${pal.deep}"/>
          <stop offset="100%" stop-color="${pal.rimWarm}"/>
        </radialGradient>
        <radialGradient id="${uid}-rim" cx="76%" cy="76%" r="58%">
          <stop offset="0%" stop-color="${pal.rimWarm}" stop-opacity="0.72"/>
          <stop offset="55%" stop-color="${pal.core}" stop-opacity="0.18"/>
          <stop offset="100%" stop-color="${pal.core}" stop-opacity="0"/>
        </radialGradient>
        <radialGradient id="${uid}-cool" cx="18%" cy="22%" r="52%">
          <stop offset="0%" stop-color="${pal.rimCool}" stop-opacity="0.58"/>
          <stop offset="100%" stop-color="${pal.core}" stop-opacity="0"/>
        </radialGradient>
        <linearGradient id="${uid}-shine" x1="0%" y1="0%" x2="0%" y2="100%">
          <stop offset="0%" stop-color="#ffffff" stop-opacity="0.52"/>
          <stop offset="100%" stop-color="#ffffff" stop-opacity="0"/>
        </linearGradient>
        <radialGradient id="${uid}-ground">
          <stop offset="0%" stop-color="${pal.deep}" stop-opacity="0.42"/>
          <stop offset="60%" stop-color="${pal.deep}" stop-opacity="0.14"/>
          <stop offset="100%" stop-color="${pal.deep}" stop-opacity="0"/>
        </radialGradient>
        ${working ? `<radialGradient id="${uid}-back"><stop offset="0%" stop-color="${pal.bright}" stop-opacity="0.8"/><stop offset="100%" stop-color="${pal.bright}" stop-opacity="0"/></radialGradient>
        <clipPath id="${uid}-clip"><path d="${def.path}"/></clipPath>` : ""}
        <filter id="${uid}-eyeglow" x="-40%" y="-40%" width="180%" height="180%">
          <feGaussianBlur stdDeviation="1.4" result="blur"/>
          <feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge>
        </filter>
      </defs>
      <ellipse class="av-shadow" cx="32" cy="60.5" rx="17" ry="3" fill="url(#${uid}-ground)"/>
      <g class="av-body">
        ${working ? `<path class="av-aura" d="${def.path}" fill="${pal.core}"/>` : ""}
        ${ring ? `<path d="${def.path}" fill="none" stroke="${pal.core}" stroke-width="3.2" opacity="0.9" transform="translate(32 32) scale(1.07) translate(-32 -32)"/>` : ""}
        <path d="${def.path}" fill="url(#${uid}-base)"/>
        <path d="${def.path}" fill="url(#${uid}-rim)"/>
        <path d="${def.path}" fill="url(#${uid}-cool)"/>
        <ellipse cx="${s.cx}" cy="${s.cy}" rx="${s.rx}" ry="${s.ry}" fill="url(#${uid}-shine)" transform="rotate(${s.rot} ${s.cx} ${s.cy})"/>
        <path d="${def.path}" fill="none" stroke="#ffffff" stroke-opacity="0.34" stroke-width="1.2"/>
        ${working ? `<g clip-path="url(#${uid}-clip)"><ellipse class="av-back" cx="32" cy="32" rx="13" ry="19" fill="url(#${uid}-back)" opacity="0"/></g>` : ""}
        ${working ? `<g clip-path="url(#${uid}-clip)">` : ""}
        <g class="av-eyes" filter="url(#${uid}-eyeglow)">
          <g class="av-blink">
            ${triangleEye(leftX, eyeY, -5)}
            ${triangleEye(rightX, eyeY, 5)}
          </g>
        </g>
        ${working ? "</g>" : ""}
      </g>
    </svg>`;
  }

  global.ZevAvatars = {
    COLORS: DEFAULT_COLORS,
    SHAPES: SHAPE_DEFS,
    SHAPE_KEYS: Object.keys(SHAPE_DEFS),
    resolveShape,
    paletteFor,
    render: renderAvatar,
  };
})(window);
