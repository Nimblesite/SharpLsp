/**
 * Refuses an assertion that no code can fail ([VERIFY-PROOF-GUARD]).
 *
 * `assert.ok(true, 'did not crash')` reads as a check in a review and in a
 * report, and checks nothing. So does comparing a list the test typed with the
 * same list. The rule reads the syntax tree: an assertion is hollow when nothing
 * it looks at was computed by the code under test.
 */

const HOLLOW =
  'This assertion cannot fail: assert something the code under test computed, or delete the test.';

const TRUTHS = new Set(['ok']);
const COMPARISONS = new Set([
  'deepEqual',
  'deepStrictEqual',
  'equal',
  'notDeepEqual',
  'notDeepStrictEqual',
  'notEqual',
  'notStrictEqual',
  'strictEqual',
]);
const IN_PLACE = new Set(['ArrayExpression', 'ObjectExpression']);
const WRAPPERS = new Set(['TSAsExpression', 'TSNonNullExpression', 'TSSatisfiesExpression']);

/** Which check a call makes: `truth`, `comparison`, or undefined when it is no assertion. */
function checkOf(call) {
  const { callee } = call;
  if (callee.type === 'Identifier') return callee.name === 'assert' ? 'truth' : undefined;
  if (callee.type !== 'MemberExpression' || callee.object.name !== 'assert') return undefined;
  if (TRUTHS.has(callee.property.name)) return 'truth';
  return COMPARISONS.has(callee.property.name) ? 'comparison' : undefined;
}

/** Whether `node` sits in the arguments of an assertion, which never changes what it reads. */
function isAsserted(node) {
  for (let at = node.parent; at; at = at.parent) {
    if (at.type === 'CallExpression') return checkOf(at) !== undefined;
    if (at.type.endsWith('Statement') || at.type.includes('Function')) return false;
  }
  return false;
}

function unwrapped(node) {
  return WRAPPERS.has(node.type) ? unwrapped(node.expression) : node;
}

function variableOf(source, node) {
  for (let scope = source.getScope(node); scope; scope = scope.upper) {
    const found = scope.set.get(node.name);
    if (found) return found;
  }
  return undefined;
}

/** The value the test itself typed for `node`, when no other code can have changed it. */
function typedValue(source, node) {
  const variable = variableOf(source, node);
  const [definition] = variable?.defs ?? [];
  if (definition?.type !== 'Variable' || definition.parent.kind !== 'const') return undefined;
  if (definition.node.id.type !== 'Identifier' || !definition.node.init) return undefined;
  const value = unwrapped(definition.node.init);
  const reads = variable.references.filter((reference) => !reference.init);
  const untouched = reads.every((reference) => isAsserted(reference.identifier));
  return IN_PLACE.has(value.type) && !untouched ? undefined : value;
}

/** Whether `node` is written out in the test, so no code under test decides it. */
function isTyped(source, node) {
  const typed = (inner) => inner !== null && isTyped(source, inner);
  switch (node.type) {
    case 'Literal':
      return true;
    case 'TemplateLiteral':
      return node.expressions.every(typed);
    case 'UnaryExpression':
      return typed(node.argument);
    case 'ArrayExpression':
      return node.elements.every(typed);
    case 'ObjectExpression':
      return node.properties.every((entry) => entry.type === 'Property' && typed(entry.value));
    case 'MemberExpression':
      return typed(node.object) && (!node.computed || typed(node.property));
    case 'Identifier': {
      const value = typedValue(source, node);
      return value !== undefined && typed(value);
    }
    default:
      return WRAPPERS.has(node.type) && typed(node.expression);
  }
}

/** `assert.ok(false, …)` marks a line no run may reach, and always fails there. */
function isAlwaysFalse(node) {
  return node.type === 'Literal' && !node.value;
}

/** Whether both sides are the same names, read twice without calling anything. */
function isSameRead(source, [left, right]) {
  const isRead = (node) =>
    node.type === 'Identifier' ||
    node.type === 'ThisExpression' ||
    (node.type === 'MemberExpression' && !node.computed && isRead(node.object));
  return isRead(left) && source.getText(left) === source.getText(right);
}

export default {
  meta: {
    type: 'problem',
    docs: { description: 'An assertion looks at something the code under test computed' },
    schema: [],
  },
  create(context) {
    const source = context.sourceCode;
    const isHollow = {
      truth: ([checked]) => !isAlwaysFalse(checked) && isTyped(source, checked),
      comparison: (sides) =>
        isSameRead(source, sides) || sides.every((side) => isTyped(source, side)),
    };
    return {
      CallExpression(node) {
        const check = checkOf(node);
        const checked = node.arguments.slice(0, check === 'truth' ? 1 : 2);
        if (check === undefined || checked.length === 0) return;
        if (isHollow[check](checked)) context.report({ node, message: HOLLOW });
      },
    };
  },
};
