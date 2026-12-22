// Where the room is put on a page: behind the home page's story, and in a box of its own.
import { Room, webglOk } from './room.js';

const IMG = '/assets/img/';   // build.py writes each `IMG + '...'` out, with a number made from what is in the file
export const APPS = [
  { id: 'spatimesh', title: 'SpatiMesh', icon: IMG + 'apps/spatimesh.svg' },
  { id: 'spatishelf', title: 'SpatiShelf', icon: IMG + 'apps/spatishelf.svg' },
  { id: 'spatireel', title: 'SpatiReel', icon: IMG + 'apps/spatireel.svg' },
  { id: 'spatiloupe', title: 'SpatiLoupe', icon: IMG + 'apps/spatiloupe.svg' },
  { id: 'spatiquill', title: 'SpatiQuill', icon: IMG + 'apps/spatiquill.svg' },
  { id: 'spatipal', title: 'SpatiPal', icon: IMG + 'apps/spatipal.svg' },
  { id: 'spatikey', title: 'SpatiKey', icon: IMG + 'apps/spatikey.svg' },
];
// Round the viewer, clockwise from straight ahead. The pictures are the applications themselves.
export const WINDOWS = [
  { id: 'spatimesh', title: 'Spatiand - SpatiMesh', yaw: 0, width: 1.42, aspect: 1280 / 800, src: IMG + 'win/spatimesh.jpg', sound: true },
  { id: 'spatireel', title: 'The Quiet Reef — SpatiReel', yaw: 47, width: 1.42, aspect: 16 / 9, src: IMG + 'win/film.jpg', film: true, sound: true },
  { id: 'spatiloupe', title: 'lake.jpg — SpatiLoupe', yaw: 94, width: 1.36, aspect: 1440 / 900, src: IMG + 'win/spatiloupe.jpg' },
  { id: 'spatikey', title: 'SpatiKey', yaw: 139, width: 1.3, aspect: 1280 / 860, src: IMG + 'win/spatikey.jpg' },
  { id: 'spatipal', title: 'Spati', yaw: 228, width: 1.3, aspect: 1280 / 860, src: IMG + 'win/spatipal.jpg' },
  { id: 'spatishelf', title: 'Home — SpatiShelf', yaw: 271, width: 1.36, aspect: 1440 / 900, src: IMG + 'win/spatishelf.jpg' },
  { id: 'spatiquill', title: 'room — SpatiQuill', yaw: 315, width: 1.36, aspect: 1280 / 820, src: IMG + 'win/spatiquill.jpg' },
  { id: 'remote', title: 'Qalculate!', yaw: 0, pitch: 33, width: 1.2, aspect: 1280 / 800, src: IMG + 'win/remote.jpg', remote: true, badge: 'from another computer' },
];
const SPATI = { src: IMG + 'spati.json', yaw: 203, pitch: -9, dist: 2.0, tall: 0.56 };

const ICON = {
  sound: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9.5h3.5L12 6v12l-4.5-3.5H4z"/><path d="M15.5 9a4.2 4.2 0 0 1 0 6M18.3 6.5a8 8 0 0 1 0 11"/></svg>',
  glasses: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="8" width="8" height="7" rx="2.5"/><rect x="13.5" y="8" width="8" height="7" rx="2.5"/><path d="M10.5 10.5q1.5-1.2 3 0"/></svg>',
  eyes: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="6" width="19" height="12" rx="2.5"/><path d="M12 6v12"/></svg>',
  grid: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="7" cy="7" r="3"/><circle cx="17" cy="7" r="3"/><circle cx="7" cy="17" r="3"/><circle cx="17" cy="17" r="3"/></svg>',
  sky: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3.2 3 14.8 0 18M12 3c-3 3.2-3 14.8 0 18"/></svg>',
  full: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"/></svg>',
  home: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="2.2"/></svg>',
  phone: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="7" y="3" width="10" height="18" rx="2.5"/><path d="M3.5 9q-1.5 3 0 6M20.5 9q1.5 3 0 6"/></svg>',
};

function hud(room, host, { lens, extra = [] } = {}) {
  const bar = document.createElement('div'); bar.className = 'hud'; bar.setAttribute('role', 'toolbar'); bar.setAttribute('aria-label', 'The room');
  const add = (key, label, fn, toggle = true) => { const b = document.createElement('button'); b.type = 'button'; b.innerHTML = ICON[key] + '<span>' + label + '</span>'; if (toggle) b.setAttribute('aria-pressed', 'false');
    b.addEventListener('click', () => fn(b)); bar.append(b); return b; };
  const bs = {};
  bs.sound = add('sound', 'Sound', async b => { const on = b.getAttribute('aria-pressed') !== 'true'; await room.enableAudio(on); });
  room.on('audio', on => bs.sound.setAttribute('aria-pressed', on));
  if (lens) bs.lens = add('glasses', 'As the glasses show it', b => { const on = b.getAttribute('aria-pressed') !== 'true'; b.setAttribute('aria-pressed', on); lens.classList.toggle('on', on); if (on && room.mode === 'sbs') { room.setMode('mono'); bs.eyes.setAttribute('aria-pressed', false); } });
  bs.eyes = add('eyes', 'Two eyes', b => { const on = room.mode !== 'sbs'; room.setMode(on ? 'sbs' : 'mono'); b.setAttribute('aria-pressed', on); if (on && lens) { lens.classList.remove('on'); bs.lens?.setAttribute('aria-pressed', false); } });
  bs.launch = add('grid', 'Launcher', b => room.openLauncher(room.launcherTarget < 0.5));
  room.on('launcher', on => bs.launch.setAttribute('aria-pressed', on));
  let env = 0; bs.env = add('sky', 'Surroundings', () => { env = (env + 1) % 3; room.setEnv(env); }, false);
  for (const e of extra) bs[e.key] = add(e.icon, e.label, e.fn, e.toggle ?? false);
  host.append(bar); return { bar, bs };
}

