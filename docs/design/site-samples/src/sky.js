// The two outdoor pictures of the page, drawn here so that no picture file of
// anyone else is needed: clouds for the sky, and a meadow for the wallpaper.

/** Smooth noise that repeats after `px` cells across, from 0 to 1. */
function field(seed) {
  const r = rng(seed), p = new Float32Array(65536).map(() => r());
  const at = (x, y, px) => { let k = Math.imul((((x % px) + px) % px) + 1, 374761393) ^ Math.imul((y & 1023) + 1, 668265263); k = Math.imul(k ^ (k >>> 13), 1274126177); return p[(k ^ (k >>> 16)) & 65535]; };
  const s = t => t * t * t * (t * (t * 6 - 15) + 10);
  return (x, y, px) => {
    const i = Math.floor(x), j = Math.floor(y), u = s(x - i), v = s(y - j);
    const a = at(i, j, px), b = at(i + 1, j, px), c = at(i, j + 1, px), d = at(i + 1, j + 1, px);
    return a + (b - a) * u + (c - a) * v + (a - b - c + d) * u * v;
  };
}

/** Clouds on nothing, white, that repeat sideways. `much` is from 0 to 1. */
function clouds(w, h, seed, { across = 5, much = .5, soft = .2, flat = 1.35 } = {}) {
  const c = document.createElement("canvas"); c.width = w; c.height = h;
  const g = c.getContext("2d"), im = g.createImageData(w, h), d = im.data, n = field(seed), k = across / w;
  const sum = (x, y, oct, px) => { let v = 0, a = .5, t = 0; for (let o = 0; o < oct; o++) { v += a * n(x, y, px); t += a; x *= 2; y *= 2; px *= 2; a *= .53; } return v / t; };
  for (let y = 0, q = 0; y < h; y++) for (let x = 0; x < w; x++, q += 4) {
    const X = x * k, Y = y * k * flat, bend = sum(X + 7, Y + 3, 3, across) - .5;
    const v = sum(X + bend * .9, Y + bend * .7 + 20, 7, across);
    const edge = 1 - much * .62, a = Math.min(1, Math.max(0, (v - edge + .12) / soft)), e = a * a * (3 - 2 * a);
    // Thick parts are a little grey below, as real ones are.
    const lit = 255 - 26 * Math.max(0, sum(X, Y - .16, 4, across) - .46) * 2.4 * e;
    d[q] = lit; d[q + 1] = Math.min(255, lit + 3); d[q + 2] = Math.min(255, lit + 7); d[q + 3] = e * 238;
  }
  g.putImageData(im, 0, 0); return c;
}

/** A green hill under a summer sky. */
function meadow(w, h) {
  const c = document.createElement("canvas"); c.width = w; c.height = h;
  const g = c.getContext("2d"), r = rng(31), n = field(8);
  const sky = g.createLinearGradient(0, 0, 0, h * .62); sky.addColorStop(0, "#2560b8"); sky.addColorStop(.55, "#5e9be4"); sky.addColorStop(1, "#c4dff5");
  g.fillStyle = sky; g.fillRect(0, 0, w, h);
  g.drawImage(clouds(w, Math.round(h * .62), 77, { across: 4, much: .62, soft: .24, flat: 1.9 }), 0, 0);
  const hill = x => h * (.56 - .1 * Math.sin((x / w) * 2.5 + .35) + .012 * Math.sin(x / w * 9));
  const back = x => h * (.55 - .05 * Math.sin((x / w) * 4 + 3.4));
  const land = (f, a, b) => { const l = g.createLinearGradient(0, h * .42, 0, h); l.addColorStop(0, a); l.addColorStop(1, b); g.fillStyle = l; g.beginPath(); g.moveTo(0, h); for (let x = 0; x <= w; x += 4) g.lineTo(x, f(x)); g.lineTo(w, h); g.fill(); };
  land(back, "#6f9f4a", "#4d8130"); land(hill, "#86b93c", "#3c7414");
  // Blades of grass: finer far away, longer near.
  for (let i = 0; i < w * h / 15; i++) {
    const x = r() * w, t = Math.pow(r(), .8), y0 = hill(x), y = y0 + (h - y0) * t + 1, shadeAt = n(x / w * 7, t * 6, 7), len = 1.6 + t * h * .028;
    g.strokeStyle = `hsla(${82 + shadeAt * 9 + r() * 9}, ${54 + r() * 16}%, ${27 + shadeAt * 13 + r() * 14 - t * 7}%, .6)`;
    g.lineWidth = .7 + t * 1.1; g.beginPath(); g.moveTo(x, y); g.quadraticCurveTo(x + (r() - .5) * len * .5, y - len * .6, x + (r() - .3) * len * .8, y - len); g.stroke();
  }
  const sun = g.createRadialGradient(w * .7, h * .3, 0, w * .7, h * .3, w * .6); sun.addColorStop(0, "#fff6c838"); sun.addColorStop(1, "#fff6c800"); g.fillStyle = sun; g.fillRect(0, 0, w, h);
  return c;
}
