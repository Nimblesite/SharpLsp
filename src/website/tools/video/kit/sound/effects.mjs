// Implements [WEB-DESIGN-MEDIA]. The sounds a film strikes on a moment of its
// picture, synthesised from code like its score: nothing is sampled. They sit
// beside the voice and never duck.
import { event, render } from './drive.mjs';
import { noise, rate } from './score.mjs';

const tau = 2 * Math.PI;
const tone = (frequency, decay) => (age) => Math.sin(tau * frequency * age) * Math.exp(-age / decay) * Math.min(1, age / 0.002);
/** Noise held for `hold` samples at a time, which darkens it. */
const dark = (hold, seed, shape) => (age, index) => noise(Math.floor(index / hold), seed) * shape(age);
const thump = (age) => Math.sin(tau * (34 * age + 9 * (1 - Math.exp(-age / 0.07)))) * Math.exp(-age / 0.55);

/** Glass: a crack, then shards ringing at their own pitches as they land. */
const shards = Array.from({ length: 26 }, (_, n) => {
  const chance = (seed) => Math.abs(noise(n + 1, seed));
  return event(0.02 + 0.9 * chance(1) ** 2, 0.6, 0.05 + 0.05 * chance(2), tone(1900 + 5200 * chance(3), 0.05 + 0.12 * chance(4)), noise(n + 1, 5) * 0.8);
});

/** Each kind of sound, as events from the moment it is struck. */
const KINDS = {
  tick: [event(0, 0.2, 0.16, tone(1760, 0.03)), event(0, 0.3, 0.07, tone(880, 0.08))],
  proved: [event(0, 2, 0.13, tone(1318.5, 0.4), -0.2), event(0.09, 2.2, 0.13, tone(1975.5, 0.55), 0.2)],
  drop: [event(-1.5, 1.5, 0.12, dark(5, 21, (age) => (age / 1.5) ** 3)), event(0, 2.4, 0.75, thump), event(0, 1.6, 0.1, dark(3, 22, (age) => Math.exp(-age / 0.35)))],
  swing: [event(0, 0.7, 0.09, dark(7, 23, (age) => Math.sin((Math.PI * age) / 0.7) ** 2))],
  shatter: [event(0, 2, 0.6, thump), event(0, 0.5, 0.22, dark(2, 24, (age) => Math.exp(-age / 0.09))), ...shards],
};

/** The stereo effects of `sounds`, `{ at, kind }` in seconds, for a film `duration` seconds long. */
export const effects = (sounds, duration) =>
  render(sounds.flatMap(({ at, kind }) => KINDS[kind].map((item) => ({ ...item, time: at + item.time }))), Math.round(duration * rate));