function fallback(el) {
  el.innerHTML = '<div class="fallback"><div><h3>The room needs WebGL</h3><p>This browser would not give a 3D context, so the live room cannot be drawn here. The pictures on the rest of the site are of the real thing.</p></div></div>';
}

// With no WebGL the room cannot be drawn. The story is told in stills instead: a plain backdrop, and
// beside each chapter's card the real picture of the window it speaks of -- never under the words.
const STILLS = { top: IMG + 'win/spatimesh.jpg', glasses: IMG + 'room/launcher.jpg', sound: IMG + 'win/spatireel-playing.jpg', pictures: IMG + 'win/spatiloupe.jpg', keys: IMG + 'win/spatikey.jpg', pal: IMG + 'win/spatipal-room.jpg', work: IMG + 'win/spatiquill.jpg', remote: IMG + 'win/remote.jpg' };
function stills(stage) {
  stage.classList.add('nogl');
  const frame = document.createElement('div'); frame.className = 'stills'; stage.append(frame);
  const chapters = [...document.querySelectorAll('.chapter')], story = document.querySelector('.story');
  const pics = chapters.map(c => { const i = new Image(); i.alt = ''; i.decoding = 'async';
    i.className = (c.classList.contains('low') ? 'mid' : c.classList.contains('right') ? 'l' : '') + (c.classList.contains('first') ? ' first' : '');
    i.src = STILLS[c.id] || STILLS.top; frame.append(i); return i; });
  const hint = document.querySelector('.chapter.first .hint');
  if (hint) hint.lastChild.textContent = 'This browser gave no WebGL, so the room is shown in pictures. Scroll for the tour.';
  document.querySelectorAll('[data-gl]').forEach(e => e.remove());
  // The sound is the room's: with no room there is none to turn on.
  document.querySelectorAll('[data-act="sound"]').forEach(b => { const p = b.closest('p'); p.nextElementSibling?.classList.contains('small') && p.nextElementSibling.remove(); p.remove(); });
  let current = -1;
  const onScroll = () => {
    const mid = innerHeight * 0.55; let best = 0, bestD = 1e9;
    chapters.forEach((c, i) => { const r = c.getBoundingClientRect(), d = Math.abs(r.top + r.height / 2 - mid); if (d < bestD) { bestD = d; best = i; } });
    if (best !== current) { current = best; pics.forEach((p, i) => p.classList.toggle('on', i === best)); }
    stage.classList.toggle('dim', story.getBoundingClientRect().bottom < innerHeight * 0.45);
  };
  addEventListener('scroll', onScroll, { passive: true }); addEventListener('resize', onScroll); onScroll();
}

