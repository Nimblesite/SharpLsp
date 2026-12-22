// Implements [WEB-DESIGN-MEDIA] and shows [VERIFY-UI-WIZARD]. The recordings the
// formal verification film plays: a guarantee added to an F# function, the
// starter replaced with a real rule, the rule broken and mended, then the other
// proof systems added to a C# project in the same way. No system is favoured
// ([VERIFY-GENERIC-NEUTRAL]): they are taken in list order.
import { snap } from '../../kit/camera.mjs';
import { clickOn, findWord } from '../../kit/code.mjs';
import { LANGUAGE, awaitSemantics, closeAll, reopen, setPane } from '../../kit/acts/language.mjs';
import { pickMenu } from '../../kit/acts/explorer.mjs';
import { runCommand } from '../../kit/editor.mjs';
import { centre, pointAt, ringClick } from '../../kit/overlay.mjs';
import { GUARANTEES } from '../../kit/set.mjs';
import { clickSharpLspIcon, goTo, openFile, sleep } from '../../kit/workbench.mjs';

export const PRICING = 'Pricing.fs';
const ORDERS = 'Orders.cs';
export const DISCOUNTED = { line: 4, word: 'discounted' };
const COUNT = { line: 8, word: 'Count' };
const VERDICT = '.codelens-decoration';

/** The rule of Pricing.fs, and what must hold for every price and percent. */
export const RULE = `namespace Pricing

/-- The rule in Pricing.fs. -/
def discounted (price percent : Nat) : Nat :=
  price - price * min percent 100 / 100

/-- No discount ever raises a price. -/
theorem never_more (price percent : Nat) :
    discounted price percent <= price := Nat.sub_le _ _

end Pricing
`;

/** The minus sign of the rule, on line 5. */
const MINUS = [5, 9];

/** Wait until the status bar counts exactly what `text` says. */
export const counted = (page, text) => page.locator('.statusbar-item', { hasText: text }).first().waitFor({ timeout: 45_000 });

/** Focus the editor showing `name`, whichever side it is on. */
export async function focusTab(page, name) {
  await page.locator('.tab', { hasText: name }).first().click();
  await sleep(500);
}

/** Right-click `spot`, and hold on the menu it opens. */
export async function contextMenu(page, spot) {
  const at = await findWord(page, spot);
  await pointAt(page, at);
  await page.mouse.click(at.x, at.y, { button: 'right' });
  await page.locator('.monaco-menu').first().waitFor();
}

export const systemRow = (page, name) =>
  page.locator('.quick-input-list .monaco-list-row').filter({ has: page.locator('.label-name', { hasText: new RegExp(`^${name}$`) }) });

/** Point at `locator` and hold there. */
async function show(page, locator, hold, reach) {
  await pointAt(page, centre(await locator.boundingBox(), reach));
  await sleep(hold);
}

/** Wait until a verdict above a promise says `text`. */
export const verdict = (page, text) => page.locator(VERDICT, { hasText: text }).first().waitFor({ timeout: 30_000 });

/** Point just past the first verdict that says `text`, and hold: the verdict itself stays readable. */
async function showVerdict({ page, set }, text, hold) {
  const verdict = page.locator(VERDICT, { hasText: text }).first();
  await verdict.waitFor({ timeout: 30_000 });
  set.cues.mark(text);
  const box = await verdict.boundingBox();
  await pointAt(page, { x: box.x + box.width + 8, y: box.y + box.height / 2 });
  await sleep(hold);
}

/** Right-click the F# function and choose Add a Guarantee. */
async function add({ page, set }) {
  await clickOn(page, DISCOUNTED);
  await sleep(3500);
  await contextMenu(page, DISCOUNTED);
  await sleep(2200);
  await pickMenu(page, set.cues, 'Add a Guarantee…');
  await systemRow(page, 'Lean 4').waitFor();
  await sleep(700);
}

/** Down the list of systems, then the first of them. */
async function choose({ page, set }) {
  for (const name of ['Lean 4', 'LeanTesting', 'Muro', 'Osprey']) await show(page, systemRow(page, name), 1300, 60);
  await ringClick(page, set.cues, systemRow(page, 'Lean 4').locator('.label-name').first(), 'Lean 4');
  await counted(page, '1 proved');
  set.cues.mark('proved');
  await sleep(700);
}

/** The starter's verdict above its theorem, then the count in the status bar. */
async function proved({ page, set }) {
  await showVerdict({ page, set }, 'Proved', 3500);
  await show(page, page.locator('.statusbar-item', { hasText: '1 proved' }).first(), 3000);
}

