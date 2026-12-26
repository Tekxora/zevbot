/// Touch for the bot's computer: the screen behaves like a photo you can also click.
///
/// Two fingers zoom and move the picture; one finger moves it while zoomed and scrolls the page
/// otherwise (or once the picture is at its edge); a tap clicks; holding right-clicks, and
/// holding then moving drags. It runs in voxl's page, ahead of voxl's own touch code, and hands
/// voxl plain mouse events. The zoom is a transform on the page body, so voxl still finds the
/// right point through getBoundingClientRect.
const String screenTouchJs = r'''
(function(){
  if (window.__zevTouch) return;
  window.__zevTouch = true;
  var root = document.documentElement, body = document.body, surface = document.getElementById('surface');
  if (!surface) return;
  root.style.overflow = 'hidden'; root.style.background = '#000';
  body.style.transformOrigin = '0 0'; body.style.willChange = 'transform';
  var MAX = 6, z = 1, x = 0, y = 0;
  var fingers = new Map(), mode = null, start = null, last = null, pinch = null, holdTimer = 0, glide = 0, track = [], lastTap = null;

  function say(what) { try { ZevTouch.postMessage(what); } catch (e) {} }
  // Where the desktop sits in the window without any zoom.
  function base() {
    var r = surface.getBoundingClientRect();
    return { l: (r.left - x) / z, t: (r.top - y) / z, w: r.width / z, h: r.height / z };
  }
  function limit(v, from, size, room) {
    if (size * z <= room) return (room - size * z) / 2 - from * z; // smaller than the window: centred
    return Math.min(-from * z, Math.max(room - (from + size) * z, v));
  }
  function apply(nz, nx, ny, animate) {
    var b = base();
    z = Math.min(MAX, Math.max(1, nz));
    if (z < 1.02) { z = 1; x = 0; y = 0; }
    else { x = limit(nx, b.l, b.w, innerWidth); y = limit(ny, b.t, b.h, innerHeight); }
    body.style.transition = animate ? 'transform .22s cubic-bezier(.2,.8,.2,1)' : 'none';
    body.style.transform = z === 1 ? '' : 'translate(' + x + 'px,' + y + 'px) scale(' + z + ')';
  }
  function zoomAt(nz, cx, cy, animate) {
    nz = Math.min(MAX, Math.max(1, nz));
    apply(nz, cx - (cx - x) * nz / z, cy - (cy - y) * nz / z, animate);
  }
  window.__zevResetZoom = function() { stopGlide(); apply(1, 0, 0, true); return true; };
  window.addEventListener('resize', function() { if (z > 1) apply(z, x, y, false); });

  function mouse(type, px, py, button) {
    var kbd = document.getElementById('kbd'), focus = kbd && kbd.focus;
    if (kbd) kbd.focus = function() {}; // the phone's keyboard opens only from its own button
    try {
      surface.dispatchEvent(new PointerEvent(type, { pointerId: 1, pointerType: 'mouse', isPrimary: true, clientX: px, clientY: py, button: button, buttons: type === 'pointerup' ? 0 : 1, bubbles: true, cancelable: true }));
    } finally { if (kbd) { delete kbd.focus; if (kbd.focus !== focus) kbd.focus = focus; } }
  }
  function click(px, py, button) {
    mouse('pointermove', px, py, 0); mouse('pointerdown', px, py, button); mouse('pointerup', px, py, button);
    var dot = document.createElement('div');
    dot.style.cssText = 'position:fixed;z-index:99;pointer-events:none;width:28px;height:28px;margin:-14px 0 0 -14px;border-radius:50%;background:rgba(80,160,255,.45);border:1.5px solid rgba(255,255,255,.9);left:' + px + 'px;top:' + py + 'px';
    root.appendChild(dot);
    dot.animate([{ transform: 'scale(.4)', opacity: 1 }, { transform: 'scale(1.5)', opacity: 0 }], { duration: 380, easing: 'ease-out' }).onfinish = function() { dot.remove(); };
  }
  function scrollPage(dx, dy, px, py) {
    if (!dx && !dy) return;
    surface.dispatchEvent(new WheelEvent('wheel', { deltaX: dx, deltaY: dy, clientX: px, clientY: py, bubbles: true, cancelable: true }));
  }
  // Moves the zoomed picture; what it cannot take any more scrolls the page.
  function pan(dx, dy, px, py) {
    var ox = x, oy = y;
    if (z > 1) apply(z, x + dx, y + dy, false);
    var restX = dx - (x - ox), restY = dy - (y - oy);
    if (window.__zevControl) scrollPage(-restX, -restY, px, py);
  }
  function stopGlide() { cancelAnimationFrame(glide); glide = 0; }
  function middle() {
    var a = Array.from(fingers.values()), cx = 0, cy = 0;
    a.forEach(function(p) { cx += p.x; cy += p.y; }); cx /= a.length; cy /= a.length;
    var s = 0; a.forEach(function(p) { s += Math.hypot(p.x - cx, p.y - cy); });
    return { x: cx, y: cy, s: Math.max(1, s / a.length) };
  }
  function down(e) {
    stopGlide();
    fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (fingers.size === 1) {
      mode = 'tap'; start = last = { x: e.clientX, y: e.clientY }; track = [];
      clearTimeout(holdTimer);
      holdTimer = setTimeout(function() {
        if (mode !== 'tap' || !window.__zevControl) return;
        mode = 'held'; say('hold');
      }, 420);
    } else {
      clearTimeout(holdTimer);
      if (mode === 'drag') mouse('pointerup', last.x, last.y, 0);
      mode = 'pinch'; pinch = middle(); pinch.z = z; pinch.ox = x; pinch.oy = y;
    }
  }
  function move(e) {
    var p = fingers.get(e.pointerId);
    if (!p) return;
    p.x = e.clientX; p.y = e.clientY;
    if (mode === 'pinch' && fingers.size > 1) {
      var m = middle(), nz = Math.min(MAX, Math.max(1, pinch.z * m.s / pinch.s));
      apply(nz, m.x - (pinch.x - pinch.ox) * nz / pinch.z, m.y - (pinch.y - pinch.oy) * nz / pinch.z, false);
      return;
    }
    if (fingers.size > 1) return;
    var far = Math.hypot(p.x - start.x, p.y - start.y) > 9;
    if (mode === 'tap' && far) { clearTimeout(holdTimer); mode = 'pan'; last = { x: p.x, y: p.y }; return; }
    if (mode === 'held' && far) { mode = 'drag'; mouse('pointermove', start.x, start.y, 0); mouse('pointerdown', start.x, start.y, 0); }
    if (mode === 'drag') mouse('pointermove', p.x, p.y, 0);
    if (mode === 'pan') {
      pan(p.x - last.x, p.y - last.y, p.x, p.y);
      track.push({ t: performance.now(), x: p.x, y: p.y }); if (track.length > 6) track.shift();
    }
    last = { x: p.x, y: p.y };
  }
  function up(e, cancelled) {
    if (!fingers.delete(e.pointerId)) return;
    clearTimeout(holdTimer);
    if (mode === 'drag') mouse('pointerup', last.x, last.y, 0);
    else if (!cancelled && mode === 'held') click(start.x, start.y, 2);
    else if (!cancelled && mode === 'tap') tap();
    else if (!cancelled && mode === 'pan' && track.length > 1) fling();
    if (fingers.size) {
      // One finger stays after a pinch: it goes on moving the picture, without a jump.
      var rest = fingers.values().next().value;
      if (fingers.size === 1) { mode = 'pan'; start = last = { x: rest.x, y: rest.y }; track = []; }
      else { pinch = middle(); pinch.z = z; pinch.ox = x; pinch.oy = y; }
    } else mode = null;
  }
  function tap() {
    var now = performance.now(), twice = lastTap && now - lastTap.t < 300 && Math.hypot(start.x - lastTap.x, start.y - lastTap.y) < 30;
    // A double click needs both clicks on the same point.
    var at = twice ? { x: lastTap.x, y: lastTap.y } : start;
    lastTap = { t: now, x: at.x, y: at.y };
    if (window.__zevControl) {
      var b = surface.getBoundingClientRect();
      click(at.x, at.y, 0);
      return say('tap:' + at.y.toFixed(1) + ':' + ((at.y - b.top) / Math.max(1, b.height)).toFixed(4));
    }
    if (twice) { lastTap = null; return zoomAt(z > 1 ? 1 : 2.5, start.x, start.y, true); }
    var mine = lastTap;
    setTimeout(function() { if (lastTap === mine && !window.__zevControl) say('take'); }, 310);
  }
  function fling() {
    var a = track[0], b = track[track.length - 1], dt = b.t - a.t;
    if (dt <= 0 || performance.now() - b.t > 60) return;
    var vx = (b.x - a.x) / dt * 16, vy = (b.y - a.y) / dt * 16, px = b.x, py = b.y;
    (function step() {
      if (Math.hypot(vx, vy) < .6) return;
      pan(vx, vy, px, py); vx *= .93; vy *= .93;
      glide = requestAnimationFrame(step);
    })();
  }
  function take(type, handler) {
    window.addEventListener(type, function(e) {
      if (e.pointerType !== 'touch') return;
      if (e.target && e.target.closest && e.target.closest('#tools,#files')) return;
      e.stopImmediatePropagation(); e.preventDefault(); handler(e);
    }, { capture: true, passive: false });
  }
  take('pointerdown', down); take('pointermove', move);
  take('pointerup', function(e) { up(e, false); }); take('pointercancel', function(e) { up(e, true); });
})();
''';