// ---------------------------------------------------------------- the home page
export function mountStory() {
  const stage = document.querySelector('.stage'), canvas = stage?.querySelector('canvas'); if (!canvas) return;
  if (!webglOk()) { stills(stage); return; }
  const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const room = new Room(canvas, { windows: WINDOWS, apps: APPS, pal: SPATI, sway: reduce ? 0 : 1, lockPitch: true, fov: 56 });
  window.__room = room;
  const lens = stage.querySelector('.lens');
  const { bar, bs } = hud(room, document.body, { lens });
  const chapters = [...document.querySelectorAll('.chapter')];
  const dots = document.querySelector('.compass');
  chapters.forEach((c, i) => { const a = document.createElement('a'); a.href = '#' + c.id; a.setAttribute('aria-label', c.dataset.name || ('Part ' + (i + 1))); dots?.append(a); });
  // The windows come in one after another, like a session waking.
  const intro = ['spatimesh', 'spatireel', 'spatiquill', 'spatiloupe', 'spatishelf', 'spatikey', 'spatipal'];
  intro.forEach((id, i) => setTimeout(() => room.byId[id]?.show(true), reduce ? 0 : 500 + i * 260));
  setTimeout(() => room.setFocus(room.byId.spatimesh), 600);
  const story = document.querySelector('.story');
  let current = -1;
  const onScroll = () => {
    const mid = window.innerHeight * 0.55; let best = 0, bestD = 1e9;
    const centres = chapters.map(c => { const r = c.getBoundingClientRect(); return r.top + r.height / 2; });
    centres.forEach((y, i) => { const d = Math.abs(y - mid); if (d < bestD) { bestD = d; best = i; } });
    // glide between one chapter's pose and the next
    let i = best, j = centres[best] < mid ? Math.min(best + 1, chapters.length - 1) : Math.max(best - 1, 0);
    const a = chapters[i], b = chapters[j], span = Math.abs(centres[j] - centres[i]) || 1, k = i === j ? 0 : Math.min(1, Math.abs(centres[i] - mid) / span);
    // On a phone the words lie over the lower half: the view is turned down, so that what they speak of is above them.
    // A chapter may say of itself where that is (`data-phone-yaw`, `data-phone-pitch`): Spati stands lower than a window, and beside one.
    const phone = window.innerWidth <= 700, down = phone ? 11 : 0;
    const e = k * k * (3 - 2 * k), num = (el, n) => parseFloat((phone && el.dataset['phone' + n[0].toUpperCase() + n.slice(1)]) || el.dataset[n] || 0);
    room.guide = { yaw: num(a, 'yaw') + (num(b, 'yaw') - num(a, 'yaw')) * e, pitch: num(a, 'pitch') + (num(b, 'pitch') - num(a, 'pitch')) * e - down };
    if (best !== current) { current = best; const c = chapters[best];
      [...(dots?.children || [])].forEach((d, n) => d.classList.toggle('on', n === best));
      const wantLens = c.dataset.lens === '1'; lens.classList.toggle('on', wantLens); bs.lens.setAttribute('aria-pressed', wantLens);
      if (wantLens && room.mode === 'sbs') { room.setMode('mono'); bs.eyes.setAttribute('aria-pressed', false); }
      if (c.dataset.focus) room.setFocus(room.byId[c.dataset.focus] || null);
      if (c.dataset.show) c.dataset.show.split(',').forEach(id => room.byId[id]?.show(true));
      room.palTarget = c.dataset.pal === '1' || room.palTarget ? 1 : 0;
      if (c.dataset.pal === '1') setTimeout(() => room.pokePal(), 900);
    }
    const end = story.getBoundingClientRect().bottom;
    const past = end < window.innerHeight * 0.45;
    stage.classList.toggle('dim', past); bar.classList.toggle('off', past || window.scrollY < 40 && false);
    room.interactive = !past;
  };
  addEventListener('scroll', onScroll, { passive: true }); addEventListener('resize', onScroll); onScroll();
  document.querySelectorAll('[data-act="sound"]').forEach(b => b.addEventListener('click', () => room.enableAudio(true)));
}

// ---------------------------------------------------------------- a room in a box, to walk about in
export function mountBox(box) {
  const canvas = box.querySelector('canvas');
  if (!webglOk()) { fallback(box); return; }
  const room = new Room(canvas, { windows: WINDOWS.map(w => ({ ...w, shown: !w.remote })), apps: APPS, pal: { ...SPATI, shown: true }, wheelDepth: true, fov: 60 });
  window.__room = room;
  room.setFocus(room.byId.spatimesh);
  const lens = box.querySelector('.lens'), tip = box.querySelector('.tip');
  room.on('touch', () => tip?.classList.add('off'));
  hud(room, box, { lens, extra: [
    { key: 'remote', icon: 'home', label: 'A window from another computer', fn: () => { const w = room.byId.remote; w.show(w.visTarget < 0.5); if (w.visTarget > 0.5) room.lookAt(0, 22); } },
    { key: 'gyro', icon: 'phone', label: 'Turn with the phone', fn: b => gyro(room, b), toggle: true },
    { key: 'full', icon: 'full', label: 'Fill the screen', fn: () => { document.fullscreenElement ? document.exitFullscreen() : box.requestFullscreen?.(); } },
  ] });
  if (!('DeviceOrientationEvent' in window) || !matchMedia('(pointer: coarse)').matches) box.querySelector('.hud button:nth-last-child(2)')?.remove();
  return room;
}

// A phone held up is a head: its turning turns the view.
async function gyro(room, b) {
  if (room._gyro) { removeEventListener('deviceorientation', room._gyro); room._gyro = null; b.setAttribute('aria-pressed', false); return; }
  try { if (typeof DeviceOrientationEvent.requestPermission === 'function') { if (await DeviceOrientationEvent.requestPermission() !== 'granted') return; } } catch (e) { return; }
  let base = null;
  room._gyro = e => { if (e.alpha == null) return; const a = e.alpha * Math.PI / 180, be = e.beta * Math.PI / 180;
    if (base == null) base = a + room.head.tyaw; let y = base - a; room.head.tyaw = room.head.yaw + Math.atan2(Math.sin(y - room.head.yaw), Math.cos(y - room.head.yaw));
    room.head.tpitch = Math.max(-0.9, Math.min(0.95, be - Math.PI / 2)); };
  addEventListener('deviceorientation', room._gyro); b.setAttribute('aria-pressed', true);
}
