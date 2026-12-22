// Implements [WEB-DESIGN-MEDIA]. Directs the formal verification film. Each shot
// draws one moment `u` seconds after its cut; world.js draws what is behind it
// and stage.js what is in front. Every editor window plays the real recording.
'use strict';

/** From render.mjs: `{ duration, shots: { id: { start, end, lines } }, clips: { id: { base, frames, marks } }, logo, drop }`. */
const FILM = window.FILM_DATA;
const { shots: SHOTS, clips: CLIPS } = FILM;
window.FILM_DURATION = FILM.duration;
const world = $('world').getContext('2d');
const over = $('over').getContext('2d');
const mark = (clip, label) => CLIPS[clip].marks[label];
/** How far into `id`'s shot film time `t` is. */
const into = (id, t) => t - SHOTS[id].start;

// The parts of the 1600x1000 editor a window can show: `[x, y, width]`.
const VIEW = { all: [0, 36, 1600], code: [455, 36, 1145], menu: [470, 90, 900], picker: [480, 0, 700], proof: [1032, 86, 560], tree: [48, 300, 760] };
const FULL = [210, 74, 1500, 844];
const LEFT = [70, 250, 900, 560];

// ── The floor, through the whole film ────────────────────────────

/** Every moment the floor changes colour, on the film's clock. */
const EVENTS = [
  { at: FILM.drop, colour: INK.green, speed: 13, power: 1.7 },
  { at: FILM.moments.broken, colour: INK.red, speed: 40, power: 1.1 },
  { at: FILM.moments.mended, colour: INK.green, speed: 40, power: 0.9 },
  { at: SHOTS.end.start, colour: INK.green, speed: 15, power: 1.6 },
];
const wavesAt = (t) => EVENTS.map(({ at, colour, speed, power }) => ({ colour, power, radius: t < at ? 0 : (t - at) * speed * (1 + (t - at) * 0.35) }));

function floor(t, eye, options = {}) {
  drawField(world, camera(eye), { t, waves: wavesAt(t), ...options });
}

/** The floor behind a window: low, drifting and quiet. */
const backdrop = (t, alpha = 0.55) => floor(t, { x: Math.sin(t * 0.13) * 5, y: 7, z: -13 + Math.sin(t * 0.09) * 2, yaw: Math.sin(t * 0.07) * 0.12, pitch: 0.2, cy: 420 }, { alpha });

// ── Shots ────────────────────────────────────────────────────────

const TESTS = [
  { i: -4, j: 1, text: '1000, 10% → 900' },
  { i: 3, j: 3, text: '250, 50% → 125' },
  { i: -1, j: 6, text: '500, 100% → 0' },
  { i: 6, j: 8, text: '80, 25% → 60' },
  { i: -8, j: 9, text: '1999, 20% → 1600' },
];

/** The F# function, as text, typed on. */
function code(u, alpha) {
  const node = element('code', () => {
    const block = make('words', 'div', 'code');
    for (const [tag, text] of [['b', 'let '], ['span', 'discounted price percent =\n    price - price * '], ['b', 'min'], ['span', ' percent 100UL / 100UL']]) {
      block.append(Object.assign(document.createElement(tag), { textContent: text }));
    }
    return block;
  });
  Object.assign(node.style, { left: '110px', top: '96px', opacity: alpha * clamp(u * 2), clipPath: `inset(0 ${100 - 100 * clamp(u / 1.4)}% 0 0)` });
}

/** Where the opening camera is, `t` seconds into the film: down among the tests, then up and back from the whole field. */
function opening(t) {
  const rise = tween(t, SHOTS.field.start - 0.2, SHOTS.field.start + 5, 0, 1, ease.inOut);
  const sink = tween(t, SHOTS.sweep.start + 0.4, SHOTS.sweep.end, 0, 1, ease.inOut);
  return { x: -2 + t * 0.1, y: 6.2 + 17 * rise - 14 * sink, z: -12 - 12 * rise + 6 * sink, yaw: 0.03 * Math.sin(t * 0.4), pitch: 0.36 + 0.02 * rise - 0.17 * sink, cy: 540 };
}

