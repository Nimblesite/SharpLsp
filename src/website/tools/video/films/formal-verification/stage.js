// Implements [WEB-DESIGN-MEDIA]. What stands in front of the film's world: windows
// playing the real footage, big type, and lines drawn over both. An element is
// made the first time a frame asks for it and hidden in any frame that does not.
'use strict';

const FOOTAGE = { width: 1600, height: 1000 };
const made = new Map();
let asked = new Set();

function element(key, make) {
  if (!made.has(key)) made.set(key, make());
  asked.add(key);
  const node = made.get(key);
  node.style.display = '';
  return node;
}

/** Start a frame: nothing is asked for yet. */
const beginFrame = () => {
  asked = new Set();
};
/** End it: whatever was not asked for is hidden. */
const endFrame = () => made.forEach((node, key) => asked.has(key) || (node.style.display = 'none'));

function make(parent, tag, className) {
  const node = document.createElement(tag);
  node.className = className;
  $(parent).append(node);
  return node;
}

// ── Footage ──────────────────────────────────────────────────────

const loaded = new WeakMap();

/** Show the frame of `clip` at `at` seconds, held at either end; resolves once it is decoded. */
function setFootage(image, { base, frames }, at) {
  const index = Math.min(frames, Math.max(1, Math.round(at * FPS) + 1));
  const src = `${base}/${String(index).padStart(5, '0')}.jpg`;
  if (loaded.get(image) === src) return undefined;
  loaded.set(image, src);
  image.src = src;
  return image.decode();
}

/** Between two framings of the footage, `[x, y, width]` in the editor's own pixels. */
const reframe = (from, to, p) => from.map((v, n) => v + (to[n] - v) * ease.inOut(clamp(p)));

/**
 * A window on `clip` at `at` seconds: placed at `box` `[x, y, w, h]`, showing the part of the editor
 * `view` `[x, y, width]` names, turned in space by `turn` `[x, y, z]` degrees and moved by `push`.
 */
function showWindow(key, { clip, at, box, view, turn = [0, 0, 0], push = [0, 0, 0], alpha = 1, speed, tag }) {
  if (alpha <= 0) return undefined;
  const node = element(key, () => {
    const frame = make('stage', 'div', 'window');
    frame.append(new Image(), Object.assign(document.createElement('div'), { className: 'speed' }), Object.assign(document.createElement('div'), { className: 'tag' }));
    return frame;
  });
  const [image, badge, label] = node.children;
  const [x, y, w, h] = box;
  Object.assign(node.style, {
    left: `${x}px`, top: `${y}px`, width: `${w}px`, height: `${h}px`, opacity: alpha,
    transform: `translate3d(${push.map((v) => `${v}px`).join(',')}) rotateX(${turn[0]}deg) rotateY(${turn[1]}deg) rotateZ(${turn[2]}deg)`,
  });
  const scale = w / view[2];
  Object.assign(image.style, { width: `${FOOTAGE.width}px`, height: `${FOOTAGE.height}px`, transform: `scale(${scale}) translate(${-view[0]}px, ${-view[1]}px)` });
  badge.style.display = speed ? '' : 'none';
  badge.textContent = `${speed}×`;
  label.style.display = tag ? '' : 'none';
  label.textContent = tag ?? '';
  return setFootage(image, clip, at);
}

/** Where the editor's pixel (x, y) is on screen, in a window that is not turned. */
const inWindow = ({ box, view }, x, y) => ({ x: box[0] + ((x - view[0]) * box[2]) / view[2], y: box[1] + ((y - view[1]) * box[2]) / view[2] });

// ── Type ─────────────────────────────────────────────────────────

/** `text` in big type: each word rises into place from `t0`, `gap` apart, and it all leaves by `t1`. */
function say(key, text, t, { t0, t1 = 1e9, x, y, size, colour = '#f1f4f2', gap = 0.09, centre = false }) {
  if (t < t0 || t > t1) return;
  const node = element(`say:${key}`, () => {
    const line = make('words', 'div', 'line');
    line.append(...text.split(' ').map((word) => Object.assign(document.createElement('span'), { textContent: `${word}\u00a0` })));
    return line;
  });
  const leaving = tween(t, t1 - 0.35, t1, 0, 1, ease.inOut);
  Object.assign(node.style, { left: `${x}px`, top: `${y}px`, fontSize: `${size}px`, color: colour, transform: centre ? 'translateX(-50%)' : '', opacity: 1 - leaving });
  [...node.children].forEach((word, n) => {
    const p = clamp((t - t0 - n * gap) / 0.6);
    Object.assign(word.style, { opacity: clamp(p * 2), transform: `translateY(${(1 - ease.expo(p)) * size * 0.7 - leaving * size * 0.3}px) rotate(${(1 - ease.expo(p)) * 5}deg)` });
  });
}

/** A changing number or label: no animation of its own. */
function write(key, text, { x, y, size, colour = '#f1f4f2', alpha = 1, mono = false }) {
  const node = element(`write:${key}`, () => make('words', 'div', 'line'));
  node.textContent = text;
  Object.assign(node.style, { left: `${x}px`, top: `${y}px`, fontSize: `${size}px`, color: colour, opacity: alpha, fontFamily: mono ? '"SF Mono", Menlo, monospace' : '' });
}
