// Small machines that each explain one thing, drawn on a 2D canvas.
const TEAL = '#16e6c0', BLUE = '#37a6f7', VIOLET = '#8f6bf2', INK = '#eef1ff', DIM = '#7f88a6';
const FONT = '500 13px "Space Grotesk", system-ui, sans-serif';

function setup(el, draw) {
  const c = el.querySelector('canvas'), g = c.getContext('2d'); let w = 0, h = 0, on = false, t0 = performance.now(), last = t0;
  const size = () => { const d = Math.min(2, devicePixelRatio || 1); w = c.clientWidth; h = +c.getAttribute('height'); c.style.height = h + 'px'; c.width = w * d; c.height = h * d; g.setTransform(d, 0, 0, d, 0, 0); };
  size(); new ResizeObserver(size).observe(c);
  const loop = now => { if (!on) return; const dt = Math.min(0.05, (now - last) / 1000); last = now; g.clearRect(0, 0, w, h); draw(g, w, h, (now - t0) / 1000, dt); requestAnimationFrame(loop); };
  new IntersectionObserver(es => { const v = es[0].isIntersecting; if (v && !on) { on = true; last = performance.now(); requestAnimationFrame(loop); } else if (!v) on = false; }).observe(c);
  const at = e => { const r = c.getBoundingClientRect(); return { x: e.clientX - r.left, y: e.clientY - r.top }; };
  return { c, at, get w() { return w; }, get h() { return h; } };
}
function seg(el, fn) { el.querySelectorAll('.seg button').forEach(b => b.addEventListener('click', () => { const group = b.parentElement.querySelectorAll('button'); if (group.length > 1) { group.forEach(x => x.setAttribute('aria-pressed', x === b)); fn(b.dataset.v, true); } else { const v = b.getAttribute('aria-pressed') !== 'true'; b.setAttribute('aria-pressed', v); fn(b.dataset.v, v); } })); }
const grad = (g, x0, x1) => { const l = g.createLinearGradient(x0, 0, x1, 0); l.addColorStop(0, TEAL); l.addColorStop(0.45, BLUE); l.addColorStop(1, VIOLET); return l; };
function rr(g, x, y, w, h, r) { g.beginPath(); g.roundRect ? g.roundRect(x, y, w, h, r) : g.rect(x, y, w, h); }
function head(g, x, y, r, yaw) { g.save(); g.translate(x, y); g.rotate(yaw); g.fillStyle = '#1b2036'; g.strokeStyle = 'rgba(255,255,255,.7)'; g.lineWidth = 1.5; g.beginPath(); g.arc(0, 0, r, 0, 7); g.fill(); g.stroke();
  g.beginPath(); g.moveTo(-r * .28, -r * .95); g.lineTo(0, -r * 1.3); g.lineTo(r * .28, -r * .95); g.stroke(); g.fillStyle = 'rgba(255,255,255,.7)'; g.fillRect(-r * 1.12, -r * .2, r * .14, r * .5); g.fillRect(r * .98, -r * .2, r * .14, r * .5); g.restore(); }

