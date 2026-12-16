---
name: hiker
description: >-
  Capture, compile, and enforce architectural intent with hiker, a tiny DSL
  whose `.tent` specs declare sorts, relations, and laws and generate
  Rust/TypeScript/Python property tests. Use when a repo has a `.hiker/`
  directory or `.tent` files, when setting up intent for a new initiative or
  plan, when stating or checking an architectural invariant (a mapping, a
  distinction two parts must agree on, a deterministic rule), or when an agent
  might quietly collapse a domain distinction to make a test pass. Sub-commands:
  `create` (set up intent for an initiative), `gen` (wire property tests),
  `check` (compile the intent), `verify` (enforce laws over extracted codebase
  facts). Also use when code has a status/state/phase field that handlers
  assign ad hoc (a hidden state machine), when a flow's steps must happen in
  order, or when dependency rules must hold across indirect import chains.
  Not for general feature or UI work.
version: 1.3.1
---

# hiker

A small DSL that keeps **architectural intent** in a *compiled* artifact so code
can't quietly drift from it. Intent lives in `.hiker/*.tent`; the `hiker`
CLI checks the intent is coherent and generates property tests from it. Three
safety nets: **intent compiles** (incoherent specs are type errors), **intent
is enforced** (generated tests fail when code contradicts a law), and **intent
conforms** (`verify` evaluates the same laws over extracted codebase facts).

## Setup

Do these before proceeding:

1. **Locate intent.** If the repo has no `.hiker/` yet, run `hiker init` to
   scaffold it (creates `.hiker/`, `.hikerconf`, and gitignores
   `.hiker-cache/`). Each intent is a folder `.hiker/tents/<slug>/` holding
   `<slug>.tent` (the spec) and `CONTEXT.md` (what it means + code anchors).
   Read any `CONTEXT.md`, then `hiker check` each `<slug>.tent` to confirm the
   intent still compiles. If `hiker` isn't on PATH:
   `cargo install --path <hiker-repo>/crates/hiker`.
2. **If invoked with a sub-command** (`create`, `gen`, `verify`), you MUST read
   `reference/<command>.md` next — it defines the flow. Don't improvise it.
3. **Before writing or editing any `.tent`**, read `reference/grammar.md`.

## Commands

- **`create`** — capture an initiative / plan / domain's intent into a new
  `.tent` (mappings, distinctions, lifecycles as `machine`s, layering rules)
  and wire a check script. → `reference/create.md`
- **`gen`** — emit property tests from a spec and wire them into the project's
  test runner (rust/ts/python, or an external backend plugin for other
  languages). → `reference/gen.md`
- **`verify`** — enforce a spec's laws over facts extracted from a real codebase
  (structural conformance: dependency direction, forbidden imports). →
  `reference/verify.md`
- **`check`** — `hiker check .hiker` (dirs recurse for `.tent`; single files
  work too; with no paths it reads `.hikerconf` globs). Prints
  `OK: N sorts, N relations, N laws, N machines` per file (exit 0) or line-numbered errors.
  Run it after every `.tent` edit. (inline; no reference needed)

## The model (5 concepts)

- **sort** — a kind of entity. `sort Tag`, `sort Point { media: Tag, t: Int }`.
  Field types are `Int` or another sort; a no-field sort is an identity.
- **relation** — a named, *typed* relationship. `relation maps_to(a: X, b: Y)`.
  A **`forbidden relation`** states a structural negative (no fact may match,
  e.g. a banned import) and carries no law — `verify` flags any matching fact.
  → `reference/grammar.md`, `reference/verify.md`.
- **well-formedness** — the checker enforces relation parameter types, so a law
  can't read a field a sort doesn't have. Violations = won't compile.
- **law** — the predicate(s) a relation must satisfy. Comparisons
  (`== <= < >= >`) AND-ed; a clause may be an implication `a => b`.
  `acyclic relation` forbids cycles; `relation r(...) = base+` is the transitive
  closure, so a law holds over indirect chains too.
- **machine** — an explicit state machine or flow: `states`, `initial`,
  `terminal`, `a -> b`, `require a before b`. Surface every hidden one (a
  `status` field handlers assign freely) before an agent changes it.
  → `reference/grammar.md` (Flows), `reference/verify.md`.

## Principles

- The `.tent` is the **source of truth** — edit it first, then change code.
- Model the distinction that must NOT collapse as *types*, so the wrong thing is
  unstatable (the anti-collapse guard).
- A green `check` proves the intent is *internally coherent*, not that the code
  matches it — pair it with tests.
- **Coding agents changing stateful code**: find the machine first. If it
  isn't declared, declare it (from the code as it is), `check`, then change
  code and spec together. A new transition is a spec change a human can review.
- Generated tests are **gitignored artifacts**: regenerate, never commit, run
  `gen` before the test command.

## Limits

Laws are comparisons + implication only — no arithmetic, no enumerated literals,
so **totality** ("every case covered") isn't expressible yet. Cover fallbacks
with a normal test. Full detail in `reference/grammar.md`.