function tests(t, alpha) {
  const project = camera(opening(t));
  const start = SHOTS.dots.start + FILM.tests.from;
  [...TESTS.entries()].sort(([, a], [, b]) => b.j - a.j).forEach(([n, test]) => drawTest(world, project, { ...test, p: (t - start - n * FILM.tests.gap) / 0.45, alpha }));
}

const draw = {
  dots(u, t) {
    floor(t, opening(t), { reach: 4 + 46 * ease.out(clamp(u / 3)), alpha: clamp(u) });
    tests(t, 1);
    code(u - 0.2, 1);
    const passed = Math.min(5, Math.max(0, Math.floor((u - FILM.tests.from) / FILM.tests.gap) + 1));
    if (passed > 0) write('passed', `${passed} of 5 tests passed`, { x: 110, y: 960, size: 44, colour: '#49d491' });
  },

  field(u, t) {
    floor(t, opening(t), { reach: 50 + 400 * ease.inOut(clamp(u / 4)), doubt: clamp((u - 2.8) / 1.2) });
    tests(t, 1 - clamp((u - 0.6) / 1.4));
    const digits = 18446744073709551616n;
    const p = ease.inOut(clamp((u - 0.5) / 2.6));
    const count = p >= 1 ? digits : BigInt(Math.round(2 ** (3 + 61 * p) / 1024)) * 1024n + BigInt(Math.floor(hash(Math.floor(u * 30), 3) * 1024));
    if (u > 0.4) write('count', count.toLocaleString('en-US'), { x: 110, y: 110, size: 104, mono: true, alpha: clamp((u - 0.4) * 3) });
    say('prices', 'prices you could charge', u, { t0: 1.2, x: 116, y: 240, size: 54, colour: '#aab4af' });
    say('doubt', 'What if one is wrong?', u, { t0: SHOTS.field.lines[0] + 3.4, x: 110, y: 900, size: 84, colour: '#f0b852' });
  },

  sweep(u, t) {
    const drop = FILM.drop - SHOTS.sweep.start;
    const end = SHOTS.sweep.end - SHOTS.sweep.start;
    const split = drop + 4.1;
    floor(t, opening(t), { doubt: 1 - clamp((u - drop) * 1.5) });
    say('price', 'Every price.', u, { t0: drop + 0.5, t1: split, x: 960, y: 300, size: 190, centre: true });
    say('percent', 'Every percent.', u, { t0: drop + 1.7, t1: split, x: 960, y: 510, size: 190, centre: true, colour: '#49d491' });
    say('title', 'Formal guarantees', u, { t0: split + 0.05, t1: end, x: 960, y: 330, size: 170, centre: true });
    say('langs', 'for F# and C#', u, { t0: split + 0.35, t1: end, x: 960, y: 530, size: 170, centre: true, colour: '#49d491' });
  },

  add(u, t) {
    backdrop(t);
    const arrive = ease.expo(clamp(u / 1.3));
    const at = mark('add', 'Add a Guarantee…') - FILM.cuts.add + u;
    const view = reframe(VIEW.code, VIEW.menu, (u - 1.2) / 1.2);
    return showWindow('main', { clip: CLIPS.add, at, box: FULL, view, turn: [22 * (1 - arrive), -38 * (1 - arrive), 4 * (1 - arrive)], push: [600 * (1 - arrive), 260 * (1 - arrive), -1400 * (1 - arrive)], alpha: clamp(u * 3) });
  },

  choose(u, t) {
    backdrop(t);
    const at = mark('choose', 'Lean 4') - FILM.cuts.choose + u;
    return showWindow('main', { clip: CLIPS.choose, at, box: FULL, view: reframe(VIEW.menu, VIEW.picker, u / 0.9) });
  },

  proved(u, t) {
    backdrop(t);
    const at = mark('choose', 'proved') - 0.6 + u;
    return showWindow('main', { clip: at < CLIPS.choose.length ? CLIPS.choose : CLIPS.proved, at: at < CLIPS.choose.length ? at : at - CLIPS.choose.length, box: FULL, view: reframe(VIEW.code, [985, 86, 615], (u - 0.8) / 1.4) });
  },

  write(u, t) {
    backdrop(t, 0.4);
    const typing = mark('write', 'typing');
    const typed = mark('write', 'typed');
    const fast = (typed - typing) / FILM.cuts.speed;
    const at = u < FILM.cuts.write + fast ? typing + Math.max(0, u - FILM.cuts.write) * FILM.cuts.speed : typed + (u - FILM.cuts.write - fast);
    const build = clamp((u - 1.6) / (fast + FILM.cuts.write - 1));
    rule(t, { sign: 1, build, proved: clamp((t - FILM.moments.proved) / 1.4), broken: 0, alpha: clamp(u - 0.8) });
    say('promise', 'Never above the price.', u, { t0: SHOTS.write.lines[0] + 3.2, x: 1010, y: 90, size: 72 });
    const arrive = ease.inOut(clamp(u / 0.9));
    const box = FULL.map((v, n) => v + (LEFT[n] - v) * arrive);
    return showWindow('main', { clip: CLIPS.write, at, box, view: reframe([985, 86, 615], VIEW.proof, u / 0.9), turn: [0, 9 * arrive, 0], speed: at > typing && at < typed ? FILM.cuts.speed : undefined });
  },

  break(u, t) {
    return wrong(u, t, 'break', mark('break', '+') - FILM.cuts.break + u);
  },

  mend(u, t) {
    return wrong(u, t, 'mend', mark('break', '-') - FILM.cuts.mend + u);
  },

  model(u, t) {
    backdrop(t);
    const window_ = { clip: CLIPS.model, at: Math.min(3.2, u), box: FULL, view: reframe(VIEW.proof, VIEW.code, u / 1.1) };
    if (u > 1.4) link(window_, clamp((u - 1.6) / 0.9));
    say('step', 'Keep the two in step.', u, { t0: SHOTS.model.lines[0] + 5, x: 960, y: 950, size: 72, centre: true });
    return showWindow('main', window_);
  },

  others(u, t) {
    backdrop(t);
    say('same', 'Same two clicks.', u, { t0: 0.3, x: 960, y: 60, size: 92, centre: true });
    return Promise.all(FILM.systems.map(({ name, clip, pick, proved }, n) => {
      const p = ease.expo(clamp((u - 0.25 - n * 0.14) / 1.1));
      const box = [n % 2 ? 980 : 180, n < 2 ? 200 : 620, 760, 390];
      const at = Math.min(proved + 1.5, pick - 0.4 + u);
      const picked = clamp((at - pick - 0.45) / 0.5);
      const view = reframe([500, 0, 620], [1032, 40, 560], picked);
      return showWindow(`system${n}`, { clip: CLIPS[clip], at, box, view, tag: name, turn: [0, (n % 2 ? -60 : 60) * (1 - p), 0], push: [0, 0, -900 * (1 - p)], alpha: clamp(p * 1.6) });
    }));
  },

  explorer(u, t) {
    backdrop(t);
    const arrive = ease.expo(clamp(u / 1.1));
    const at = mark('explorer', 'proof') - FILM.cuts.explorer + u;
    const view = reframe(VIEW.tree, VIEW.all, (u - FILM.cuts.explorer - 0.5) / 1.1);
    return showWindow('main', { clip: CLIPS.explorer, at, box: FULL, view, turn: [0, 32 * (1 - arrive), 0], push: [-500 * (1 - arrive), 0, -900 * (1 - arrive)], alpha: clamp(u * 3) });
  },

  end(u, t) {
    const lift = ease.out(clamp(u / 6));
    floor(t, { x: 0, y: 5 + 16 * lift, z: -14 - 6 * lift, yaw: 0.1 - 0.1 * lift, pitch: 0.3 + 0.12 * lift, cy: 620 }, { alpha: 0.95 });
    const logo = element('logo', () => Object.assign(make('words', 'img', ''), { id: 'logo', src: FILM.logo }));
    const p = ease.back(clamp((u - 0.2) / 0.8));
    Object.assign(logo.style, { top: '170px', opacity: clamp(u * 2), transform: `scale(${p})` });
    say('name', 'SharpLsp', u, { t0: 0.4, x: 960, y: 370, size: 210, centre: true });
    say('free', 'Free. Open source. No lock-in.', u, { t0: 0.9, x: 960, y: 610, size: 70, centre: true, colour: '#d3dcd7' });
    say('go', 'Go and prove something.', u, { t0: SHOTS.end.lines[0] + 2.1, x: 960, y: 730, size: 92, centre: true, colour: '#49d491' });
  },
};

