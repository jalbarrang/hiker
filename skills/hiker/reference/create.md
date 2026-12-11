# `create` — set up hiker intent for an initiative

Goal: turn an initiative / plan / PRD into a compiled `.tent` spec that captures
the one or two architectural invariants the work must preserve, then wire a check
so they can't silently drift.

Read `grammar.md` first if you haven't. Keep the spec **small** — a spec is a
condensed reference, not a re-implementation. One or two relations is normal.

Each intent gets its own folder so a repo can hold several:

```
.hiker/tents/<slug>/
  <slug>.tent      # the spec
  CONTEXT.md       # what it means, code anchors, expressiveness boundary
```

## Flow

1. **Find the intent source.** Read the initiative's `INITIATIVE.md` / the plan's
   `HANDOFF.md` / the PRD. Extract the *architectural invariant(s)* — the rule the
   system must keep true everywhere, independent of any single module:
   - a **mapping** that must be preserved (e.g. error tag → HTTP status),
   - a **distinction** two parts must agree on (e.g. point-like vs range-like),
   - a **deterministic rule** (same input class → same output),
   - a **lifecycle / flow** — an entity moves through states, or steps must
     happen in order (e.g. order `cart → placed → paid → shipped`, "never ship
     before payment"). Spot it by a `status`/`state`/`phase` field, an enum or
     string union of states, booleans like `isPaid`/`isShipped`, or nullable
     timestamps like `paid_at`. → a **`machine`**,
   - a **layering rule** — what may depend on what, including through other
     modules (e.g. "domain never reaches infra", "no import cycles"). → an
     **`acyclic` relation** plus a **derived** `= base+` relation.

2. **Name the collapse you want to prevent.** What shortcut would make a test
   pass while quietly breaking the architecture? Design the model so that shortcut
   is *unstatable*: omit the field/sort that the wrong code would lean on (e.g. no
   `message` field if classification must be by tag). For a flow, the shortcut is
   usually a **skipped step** (`placed -> shipped`): state it as
   `require paid before shipped`. For layering, it is an **indirect import**
   that a single-edge rule can't see: put the law on the closure.

3. **Write `.hiker/tents/<slug>/<slug>.tent`.** Declare:
   - **sorts** — the kinds of entities (give them only the fields the laws need;
     `Int` for numbers, an identity sort for opaque ids/tags). A **status is not
     an `Int`**: declare it as a machine (`check` warns about a `status`,
     `state`, `phase`, `stage`, or `step` field with no machine named
     `<sort_snake>_<field>`). If the field is a plain value rather than a
     lifecycle — an HTTP status code, a step count — rename it to what it is
     (`code`, `step_count`) instead of declaring a fake machine;
   - **relation(s)** — the seam where the invariant lives, with typed parameters;
     mark a dependency graph `acyclic`, and add `relation r(a: M, b: M) = base+`
     when the rule must hold over chains;
   - **law(s)** — the invariant as comparisons, AND-ed. Use an implication
     `a => b` for conditional rules like determinism;
   - **machine(s)** — for each lifecycle: `states` (all of them, from the code
     as it is today, including odd ones like `refunded`), `initial`, `terminal`
     (where a run may stop), every allowed `from -> to`, and a
     `require a before b` for each ordering rule. Write down what the code
     *does*, then tighten it in a reviewed change — a spec that disagrees with
     today's code on day one gets ignored.

4. **Write `.hiker/tents/<slug>/CONTEXT.md`** — the prose the spec can't hold:
   one paragraph on the invariant, any canonical table, the code anchors it maps
   to (files/functions), and the expressiveness boundary (what the model does
   NOT capture). This is what a reviewer reads alongside the spec.

5. **Compile it:** `hiker check .hiker/tents/<slug>/<slug>.tent` until it
   prints `OK: ...` with no warnings. Errors carry line numbers. Fix the spec,
   not the checker. For a machine, `check` names unreachable states, dead ends,
   and the exact path that breaks a `require` — each one is either a spec typo
   or a real bug in the flow; ask before "fixing" a real one.

6. **Wire a script** so the team/agents run it (check every tent):
   - npm/pnpm: `"intent": "hiker check .hiker"` (directories recurse for `.tent`).
   - Or drop a `.hikerconf` at the repo root — `{ "files": [".hiker/**/*.tent"] }` —
     and the script is just `hiker check`.
   - Make/justfile: an `intent` target with the same command.
   - Gitignore generated output: add `.hiker-cache/`.

7. **Optional — generate the bridge.** If a concrete function already implements
   the relation, run the `gen` flow (`gen.md`) to emit property tests against it.
   For a machine, the code must expose `<machine>_can_transition(from, to)`
   (state names as strings); if it doesn't, add that thin wrapper over the
   existing logic.

8. **Optional — enforce over the real code (`verify`).** Layering rules and
   machine transitions live in the code's *structure*, so wire an extractor in
   the consuming repo that writes `facts.json` (`verify.md`): import edges as
   tuples (`madge --json`, `dependency-cruiser`, a grep), and each guarded
   status assignment as a `transitions` entry with `at: "file:line"`. Then add
   `hiker verify <slug>.tent --facts <facts.json>` to the script / CI.
   `.hiker/hiker.tent` + `scripts/extract_hiker_facts.py` in the hiker repo are
   a complete worked pair.

## Worked example (a tag → status mapping)

```
// .hiker/tents/typed-errors/typed-errors.tent
// Classification is by TAG, never by message. There is deliberately no
// `message` field, so "classify by message" cannot be stated.

sort Tag
sort CoreError { tag: Tag, code: Int }
sort HttpError { code: Int }

relation maps_to(core: CoreError, http: HttpError)

// The mapped HTTP status code equals the code the core error's tag designates.
// (`code`, not `status`: it is a value, not a lifecycle — see step 3.)
law maps_to(core, http) {
  core.code == http.code
}

// Determinism: same tag => same status (conditional invariant via implication).
relation same_classification(a: CoreError, b: CoreError)
law same_classification(a, b) {
  a.tag == b.tag => a.code == b.code
}
```

```sh
hiker check .hiker/tents/typed-errors/typed-errors.tent
# OK: 3 sorts, 2 relations, 2 laws, 0 machines
```

## Worked example (a hidden state machine)

The code has `order.status = "..."` assignments in several handlers. Write down
what they do today, then the ordering rules:

```
// .hiker/tents/order-lifecycle/order-lifecycle.tent
machine order_status {
  states cart, placed, paid, shipped, delivered, cancelled, refunded
  initial cart
  terminal delivered, cancelled, refunded

  cart -> placed
  placed -> paid, cancelled
  paid -> shipped, refunded
  shipped -> delivered
  delivered -> refunded

  // Money first: nothing ships, and nothing is refunded, before payment.
  require paid before shipped
  require paid before refunded
}
```

```sh
hiker check .hiker/tents/order-lifecycle/order-lifecycle.tent
# OK: 0 sorts, 0 relations, 0 laws, 1 machines
```

If an agent later adds `placed -> shipped`, `check` fails with
``reaches `shipped` without passing `paid`: cart -> placed -> shipped``.

## Worked example (layering over chains)

```
// .hiker/tents/layers/layers.tent
// `layer`: 0 = domain, 1 = application, 2 = infra/adapters.
// `domain`: 1 for modules in the domain core.
sort Module { layer: Int, domain: Int }

acyclic relation imports(a: Module, b: Module)  // no import cycles
law imports(a, b) {
  b.layer <= a.layer                             // each edge points inward
}

relation reaches(a: Module, b: Module) = imports+
law reaches(a, b) {
  a.domain == 1 => b.domain == 1                 // the core reaches only the core
}
```

This needs facts (step 8): one `Module` instance per module with its `layer` and
`domain`, and the `imports` edges. Never supply `reaches` — `verify` computes it.

## Done when

- `.hiker/tents/<slug>/<slug>.tent` compiles (`OK: ...`).
- `.hiker/tents/<slug>/CONTEXT.md` records the invariant + boundary.
- A `check` script exists and `.hiker-cache/` is gitignored.
- Every `status`-like field is a declared `machine` (no hidden-state warnings).
- If the spec has layering rules or machines with real code behind them, an
  extractor + `hiker verify` runs in the same script or CI (step 8).