// ---- steadiness: a hand that trembles, and what the room does about it
function steady(el) {
  let level = 2, raw = { x: 200, y: 150 }, held = { x: 200, y: 150 }, target = { x: 200, y: 150 }, hits = 0, misses = 0, flash = 0, trail = [], trail2 = [];
  const band = [0, 5, 12, 24];
  const d = setup(el, (g, w, h, t, dt) => {
    // the trembling: slow sway and quick shake, as a thumb on a pad has
    const amp = 13; raw.x = target.x + amp * (Math.sin(t * 2.1) * .6 + Math.sin(t * 7.3 + 1) * .3 + Math.sin(t * 17) * .16);
    raw.y = target.y + amp * (Math.cos(t * 1.7) * .6 + Math.sin(t * 8.9) * .3 + Math.cos(t * 19) * .16);
    const b = band[level], dx = raw.x - held.x, dy = raw.y - held.y, dist = Math.hypot(dx, dy);
    if (b === 0) { held.x = raw.x; held.y = raw.y; } else if (dist > b) { const k = (dist - b) / dist; held.x += dx * k; held.y += dy * k; }
    trail.push({ x: raw.x, y: raw.y }); trail2.push({ x: held.x, y: held.y }); if (trail.length > 70) { trail.shift(); trail2.shift(); }
    const bw = 150, bh = 46, bx = w / 2 - bw / 2, by = h / 2 - bh / 2, over = held.x > bx && held.x < bx + bw && held.y > by && held.y < by + bh;
    flash = Math.max(0, flash - dt * 2.5);
    rr(g, bx, by, bw, bh, 23); g.fillStyle = flash > 0 ? `rgba(22,230,192,${.25 + flash * .5})` : over ? 'rgba(55,166,247,.30)' : 'rgba(255,255,255,.09)'; g.fill();
    g.fillStyle = INK; g.font = '600 16px "Space Grotesk", system-ui, sans-serif'; g.textAlign = 'center'; g.textBaseline = 'middle'; g.fillText('Press me', w / 2, h / 2);
    for (const [i, name] of ['Close', 'Hide', 'Pin'].entries()) { const x = w - 44 - i * 44, y = 40; g.beginPath(); g.arc(x, y, 15, 0, 7); g.fillStyle = Math.hypot(held.x - x, held.y - y) < 15 ? 'rgba(55,166,247,.45)' : 'rgba(255,255,255,.12)'; g.fill(); }
    g.font = FONT; g.textAlign = 'left'; g.fillStyle = DIM; g.fillText('small targets, two metres away', 18, 40);
    const line = (pts, col, wd) => { g.beginPath(); pts.forEach((p, i) => i ? g.lineTo(p.x, p.y) : g.moveTo(p.x, p.y)); g.strokeStyle = col; g.lineWidth = wd; g.stroke(); };
    line(trail, 'rgba(255,158,140,.45)', 1); if (level) line(trail2, 'rgba(22,230,192,.8)', 2);
    g.beginPath(); g.arc(raw.x, raw.y, 3, 0, 7); g.fillStyle = '#ff9e8c'; g.fill();
    if (level) { g.beginPath(); g.arc(held.x, held.y, band[level], 0, 7); g.strokeStyle = 'rgba(22,230,192,.25)'; g.lineWidth = 1; g.stroke(); }
    g.beginPath(); g.arc(held.x, held.y, 7, 0, 7); g.fillStyle = '#fff'; g.fill(); g.beginPath(); g.arc(held.x, held.y, 12, 0, 7); g.strokeStyle = 'rgba(120,200,255,.7)'; g.lineWidth = 2; g.stroke();
    g.fillStyle = '#ff9e8c'; g.fillText('● your hand', 18, h - 40); g.fillStyle = TEAL; g.fillText('● what the room takes it for', 18, h - 20);
    g.textAlign = 'right'; g.fillStyle = INK; g.fillText(`pressed ${hits}   missed ${misses}`, w - 18, h - 20);
  });
  target = { x: d.w / 2 - 120, y: d.h / 2 + 70 }; held = { ...target };
  d.c.addEventListener('pointermove', e => { target = d.at(e); });
  d.c.addEventListener('pointerdown', e => { target = d.at(e); const w = d.w, h = d.h, bw = 150, bh = 46, bx = w / 2 - bw / 2, by = h / 2 - bh / 2;
    if (held.x > bx && held.x < bx + bw && held.y > by && held.y < by + bh) { hits++; flash = 1; } else misses++; });
  seg(el, v => { level = +v; });
}

