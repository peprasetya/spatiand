// The room, in a browser: a simulation of what Spatiand shows in the glasses.
// Windows hang on a sphere round the viewer, curve with their distance, stay where they were left
// when the head turns, and each one's sound comes from where it is. The pictures inside the
// windows are the real applications, photographed in Spatiand's headless room.
import * as THREE from './three.module.min.js';

const DEG = Math.PI / 180;
const MARK = ['#16e6c0', '#37a6f7', '#8f6bf2'];
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const lerp = (a, b, t) => a + (b - a) * t;
const ease = t => t * t * (3 - 2 * t);

function dirOf(yaw, pitch, out = new THREE.Vector3()) {
  const c = Math.cos(pitch);
  return out.set(Math.sin(yaw) * c, Math.sin(pitch), -Math.cos(yaw) * c);
}
function anglesOf(v) {
  return { yaw: Math.atan2(v.x, -v.z), pitch: Math.asin(clamp(v.y / v.length(), -1, 1)) };
}
function wrap(a) { while (a > Math.PI) a -= 2 * Math.PI; while (a < -Math.PI) a += 2 * Math.PI; return a; }

// ---------------------------------------------------------------- the surroundings
const SKY_VERT = `varying vec3 vDir; void main(){ vDir = position; gl_Position = projectionMatrix * modelViewMatrix * vec4(position,1.0); }`;
const SKY_FRAG = `
precision highp float;
varying vec3 vDir; uniform float uEnv; uniform float uTime; uniform float uDim;
float hash(vec2 p){ p = fract(p*vec2(123.34,456.21)); p += dot(p,p+45.32); return fract(p.x*p.y); }
float noise(vec2 p){ vec2 i=floor(p), f=fract(p); f=f*f*(3.0-2.0*f);
  return mix(mix(hash(i),hash(i+vec2(1,0)),f.x), mix(hash(i+vec2(0,1)),hash(i+vec2(1,1)),f.x), f.y); }
float fbm(vec2 p){ float a=0.5, s=0.0; for(int i=0;i<4;i++){ s+=a*noise(p); p*=2.03; a*=0.5; } return s; }
vec3 studio(vec3 d){
  float h = d.y;
  vec3 top = vec3(0.150,0.180,0.290), mid = vec3(0.285,0.265,0.320), low = vec3(0.300,0.280,0.300), deep = vec3(0.085,0.090,0.140);
  vec3 c = h > 0.0 ? mix(mid, top, smoothstep(0.0, 0.75, h)) : mix(low, deep, smoothstep(0.0, 0.7, -h));
  c += vec3(0.20,0.25,0.36) * exp(-abs(h) * 90.0);                // the lit line of the horizon
  c += vec3(0.06,0.07,0.10) * exp(-abs(h) * 9.0);
  if (h < -0.015) {                                                // a floor of rings and spokes
    float lon = atan(d.x, -d.z);
    float r = 1.0 / max(-h / length(d.xz), 0.02);
    float fade = smoothstep(0.015, 0.12, -h) * smoothstep(1.0, 0.35, -h);
    float ring = abs(fract(log(r) * 1.9) - 0.5);
    float lr = smoothstep(0.035, 0.0, ring);
    float sp = abs(fract(lon / (3.14159265 / 9.0) + 0.5) - 0.5);
    float ls = smoothstep(0.022, 0.0, sp * (0.4 + 1.2 * (-h)));
    c += vec3(0.13,0.18,0.27) * max(lr * 0.5, ls * 0.6) * fade;
  }
  return c;
}
vec3 night(vec3 d){
  float h = d.y;
  vec3 c = mix(vec3(0.030,0.034,0.070), vec3(0.008,0.010,0.022), smoothstep(-0.2, 0.9, h));
  float lon = atan(d.x, -d.z);
  vec2 sp = vec2(lon * 60.0, asin(clamp(h,-1.0,1.0)) * 60.0);
  vec2 cell = floor(sp); vec2 f = fract(sp) - 0.5;
  float st = hash(cell);
  float tw = 0.75 + 0.25 * sin(uTime * (1.0 + st * 3.0) + st * 40.0);
  c += vec3(0.9,0.95,1.0) * smoothstep(0.985, 1.0, st) * smoothstep(0.16, 0.0, length(f + (vec2(hash(cell+1.7),hash(cell+9.1))-0.5)*0.6)) * tw * smoothstep(-0.05,0.15,h);
  float band = fbm(vec2(lon * 1.6 + uTime * 0.02, h * 3.0));
  float curtain = smoothstep(0.02, 0.30, h) * smoothstep(0.75, 0.25, h);
  float rays = fbm(vec2(lon * 9.0 - uTime * 0.05, h * 1.2 + band));
  vec3 aur = mix(vec3(0.086,0.90,0.75), vec3(0.56,0.42,0.95), smoothstep(0.15,0.6,h + band*0.2));
  c += aur * curtain * pow(rays, 2.2) * smoothstep(0.35, 0.7, band) * 0.9;
  c += vec3(0.05,0.10,0.14) * exp(-abs(h) * 14.0);
  if (h < 0.0) c = mix(c, vec3(0.012,0.014,0.03), smoothstep(0.0, 0.10, -h));
  return c;
}
void main(){
  vec3 d = normalize(vDir);
  vec3 c = uEnv < 0.5 ? studio(d) : (uEnv < 1.5 ? night(d) : vec3(0.0));
  c *= uDim;
  c += (hash(gl_FragCoord.xy + uTime) - 0.5) / 255.0;            // dither, or the gradient bands
  gl_FragColor = vec4(c, 1.0);
}`;

// ---------------------------------------------------------------- a window's picture
const CONTENT_VERT = `varying vec2 vUv; void main(){ vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position,1.0); }`;
const CONTENT_FRAG = `
precision highp float;
varying vec2 vUv; uniform sampler2D map; uniform float uOpacity, uDim, uAspect, uReveal, uPan, uTime, uHas;
float rbox(vec2 p, vec2 b, float r){ vec2 q = abs(p) - b + r; return length(max(q,0.0)) + min(max(q.x,q.y),0.0) - r; }
void main(){
  vec2 uv = vUv;
  if (uPan > 0.0) {                                               // a film: the picture drifts
    float t = uTime * 0.035;
    float z = 0.80 + 0.06 * sin(t * 1.7);
    uv = (uv - 0.5) * z + 0.5 + vec2(0.07 * sin(t), 0.035 * cos(t * 1.3));
  }
  if (uReveal < 1.0) {                                            // arriving over a network: blocks first
    float n = mix(10.0, 220.0, uReveal * uReveal);
    uv = (floor(uv * vec2(n * uAspect, n)) + 0.5) / vec2(n * uAspect, n);
  }
  vec3 c = mix(vec3(0.043,0.050,0.072), texture2D(map, uv).rgb, uHas);
  vec2 p = (vUv - 0.5) * vec2(uAspect, 1.0);
  float d = rbox(p, vec2(uAspect, 1.0) * 0.5, 0.022);
  float a = smoothstep(0.003, -0.003, d);
  gl_FragColor = vec4(c * uDim, a * uOpacity);
}`;

