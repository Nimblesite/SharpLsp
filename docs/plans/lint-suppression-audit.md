# Lint-suppression audit

Every lint suppression in SharpLsp is either removed with the code fixed, or kept as `#[expect(lint, reason = "...")]` with a strong, specific reason ([SHARPLSP-LINTS-MEMORY-SAFETY], [`.claude/rules/rust.md`](../../.claude/rules/rust.md)).

- [ ] Rust: `#[allow]` / `#[expect]` (143 at start)
- [ ] C#: `#pragma warning disable` (396), `[SuppressMessage]` (39), csproj `NoWarn`
- [ ] F#: `#nowarn`
- [ ] TypeScript: `eslint-disable` (6)

## Rust log