// ---- sound: a window dragged round a head, heard through the browser's HRTF
function sound(el) {
  let ang = -0.6, dist = 0.7, drag = false, ctx = null, pan = null, gain = null, on = false, yaw = 0;
  const d = setup(el, (g, w, h, t) => {
    const cx = w / 2, cy = h / 2 + 10, R = Math.min(w, h) * 0.42; yaw = Math.sin(t * 0.4) * 0.0;
    for (let i = 1; i <= 3; i++) { g.beginPath(); g.arc(cx, cy, R * i / 3, 0, 7); g.strokeStyle = 'rgba(140,179,255,.10)'; g.lineWidth = 1; g.stroke(); }
    const wx = cx + Math.sin(ang) * R * dist, wy = cy - Math.cos(ang) * R * dist;
    // the window, facing the head, and its speakers: fronts on its edges, the rest round the listener
    const spk = [['L', -0.5, 0], ['C', 0, 0], ['R', 0.5, 0]], width = 110;
    g.save(); g.translate(wx, wy); g.rotate(ang);
    rr(g, -width / 2, -9, width, 18, 9); g.fillStyle = grad(g, -width / 2, width / 2); g.fill();
    g.restore();
    const ringR = R * dist; const others = [['Ls', 110], ['Rs', -110], ['Lb', 150], ['Rb', -150]];
    g.font = FONT; g.textAlign = 'center'; g.textBaseline = 'middle';
    const pulse = on ? 0.5 + 0.5 * Math.sin(t * 6) : 0;
    spk.forEach(([n, o]) => { const x = wx + Math.cos(ang) * o * width, y = wy + Math.sin(ang) * o * width; g.beginPath(); g.arc(x, y, 9 + pulse * 2, 0, 7); g.fillStyle = '#0b0d12'; g.fill(); g.strokeStyle = '#fff'; g.lineWidth = 1.5; g.stroke(); g.fillStyle = INK; g.fillText(n, x, y + 1); });
    others.forEach(([n, a]) => { const aa = ang - a * Math.PI / 180, x = cx + Math.sin(aa) * ringR, y = cy - Math.cos(aa) * ringR; g.beginPath(); g.arc(x, y, 11, 0, 7); g.fillStyle = 'rgba(143,107,242,.25)'; g.fill(); g.fillStyle = INK; g.fillText(n, x, y + 1); g.beginPath(); g.setLineDash([3, 5]); g.moveTo(cx, cy); g.lineTo(x, y); g.strokeStyle = 'rgba(143,107,242,.25)'; g.stroke(); g.setLineDash([]); });
    g.beginPath(); g.moveTo(cx, cy); g.lineTo(wx, wy); g.strokeStyle = 'rgba(55,166,247,.5)'; g.lineWidth = 1.5; g.stroke();
    if (on) for (let i = 0; i < 3; i++) { const k = ((t * 0.9 + i / 3) % 1); g.beginPath(); g.arc(wx, wy, 14 + k * 46, 0, 7); g.strokeStyle = `rgba(22,230,192,${0.5 * (1 - k)})`; g.lineWidth = 2; g.stroke(); }
    head(g, cx, cy, 20, yaw);
    g.textAlign = 'left'; g.fillStyle = DIM; g.fillText('seen from above', 18, 24);
    const deg = Math.round(ang * 180 / Math.PI); g.textAlign = 'right'; g.fillStyle = INK; g.fillText(`${Math.abs(deg)}° ${deg < -2 ? 'to your left' : deg > 2 ? 'to your right' : 'ahead'}${Math.abs(deg) > 100 ? ', behind you' : ''}`, w - 18, 24);
    if (pan) { const x = Math.sin(ang) * dist * 3, z = -Math.cos(ang) * dist * 3; if (pan.positionX) { pan.positionX.value = x; pan.positionZ.value = z; } else pan.setPosition(x, 0, z); }
  });
  const move = e => { const p = d.at(e), cx = d.w / 2, cy = d.h / 2 + 10, R = Math.min(d.w, d.h) * 0.42; ang = Math.atan2(p.x - cx, -(p.y - cy)); dist = Math.max(0.35, Math.min(1, Math.hypot(p.x - cx, p.y - cy) / R)); };
  d.c.addEventListener('pointerdown', e => { drag = true; d.c.setPointerCapture(e.pointerId); move(e); }); d.c.addEventListener('pointermove', e => drag && move(e)); d.c.addEventListener('pointerup', () => drag = false);
  d.c.style.cursor = 'grab';
  seg(el, async (v, val) => { on = val;
    if (on && !ctx) { ctx = new (window.AudioContext || window.webkitAudioContext)(); pan = ctx.createPanner(); pan.panningModel = 'HRTF'; pan.refDistance = 1.5; gain = ctx.createGain(); gain.gain.value = 0; gain.connect(pan); pan.connect(ctx.destination);
      const notes = [220, 277.18, 329.63, 415.3]; notes.forEach((f, i) => { const o = ctx.createOscillator(), lp = ctx.createBiquadFilter(), g2 = ctx.createGain(); o.type = 'sawtooth'; o.frequency.value = f; lp.type = 'lowpass'; lp.frequency.value = 900; g2.gain.value = 0.07;
        const lfo = ctx.createOscillator(), lg = ctx.createGain(); lfo.frequency.value = 0.13 + i * 0.07; lg.gain.value = 0.05; lfo.connect(lg); lg.connect(g2.gain); lfo.start(); o.connect(lp); lp.connect(g2); g2.connect(gain); o.start(); });
      const tick = () => { if (!ctx) return; const o = ctx.createOscillator(), g2 = ctx.createGain(), t = ctx.currentTime; o.type = 'sine'; o.frequency.value = [660, 880, 990, 1320][Math.floor(Math.random() * 4)]; g2.gain.setValueAtTime(0.12, t); g2.gain.exponentialRampToValueAtTime(0.001, t + 0.5); o.connect(g2); g2.connect(gain); o.start(t); o.stop(t + 0.55); setTimeout(tick, 380 + Math.random() * 500); }; tick(); }
    if (ctx) { await ctx.resume(); gain.gain.linearRampToValueAtTime(on ? 1 : 0, ctx.currentTime + 0.3); } });
}

