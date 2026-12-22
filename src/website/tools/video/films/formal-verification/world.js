// Implements [WEB-DESIGN-MEDIA]. The world the formal verification film happens in,
// drawn on one canvas, every frame a pure function of what it is given:
//
//   field    a floor of dots, one for each price and percent. Waves recolour it.
//   surface  the real discount rule as a surface: price - price * percent / 100,
//            or with a plus when `sign` is -1. Nothing about its shape is posed.
//   ceiling  the price itself, as glass. The rule promises to stay under it.
'use strict';

const W = 1920;
const H = 1080;
const INK = { idle: [122, 142, 132], green: [73, 212, 145], red: [244, 96, 84], amber: [240, 184, 82], glass: [190, 214, 228], light: [226, 255, 240] };
const rgba = ([r, g, b], a = 1) => `rgba(${r | 0},${g | 0},${b | 0},${a})`;
const blend = (from, to, p) => from.map((v, i) => v + (to[i] - v) * p);
/** A steady pseudo-random number in [0, 1) for a pair of integers. */
const hash = (i, j) => {
  const v = Math.sin(i * 127.1 + j * 311.7) * 43758.5453;
  return v - Math.floor(v);
};

/** A camera at (x, y, z), turned by `yaw` and tipped down by `pitch`; returns a projector to `{ x, y, s, d }`, or null behind it. */
function camera({ x, y, z, yaw = 0, pitch = 0, fov = 1500, cx = W / 2, cy = H / 2 }) {
  const [sy, cyaw, sp, cp] = [Math.sin(yaw), Math.cos(yaw), Math.sin(pitch), Math.cos(pitch)];
  return (px, py, pz) => {
    const [dx, dy, dz] = [px - x, py - y, pz - z];
    const rx = dx * cyaw - dz * sy;
    const rz = dx * sy + dz * cyaw;
    const d = rz * cp - dy * sp;
    if (d < 0.3) return null;
    const s = fov / d;
    return { x: cx + rx * s, y: cy - (dy * cp + rz * sp) * s, s, d };
  };
}

// ── The field ────────────────────────────────────────────────────

const FIELD = { half: 105, deep: 150, crest: 2.6, width: 3.4 };

/** A dot's colour and lift: the last wave to have passed it, and how near a wave's crest it is. */
function waved(distance, waves, base) {
  let colour = base;
  let lift = 0;
  let heat = 0;
  for (const wave of waves) {
    if (wave.radius <= 0) continue;
    const passed = clamp((wave.radius - distance) / 2 + 0.5);
    colour = blend(colour, wave.colour, passed);
    const crest = Math.exp(-(((distance - wave.radius) / FIELD.width) ** 2)) * wave.power;
    colour = blend(colour, INK.light, crest * 0.75 * passed);
    lift += crest * FIELD.crest;
    heat = Math.max(heat, crest, passed * 0.45);
  }
  return { colour, lift, heat };
}

function dot(ctx, at, size, style) {
  ctx.fillStyle = style;
  if (size < 1.6) return ctx.fillRect(at.x - size, at.y - size, size * 2, size * 2);
  ctx.beginPath();
  ctx.arc(at.x, at.y, size, 0, 7);
  return ctx.fill();
}

/** What a lifted dot stands on: the wave reads as a wall of light, not as loose dots. */
function stalk(ctx, foot, head, style) {
  ctx.strokeStyle = style;
  ctx.lineWidth = Math.max(1, head.s * 0.035);
  ctx.beginPath();
  ctx.moveTo(foot.x, foot.y);
  ctx.lineTo(head.x, head.y);
  ctx.stroke();
}

function ring(ctx, at, radius, style) {
  ctx.strokeStyle = style;
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  ctx.ellipse(at.x, at.y, radius, radius * 0.45, 0, 0, 7);
  ctx.stroke();
}

/** One dot per price and percent, to the horizon. `doubt` in [0, 1] lights random ones amber. */
function drawField(ctx, project, { t, waves = [], reach = 1e9, doubt = 0, alpha = 1 }) {
  for (let j = FIELD.deep; j >= -14; j--) {
    for (let i = -FIELD.half; i <= FIELD.half; i++) {
      const distance = Math.hypot(i, j);
      const shown = clamp((reach - distance) / 4);
      const at = shown > 0 && project(i, 0, j);
      if (!at || at.x < -20 || at.x > W + 20 || at.y > H + 60) continue;
      const { colour, lift, heat } = waved(distance, waves, INK.idle);
      const up = lift > 0.02 ? project(i, lift, j) : at;
      const flicker = doubt > 0 && hash(i, j) > 0.988 ? doubt * (0.5 + 0.5 * Math.sin(t * 5 + hash(j, i) * 40)) : 0;
      const fog = Math.min(1, 48 / at.d) * clamp((FIELD.deep - j) / 70) * clamp((FIELD.half - Math.abs(i)) / 25);
      const tone = flicker > 0 ? blend(colour, INK.amber, flicker) : colour;
      const strength = alpha * shown * Math.max(fog, flicker * 0.9) * (0.6 + 0.4 * heat);
      if (lift > 0.25) stalk(ctx, at, up, rgba(tone, strength * 0.4 * Math.min(1, lift / 2)));
      dot(ctx, up, Math.max(1, up.s * (0.05 + 0.05 * heat + 0.12 * flicker)), rgba(tone, strength));
      if (flicker > 0.3) ring(ctx, at, up.s * 0.75 * flicker, rgba(INK.amber, (alpha * flicker) / 2));
    }
  }
}

