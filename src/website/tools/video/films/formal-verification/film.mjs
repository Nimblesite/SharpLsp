// Implements [WEB-DESIGN-MEDIA] and shows [VERIFY-UI-WIZARD]. The formal
// verification film (`formal-verification`) shows what a proof is, then how to
// add one. Tests are five dots on a field of every price there is; the discount
// rule is a surface under a glass price, and breaking the rule breaks the glass.
// It is a composite: shoot.mjs records the real editor, and render.mjs steps
// film.html (film.js directs, stage.js and world.js draw) over those recordings.
//
//   node src/website/tools/video/film.mjs formal-verification
//   node src/website/tools/video/film.mjs formal-verification --preview 4,14,52
import { shootWalkthrough } from '../../kit/scenes.mjs';
import { preview, publish } from './render.mjs';
import { SHOOT } from './shoot.mjs';

export default { name: 'formal-verification', shoot: (out) => shootWalkthrough({ ...SHOOT, out }), publish, preview };
