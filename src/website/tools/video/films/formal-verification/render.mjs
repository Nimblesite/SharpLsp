// Implements [WEB-DESIGN-MEDIA]. Times the formal verification film from its
// recordings and its speech, then steps film.html through it. Each shot is as
// long as its footage needs, and holds until its line is spoken.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { duration, poster, publishStills } from '../../kit/encode.mjs';
import { explode, previewFrames, renderMaster } from '../../kit/frames.mjs';
import { narrated } from '../../kit/publish.mjs';
import { startsOf, timed } from '../../kit/sound/soundtrack.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const HTML = path.join(here, 'film.html');
const LOGO = pathToFileURL(path.resolve(here, '../../../../src/assets/images/sharplsp-logo.svg')).href;
const NAME = 'formal-verification';
const script = JSON.parse(fs.readFileSync(path.join(here, 'narration.json'), 'utf8'));

/** Seconds each shot shows before the click or keystroke it is about, and how fast the typing plays. */
const CUTS = { add: 3.4, choose: 4.4, write: 1.4, speed: 2, break: 3.4, mend: 1.2, explorer: 2.6 };
const TESTS = { from: 2.4, gap: 0.42 };
/** Spoken words a second, for a draft timed without speaking. */
const DRAFT_RATE = 2.9;

/** `clip`'s recording as numbered frames, its length, and when each moment it logged happened. */
function footage(out, clip) {
  const video = path.join(out, 'clips', `${clip}.mp4`);
  const dir = path.join(out, 'film', clip);
  const frames = fs.existsSync(dir) ? fs.readdirSync(dir).length : explode(video, dir, 'scale=2400:-2:flags=lanczos');
  const cues = JSON.parse(fs.readFileSync(path.join(out, 'clips', `${clip}.cues.json`), 'utf8'));
  return { base: pathToFileURL(dir).href, frames, length: duration(video), marks: Object.fromEntries(cues.map(({ label, t }) => [label, t])) };
}

/** Seconds from each shot's cut to the moments its recording reaches. */
function reached({ write, break: broken }) {
  const { typing, typed } = write.marks;
  return {
    proved: CUTS.write + (typed - typing) / CUTS.speed + write.marks.Proved - typed,
    plus: CUTS.break,
    broken: CUTS.break + broken.marks.Failed - broken.marks['+'],
    minus: CUTS.mend,
    mended: CUTS.mend + broken.marks.Proved - broken.marks['-'],
  };
}

/** The film's shots in order: the least each lasts, and the sounds it strikes. */
function shotList(at) {
  const ticks = [0, 1, 2, 3, 4].map((n) => ({ at: TESTS.from + n * TESTS.gap, kind: 'tick' }));
  const swing = { at: 0, kind: 'swing' };
  const shot = (clip, length, ...sounds) => ({ clip, length, sounds });
  return [
    shot('dots', 5.4, ...ticks),
    shot('field', 6.6),
    shot('sweep', 9.6),
    shot('add', CUTS.add + 0.7, swing),
    shot('choose', CUTS.choose + 0.6),
    shot('proved', 4.4, { at: 0.6, kind: 'proved' }),
    shot('write', at.proved + 2.4, swing, { at: at.proved, kind: 'proved' }),
    shot('break', at.broken + 3.2, { at: at.broken, kind: 'shatter' }),
    shot('mend', at.mended + 2, { at: at.mended, kind: 'proved' }),
    shot('model', 7),
    shot('others', 7.5, swing),
    shot('explorer', CUTS.explorer + 3.4, swing),
    shot('end', 6),
  ];
}

/** Each system's window: the recording it was added in, and when it was picked and proved there. */
function systems(clips) {
  const added = (name) => ({ name, clip: 'others', pick: clips.others.marks[name], proved: clips.others.marks[`${name} proved`] });
  return [{ name: 'Lean 4', clip: 'choose', pick: clips.choose.marks['Lean 4'], proved: clips.choose.marks.proved }, ...['LeanTesting', 'Muro', 'Osprey'].map(added)];
}

/** What film.js reads, once `film` is timed. */
function filmData(clips, at, film) {
  const starts = startsOf(film);
  const shots = Object.fromEntries(
    film.shots.map((shot) => {
      const start = starts[shot.clip];
      const lines = film.lines.filter((line) => line.scene === shot.clip).map((line) => line.start - start);
      return [shot.clip, { start, end: start + shot.length + shot.hold, lines }];
    }),
  );
  const shotOf = { proved: 'write', plus: 'break', broken: 'break', minus: 'mend', mended: 'mend' };
  const moments = Object.fromEntries(Object.entries(at).map(([moment, seconds]) => [moment, starts[shotOf[moment]] + seconds]));
  return { duration: film.duration, drop: film.drop, shots, moments, clips, cuts: CUTS, tests: TESTS, systems: systems(clips), logo: LOGO };
}

function plan(out) {
  const clips = Object.fromEntries(['add', 'choose', 'proved', 'write', 'break', 'model', 'others', 'explorer'].map((clip) => [clip, footage(out, clip)]));
  const at = reached(clips);
  return { shots: shotList(at), data: (film) => filmData(clips, at, film) };
}

/** Stills at `times`, timed from the script's word counts instead of its speech, into `<out>/preview`. */
export async function preview(out, times) {
  const { shots, data } = plan(out);
  const takes = script.lines.map((line) => ({ ...line, length: line.en.split(' ').length / DRAFT_RATE }));
  return previewFrames(HTML, 'FILM_DATA', data(timed(script, shots, takes)), times, path.join(out, 'preview'));
}

/** Speak, render and publish the film; resolves to its length. */
export async function publish(out) {
  const { shots, data } = plan(out);
  const master = path.join(out, `${NAME}-master.mp4`);
  let posterAt = 0;
  const length = await narrated(NAME, script, shots, async (film) => {
    const film_ = data(film);
    posterAt = film_.moments.broken + 0.75;
    await renderMaster(HTML, 'FILM_DATA', film_, master);
    return master;
  });
  poster(master, posterAt, NAME);
  publishStills(path.join(out, 'stills'), 'docs');
  return length;
}