function roundRect(g, x, y, w, h, rt, rb = rt) {
  g.beginPath();
  g.moveTo(x + rt, y); g.lineTo(x + w - rt, y); g.quadraticCurveTo(x + w, y, x + w, y + rt);
  g.lineTo(x + w, y + h - rb); g.quadraticCurveTo(x + w, y + h, x + w - rb, y + h);
  g.lineTo(x + rb, y + h); g.quadraticCurveTo(x, y + h, x, y + h - rb);
  g.lineTo(x, y + rt); g.quadraticCurveTo(x, y, x + rt, y); g.closePath();
}

const FONT = '"Noto Sans","Segoe UI",system-ui,-apple-system,"Helvetica Neue",Arial,sans-serif';

class RoomWindow {
  constructor(room, spec) {
    this.room = room; this.spec = spec; this.id = spec.id; this.title = spec.title;
    this.yaw = (spec.yaw || 0) * DEG; this.pitch = (spec.pitch || 0) * DEG; this.dist = spec.dist || 2.2;
    this.width = spec.width || 1.5; this.aspect = spec.aspect || 16 / 10;
    this.home = { yaw: this.yaw, pitch: this.pitch, dist: this.dist };
    this.vis = 0; this.visTarget = 0; this.reveal = spec.remote ? 0 : 1; this.pinned = false; this.sound = !!spec.sound;
    this.muted = false; this.hover = null; this.focused = false;
    const q = room.quality;
    this.CW = Math.round(1100 * q); this.CH = Math.round(this.CW / this.aspect);
    this.M = Math.round(0.064 * this.CW); this.B = Math.round(0.127 * this.CW); this.Mb = Math.round(0.034 * this.CW);
    this.W = this.CW + 2 * this.M; this.H = this.B + this.CH + this.Mb;
    this.canvas = document.createElement('canvas'); this.canvas.width = this.W; this.canvas.height = this.H;
    this.tex = new THREE.CanvasTexture(this.canvas); this.tex.colorSpace = THREE.SRGBColorSpace; this.tex.anisotropy = room.aniso;
    this.frameMat = new THREE.MeshBasicMaterial({ map: this.tex, transparent: true, depthWrite: false, side: THREE.DoubleSide });
    this.contentMat = new THREE.ShaderMaterial({
      vertexShader: CONTENT_VERT, fragmentShader: CONTENT_FRAG, transparent: true, depthWrite: false,
      uniforms: { map: { value: null }, uOpacity: { value: 0 }, uDim: { value: 1 }, uAspect: { value: this.aspect }, uReveal: { value: this.reveal },
        uPan: { value: spec.film ? 1 : 0 }, uTime: { value: 0 }, uHas: { value: 0 } },
    });
    this.group = new THREE.Group();
    this.frame = new THREE.Mesh(new THREE.BufferGeometry(), this.frameMat);
    this.content = new THREE.Mesh(new THREE.BufferGeometry(), this.contentMat);
    this.frame.userData.win = this; this.frame.renderOrder = 1; this.content.renderOrder = 2;
    this.group.add(this.frame, this.content);
    room.scene.add(this.group);
    this.build(); this.draw(); this.place();
    if (spec.src) room.loadTexture(spec.src, t => { this.contentMat.uniforms.map.value = t; this.contentMat.uniforms.uHas.value = 1; });
  }
  // The frame and the picture, bent round the viewer: an arc of the circle the window sits on.
  build() {
    const D = this.pinned ? 1e3 : this.dist, k = this.width / this.CW;
    const fw = this.W * k, fh = this.H * k, cw = this.width, ch = this.CH * k;
    const cy = (this.Mb * k + ch / 2) - fh / 2;                    // the picture's centre within the frame
    const bent = (w, h, oy, z) => {
      const seg = 28, pos = [], uv = [], idx = [];
      for (let j = 0; j <= 1; j++) for (let i = 0; i <= seg; i++) {
        const x = (i / seg - 0.5) * w, a = x / D;
        pos.push(D * Math.sin(a), oy + (j - 0.5) * h, D - D * Math.cos(a) + z); uv.push(i / seg, j);
      }
      for (let i = 0; i < seg; i++) idx.push(i, i + 1, i + seg + 1, i + 1, i + seg + 2, i + seg + 1);
      const g = new THREE.BufferGeometry();
      g.setAttribute('position', new THREE.Float32BufferAttribute(pos, 3));
      g.setAttribute('uv', new THREE.Float32BufferAttribute(uv, 2)); g.setIndex(idx); return g;
    };
    this.frame.geometry.dispose(); this.content.geometry.dispose();
    this.frame.geometry = bent(fw, fh, 0, 0); this.content.geometry = bent(cw, ch, cy, 0.004);
    this.frameW = fw; this.frameH = fh;
  }
  buttons() {
    const r = 0.0265 * this.CW, y = this.B * 0.6, step = 0.067 * this.CW, x0 = this.W - this.M - r - 2;
    return [{ id: 'close', x: x0, y, r }, { id: 'min', x: x0 - step, y, r }, { id: 'pin', x: x0 - 2 * step, y, r }];
  }
  draw() {
    const g = this.canvas.getContext('2d'), { W, H, M, B, CW } = this;
    g.clearRect(0, 0, W, H);
    roundRect(g, 0, 0, W, H, 0.05 * CW, 0.03 * CW);
    const glass = g.createLinearGradient(0, 0, 0, H);
    const a = this.focused ? 0.50 : 0.36;
    glass.addColorStop(0, `rgba(170,180,206,${a + 0.08})`); glass.addColorStop(0.25, `rgba(140,150,180,${a})`); glass.addColorStop(1, `rgba(110,118,150,${a - 0.08})`);
    g.fillStyle = glass; g.fill();
    g.save(); g.clip(); g.strokeStyle = 'rgba(255,255,255,0.55)'; g.lineWidth = 3;
    roundRect(g, 1.5, 1.5, W - 3, H * 2, 0.05 * CW); g.stroke(); g.restore();
    g.fillStyle = '#0b0d12'; roundRect(g, M, B, CW, this.CH, 0.02 * CW); g.fill();
    g.fillStyle = 'rgba(255,255,255,0.94)'; g.font = `500 ${Math.round(0.046 * CW)}px ${FONT}`; g.textAlign = 'center'; g.textBaseline = 'middle';
    let title = this.title; const maxW = CW * 0.6;
    while (g.measureText(title).width > maxW && title.length > 4) title = title.slice(0, -2);
    if (title !== this.title) title += '…';
    g.fillText(title, W / 2, B * 0.6);
    g.lineCap = 'round'; g.lineJoin = 'round';
    for (const b of this.buttons()) {
      g.beginPath(); g.arc(b.x, b.y, b.r, 0, 7);
      g.fillStyle = this.hover === b.id ? 'rgba(255,255,255,0.42)' : (b.id === 'pin' && this.pinned ? 'rgba(55,166,247,0.7)' : 'rgba(255,255,255,0.20)'); g.fill();
      g.strokeStyle = '#fff'; g.lineWidth = Math.max(2, b.r * 0.12); const s = b.r * 0.36;
      g.beginPath();
      if (b.id === 'close') { g.moveTo(b.x - s * .7, b.y - s * .7); g.lineTo(b.x + s * .7, b.y + s * .7); g.moveTo(b.x + s * .7, b.y - s * .7); g.lineTo(b.x - s * .7, b.y + s * .7); g.stroke(); }
      else if (b.id === 'min') { g.moveTo(b.x - s, b.y); g.lineTo(b.x + s, b.y); g.stroke(); }
      else { g.strokeRect(b.x - s * 1.1, b.y - s * .8, s * 2.2, s * 1.6); g.fillStyle = '#fff'; g.fillRect(b.x, b.y, s * .9, s * .6); }
    }
    if (this.sound) {                                              // a window that makes a sound grows a speaker
      const x = M + 0.0265 * CW, y = B * 0.6, r = 0.0265 * CW, s = r * 0.36;
      g.beginPath(); g.arc(x, y, r, 0, 7); g.fillStyle = this.hover === 'speaker' ? 'rgba(255,255,255,0.42)' : 'rgba(255,255,255,0.20)'; g.fill();
      g.fillStyle = '#fff'; g.beginPath(); g.moveTo(x - s * 1.1, y - s * .45); g.lineTo(x - s * .5, y - s * .45); g.lineTo(x + s * .2, y - s); g.lineTo(x + s * .2, y + s); g.lineTo(x - s * .5, y + s * .45); g.lineTo(x - s * 1.1, y + s * .45); g.fill();
      g.strokeStyle = '#fff'; g.lineWidth = Math.max(2, r * 0.1); g.beginPath();
      if (this.muted || !this.room.audioOn) { g.moveTo(x + s * .55, y - s * .5); g.lineTo(x + s * 1.3, y + s * .5); g.moveTo(x + s * 1.3, y - s * .5); g.lineTo(x + s * .55, y + s * .5); }
      else { g.arc(x + s * .15, y, s * .75, -0.8, 0.8); g.moveTo(x + s * 1.1, y - s * .95); g.arc(x + s * .2, y, s * 1.3, -0.8, 0.8); }
      g.stroke();
    }
    if (this.spec.badge) {
      g.font = `500 ${Math.round(0.022 * CW)}px ${FONT}`; g.textAlign = 'left';
      const tw = g.measureText(this.spec.badge).width, x = M + (this.sound ? 0.07 * CW : 0), h = 0.036 * CW, y = B * 0.6 - h / 2;
      g.fillStyle = 'rgba(8,9,15,0.45)'; roundRect(g, x, y, tw + h, h, h / 2); g.fill();
      g.fillStyle = 'rgba(255,255,255,0.85)'; g.fillText(this.spec.badge, x + h / 2, B * 0.6 + 1);
    }
    this.tex.needsUpdate = true;
  }
  zoneAt(uv) {
    const px = uv.x * this.W, py = (1 - uv.y) * this.H;
    if (py < this.B) {
      for (const b of this.buttons()) if (Math.hypot(px - b.x, py - b.y) < b.r * 1.15) return b.id;
      if (this.sound && Math.hypot(px - (this.M + 0.0265 * this.CW), py - this.B * 0.6) < 0.031 * this.CW) return 'speaker';
      return 'title';
    }
    return 'content';
  }
  place() {
    const g = this.group;
    if (this.pinned) return;
    dirOf(this.yaw, this.pitch, g.position).multiplyScalar(this.dist);
    g.lookAt(0, 0, 0);
    const s = 0.86 + 0.14 * ease(this.vis); g.scale.setScalar(s);
  }
  setHover(z) { const h = (z === 'close' || z === 'min' || z === 'pin' || z === 'speaker') ? z : null; if (h !== this.hover) { this.hover = h; this.draw(); } }
  show(on = true) { this.visTarget = on ? 1 : 0; if (on && this.spec.remote && this.vis < 0.05) this.reveal = 0; }
  update(dt, t) {
    const before = this.vis;
    this.vis += clamp(this.visTarget - this.vis, -dt * 2.6, dt * 2.6);
    if (this.vis > 0.6 && this.reveal < 1) this.reveal = Math.min(1, this.reveal + dt * 0.55);
    const o = ease(this.vis);
    this.group.visible = o > 0.004;
    this.frameMat.opacity = o;
    const u = this.contentMat.uniforms;
    u.uOpacity.value = o; u.uReveal.value = this.reveal; u.uTime.value = t;
    u.uDim.value = lerp(u.uDim.value, this.focused || this.room.focus == null ? 1 : 0.78, Math.min(1, dt * 6));
    if (before !== this.vis) this.place();
  }
}