/** The starter replaced with the discount rule, saved and proved. */
async function write({ page, set }) {
  await clickOn(page, { line: 5, word: 'keep' });
  await page.keyboard.press('ControlOrMeta+A');
  await sleep(500);
  set.cues.mark('typing');
  await page.keyboard.type(RULE, { delay: 32 });
  set.cues.mark('typed');
  await sleep(500);
  await page.keyboard.press('ControlOrMeta+S');
  await showVerdict({ page, set }, 'Proved', 3500);
}

/** One sign typed over, and saved. */
export async function sign({ page, set }, text) {
  await goTo(page, ...MINUS);
  await page.keyboard.press('Shift+ArrowRight');
  await sleep(700);
  set.cues.mark(text);
  await page.keyboard.type(text);
  await sleep(700);
  await page.keyboard.press('ControlOrMeta+S');
}

/** Minus typed as plus: the proof fails where it is stated. Then mended. */
async function breakAndMend({ page, set }) {
  await sign({ page, set }, '+');
  await showVerdict({ page, set }, 'Failed', 4500);
  await sign({ page, set }, '-');
  await showVerdict({ page, set }, 'Proved', 2500);
}

/** "model only", then the F# it is a model of. */
async function modelOnly({ page, set }) {
  await showVerdict({ page, set }, 'model only', 4000);
  await focusTab(page, PRICING);
  await clickOn(page, { line: 5, word: 'price' });
  await sleep(3000);
}

/** Every other system, added to the C# project with the same two clicks. */
async function others({ page, set }) {
  for (const [index, name] of ['LeanTesting', 'Muro', 'Osprey'].entries()) {
    await focusTab(page, ORDERS);
    await contextMenu(page, COUNT);
    await sleep(500);
    await pickMenu(page, set.cues, 'Add a Guarantee…');
    await systemRow(page, name).waitFor();
    await sleep(500);
    await ringClick(page, set.cues, systemRow(page, name).locator('.label-name').first(), name);
    await counted(page, `${index + 2} proved`);
    set.cues.mark(`${name} proved`);
    await sleep(2000);
  }
}

/** Every proof in the Proof Explorer; one opened from there. */
async function explorer({ page, set }) {
  const own = page.locator('.monaco-list-row', { hasText: 'No discount ever raises a price' }).first();
  await show(page, own, 3000, 90);
  await ringClick(page, set.cues, own, 'proof');
  await page.locator('.tab.active', { hasText: 'Pricing.lean' }).waitFor();
  await sleep(3500);
}

/** Drag the side bar's edge right, so the Proof Explorer shows each proof's system and project. */
export async function widenSideBar(page) {
  const { x, width, y, height } = await page.locator('.part.sidebar').boundingBox();
  await page.mouse.move(x + width, y + height / 2);
  await page.mouse.down();
  await page.mouse.move(x + width + 110, y + height / 2, { steps: 8 });
  await page.mouse.up();
  await sleep(600);
}

/** A recorded scene. The film draws its own words, so it logs no step caption. */
const clip = ([name, act]) => ({ clip: name, act });

/** Off camera: both engines answering, and only the Solution and Proof Explorers beside the code. */
export async function ready({ page }) {
  await sleep(4000);
  await runCommand(page, 'Notifications: Toggle Do Not Disturb Mode');
  await clickSharpLspIcon(page);
  for (const pane of ['Code Style Rules', 'Processes']) await setPane(page, pane, false);
  for (const [file, probe] of [[ORDERS, COUNT], [PRICING, DISCOUNTED]]) {
    await openFile(page, file);
    await awaitSemantics(page, probe);
  }
  await widenSideBar(page);
  // The in-app tutorial opens beside the first file.
  await closeAll(page);
  await openFile(page, PRICING);
  await sleep(1500);
}

/** The set, the editor's settings and the scenes, each recorded in real time with the moments the film draws on. */
export const SHOOT = {
  demo: GUARANTEES,
  // The proof is typed whole, so VS Code must not close its comments a second time.
  settings: { ...LANGUAGE, 'editor.autoClosingComments': 'never' },
  scenes: [
    { offCamera: ready },
    ...Object.entries({ add, choose, proved, write }).map(clip),
    { offCamera: (shot) => snap(shot, 'formal-verification') },
    ...Object.entries({ break: breakAndMend, model: modelOnly }).map(clip),
    { offCamera: reopen(ORDERS) },
    ...Object.entries({ others, explorer }).map(clip),
  ],
};