/** A test: one dot that passed, with what was checked written over it. `p` runs from 0 to 1 as it lands. */
function drawTest(ctx, project, { i, j, text, p, alpha = 1 }) {
  if (p <= 0) return;
  const at = project(i, 0, j);
  const top = project(i, 1.15 * ease.back(clamp(p)), j);
  if (!at || !top) return;
  ctx.globalAlpha = alpha * clamp(p * 3);
  ctx.strokeStyle = rgba(INK.green, 0.8);
  ctx.lineWidth = 2;
  ctx.beginPath();
  ctx.moveTo(at.x, at.y);
  ctx.lineTo(top.x, top.y);
  ctx.stroke();
  dot(ctx, at, at.s * 0.13, rgba(INK.green));
  ctx.beginPath();
  ctx.ellipse(at.x, at.y, at.s * 0.7 * ease.out(clamp(p)), at.s * 0.28 * ease.out(clamp(p)), 0, 0, 7);
  ctx.strokeStyle = rgba(INK.green, 1 - clamp(p) * 0.65);
  ctx.stroke();
  chip(ctx, top, text, Math.min(30, top.s * 0.27));
  ctx.globalAlpha = 1;
}

/** `text` in a bordered label whose foot stands on `at`. */
function chip(ctx, at, text, size) {
  ctx.font = `600 ${size}px "SF Mono", Menlo, monospace`;
  const width = ctx.measureText(text).width + size * 1.4;
  ctx.beginPath();
  ctx.roundRect(at.x - width / 2, at.y - size * 2, width, size * 2, size * 0.5);
  ctx.fillStyle = '#131f19';
  ctx.fill();
  ctx.strokeStyle = rgba(INK.green, 0.7);
  ctx.stroke();
  ctx.fillStyle = '#e8f4ee';
  ctx.fillText(text, at.x - width / 2 + size * 0.7, at.y - size * 0.68);
}

// ── The rule as a surface, under the price as glass ──────────────

const SPAN = 8;
const TALL = 3.6;
const CELLS = 26;
const PANES = 9;
const place = (p, q, value) => [(p - 0.5) * SPAN, value * TALL, (0.5 - q) * SPAN];
/** What the rule charges for price `p` at percent `q`, both from 0 to 1. `sign` is 1 for minus and -1 for plus. */
const charged = (p, q, sign) => p - sign * p * q;

function polygon(ctx, points, fill, stroke) {
  if (points.some((point) => !point)) return;
  ctx.beginPath();
  points.forEach((point, n) => (n ? ctx.lineTo(point.x, point.y) : ctx.moveTo(point.x, point.y)));
  ctx.closePath();
  if (fill) {
    ctx.fillStyle = fill;
    ctx.fill();
  }
  if (stroke) {
    ctx.strokeStyle = stroke;
    ctx.stroke();
  }
}

/** The surface's cells, far to near: built up to `build`, coloured up to `proved`, red where it is over the price. */
function drawSurface(ctx, project, { sign, build, proved, alpha }) {
  const cells = [];
  for (let a = 0; a < CELLS; a++) {
    for (let b = 0; b < CELLS; b++) {
      const grown = ease.back(clamp((build * 1.5 - (a + b) / (2 * CELLS)) * 3), 0.8);
      if (grown <= 0) continue;
      const corner = (x, y) => project(...place(x / CELLS, y / CELLS, charged(x / CELLS, y / CELLS, sign) * grown));
      const points = [corner(a, b), corner(a + 1, b), corner(a + 1, b + 1), corner(a, b + 1)];
      if (points.every(Boolean)) cells.push({ a, b, points, d: points.reduce((sum, { d }) => sum + d, 0) });
    }
  }
  ctx.lineWidth = 1;
  for (const { a, b, points } of cells.sort((left, right) => right.d - left.d)) {
    const over = sign < 0 ? clamp(-sign * 2.5) : 0;
    const lit = clamp((proved * 1.6 - (a + b) / (2 * CELLS)) * 4);
    const crest = lit > 0 && lit < 1 ? 0.5 : 0;
    const tone = blend(blend([58, 74, 67], INK.green, lit), INK.red, over);
    const shade = 0.42 + 0.5 * (b / CELLS) * (over ? 0.8 : 1) + ((a + b) % 2) * 0.035 + crest;
    polygon(ctx, points, rgba(tone.map((v) => Math.min(255, v * shade)), alpha), rgba(tone, alpha * 0.55));
  }
}