// ---------------------------------------------------------------- Spati, the built-in pal
// The figure is the room's own (its file is made by website/tools/figure.py) and so is the light on
// it: some of its colour with no light at all, and a key light from over the viewer's shoulder.
const PAL_VERT = `
#include <common>
#include <skinning_pars_vertex>
#include <morphtarget_pars_vertex>
varying vec3 vN; varying vec3 vW; varying vec3 vC;
void main() {
  #include <beginnormal_vertex>
  #include <skinbase_vertex>
  #include <skinnormal_vertex>
  #include <begin_vertex>
  #include <morphtarget_vertex>
  #include <skinning_vertex>
  vN = normalize(mat3(modelMatrix) * objectNormal); vC = color;
  vec4 w = modelMatrix * vec4(transformed, 1.0); vW = w.xyz;
  gl_Position = projectionMatrix * viewMatrix * w;
}`;
const PAL_FRAG = `
varying vec3 vN; varying vec3 vW; varying vec3 vC; uniform float uGlow; uniform float uGloss;
void main() {
  vec3 n = normalize(vN), v = normalize(cameraPosition - vW), up = vec3(0.0, 1.0, 0.0);
  if (dot(n, v) < 0.0) n = -n;
  vec3 side = normalize(cross(up, v) + vec3(1e-4, 0.0, 0.0)), l = normalize(v + up * 0.55 + side * 0.35);
  vec3 ambient = mix(vec3(0.30, 0.29, 0.30), vec3(0.44, 0.45, 0.48), n.y * 0.5 + 0.5);
  vec3 c = vC * mix(ambient + vec3(0.62, 0.60, 0.57) * max(dot(n, l), 0.0), vec3(1.0), uGlow);
  float nh = max(dot(n, normalize(l + v)), 0.0);
  c += pow(nh, 16.0) * 0.03 + pow(1.0 - max(dot(n, v), 0.0), 3.0) * 0.12 * vec3(0.55, 0.85, 1.0) + pow(nh, 48.0) * uGloss;
  gl_FragColor = vec4(c, 1.0);
}`;
class Pal {
  constructor(d) {
    const summed = (list, wide) => { for (let i = wide; i < list.length; i++) list[i] += list[i - wide]; return list; };   // each number is kept as how far from the last
    const lengths = list => Float32Array.from(list, v => v / d.unit);
    this.group = new THREE.Group();
    this.nodes = d.nodes.map(() => new THREE.Bone());
    d.nodes.forEach(([parent], i) => (parent < 0 ? this.group : this.nodes[parent]).add(this.nodes[i]));
    this.head = new THREE.Group();                                   // between its neck and its head: where it looks
    const head = this.nodes[d.head]; head.parent.add(this.head); this.head.add(head);
    const skeleton = new THREE.Skeleton(this.nodes, this.nodes.map(() => new THREE.Matrix4()));
    this.faces = [];
    for (const p of d.parts) {
      const g = new THREE.BufferGeometry(), n = p.points.length / 3;
      g.setAttribute('position', new THREE.BufferAttribute(lengths(summed(p.points, 3)), 3));
      g.setAttribute('normal', new THREE.BufferAttribute(Float32Array.from(summed(p.normals, 3), v => v / 127), 3));
      g.setAttribute('color', new THREE.BufferAttribute(Float32Array.from(summed(p.colors, 3), v => v / 255), 3));
      g.setIndex(summed(p.faces, 1));
      const m = new THREE.ShaderMaterial({ vertexShader: PAL_VERT, fragmentShader: PAL_FRAG, vertexColors: true, uniforms: { uGlow: { value: p.glow }, uGloss: { value: p.gloss } } });
      if (p.joints) {
        const on = new Uint16Array(n * 4), w = new Float32Array(n * 4);
        summed(p.joints, 1).forEach((j, i) => { on[i * 4] = j; w[i * 4] = 1; });
        g.setAttribute('skinIndex', new THREE.BufferAttribute(on, 4)); g.setAttribute('skinWeight', new THREE.BufferAttribute(w, 4));
        const mesh = new THREE.SkinnedMesh(g, m); mesh.frustumCulled = false; this.group.add(mesh); mesh.bind(skeleton, new THREE.Matrix4());
      } else {
        if (p.looks) { g.morphTargetsRelative = true; g.morphAttributes.position = Object.entries(p.looks).map(([name, l]) => { const a = new THREE.BufferAttribute(lengths(summed(l, 3)), 3); a.name = name; return a; }); }
        const mesh = new THREE.Mesh(g, m); mesh.frustumCulled = false; this.nodes[p.node].add(mesh); if (p.looks) this.faces.push(mesh);
      }
    }
    const WIDE = { t: 3, r: 4, s: 3 }, AT = { t: 0, r: 3, s: 7 };
    this.rest = Float32Array.from(d.nodes.flatMap(n => n.slice(1)));
    this.moves = Object.fromEntries(Object.entries(d.moves).map(([name, m]) => [name, { ...m, tracks: m.tracks.map(([node, kind, keys]) => {
      const k = kind === 'r' ? 16383 : d.unit; return { at: node * 10 + AT[kind], wide: WIDE[kind], keys: Float32Array.from(summed(keys, WIDE[kind]), v => v / k) }; }) }]));
    this.now = new Float32Array(this.rest.length); this.other = new Float32Array(this.rest.length);
    this.move = null; this.much = 0; this.t = 0; this.look = { blink: 0, happy: 0, aa: 0 }; this.nextBlink = 2; this.blink = 0; this.talk = 0; this.turn = 0;
    // What the pointer meets: a soft shape round it, rather than its ten thousand corners each time.
    this.touch = new THREE.Mesh(new THREE.SphereGeometry(1, 16, 12), new THREE.MeshBasicMaterial()); this.touch.scale.set(0.3, 0.45, 0.26); this.touch.position.y = 0.44; this.touch.visible = false; this.group.add(this.touch);
  }
  sample(move, t, out) {
    out.set(this.rest); const f = clamp(t / move.length, 0, 1) * (move.frames - 1), i = Math.min(Math.floor(f), move.frames - 2), k = f - i;
    for (const { at, wide, keys } of move.tracks) { const a = keys.length > wide ? i * wide : 0, b = keys.length > wide ? a + wide : 0; this.between(keys, a, keys, b, k, out, at, wide); }
  }
  between(p, a, q, b, k, out, at, wide) {
    let same = 1; if (wide === 4 && p[a] * q[b] + p[a + 1] * q[b + 1] + p[a + 2] * q[b + 2] + p[a + 3] * q[b + 3] < 0) same = -1;
    for (let i = 0; i < wide; i++) out[at + i] = p[a + i] + (q[b + i] * same - p[a + i]) * k;
  }
  poke() { const names = Object.keys(this.moves).filter(n => n !== 'idle'); this.move = this.moves[names[this.turn++ % names.length]]; this.began = this.t; this.talk = 0.7; }
  // `at`: where it looks, in its own frame.
  update(dt, at) {
    this.t += dt; const idle = this.moves.idle; this.sample(idle, this.t % idle.length, this.now);
    const into = this.move ? this.t - this.began : 0; if (this.move && into > this.move.length) this.move = null;
    this.much = this.move ? Math.min(1, into / 0.25, (this.move.length - into) / 0.25) : 0;
    if (this.much > 0) { this.sample(this.move, into, this.other); const n = this.now, o = this.other, k = ease(this.much);
      for (let i = 0; i < n.length; i += 10) { this.between(n, i, o, i, k, n, i, 3); this.between(n, i + 3, o, i + 3, k, n, i + 3, 4); this.between(n, i + 7, o, i + 7, k, n, i + 7, 3); } }
    this.nodes.forEach((b, i) => { const p = this.now, k = i * 10; b.position.set(p[k], p[k + 1], p[k + 2]); b.quaternion.set(p[k + 3], p[k + 4], p[k + 5], p[k + 6]).normalize(); b.scale.set(p[k + 7], p[k + 8], p[k + 9]); });
    const soon = Math.min(1, dt * 5), r = this.head.rotation; r.y = lerp(r.y, this.move ? 0 : clamp(Math.atan2(at.x, at.z), -0.6, 0.6), soon); r.x = lerp(r.x, this.move ? 0 : clamp(-Math.atan2(at.y - 0.6, Math.hypot(at.x, at.z)), -0.35, 0.35), soon);
    this.nextBlink -= dt; if (this.nextBlink < 0) { this.blink = 0.14; this.nextBlink = 2 + Math.random() * 3.5; }
    this.blink = Math.max(0, this.blink - dt); this.talk = Math.max(0, this.talk - dt);
    const l = this.look, quick = Math.min(1, dt * 28); l.happy = lerp(l.happy, this.move ? 1 : 0, Math.min(1, dt * 9)); l.blink = lerp(l.blink, this.blink > 0 && !this.move ? 1 : 0, quick); l.aa = lerp(l.aa, this.talk > 0 ? Math.abs(Math.sin(this.talk * 16)) * 0.8 : 0, quick);
    for (const m of this.faces) m.geometry.morphAttributes.position.forEach((a, i) => { m.morphTargetInfluences[i] = l[a.name]; });
  }
}

