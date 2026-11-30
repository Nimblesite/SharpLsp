---
paths:
  - "docs/**"
---

# 📚 Specs, plans and diagrams

- `docs/specs/` — **specifications**, the source of truth for behavior, protocols and architecture: `[COMPONENT]-[FEATURE]-SPEC.md`
- `docs/plans/` — **implementation plans**, each ending in TODO checklists toward its spec: `[COMPONENT]-[FEATURE]-PLAN.md`

`docs/specs/SHARPLSP-SPEC.md` is the **full spec**. **Read the relevant spec before a feature**; update its plan's TODOs as you go.

Diagrams are **Mermaid**, except model design, which **must** use [typeDiagram](https://typediagram.dev/docs/language-reference.html) with type code generated *from* it.

## 🏷️ Spec IDs

Every spec section **must** have a hierarchical ID, `[GROUP-TOPIC]` or `[GROUP-TOPIC-DETAIL]`: uppercase, hyphenated, **never numbered**, same-group sections adjacent. Specs, plans, code and tests cross-reference IDs; implementing code and tests **cite them** (e.g. `// Implements [AUTH-TOKEN-VERIFY]`).
