/**
 * Refuses state held by a module ([SHARPLSP-ARCHITECTURE-STATE]).
 *
 * Every mutable value belongs to a signal of the one root, `App`. A module may
 * declare constants; it may not declare anything that can change, whether by
 * rebinding (`let`) or in place (a collection, an instance, a writable object).
 */

const MUTABLE = 'Module state: hold it in a signal of `App` (src/app.ts) instead.';
const WRITABLE =
  'Writable module constant: annotate it readonly (`ReadonlyMap`, `readonly T[]`, `Readonly<…>`) or add `as const`.';
const GLOBAL = 'Global state: hold it in a signal of `App` (src/app.ts) instead.';

const READONLY_REFERENCES = new Set(['Readonly', 'ReadonlyArray', 'ReadonlyMap', 'ReadonlySet']);
/** Types whose fields are writable whatever the annotation says about the binding. */
const WRITABLE_REFERENCES = new Set(['Array', 'Map', 'Record', 'Set', 'WeakMap', 'WeakSet']);

function referenceName(type) {
  return type?.type === 'TSTypeReference' && type.typeName.type === 'Identifier'
    ? type.typeName.name
    : undefined;
}

function isReadonlyType(type) {
  if (type === undefined) return false;
  if (type.type === 'TSTypeOperator') return type.operator === 'readonly';
  return READONLY_REFERENCES.has(referenceName(type));
}

/** Whether `type` names something an in-place write can reach. */
function isWritableType(type) {
  return type.type === 'TSArrayType' || WRITABLE_REFERENCES.has(referenceName(type));
}

function isConstAssertion(node) {
  return (
    (node.type === 'TSAsExpression' || node.type === 'TSSatisfiesExpression') &&
    (referenceName(node.typeAnnotation) === 'const' || isConstAssertion(node.expression))
  );
}

/** What is wrong with a module or static binding of `init` declared as `type`, if anything. */
function complaint(init, type, rootClass) {
  if (init === null || isConstAssertion(init) || isReadonlyType(type)) return undefined;
  if (init.type === 'NewExpression') return init.callee.name === rootClass ? undefined : MUTABLE;
  const literal = init.type === 'ArrayExpression' || init.type === 'ObjectExpression';
  const writable = type === undefined ? literal : isWritableType(type);
  return writable ? WRITABLE : undefined;
}

function isGlobalThis(node) {
  return (
    node.type === 'MemberExpression' &&
    ((node.object.type === 'Identifier' && node.object.name === 'globalThis') ||
      isGlobalThis(node.object))
  );
}

export default {
  meta: {
    type: 'problem',
    docs: { description: 'State lives in signals of one root, never in a module' },
    // `root`: the one class an entry point may instantiate at module level.
    schema: [
      { type: 'object', properties: { root: { type: 'string' } }, additionalProperties: false },
    ],
  },
  create(context) {
    const rootClass = context.options[0]?.root;
    const report = (node, message) => {
      if (message !== undefined) context.report({ node, message });
    };
    const checkAssignment = (node, target) => {
      if (isGlobalThis(target)) report(node, GLOBAL);
    };
    return {
      'Program > VariableDeclaration, Program > ExportNamedDeclaration > VariableDeclaration'(
        node,
      ) {
        for (const { id, init } of node.declarations) {
          const type = id.typeAnnotation?.typeAnnotation;
          report(node, node.kind === 'const' ? complaint(init, type, rootClass) : MUTABLE);
        }
      },
      'PropertyDefinition[static=true]'(node) {
        const type = node.typeAnnotation?.typeAnnotation;
        report(node, node.readonly ? complaint(node.value, type, rootClass) : MUTABLE);
      },
      TSModuleDeclaration(node) {
        if (node.kind === 'global') report(node, GLOBAL);
      },
      AssignmentExpression(node) {
        checkAssignment(node, node.left);
      },
      UpdateExpression(node) {
        checkAssignment(node, node.argument);
      },
    };
  },
};
