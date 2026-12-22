// Implements [WEB-DESIGN-MEDIA] and shows [VERIFY-UI-WIZARD]. The Formal
// Verification page's stills: a guarantee added to an F# function, the rule
// proved, then the rule broken. No clips, only clean frames of the real editor.
//
//   node src/website/tools/video/film.mjs guarantee-stills
import { snap } from '../../kit/camera.mjs';
import { clickOn } from '../../kit/code.mjs';
import { pickMenu } from '../../kit/acts/explorer.mjs';
import { LANGUAGE } from '../../kit/acts/language.mjs';
import { GUARANTEES } from '../../kit/set.mjs';
import { sleep } from '../../kit/workbench.mjs';
import { DISCOUNTED, RULE, contextMenu, counted, ready, sign, systemRow, verdict } from '../formal-verification/shoot.mjs';

async function menu(shot) {
  await clickOn(shot.page, DISCOUNTED);
  await contextMenu(shot.page, DISCOUNTED);
  await shot.page.locator('.monaco-menu .action-label', { hasText: 'Add a Guarantee…' }).first().hover();
  await snap(shot, 'guarantee-menu', { hovering: true });
}

async function systems(shot) {
  await pickMenu(shot.page, shot.set.cues, 'Add a Guarantee…');
  await systemRow(shot.page, 'Lean 4').waitFor();
  await snap(shot, 'guarantee-systems');
}

async function proved(shot) {
  const { page } = shot;
  await systemRow(page, 'Lean 4').locator('.label-name').first().click();
  await counted(page, '1 proved');
  await clickOn(page, { line: 5, word: 'keep' });
  await page.keyboard.press('ControlOrMeta+A');
  await page.keyboard.type(RULE);
  await page.keyboard.press('ControlOrMeta+S');
  await page.locator('.monaco-list-row', { hasText: 'No discount ever raises a price' }).first().waitFor({ timeout: 45_000 });
  await counted(page, '1 proved');
  await verdict(page, 'Proved');
  await snap(shot, 'guarantee-proved');
}

async function failed(shot) {
  const { page, set } = shot;
  await sign({ page, set }, '+');
  await counted(page, '1 failed');
  await verdict(page, 'Failed');
  await page.keyboard.press('ControlOrMeta+Shift+M');
  await sleep(2000);
  await snap(shot, 'guarantee-failed');
}

export default {
  name: 'guarantee-stills',
  stillsFolder: 'docs',
  demo: GUARANTEES,
  settings: { ...LANGUAGE, 'editor.autoClosingComments': 'never' },
  scenes: [ready, menu, systems, proved, failed].map((offCamera) => ({ offCamera })),
};