// ---------------------------------------------------------------- sound from where the window is
class RoomAudio {
  constructor(room) {
    this.room = room;
    const AC = window.AudioContext || window.webkitAudioContext;
    this.ctx = new AC(); const c = this.ctx;
    this.master = c.createGain(); this.master.gain.value = 0.0;
    const comp = c.createDynamicsCompressor(); this.master.connect(comp); comp.connect(c.destination);
    this.master.gain.linearRampToValueAtTime(0.9, c.currentTime + 1.2);
    this.voices = {}; this.timer = setInterval(() => this.schedule(), 120); this.next = { pluck: c.currentTime + 0.2, pad: c.currentTime + 0.1 }; this.step = 0; this.bar = 0;
  }
  // One channel of a window: a panner at a point of the window, heard through the browser's HRTF.
  voice(win, side) {
    const key = win.id + side; if (this.voices[key]) return this.voices[key];
    const c = this.ctx, p = c.createPanner();
    p.panningModel = 'HRTF'; p.distanceModel = 'inverse'; p.refDistance = 2; p.rolloffFactor = 0.9;
    const g = c.createGain(); g.gain.value = 1; g.connect(p); p.connect(this.master);
    return (this.voices[key] = { p, g, win, side });
  }
  schedule() {
    const c = this.ctx, room = this.room; if (c.state !== 'running') return;
    const film = room.byId.spatireel, web = room.byId.spatimesh;
    const chords = [[220.0, 261.63, 329.63, 392.0], [174.61, 220.0, 261.63, 349.23], [196.0, 246.94, 293.66, 392.0], [164.81, 196.0, 246.94, 329.63]];
    while (film && this.next.pad < c.currentTime + 0.5) {            // the film's score: a slow pad, left and right at the window's edges
      const ch = chords[this.bar++ % chords.length], t = this.next.pad, len = 6.0;
      ch.forEach((f, i) => {
        const v = this.voice(film, i % 2 ? 'R' : 'L'), o = c.createOscillator(), o2 = c.createOscillator(), g = c.createGain(), lp = c.createBiquadFilter();
        o.type = 'sawtooth'; o2.type = 'triangle'; o.frequency.value = f / 2; o2.frequency.value = f * 1.003; lp.type = 'lowpass'; lp.frequency.value = 520 + i * 90; lp.Q.value = 0.4;
        g.gain.setValueAtTime(0, t); g.gain.linearRampToValueAtTime(0.085, t + 2.2); g.gain.linearRampToValueAtTime(0.0, t + len + 1.5);
        o.connect(lp); o2.connect(lp); lp.connect(g); g.connect(v.g); o.start(t); o2.start(t); o.stop(t + len + 1.6); o2.stop(t + len + 1.6);
      });
      this.next.pad += len;
    }
    const scale = [523.25, 587.33, 659.25, 783.99, 880.0, 1046.5, 1174.66];
    while (web && this.next.pluck < c.currentTime + 0.4) {          // the browser's tab: a small plucked tune
      const t = this.next.pluck, i = this.step++;
      if ((i % 8) !== 7 && Math.sin(i * 12.9898) * 43758.5453 % 1 > -0.55) {
        const v = this.voice(web, 'C'), o = c.createOscillator(), g = c.createGain();
        o.type = 'sine'; o.frequency.value = scale[Math.abs(Math.floor(Math.sin(i * 7.31) * 100)) % scale.length] / 2;
        g.gain.setValueAtTime(0, t); g.gain.linearRampToValueAtTime(0.16, t + 0.012); g.gain.exponentialRampToValueAtTime(0.0008, t + 0.9);
        o.connect(g); g.connect(v.g); o.start(t); o.stop(t + 1);
      }
      this.next.pluck += 0.31;
    }
  }
  chirp(pos) {
    const c = this.ctx, p = c.createPanner(); p.panningModel = 'HRTF'; p.refDistance = 2; p.positionX.value = pos.x; p.positionY.value = pos.y; p.positionZ.value = pos.z; p.connect(this.master);
    [0, 0.09, 0.2].forEach((d, i) => { const o = c.createOscillator(), g = c.createGain(), t = c.currentTime + d; o.type = 'triangle';
      o.frequency.setValueAtTime([880, 1320, 1760][i], t); o.frequency.exponentialRampToValueAtTime([1320, 1100, 2100][i], t + 0.08);
      g.gain.setValueAtTime(0, t); g.gain.linearRampToValueAtTime(0.2, t + 0.01); g.gain.exponentialRampToValueAtTime(0.001, t + 0.12); o.connect(g); g.connect(p); o.start(t); o.stop(t + 0.14); });
  }
  update(cam) {
    const c = this.ctx, l = c.listener, f = new THREE.Vector3(0, 0, -1).applyQuaternion(cam.quaternion), u = new THREE.Vector3(0, 1, 0).applyQuaternion(cam.quaternion);
    if (l.forwardX) { l.forwardX.value = f.x; l.forwardY.value = f.y; l.forwardZ.value = f.z; l.upX.value = u.x; l.upY.value = u.y; l.upZ.value = u.z; }
    else l.setOrientation(f.x, f.y, f.z, u.x, u.y, u.z);
    const v3 = new THREE.Vector3();
    for (const k in this.voices) {
      const v = this.voices[k], w = v.win, off = v.side === 'L' ? -1 : v.side === 'R' ? 1 : 0;
      w.group.updateMatrixWorld(); v3.set(off * w.width * 0.5, 0, 0).applyMatrix4(w.group.matrixWorld);
      if (v.p.positionX) { v.p.positionX.value = v3.x; v.p.positionY.value = v3.y; v.p.positionZ.value = v3.z; } else v.p.setPosition(v3.x, v3.y, v3.z);
      const want = (w.muted || w.visTarget < 0.5) ? 0 : 1;
      v.g.gain.value += (want - v.g.gain.value) * 0.12;
    }
  }
}

