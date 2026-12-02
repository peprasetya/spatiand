// What every page does: the bar, things appearing as they are scrolled to, and the small machines.
const $ = (s, r = document) => r.querySelector(s), $$ = (s, r = document) => [...r.querySelectorAll(s)];

// the bar: a list behind a button on a narrow screen; out of the way while reading down
const top = $('.top'), nav = $('.nav'), burger = $('.burger');
burger?.addEventListener('click', () => { const o = nav.classList.toggle('open'); burger.setAttribute('aria-expanded', o); });
nav?.addEventListener('click', e => { if (e.target.closest('a')) nav.classList.remove('open'); });
let lastY = scrollY;
addEventListener('scroll', () => { const y = scrollY; if (!nav.classList.contains('open')) top.classList.toggle('hide', y > lastY && y > 300); lastY = y; }, { passive: true });

// appear on scroll
const io = 'IntersectionObserver' in window ? new IntersectionObserver(es => es.forEach(e => { if (e.isIntersecting) { e.target.classList.add('in'); io.unobserve(e.target); } }), { rootMargin: '0px 0px -8% 0px', threshold: 0.08 }) : null;
$$('.rv').forEach(el => io ? io.observe(el) : el.classList.add('in'));
$$('[data-stagger]').forEach(p => [...p.children].forEach((c, i) => c.style.setProperty('--i', i)));

// a picture that leans towards the pointer
$$('.tilt').forEach(el => { const host = el.parentElement;
  host.addEventListener('pointermove', e => { const r = host.getBoundingClientRect(); el.style.setProperty('--ry', ((e.clientX - r.left) / r.width - 0.5) * 16 + 'deg'); el.style.setProperty('--rx', -((e.clientY - r.top) / r.height - 0.5) * 10 + 'deg'); });
  host.addEventListener('pointerleave', () => { el.style.removeProperty('--ry'); el.style.removeProperty('--rx'); }); });

// copy a command
$$('pre').forEach(pre => { if (!pre.querySelector('code')) return; const b = document.createElement('button'); b.className = 'copy'; b.type = 'button'; b.textContent = 'Copy';
  b.addEventListener('click', async () => { try { await navigator.clipboard.writeText(pre.querySelector('code').innerText); b.textContent = 'Copied'; setTimeout(() => b.textContent = 'Copy', 1400); } catch (e) {} }); pre.append(b); });

// the list at the side of a long page follows the reading
const aside = $('.doc aside');
if (aside && io) { const links = $$('a', aside), map = new Map(links.map(a => [a.getAttribute('href').slice(1), a]));
  const spy = new IntersectionObserver(es => es.forEach(e => { if (e.isIntersecting) { links.forEach(a => a.classList.remove('on')); map.get(e.target.id)?.classList.add('on'); } }), { rootMargin: '-20% 0px -70% 0px' });
  $$('.doc section[id]').forEach(s => spy.observe(s)); }

// numbers that count up when first seen
$$('[data-count]').forEach(el => { const to = parseFloat(el.dataset.count), dec = (el.dataset.count.split('.')[1] || '').length; const sm = el.querySelector('small'); const tn = document.createTextNode('0'); el.insertBefore(tn, el.firstChild); [...el.childNodes].forEach(n => { if (n !== tn && n !== sm) n.remove(); });
  const run = () => { const t0 = performance.now(), d = 1400; const f = t => { const k = Math.min(1, (t - t0) / d), e = 1 - Math.pow(1 - k, 3); tn.nodeValue = (to * e).toLocaleString('en-US', { minimumFractionDigits: dec, maximumFractionDigits: dec }); if (k < 1) requestAnimationFrame(f); }; requestAnimationFrame(f); };
  if (io) new IntersectionObserver((es, o) => { if (es[0].isIntersecting) { run(); o.disconnect(); } }).observe(el); else tn.nodeValue = to.toLocaleString('en-US'); });

// the room, where a page has one
if ($('.stage canvas')) import('./rooms.js').then(m => m.mountStory());
$$('.roombox').forEach(b => import('./rooms.js').then(m => m.mountBox(b)));
if ($('[data-demo]')) import('./demos.js').then(m => m.mountDemos());
