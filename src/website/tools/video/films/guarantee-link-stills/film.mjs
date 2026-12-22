// Implements [WEB-DESIGN-MEDIA] and shows [VERIFY-ADAPTERS-LEANTESTING]. The
// Formal Verification page's linked-proof stills: a C# method whose guarantee is
// proved, then the same method after an edit breaks what was reviewed.
//
//   node src/website/tools/video/film.mjs guarantee-link-stills
import { snap } from '../../kit/camera.mjs';
import { LANGUAGE, awaitSemantics, closeAll, setPane } from '../../kit/acts/language.mjs';
import { runCommand } from '../../kit/editor.mjs';
import { REFUNDS } from '../../kit/set.mjs';
import { clickSharpLspIcon, openFile, sleep, typeAt } from '../../kit/workbench.mjs';
import { counted, verdict, widenSideBar } from '../formal-verification/shoot.mjs';

const VERIFY = 'SharpLsp: Verify All';

async function ready({ page }) {
  await sleep(4000);
  await runCommand(page, 'Notifications: Toggle Do Not Disturb Mode');
  await clickSharpLspIcon(page);
  for (const pane of ['Code Style Rules', 'Processes']) await setPane(page, pane, false);
  await widenSideBar(page);
  await closeAll(page);
  await openFile(page, 'Refunds.cs');
  await awaitSemantics(page, { line: 6, word: 'Refund' });
}

async function proved(shot) {
  await runCommand(shot.page, VERIFY);
  await counted(shot.page, '1 proved');
  await verdict(shot.page, 'Proved');
  await sleep(1500);
  await snap(shot, 'guarantee-linked');
}

async function changed(shot) {
  const { page } = shot;
  await typeAt(page, { line: 7, text: '        requested;' });
  await page.keyboard.press('ControlOrMeta+S');
  await runCommand(page, VERIFY);
  await counted(page, '1 failed');
  await verdict(page, 'Failed');
  await sleep(1500);
  await snap(shot, 'guarantee-linked-failed');
}

export default {
  name: 'guarantee-link-stills',
  stillsFolder: 'docs',
  demo: REFUNDS,
  settings: LANGUAGE,
  scenes: [ready, proved, changed].map((offCamera) => ({ offCamera })),
};
