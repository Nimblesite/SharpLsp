import tseslint from 'typescript-eslint';
import eslint from '@eslint/js';
import noHollowAssertion from './eslint/no-hollow-assertion.mjs';
import noModuleState from './eslint/no-module-state.mjs';

/** `_`-prefixed names opt out of the unused check, in source and tests alike. */
const UNUSED_VARS = [
  'error',
  {
    argsIgnorePattern: '^_',
    varsIgnorePattern: '^_',
    caughtErrorsIgnorePattern: '^_',
  },
];

export default tseslint.config(
  eslint.configs.recommended,
  ...tseslint.configs.strictTypeChecked,
  ...tseslint.configs.stylisticTypeChecked,
  {
    languageOptions: {
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
      },
    },
  },
  {
    // Source files — max type safety
    files: ['src/**/*.{ts,mts}'],
    ignores: ['src/test/**/*.ts'],
    plugins: { sharplsp: { rules: { 'no-module-state': noModuleState } } },
    rules: {
      // ── 0. No module state — it lives in the signals of one `App` ───
      //        [SHARPLSP-ARCHITECTURE-STATE]
      'sharplsp/no-module-state': 'error',

      // ── 1. No implicit any — every value must have a known type ────
      '@typescript-eslint/no-explicit-any': 'error',
      '@typescript-eslint/no-unsafe-assignment': 'error',
      '@typescript-eslint/no-unsafe-call': 'error',
      '@typescript-eslint/no-unsafe-member-access': 'error',
      '@typescript-eslint/no-unsafe-return': 'error',
      '@typescript-eslint/no-unsafe-argument': 'error',

      // ── 2. Strict null checks — no accidental undefined ────────────
      '@typescript-eslint/no-non-null-assertion': 'error',
      '@typescript-eslint/strict-boolean-expressions': [
        'error',
        {
          allowNullableBoolean: false,
          allowNullableString: false,
          allowNullableNumber: false,
          allowNullableObject: false,
          allowAny: false,
        },
      ],

      // ── 3. Exhaustive switches — catch missing enum cases ──────────
      '@typescript-eslint/switch-exhaustiveness-check': 'error',

      // ── 4. No floating promises — every async call awaited ─────────
      '@typescript-eslint/no-floating-promises': 'error',
      '@typescript-eslint/no-misused-promises': 'error',
      'no-void': ['error', { allowAsStatement: true }],

      // ── 5. No unused variables — dead code is a bug vector ─────────
      '@typescript-eslint/no-unused-vars': UNUSED_VARS,

      // ── 6. Prefer const — immutability by default ──────────────────
      'prefer-const': 'error',

      // ── 7. Explicit return types — contracts must be clear ─────────
      '@typescript-eslint/explicit-function-return-type': [
        'error',
        {
          allowExpressions: true,
          allowTypedFunctionExpressions: true,
          allowHigherOrderFunctions: true,
        },
      ],

      // ── 8. No shadow — inner vars must not hide outer vars ─────────
      '@typescript-eslint/no-shadow': 'error',
      'no-shadow': 'off',

      // ── 9. Consistent type imports — enforce `import type` ─────────
      '@typescript-eslint/consistent-type-imports': [
        'error',
        {
          prefer: 'type-imports',
          fixStyle: 'inline-type-imports',
        },
      ],

      // ── 10. No require — ESM only ─────────────────────────────────
      '@typescript-eslint/no-require-imports': 'error',

      // ── 11. Immutable fields — never-reassigned privates must be readonly ─
      '@typescript-eslint/prefer-readonly': 'error',

      // ── 12. Safe sort — Array.sort() without comparator is a bug ────────
      '@typescript-eslint/require-array-sort-compare': 'error',

      // ── 13. Async consistency — promise-returning functions must be async ─
      '@typescript-eslint/promise-function-async': 'error',

      // ── 14. Explicit visibility — no implicit public on class members ────
      '@typescript-eslint/explicit-member-accessibility': [
        'error',
        {
          accessibility: 'explicit',
          overrides: { constructors: 'no-public' },
        },
      ],

      // ── 15. No deprecated — flag usage of deprecated APIs immediately ────
      '@typescript-eslint/no-deprecated': 'error',

      // ── 16. No type assertions — casting is illegal ─────────────────
      '@typescript-eslint/consistent-type-assertions': [
        'error',
        {
          assertionStyle: 'never',
        },
      ],

      // Conflicts with no-non-null-assertion — disable the weaker rule.
      '@typescript-eslint/non-nullable-type-assertion-style': 'off',

      // ── 17. No raw console — diagnostics go through the `log` module ─────
      // Enforces AGENTS.md logging principle #1 ("No raw console.log for
      // diagnostics"). Source uses the OutputChannel-backed `./log` wrapper;
      // test files keep console access via the relaxed test override below.
      'no-console': 'error',

      // ── 18. Await before returning — a bare `return promise` inside a
      //        try block escapes its own catch/finally, so the error surfaces
      //        as an unhandled rejection instead of being handled, and the
      //        stack trace loses every frame above the async boundary. ───────
      '@typescript-eslint/return-await': ['error', 'always'],
      'no-return-await': 'off',

      // ── 19. No async races — reading a shared variable, awaiting, then
      //        assigning back lets a second call interleave and clobber the
      //        result. The extension caches targets, sessions and profiles
      //        across awaits, which is exactly where this bites. ─────────────
      'require-atomic-updates': 'error',

      // ── 20. A value returned from a Promise executor is discarded, always.
      //        It reads like it resolves the promise and never does, so the
      //        promise hangs forever — the process-wrapper code builds
      //        promises around child-process callbacks. ────────────────────
      'no-promise-executor-return': 'error',

      // ── Bonus rules ────────────────────────────────────────────────
      eqeqeq: ['error', 'always'],
      'no-param-reassign': 'error',
      '@typescript-eslint/consistent-type-definitions': ['error', 'interface'],
    },
  },
  {
    // On Windows a bare recursive delete fails with EPERM while anything holds the tree.
    files: ['src/**/*.{ts,mts}'],
    rules: {
      'no-restricted-syntax': [
        'error',
        {
          selector:
            'CallExpression[callee.property.name=/^rm(Sync)?$/] > ObjectExpression > Property[key.name="recursive"]',
          message: 'Use removeDirRecursive or RETRYING_RM ([DIST-CI-WIN-VSIX]).',
        },
      ],
    },
  },
  {
    // The entry point VS Code loads holds the one root.
    files: ['src/extension.ts'],
    rules: { 'sharplsp/no-module-state': ['error', { root: 'App' }] },
  },
  {
    // Test files — relaxed
    files: ['src/test/**/*.ts'],
    plugins: { sharplsp: { rules: { 'no-hollow-assertion': noHollowAssertion } } },
    rules: {
      // A check nothing can fail only looks like one ([VERIFY-PROOF-GUARD]).
      'sharplsp/no-hollow-assertion': 'error',
      '@typescript-eslint/no-unsafe-assignment': 'off',
      '@typescript-eslint/no-unsafe-member-access': 'off',
      '@typescript-eslint/no-unsafe-call': 'off',
      '@typescript-eslint/no-explicit-any': 'off',
      '@typescript-eslint/explicit-function-return-type': 'off',
      '@typescript-eslint/strict-boolean-expressions': 'off',
      '@typescript-eslint/no-unsafe-argument': 'off',
      '@typescript-eslint/no-unsafe-return': 'off',
      // Fakes stand in for vscode API classes structurally, like the unsafe-* rules above.
      '@typescript-eslint/no-unsafe-class-instance-assignment': 'off',
      '@typescript-eslint/restrict-template-expressions': ['error', { allowNumber: true }],
      '@typescript-eslint/no-unused-vars': UNUSED_VARS,
      '@typescript-eslint/require-await': 'off',
      // A test may read a private member or an index signature by name; anything
      // else is written with a dot.
      '@typescript-eslint/dot-notation': [
        'error',
        {
          allowPrivateClassPropertyAccess: true,
          allowProtectedClassPropertyAccess: true,
          allowIndexSignaturePropertyAccess: true,
        },
      ],
      '@typescript-eslint/no-unnecessary-condition': 'off',
    },
  },
  {
    ignores: [
      'out/',
      'dist/',
      'coverage/',
      'node_modules/',
      // The VS Code build the test host downloads. Not our source, and it only
      // exists on a machine that has run the VSIX suite — without this, `make
      // lint` passes in CI and fails locally on thousands of vendored .d.ts.
      '.vscode-test/',
      '**/*.mjs',
      '**/*.cjs',
      '**/*.js',
    ],
  },
);
