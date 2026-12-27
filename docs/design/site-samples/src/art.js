// Cloth, thread and the octopus, drawn in code: no image files, no licences.
const DPR = Math.min(2, window.devicePixelRatio || 1);
function rng(seed) {
  return () => {
    seed = (seed + 0x6D2B79F5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const hex = c => [1, 3, 5].map(i => parseInt(c.slice(i, i + 2), 16));
// The colour, lighter (k > 0) or darker (k < 0).
function shade(c, k) {
  const to = k > 0 ? 255 : 0, a = Math.min(1, Math.abs(k));
  return `rgb(${hex(c).map(v => Math.round(v + (to - v) * a)).join(",")})`;
}
function sheet(w, h, ratio = DPR) {
  const c = document.createElement("canvas");
  c.width = Math.max(1, Math.round(w * ratio)); c.height = Math.max(1, Math.round(h * ratio));
  c.style.width = w + "px"; c.style.height = h + "px";
  return c;
}

// A tile of plain weave, light and dark with alpha, to lie on any colour.
function weave(pitch = 3, strength = 1, seed = 7) {
  const n = 64, r = rng(seed), c = sheet(n * pitch, n * pitch, 2), g = c.getContext("2d");
  g.scale(2, 2);
  const warp = Array.from({ length: n }, () => r() - .5), weft = Array.from({ length: n }, () => r() - .5);
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
    const over = (x + y) % 2, k = ((over ? weft[y] : warp[x]) * .16 + (r() - .5) * .07 + (over ? .055 : -.055)) * strength;
    g.fillStyle = k > 0 ? `rgba(255,255,255,${k})` : `rgba(0,0,0,${-k * 1.5})`;
    g.fillRect(x * pitch, y * pitch, pitch, pitch);
    g.fillStyle = `rgba(0,0,0,${.13 * strength})`;
    if (over) g.fillRect(x * pitch, (y + 1) * pitch - .6, pitch, .6);
    else g.fillRect((x + 1) * pitch - .6, y * pitch, .6, pitch);
  }
  return c;
}

// Fills whatever `draw` paints with satin stitches, row by row.
function stitch(g, w, h, draw, color, o = {}) {
  const { step = 1.5, max = 17, slant = 1.6, seed = 3, ratio = DPR } = o, r = rng(seed);
  const m = sheet(w, h, ratio), mg = m.getContext("2d", { willReadFrequently: true });
  mg.scale(ratio, ratio); mg.fillStyle = "#000"; draw(mg);
  const px = mg.getImageData(0, 0, m.width, m.height).data;
  g.lineCap = "round";
  for (let y = 0; y < h; y += step) {
    const line = Math.min(m.height - 1, Math.round(y * ratio)) * m.width;
    let from = -1;
    for (let x = 0; x <= m.width; x++) {
      const on = x < m.width && px[(line + x) * 4 + 3] > 120;
      if (on && from < 0) from = x;
      if (!on && from >= 0) {
        const a = from / ratio, b = x / ratio;
        let s = a, first = b - a > max ? max * (.35 + .65 * ((y / step % 4) / 4)) : max;
        while (s < b) {
          const e = Math.min(b, s + first); first = max * (.9 + r() * .2);
          const col = typeof color === "function" ? color(s, y) : color;
          g.strokeStyle = shade(col, (r() - .5) * .22 - .1); g.lineWidth = step * 1.25;
          g.beginPath(); g.moveTo(s, y + slant / 2); g.lineTo(e, y - slant / 2); g.stroke();
          const mid = (s + e) / 2, half = (e - s) * .27;
          g.strokeStyle = shade(col, .2 + r() * .16); g.lineWidth = step * .7;
          g.beginPath(); g.moveTo(mid - half, y + slant * .27); g.lineTo(mid + half, y - slant * .27); g.stroke();
          s = e;
        }
        from = -1;
      }
    }
  }
}

function sample(p0, p1, p2, p3, n) {
  const out = [];
  for (let i = 0; i <= n; i++) {
    const t = i / n, u = 1 - t;
    out.push([u * u * u * p0[0] + 3 * u * u * t * p1[0] + 3 * u * t * t * p2[0] + t * t * t * p3[0],
      u * u * u * p0[1] + 3 * u * u * t * p1[1] + 3 * u * t * t * p2[1] + t * t * t * p3[1]]);
  }
  return out;
}
// A sewn cord along points: short stitches across it, thinner to the end.
function cord(g, pts, w0, w1, color, seed = 1) {
  const r = rng(seed);
  g.save(); g.lineCap = "round"; g.lineJoin = "round";
  g.shadowColor = "rgba(0,0,0,.5)"; g.shadowBlur = 9 * DPR; g.shadowOffsetY = 5 * DPR;
  for (let i = 1; i < pts.length; i += 3) {
    const k = i / pts.length;
    g.strokeStyle = shade(color, -.5); g.lineWidth = w0 + (w1 - w0) * k;
    g.beginPath(); g.moveTo(...pts[i - 1]); g.lineTo(...pts[Math.min(i + 3, pts.length - 1)]); g.stroke();
  }
  g.restore(); g.lineCap = "round";
  let left = 0;
  for (let i = 1; i < pts.length; i++) {
    const [ax, ay] = pts[i - 1], [bx, by] = pts[i], d = Math.hypot(bx - ax, by - ay) || 1;
    const tx = (bx - ax) / d, ty = (by - ay) / d;
    for (; left < d; left += 1.7) {
      const k = (i + left / d) / pts.length, w = (w0 + (w1 - w0) * k) / 2;
      const x = ax + tx * left, y = ay + ty * left, s = w * .45;
      const l = [x - ty * w - tx * s, y + tx * w - ty * s], q = [x + ty * w + tx * s, y - tx * w + ty * s];
      g.strokeStyle = shade(color, (r() - .5) * .2 - .16); g.lineWidth = 2;
      g.beginPath(); g.moveTo(...l); g.lineTo(...q); g.stroke();
      g.strokeStyle = shade(color, .16 + r() * .2); g.lineWidth = 1.1;
      g.beginPath(); g.moveTo(l[0] * .7 + q[0] * .3, l[1] * .7 + q[1] * .3); g.lineTo(l[0] * .28 + q[0] * .72, l[1] * .28 + q[1] * .72); g.stroke();
    }
    left -= d;
  }
}

// The octopus's head, in a box of 200 by 200.
function headPath(g) {
  g.beginPath(); g.moveTo(100, 8);
  g.bezierCurveTo(158, 8, 184, 52, 176, 96);
  g.bezierCurveTo(172, 120, 156, 128, 158, 150);
  g.bezierCurveTo(158, 176, 42, 176, 42, 150);
  g.bezierCurveTo(44, 128, 28, 120, 24, 96);
  g.bezierCurveTo(16, 52, 42, 8, 100, 8); g.closePath();
}
function eyes(g, scale) {
  for (const x of [72, 128]) {
    g.save(); g.translate(x * scale, 108 * scale); g.shadowColor = "rgba(0,0,0,.35)"; g.shadowBlur = 4;
    g.fillStyle = "#f4f2ee"; g.beginPath(); g.ellipse(0, 0, 15 * scale, 18 * scale, 0, 0, 7); g.fill(); g.restore();
  }
}
function sewnHead(g, size, color, seed = 5) {
  const k = size / 200;
  g.save(); g.shadowColor = "rgba(0,0,0,.5)"; g.shadowBlur = 16 * DPR; g.shadowOffsetY = 8 * DPR;
  g.fillStyle = shade(color, -.45); g.save(); g.scale(k, k); headPath(g); g.fill(); g.restore(); g.restore();
  stitch(g, size, size, m => { m.scale(k, k); headPath(m); m.fill(); }, (x, y) => {
    const d = Math.hypot(x / size - .38, y / size - .26);
    return d < .2 ? mix(color, "#ffffff", .22) : d > .52 ? mix(color, "#1b1440", .3) : color;
  }, { max: size * .11, seed });
  eyes(g, k);
  stitch(g, size, size, m => { m.scale(k, k); for (const x of [72, 128]) { m.beginPath(); m.ellipse(x, 108, 15, 18, 0, 0, 7); m.fill(); } }, "#f4f2ee", { max: 40, seed: 9 });
  stitch(g, size, size, m => { m.scale(k, k); for (const x of [75, 125]) { m.beginPath(); m.ellipse(x, 111, 7.5, 9.5, 0, 0, 7); m.fill(); } }, "#17151f", { max: 40, seed: 11 });
}
function mix(a, b, k) {
  const x = hex(a), y = hex(b);
  return "#" + x.map((v, i) => Math.round(v + (y[i] - v) * k).toString(16).padStart(2, "0")).join("");
}

// Eight free arms with curled ends, for where there are no windows to hold.
function freeArms(cx, cy, size) {
  const s = size / 200, arms = [];
  for (let i = 0; i < 8; i++) {
    const side = i < 4 ? -1 : 1, k = i < 4 ? 3 - i : i - 4;
    const x0 = cx + side * (12 + k * 13) * s, y0 = cy - (14 + k * 9) * s;
    const ex = cx + side * (34 + k * 52) * s, ey = cy + (178 - k * 34) * s;
    const p = sample([x0, y0], [x0 + side * k * 4 * s, y0 + 70 * s], [ex - side * 8 * s, ey + 34 * s], [ex, ey], 60);
    const turn = 26; // the curl
    for (let j = 1; j <= turn; j++) {
      const a = j / turn * 4.4, rad = (15 - j / turn * 10) * s;
      p.push([ex + side * (15 * s - Math.cos(a) * rad), ey - Math.sin(a) * rad]);
    }
    arms.push(p);
  }
  return arms;
}
function sewnOctopus(size, color) {
  const w = size * 2.1, h = size * 1.95, c = sheet(w, h), g = c.getContext("2d");
  g.scale(DPR, DPR);
  freeArms(w / 2, size * .82, size).forEach((p, i) => cord(g, p, size * .115, size * .04, i % 2 ? color : mix(color, "#2a1f66", .16), i + 1));
  g.translate(w / 2 - size / 2, 0); sewnHead(g, size, color);
  c.setAttribute("role", "img"); c.setAttribute("aria-label", "An embroidered octopus");
  return c;
}
// The same octopus in few, hard pixels.
function pixelOctopus(cell, color) {
  const W = 66, H = 60, m = sheet(W, H, 1), g = m.getContext("2d", { willReadFrequently: true });
  g.lineCap = "round"; g.lineJoin = "round";
  freeArms(W / 2, 29, 31).forEach(p => { g.lineWidth = 2.7; g.beginPath(); p.forEach((q, i) => i ? g.lineTo(...q) : g.moveTo(...q)); g.stroke(); });
  g.save(); g.translate(W / 2 - 17, 0); g.scale(.17, .17); headPath(g); g.fill(); g.restore();
  const px = g.getImageData(0, 0, W, H).data, on = (x, y) => x >= 0 && y >= 0 && x < W && y < H && px[(y * W + x) * 4 + 3] > 110;
  const c = sheet(W * cell, H * cell, 1), o = c.getContext("2d");
  for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) {
    if (!on(x, y)) continue;
    const edge = !on(x - 1, y) || !on(x + 1, y) || !on(x, y - 1) || !on(x, y + 1);
    o.fillStyle = edge ? "#17151f" : y < 9 && x < 32 ? mix(color, "#ffffff", .45) : (x + y) % 2 && x > 38 ? mix(color, "#17151f", .25) : color;
    o.fillRect(x * cell, y * cell, cell, cell);
  }
  for (const x of [26, 36]) { o.fillStyle = "#fff"; o.fillRect(x * cell, 16 * cell, 5 * cell, 6 * cell); o.fillStyle = "#17151f"; o.fillRect((x + (x < 30 ? 2 : 1)) * cell, 18 * cell, 2 * cell, 3 * cell); }
  c.setAttribute("role", "img"); c.setAttribute("aria-label", "A pixel octopus");
  return c;
}
// An icon from its bitmap: "pixel" squares or "cross" stitches.
function icon(id, cell, color, how = "pixel") {
  const rows = ICONS[id].split("|"), c = sheet(12 * cell, 12 * cell), g = c.getContext("2d"), r = rng(id.length);
  g.scale(DPR, DPR); g.lineCap = "round";
  rows.forEach((l, y) => [...l].forEach((ch, x) => {
    if (ch !== "#") return;
    const a = x * cell, b = y * cell;
    if (how === "pixel") { g.fillStyle = color; g.fillRect(a, b, cell + .2, cell + .2); return; }
    g.lineWidth = cell * .36;
    g.strokeStyle = shade(color, -.28 - r() * .1); g.beginPath(); g.moveTo(a + .8, b + .8); g.lineTo(a + cell - .8, b + cell - .8); g.stroke();
    g.strokeStyle = shade(color, r() * .22); g.beginPath(); g.moveTo(a + cell - .8, b + .8); g.lineTo(a + .8, b + cell - .8); g.stroke();
  }));
  c.setAttribute("aria-hidden", "true");
  return c;
}

// Turns an element into a cut piece of cloth with a sewn, fraying edge.
const WEAVE = weave(2.4, 1.15, 21);
function patch(el, seed = 1) {
  const pad = 34, color = el.dataset.cloth || "#d9d5cf", thread = el.dataset.thread || "#eee9e1";
  const w = el.offsetWidth, h = el.offsetHeight, r = rng(seed * 97 + 13);
  if (!w || !h) return;
  const c = sheet(w + pad * 2, h + pad * 2), g = c.getContext("2d"); g.scale(DPR, DPR); g.translate(pad, pad);
  const edge = [], go = (x0, y0, x1, y1) => {
    const n = Math.max(4, Math.round(Math.hypot(x1 - x0, y1 - y0) / 7));
    for (let i = 0; i < n; i++) edge.push([x0 + (x1 - x0) * i / n + (r() - .5) * 1.8, y0 + (y1 - y0) * i / n + (r() - .5) * 1.8]);
  };
  go(0, 0, w, 0); go(w, 0, w, h); go(w, h, 0, h); go(0, h, 0, 0);
  g.beginPath(); edge.forEach((p, i) => i ? g.lineTo(...p) : g.moveTo(...p)); g.closePath();
  g.save(); g.shadowColor = "rgba(0,0,0,.55)"; g.shadowBlur = 22 * DPR; g.shadowOffsetY = 10 * DPR; g.shadowOffsetX = 5 * DPR; g.fillStyle = color; g.fill(); g.restore();
  g.save(); g.clip(); g.fillStyle = g.createPattern(WEAVE, "repeat");
  g.scale(.5, .5); g.fillRect(-20, -20, w * 2 + 40, h * 2 + 40); g.restore();
  // The stitches that hold the edge.
  g.lineCap = "round";
  const side = (x, y, nx, ny, len) => {
    for (let i = 0; i < len; i += 2.1) {
      const px = x + ny * i, py = y + nx * i, inw = 3.5 + r() * 3.5, out = .5 + r() * 2.2;
      g.strokeStyle = shade(thread, -r() * .3); g.globalAlpha = .62 + r() * .38; g.lineWidth = .8 + r() * .6;
      g.beginPath(); g.moveTo(px - nx * out, py - ny * out); g.lineTo(px + nx * inw + ny * (r() - .5) * 2, py + ny * inw + nx * (r() - .5) * 2); g.stroke();
    }
  };
  side(0, 0, 0, 1, w); side(0, 0, 1, 0, h);
  for (let i = 0; i < w; i += 2.1) { g.strokeStyle = shade(thread, -.1 - r() * .35); g.globalAlpha = .62 + r() * .38; g.lineWidth = .8 + r() * .6; g.beginPath(); g.moveTo(i, h + r() * 2.4); g.lineTo(i + (r() - .5) * 2, h - 3.5 - r() * 3); g.stroke(); }
  for (let i = 0; i < h; i += 2.1) { g.strokeStyle = shade(thread, -.1 - r() * .35); g.globalAlpha = .62 + r() * .38; g.lineWidth = .8 + r() * .6; g.beginPath(); g.moveTo(w + r() * 2.4, i); g.lineTo(w - 3.5 - r() * 3, i + (r() - .5) * 2); g.stroke(); }
  // Loose threads, mostly at the corners.
  for (const [x, y] of [[0, 0], [w, 0], [w, h], [0, h], [0, h * r()], [w, h * r()]]) for (let i = 0; i < 3; i++) {
    const a = r() * 6.3, l = 7 + r() * 17;
    g.globalAlpha = .75; g.strokeStyle = shade(thread, -r() * .25); g.lineWidth = .7;
    g.beginPath(); g.moveTo(x, y); g.quadraticCurveTo(x + Math.cos(a) * l, y + Math.sin(a) * l, x + Math.cos(a + 1) * l, y + Math.sin(a + 1) * l); g.stroke();
  }
  c.className = "cloth"; c.setAttribute("aria-hidden", "true"); c.style.left = c.style.top = -pad + "px";
  el.querySelector(":scope > .cloth")?.remove(); el.prepend(c);
}

// A painted backdrop: many strokes that follow a slow current.
function painting(w, h, colors, seed) {
  const c = sheet(w, h, 1), g = c.getContext("2d"), r = rng(seed);
  g.fillStyle = colors[0]; g.fillRect(0, 0, w, h); g.lineCap = "round";
  const n = Math.round(w * h / 95);
  for (let i = 0; i < n; i++) {
    const x = r() * w, y = r() * h, late = i / n;
    const wave = Math.sin(x / w * 5 + seed) * .16 + Math.sin(x / w * 11 + seed * 2) * .05;
    const band = Math.max(0, Math.min(.999, y / h + wave + (r() - .5) * .24));
    const a = Math.cos(x / w * 5 + seed) * .55 + (r() - .5) * .5, l = (30 - late * 18) * (.5 + r());
    g.strokeStyle = shade(colors[Math.floor(band * colors.length)], (r() - .5) * .3); g.globalAlpha = .5 + r() * .4;
    g.lineWidth = (9 - late * 6) * (.5 + r() * .8);
    g.beginPath(); g.moveTo(x, y); g.quadraticCurveTo(x + Math.cos(a) * l / 2, y + Math.sin(a) * l / 2 - 3, x + Math.cos(a) * l, y + Math.sin(a) * l); g.stroke();
  }
  return c;
}