// ---------------------------------------------------------------- the room
export class Room {
  constructor(canvas, opts = {}) {
    this.canvas = canvas; this.opts = opts; this.events = {};
    const small = Math.min(window.innerWidth, window.innerHeight) < 700;
    this.quality = opts.quality || (small ? 0.62 : 1);
    this.renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: false, powerPreference: 'high-performance' });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, small ? 1.5 : 2));
    this.aniso = Math.min(8, this.renderer.capabilities.getMaxAnisotropy());
    this.scene = new THREE.Scene();
    this.fov = opts.fov || 58;
    this.camera = new THREE.PerspectiveCamera(this.fov, 1, 0.05, 200);
    this.scene.add(this.camera);
    this.sky = new THREE.Mesh(new THREE.SphereGeometry(80, 48, 32), new THREE.ShaderMaterial({ vertexShader: SKY_VERT, fragmentShader: SKY_FRAG, side: THREE.BackSide, depthWrite: false,
      uniforms: { uEnv: { value: 0 }, uTime: { value: 0 }, uDim: { value: 1 } } }));
    this.sky.renderOrder = -10; this.scene.add(this.sky);
    this.scene.add(new THREE.HemisphereLight(0xcfd8ff, 0x20222e, 1.5));
    const sun = new THREE.DirectionalLight(0xffffff, 2.0); sun.position.set(1.5, 3, 2.5); this.scene.add(sun);
    this.loader = new THREE.TextureLoader();
    this.windows = []; this.byId = {}; this.focus = null;
    this.head = { yaw: 0, pitch: 0, tyaw: 0, tpitch: 0, vyaw: 0, vpitch: 0, free: 0 };
    this.guide = null;                                             // a head pose the page asks for (the scroll story)
    this.mode = 'mono'; this.sway = opts.sway ?? 1; this.interactive = opts.interactive ?? true; this.wheelDepth = !!opts.wheelDepth;
    this.ray = new THREE.Raycaster(); this.ndc = new THREE.Vector2(0, 0); this.pointerIn = false; this.drag = null;
    this.clock = new THREE.Clock(); this.time = 0; this.running = false; this.visible = true;
    this.makePointer(); this.makeLauncher(opts.apps || []);
    for (const s of (opts.windows || [])) this.addWindow(s);
    if (opts.pal) this.addPal(opts.pal);
    this.bind(); this.resize();
    new ResizeObserver(() => this.resize()).observe(canvas);
    if ('IntersectionObserver' in window) new IntersectionObserver(es => { this.visible = es[0].isIntersecting; if (this.visible) this.start(); }).observe(canvas);
    document.addEventListener('visibilitychange', () => { if (!document.hidden) this.start(); });
    this.start();
  }
  on(name, fn) { (this.events[name] ||= []).push(fn); return this; }
  emit(name, ...a) { (this.events[name] || []).forEach(f => f(...a)); }
  loadTexture(src, done) {
    this.loader.load(src, t => { t.colorSpace = THREE.NoColorSpace; t.anisotropy = this.aniso; t.minFilter = THREE.LinearMipmapLinearFilter; t.generateMipmaps = true; done(t); });
  }
  addWindow(spec) { const w = new RoomWindow(this, spec); this.windows.push(w); this.byId[w.id] = w; if (spec.shown) { w.visTarget = 1; } return w; }
  addPal(p) {
    this.palAt = { yaw: (p.yaw || 0) * DEG, pitch: (p.pitch || -10) * DEG, dist: p.dist || 2.0 }; this.palVis = 0; this.palTarget = p.shown ? 1 : 0;
    fetch(p.src).then(r => r.json()).then(d => { this.pal = new Pal(d); this.scene.add(this.pal.group); if (this.palWaits) this.pokePal(); }).catch(() => {});   // without it, the room is as it was
  }
  makePointer() {
    const g = new THREE.CylinderGeometry(0.0035, 0.0012, 1, 8, 1, true); g.translate(0, 0.5, 0); g.rotateX(Math.PI / 2);
    this.beam = new THREE.Mesh(g, new THREE.MeshBasicMaterial({ color: 0x7fd4ff, transparent: true, opacity: 0.55, blending: THREE.AdditiveBlending, depthWrite: false, depthTest: false }));
    this.beam.renderOrder = 20; this.beam.visible = false; this.scene.add(this.beam);
    const c = document.createElement('canvas'); c.width = c.height = 96; const x = c.getContext('2d');
    const gr = x.createRadialGradient(48, 48, 2, 48, 48, 46); gr.addColorStop(0, 'rgba(255,255,255,1)'); gr.addColorStop(0.16, 'rgba(255,255,255,0.95)'); gr.addColorStop(0.22, 'rgba(120,200,255,0.5)'); gr.addColorStop(1, 'rgba(55,166,247,0)');
    x.fillStyle = gr; x.fillRect(0, 0, 96, 96);
    this.dot = new THREE.Sprite(new THREE.SpriteMaterial({ map: new THREE.CanvasTexture(c), transparent: true, depthTest: false, depthWrite: false, blending: THREE.AdditiveBlending }));
    this.dot.renderOrder = 21; this.dot.visible = false; this.scene.add(this.dot);
  }
  // The launcher: each application a glass bubble, as in the room.
  makeLauncher(apps) {
    this.launcher = new THREE.Group(); this.launcher.visible = false; this.scene.add(this.launcher); this.launcherOpen = 0; this.launcherTarget = 0; this.bubbles = [];
    apps.forEach((a, i) => {
      const c = document.createElement('canvas'); c.width = 320; c.height = 384; const tex = new THREE.CanvasTexture(c); tex.colorSpace = THREE.SRGBColorSpace;
      const sp = new THREE.Sprite(new THREE.SpriteMaterial({ map: tex, transparent: true, depthTest: false, depthWrite: false })); sp.renderOrder = 30;
      const b = { app: a, sprite: sp, canvas: c, tex, hover: false, img: null, i };
      const img = new Image(); img.onload = () => { b.img = img; this.drawBubble(b); }; img.src = a.icon;
      this.drawBubble(b); sp.userData.bubble = b; this.launcher.add(sp); this.bubbles.push(b);
    });
  }
  drawBubble(b) {
    const g = b.canvas.getContext('2d'), R = b.hover ? 132 : 118, cx = 160, cy = 150; g.clearRect(0, 0, 320, 384);
    const gl = g.createRadialGradient(cx - R * .25, cy - R * .4, R * .1, cx, cy, R);
    gl.addColorStop(0, b.hover ? 'rgba(200,220,255,0.55)' : 'rgba(150,170,210,0.32)'); gl.addColorStop(0.7, 'rgba(60,70,110,0.30)'); gl.addColorStop(1, 'rgba(190,210,255,0.55)');
    g.beginPath(); g.arc(cx, cy, R, 0, 7); g.fillStyle = gl; g.fill();
    g.strokeStyle = 'rgba(255,255,255,0.5)'; g.lineWidth = 2; g.stroke();
    if (b.img) { const s = R * 1.16; g.drawImage(b.img, cx - s / 2, cy - s / 2, s, s); }
    g.beginPath(); g.ellipse(cx - R * .1, cy - R * .62, R * .52, R * .2, -0.2, 0, 7); g.fillStyle = 'rgba(255,255,255,0.16)'; g.fill();
    g.font = `500 26px ${FONT}`; g.textAlign = 'center'; g.textBaseline = 'middle'; const tw = g.measureText(b.app.title).width + 34;
    g.fillStyle = 'rgba(12,14,22,0.82)'; roundRect(g, cx - tw / 2, 318, tw, 44, 22); g.fill(); g.fillStyle = '#fff'; g.fillText(b.app.title, cx, 341);
    b.tex.needsUpdate = true;
  }
  openLauncher(on = true) {
    this.launcherTarget = on ? 1 : 0;
    if (on) { this.launcherYaw = this.head.yaw; this.launcherPitch = this.head.pitch * 0.5; }
    this.emit('launcher', on);
  }
  setEnv(i) { this.sky.material.uniforms.uEnv.value = i; }
  setMode(m) { this.mode = m; this.resize(); }
  lookAt(yawDeg, pitchDeg = 0) { this.head.tyaw = this.head.yaw + wrap(yawDeg * DEG - this.head.yaw); this.head.tpitch = pitchDeg * DEG; }
  // Bring a window to the centre of the view, as the room's window list does.
  bring(win) {
    win.show(true); win.pinned && this.pin(win, false);
    win._anim = { y0: win.yaw, p0: win.pitch, y1: win.yaw + wrap(this.head.yaw - win.yaw), p1: this.head.pitch, t: 0 }; this.setFocus(win);
  }
  setFocus(win) { if (this.focus === win) return; if (this.focus) { this.focus.focused = false; this.focus.draw(); } this.focus = win; if (win) { win.focused = true; win.draw(); } this.emit('focus', win); }
  pin(win, on = !win.pinned) {
    if (on === win.pinned) return; win.pinned = on;
    if (on) { for (const w of this.windows) if (w !== win && w.pinned) this.pin(w, false);
      this.scene.remove(win.group); this.camera.add(win.group); win.build(); win.group.rotation.set(0, 0, 0); win.group.scale.setScalar(1); this.placePinned(win); }
    else { this.camera.remove(win.group); this.scene.add(win.group); win.build(); win.place(); }
    win.draw(); this.emit('pin', win, on);
  }
  placePinned(win) {
    const d = 1.4, vh = 2 * d * Math.tan(this.camera.fov * DEG / 2), vw = vh * this.eyeAspect, s = (vw * 0.27) / win.frameW;
    win.group.scale.setScalar(s); win.group.position.set(vw / 2 - win.frameW * s / 2 - vw * 0.025, -vh / 2 + win.frameH * s / 2 + vh * 0.04, -d);
  }
  async enableAudio(on = true) {
    if (on && !this.audio) { try { this.audio = new RoomAudio(this); } catch (e) { return false; } }
    if (this.audio) { if (on) await this.audio.ctx.resume(); else await this.audio.ctx.suspend(); }
    this.audioOn = on && !!this.audio; this.windows.forEach(w => w.sound && w.draw()); this.emit('audio', this.audioOn); return this.audioOn;
  }
  bind() {
    const el = this.canvas, pos = e => { const r = el.getBoundingClientRect(); let x = (e.clientX - r.left) / r.width, y = (e.clientY - r.top) / r.height;
      if (this.mode === 'sbs') x = (x * 2) % 1; this.ndc.set(x * 2 - 1, -(y * 2 - 1)); };
    el.addEventListener('pointermove', e => { pos(e); this.pointerIn = true; this.moved(e); });
    el.addEventListener('pointerleave', () => { if (!this.drag) this.pointerIn = false; });
    el.addEventListener('pointerdown', e => { if (!this.interactive) return; pos(e); this.pointerIn = true; el.setPointerCapture?.(e.pointerId); this.down(e); });
    const up = e => { this.up(e); if (e.pointerType === 'touch') this.pointerIn = false; };
    el.addEventListener('pointerup', up); el.addEventListener('pointercancel', up);
    el.addEventListener('wheel', e => { if (!this.wheelDepth) return; const h = this.hit(); if (!h || !h.win || h.win.pinned) return; e.preventDefault();
      const w = h.win; w.dist = clamp(w.dist * (1 + Math.sign(e.deltaY) * 0.06), 1.1, 4.5); w.build(); w.place(); }, { passive: false });
    el.addEventListener('dblclick', () => { const h = this.hit(); if (h?.win && !h.win.pinned) this.bring(h.win); });
  }
  hit() {
    this.ray.setFromCamera(this.ndc, this.camera);
    if (this.launcherOpen > 0.5) { const hs = this.ray.intersectObjects(this.launcher.children, false); if (hs.length) return { bubble: hs[0].object.userData.bubble, point: hs[0].point }; }
    if (this.pal && this.palVis > 0.5) { const hp = this.ray.intersectObject(this.pal.touch, false); if (hp.length) return { pal: true, point: hp[0].point }; }
    const frames = this.windows.filter(w => w.vis > 0.5).map(w => w.frame), hs = this.ray.intersectObjects(frames, false);
    if (!hs.length) return null;
    hs.sort((a, b) => (b.object.userData.win.pinned - a.object.userData.win.pinned) || (b.object.userData.win.focused - a.object.userData.win.focused) || (a.distance - b.distance));
    const h = hs[0], win = h.object.userData.win; return { win, zone: win.zoneAt(h.uv), point: h.point };
  }
  rayAngles() { this.ray.setFromCamera(this.ndc, this.camera); return anglesOf(this.ray.ray.direction); }
  down(e) {
    const h = this.hit(); this.head.free = 1;
    const base = { x: e.clientX, y: e.clientY, moved: 0, hit: h, yaw: this.head.tyaw, pitch: this.head.tpitch, t: performance.now() };
    if (h?.win && h.zone === 'title' && !h.win.pinned) { const a = this.rayAngles(); this.drag = { ...base, kind: 'move', win: h.win, a0: a, w0: { yaw: h.win.yaw, pitch: h.win.pitch } }; this.setFocus(h.win); }
    else this.drag = { ...base, kind: 'look' };
    this.emit('touch');
  }
  moved(e) {
    const d = this.drag;
    if (!d) { if (this.interactive) { const h = this.hit(); for (const w of this.windows) w.setHover(h?.win === w ? h.zone : null);
        for (const b of this.bubbles) { const hv = h?.bubble === b; if (hv !== b.hover) { b.hover = hv; this.drawBubble(b); } }
        this.canvas.style.cursor = h ? (h.zone === 'title' ? 'grab' : (h.zone === 'content' ? 'default' : 'pointer')) : 'grab'; } return; }
    const dx = e.clientX - d.x, dy = e.clientY - d.y; d.moved = Math.max(d.moved, Math.hypot(dx, dy));
    if (d.kind === 'move') { const a = this.rayAngles(); d.win.yaw = d.w0.yaw + wrap(a.yaw - d.a0.yaw); d.win.pitch = clamp(d.w0.pitch + (a.pitch - d.a0.pitch), -55 * DEG, 60 * DEG); d.win.place(); this.canvas.style.cursor = 'grabbing'; }
    else if (d.moved > 4) { const k = (this.camera.fov * DEG) / this.canvas.clientHeight * 1.15;
      this.head.tyaw = d.yaw - dx * k; if (!this.opts.lockPitch || e.pointerType !== 'touch') this.head.tpitch = clamp(d.pitch + dy * k, -50 * DEG, 55 * DEG); this.canvas.style.cursor = 'grabbing'; }
  }
  up() {
    const d = this.drag; this.drag = null; if (!d) return;
    if (d.moved < 6 && performance.now() - d.t < 600) {
      const h = d.hit;
      if (h?.bubble) { const w = this.byId[h.bubble.app.id]; if (w) this.bring(w); this.openLauncher(false); this.emit('open', h.bubble.app); }
      else if (h?.pal) this.pokePal();
      else if (h?.win) { const w = h.win;
        if (h.zone === 'close' || h.zone === 'min') { w.show(false); if (w.pinned) this.pin(w, false); if (this.focus === w) this.setFocus(null); this.emit('hide', w); }
        else if (h.zone === 'pin') this.pin(w);
        else if (h.zone === 'speaker') { if (!this.audioOn) this.enableAudio(true); else { w.muted = !w.muted; w.draw(); } }
        else this.setFocus(w); }
      else if (this.launcherOpen > 0.5) this.openLauncher(false);
    }
  }
  pokePal() { if (!this.pal) { this.palWaits = true; return; } this.pal.poke(); if (this.audioOn) this.audio.chirp(this.pal.group.position); this.emit('pal'); }
  resize() {
    const w = this.canvas.clientWidth || 1, h = this.canvas.clientHeight || 1;
    this.renderer.setSize(w, h, false);
    this.eyeAspect = (this.mode === 'sbs' ? w / 2 : w) / h;
    this.camera.aspect = this.eyeAspect;
    // Keep a sensible width of view on a tall phone: the field is set across, not down.
    const want = this.fov * DEG, minH = 74 * DEG;
    let v = want; const hfov = 2 * Math.atan(Math.tan(v / 2) * this.eyeAspect);
    if (hfov < minH) v = 2 * Math.atan(Math.tan(minH / 2) / this.eyeAspect);
    this.camera.fov = clamp(v / DEG, 20, 100); this.camera.updateProjectionMatrix();
    for (const w2 of this.windows) if (w2.pinned) this.placePinned(w2);
  }
  start() { if (this.running) return; this.running = true; this.clock.getDelta(); const loop = () => { if (!this.visible || document.hidden) { this.running = false; return; } this.frame(); requestAnimationFrame(loop); }; requestAnimationFrame(loop); }
  frame() {
    const dt = Math.min(0.05, this.clock.getDelta()); this.time += dt; const t = this.time, H = this.head;
    if (this.guide && !this.drag) { H.free = Math.max(0, H.free - dt * 0.5); const k = 1 - H.free;
      H.tyaw = lerp(H.tyaw, H.tyaw + wrap(this.guide.yaw * DEG - H.tyaw), Math.min(1, dt * 2.2 * k)); H.tpitch = lerp(H.tpitch, this.guide.pitch * DEG, Math.min(1, dt * 2.2 * k)); }
    const s = Math.min(1, dt * 9); H.yaw = lerp(H.yaw, H.tyaw, s); H.pitch = lerp(H.pitch, H.tpitch, s);
    const sw = this.sway;                                          // a head is never quite still
    const yaw = H.yaw + sw * 0.006 * Math.sin(t * 0.7) + sw * 0.003 * Math.sin(t * 1.9), pitch = H.pitch + sw * 0.004 * Math.sin(t * 0.9 + 1);
    this.camera.rotation.set(pitch, -yaw, sw * 0.003 * Math.sin(t * 0.5), 'YXZ');
    this.camera.position.set(0, 0, -0.09).applyEuler(this.camera.rotation).add(new THREE.Vector3(0, 0, 0)); // the eyes turn about the neck
    this.camera.position.multiplyScalar(1); this.camera.updateMatrixWorld();
    this.sky.material.uniforms.uTime.value = t; this.sky.position.copy(this.camera.position);
    for (const w of this.windows) { if (w._anim) { const a = w._anim; a.t = Math.min(1, a.t + dt * 2.2); const e = ease(a.t); w.yaw = lerp(a.y0, a.y1, e); w.pitch = lerp(a.p0, a.p1, e); w.place(); if (a.t >= 1) w._anim = null; } w.update(dt, t); }
    // the launcher
    this.launcherOpen = lerp(this.launcherOpen, this.launcherTarget, Math.min(1, dt * 8)); this.launcher.visible = this.launcherOpen > 0.01;
    if (this.launcher.visible) { const n = this.bubbles.length, cols = Math.min(4, n), o = ease(clamp(this.launcherOpen, 0, 1));
      this.bubbles.forEach((b, i) => { const r = Math.floor(i / cols), c = i % cols, inRow = Math.min(cols, n - r * cols);
        const y = this.launcherYaw + (c - (inRow - 1) / 2) * 13.5 * DEG, p = this.launcherPitch + (0.5 - r) * 13 * DEG + 2 * DEG;
        dirOf(y, p, b.sprite.position).multiplyScalar(1.7); const sc = (0.36 + (b.hover ? 0.03 : 0)) * (0.6 + 0.4 * o); b.sprite.scale.set(sc, sc * 1.2, 1); b.sprite.material.opacity = o; }); }
    // Spati: stood where it is, turned to the viewer, looking where the pointer is
    if (this.pal) { const P = this.pal.group; this.palVis = lerp(this.palVis, this.palTarget, Math.min(1, dt * 4)); P.visible = this.palVis > 0.01;
      if (P.visible) { const sc = (this.opts.pal.tall || 0.56) / 0.86 * ease(clamp(this.palVis, 0, 1)); P.scale.setScalar(Math.max(sc, 1e-3));
        dirOf(this.palAt.yaw, this.palAt.pitch, P.position).multiplyScalar(this.palAt.dist); P.position.y -= 0.43 * sc + (1 - this.palVis) * 0.3;
        P.lookAt(this.camera.position.x, P.position.y, this.camera.position.z);
        const at = (this.pointerIn ? this.dot.position : this.camera.position).clone().sub(P.position).applyQuaternion(P.quaternion.clone().invert()).divideScalar(P.scale.x); this.pal.update(dt, at); } }
    // the pointer and its beam
    let h = null; if (this.pointerIn && this.interactive) h = this.hit();
    const show = this.pointerIn && this.interactive && this.opts.pointer !== false;
    this.beam.visible = this.dot.visible = show;
    if (show) { const end = h?.point ? h.point.clone() : this.ray.ray.direction.clone().multiplyScalar(6).add(this.camera.position);
      const hand = new THREE.Vector3(0.16, -0.30, -0.25).applyQuaternion(this.camera.quaternion).add(this.camera.position);
      this.beam.position.copy(hand); this.beam.lookAt(end); this.beam.scale.set(1, 1, hand.distanceTo(end));
      this.dot.position.copy(end); const ds = 0.028 * end.distanceTo(this.camera.position) * (h ? 1 : 0.6) * (this.drag ? 0.75 : 1); this.dot.scale.set(ds, ds, 1); }
    if (this.audioOn) this.audio.update(this.camera);
    this.emit('frame', dt, t);
    // draw: one picture, or the two eyes side by side as the glasses are sent them
    const r = this.renderer, w = this.canvas.clientWidth, hgt = this.canvas.clientHeight;
    if (this.mode === 'sbs') { r.setScissorTest(true); const ipd = 0.063, right = new THREE.Vector3(1, 0, 0).applyQuaternion(this.camera.quaternion), c0 = this.camera.position.clone();
      for (let i = 0; i < 2; i++) { r.setViewport(i * w / 2, 0, w / 2, hgt); r.setScissor(i * w / 2, 0, w / 2, hgt); this.camera.position.copy(c0).addScaledVector(right, (i - 0.5) * ipd); this.camera.updateMatrixWorld(); r.render(this.scene, this.camera); }
      this.camera.position.copy(c0); r.setScissorTest(false); }
    else { r.setViewport(0, 0, w, hgt); r.render(this.scene, this.camera); }
  }
  // The angle of the head, for pages that draw their own things with it.
  get yawDeg() { return this.head.yaw / DEG; }
  get pitchDeg() { return this.head.pitch / DEG; }
}

export function webglOk() { try { const c = document.createElement('canvas'); return !!(window.WebGLRenderingContext && (c.getContext('webgl2') || c.getContext('webgl'))); } catch (e) { return false; } }