/** Where a pane's corner is `age` seconds after it broke: thrown up, turning, falling. */
function thrown([x, y, z], [mx, my, mz], a, b, age) {
  const spin = age * (2 + 5 * hash(a, b)) * (hash(b, a) > 0.5 ? 1 : -1);
  const [dx, dy, dz] = [x - mx, y - my, z - mz];
  const [s, c] = [Math.sin(spin), Math.cos(spin)];
  const up = (4.5 + 5 * hash(a + 9, b)) * age - 7.5 * age * age;
  return [mx + dx * c - dy * s + (hash(a, b + 5) - 0.5) * 7 * age, my + dx * s + dy * c + up, mz + dz * c + (hash(a + 3, b + 7) - 0.4) * -5 * age];
}

/** The glass: whole at `broken` 0, and that many seconds into its fall above it. The dear end breaks first. */
function drawCeiling(ctx, project, { broken, alpha, build }) {
  ctx.lineWidth = 1.6;
  for (let b = PANES - 1; b >= 0; b--) {
    for (let a = 0; a < PANES; a++) {
      const p = (n) => n / PANES;
      const age = Math.max(0, broken - 0.55 * (1 - p(a) * p(b)));
      const middle = place(p(a + 0.5), p(b + 0.5), p(a + 0.5));
      const corners = [[a, b], [a + 1, b], [a + 1, b + 1], [a, b + 1]].map(([x, y]) => thrown(place(p(x), p(y), p(x)), middle, a, b, age));
      const shown = alpha * clamp(build * 3 - (a + b) / PANES) * clamp(1.6 - age);
      if (shown > 0.01) polygon(ctx, corners.map((corner) => project(...corner)), rgba(INK.glass, shown * (0.13 + 0.08 * hash(a, b))), rgba(INK.glass, shown * 0.65));
    }
  }
}

function drawAxis(ctx, project, from, to, text, alpha) {
  const [start, end] = [project(...from), project(...to)];
  if (!start || !end) return;
  ctx.strokeStyle = rgba(INK.glass, 0.45 * alpha);
  ctx.lineWidth = 2;
  ctx.beginPath();
  ctx.moveTo(start.x, start.y);
  ctx.lineTo(end.x, end.y);
  ctx.stroke();
  ctx.save();
  ctx.translate((start.x + end.x) / 2, (start.y + end.y) / 2);
  const angle = Math.atan2(end.y - start.y, end.x - start.x);
  ctx.rotate(Math.abs(angle) > Math.PI / 2 ? angle + Math.PI : angle);
  ctx.font = '600 24px system-ui, sans-serif';
  ctx.textAlign = 'center';
  ctx.fillStyle = rgba([200, 214, 207], alpha);
  ctx.fillText(text, 0, 38);
  ctx.restore();
}

/** A word `drop` pixels below the part of the drawing it names. */
function note(ctx, at, text, colour, alpha, drop = 0) {
  if (!at || alpha <= 0) return;
  ctx.font = '700 34px system-ui, sans-serif';
  ctx.textAlign = 'center';
  ctx.fillStyle = rgba(colour, alpha);
  ctx.fillText(text, at.x, at.y + drop);
  ctx.textAlign = 'left';
}

/** The rule under its ceiling, on its axes. A broken rule is over the glass, so it is drawn last. */
function drawRule(ctx, project, { sign, build, proved, broken, alpha }) {
  if (alpha <= 0) return;
  drawAxis(ctx, project, place(0, 0, 0).map((v, n) => (n === 2 ? v + 0.4 : v)), place(1, 0, 0).map((v, n) => (n === 2 ? v + 0.4 : v)), 'price', alpha);
  drawAxis(ctx, project, place(1, 0, 0).map((v, n) => (n === 0 ? v + 0.4 : v)), place(1, 1, 0).map((v, n) => (n === 0 ? v + 0.4 : v)), 'percent off', alpha);
  const layers = [() => drawSurface(ctx, project, { sign, build, proved, alpha }), () => drawCeiling(ctx, project, { broken, alpha, build })];
  for (const draw of sign < 0 ? layers.reverse() : layers) draw();
  note(ctx, project(...place(1, 0.06, 1.05)), 'the price', INK.glass, alpha * clamp(build * 3 - 1.6) * clamp(sign * 2));
  const paid = alpha * clamp(proved * 3 - 1);
  note(ctx, project(...place(0.6, 1, 0)), 'what you pay', INK.green, paid * clamp(sign * 4 - 3), 62);
  note(ctx, project(...place(1, 1, charged(1, 1, sign))), 'what you pay', INK.red, paid * clamp(-sign * 4 - 3), -26);
}