// ---- pacing: what a host sends, by where the wearer is looking
function pacing(el) {
  const wins = [{ a: 0, name: 'browser', act: 1 }, { a: 38, name: 'film', act: 1 }, { a: -38, name: 'terminal', act: 0 }, { a: 125, name: 'viewer', act: 1 }, { a: -150, name: 'notes', act: 0 }];
  wins.forEach(w => { w.acc = 0; w.pk = []; w.rate = 0; });
  let yaw = 0, drag = null, moved = 0; const out = el.querySelector('[data-out]');
  const d = setup(el, (g, w, h, t, dt) => {
    const cx = w * 0.5, cy = h * 0.54, R = Math.min(w * 0.36, h * 0.34), hx = w - 70, hy = 60, fov = 40 * Math.PI / 180;
    if (!drag) yaw += Math.sin(t * 0.25) * 0.0;
    g.beginPath(); g.moveTo(cx, cy); g.arc(cx, cy, R * 1.12, yaw - Math.PI / 2 - fov / 2, yaw - Math.PI / 2 + fov / 2); g.closePath();
    const cone = g.createRadialGradient(cx, cy, 0, cx, cy, R * 1.12); cone.addColorStop(0, 'rgba(55,166,247,.30)'); cone.addColorStop(1, 'rgba(55,166,247,.03)'); g.fillStyle = cone; g.fill();
    g.beginPath(); g.arc(cx, cy, R, 0, 7); g.strokeStyle = 'rgba(140,179,255,.10)'; g.lineWidth = 1; g.stroke();
    // the host, off in a corner
    rr(g, hx - 44, hy - 26, 88, 52, 12); g.fillStyle = 'rgba(255,255,255,.08)'; g.fill(); g.font = FONT; g.textAlign = 'center'; g.textBaseline = 'middle'; g.fillStyle = INK; g.fillText('the host', hx, hy - 6); g.fillStyle = DIM; g.fillText('encodes', hx, hy + 10);
    let total = 0, focus = null, best = 9;
    wins.forEach(wn => { const diff = Math.abs(Math.atan2(Math.sin(wn.a * Math.PI / 180 - yaw), Math.cos(wn.a * Math.PI / 180 - yaw))); wn.diff = diff; if (diff < best) { best = diff; focus = wn; } });
    wins.forEach(wn => { const a = wn.a * Math.PI / 180, x = cx + Math.sin(a) * R, y = cy - Math.cos(a) * R, inView = wn.diff < fov / 2 + 0.42, isF = wn === focus && wn.diff < 0.5;
      const full = 72, rate = !wn.act ? 0 : isF ? full : inView ? full / 2 : 1; wn.rate = rate; total += rate; wn.x = x; wn.y = y;
      wn.acc += rate * dt / 9; while (wn.acc > 1) { wn.acc -= 1; wn.pk.push(0); }
      wn.pk = wn.pk.map(p => p + dt * 1.1).filter(p => p < 1);
      for (const p of wn.pk) { const px = hx + (x - hx) * p, py = hy + (y - hy) * p; g.beginPath(); g.arc(px, py, 2.6, 0, 7); g.fillStyle = isF ? TEAL : inView ? BLUE : VIOLET; g.fill(); }
      g.save(); g.translate(x, y); g.rotate(a); rr(g, -46, -8, 92, 16, 8); g.fillStyle = wn.act ? (isF ? grad(g, -46, 46) : inView ? 'rgba(55,166,247,.75)' : 'rgba(143,107,242,.55)') : 'rgba(255,255,255,.16)'; g.fill(); g.restore();
      const lx = cx + Math.sin(a) * (R + 62), ly = cy - Math.cos(a) * (R + 40); g.fillStyle = INK; g.font = FONT; g.fillText(wn.name, lx, ly - 8); g.fillStyle = wn.act ? (isF ? TEAL : DIM) : DIM; g.fillText(wn.act ? (rate >= 2 ? rate + ' a second' : 'once a second') : 'still: nothing', lx, ly + 8); });
    head(g, cx, cy, 18, yaw);
    g.textAlign = 'left'; g.fillStyle = DIM; g.fillText('seen from above', 18, 24);
    if (out) out.textContent = `${Math.round(total)} pictures a second in all, not ${wins.length * 72}`;
  });
  d.c.addEventListener('pointerdown', e => { drag = d.at(e); moved = 0; d.c.setPointerCapture(e.pointerId); });
  d.c.addEventListener('pointermove', e => { if (!drag) return; const p = d.at(e); moved += Math.abs(p.x - drag.x); yaw += (p.x - drag.x) * 0.012; drag = p; });
  d.c.addEventListener('pointerup', e => { const p = d.at(e); if (moved < 5) { const hit = wins.find(wn => Math.hypot(wn.x - p.x, wn.y - p.y) < 50); if (hit) hit.act = hit.act ? 0 : 1; } drag = null; });
  d.c.style.cursor = 'ew-resize';
}

export function mountDemos() {
  const kinds = { steady, sound, pacing };
  document.querySelectorAll('[data-demo]').forEach(el => kinds[el.dataset.demo]?.(el));
}