/** The rule and its glass, turning slowly on the right of the frame. */
function rule(t, state) {
  const yaw = 0.5 + 0.14 * Math.sin((t - SHOTS.write.start) * 0.3);
  const up = clamp((1 - state.sign) / 2);
  const [far, pitch] = [17.5 + 3.5 * up, 0.36];
  const eye = { x: -Math.sin(yaw) * far * Math.cos(pitch), y: 1.6 + 1.9 * up + Math.sin(pitch) * far, z: -Math.cos(yaw) * far * Math.cos(pitch), yaw, pitch, fov: 1400, cx: 1450, cy: 610 };
  drawRule(world, camera(eye), state);
}

/** The plus typed and mended: the rule bends through its glass, and back under it. */
function wrong(u, t, shot, at) {
  const { plus, minus, broken, mended } = FILM.moments;
  const shake = 14 * Math.exp(-Math.max(0, t - broken) * 5) * (t > broken && t < broken + 1.5 ? 1 : 0);
  world.save();
  world.translate(Math.sin(t * 91) * shake, Math.cos(t * 77) * shake);
  backdrop(t, 0.4);
  const bent = tween(t, plus + 0.25, broken + 0.5, 0, 1, ease.back) - tween(t, minus + 0.2, mended, 0, 1);
  const age = t < broken ? 0 : t < minus ? t - broken : tween(t, minus, mended + 0.2, Math.min(2.2, minus - broken), 0);
  rule(t, { sign: 1 - 2 * bent, build: 1, proved: 1, broken: age, alpha: 1 });
  world.restore();
  if (shot === 'break') say('over', 'Now it can cost more.', t, { t0: broken + 0.3, x: 1010, y: 90, size: 72, colour: '#f46054' });
  else say('back', 'Proved again.', t, { t0: mended, x: 1010, y: 90, size: 72, colour: '#49d491' });
  return showWindow('main', { clip: CLIPS.break, at, box: LEFT, view: VIEW.proof, turn: [0, 9, 0], push: [shake, -shake, 0] });
}

/** A line from the F# rule to the copy of it in the proof, drawn on by `p`. */
function link(window_, p) {
  const [from, to] = [inWindow(window_, 700, 252), inWindow(window_, 1240, 212)];
  const dip = 230;
  over.strokeStyle = rgba(INK.green);
  over.lineWidth = 6;
  over.lineCap = 'round';
  over.beginPath();
  for (let n = 0; n <= 60 * ease.inOut(p); n++) {
    const k = n / 60;
    const x = from.x + (to.x - from.x) * k;
    const y = from.y + (to.y - from.y) * k + dip * 4 * k * (1 - k);
    if (n) over.lineTo(x, y);
    else over.moveTo(x, y);
  }
  over.stroke();
  for (const [end, shown] of [[from, p * 5], [to, (p - 0.9) * 10]]) dot(over, end, 11 * clamp(shown), rgba(INK.green));
}

window.renderFrame = async (t) => {
  beginFrame();
  world.clearRect(0, 0, W, H);
  over.clearRect(0, 0, W, H);
  const id = Object.keys(SHOTS).findLast((shot) => t >= SHOTS[shot].start);
  await draw[id](into(id, t), t);
  endFrame();
};
