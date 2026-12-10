# `verify` — enforce laws over real codebase facts

Goal: catch **structural** violations (dependency direction, "no fs under
routers/") that a generated test can't see, because they describe the codebase
*graph*, not a callable function. `verify` evaluates the **same laws** as `gen`,
but over a **finite population of facts** the consuming repo extracted — not
random inputs.

```sh
hiker verify <file.tent> --facts <facts.json>
```

- Checks the spec first (refuses to verify intent that doesn't `check`).
- Exits `0` and prints `OK: 0 violations across N laws` when every law holds.
- Exits `1` and prints one line per violation otherwise.

This is the **third safety net**, alongside `check` (intent compiles) and `gen`
(behavioral laws over random inputs):

```
law ──gen────→ random inputs   → property test  (behavioral)
law ──verify─→ extracted facts → conformance    (structural)
```

What it checks, in this order: `forbidden` relations (any fact is a violation),
**`acyclic`** relations (no cycle in the facts), then **laws** (tuple-driven /
cross-product / derived closure), then **machines** (code transitions outside
the declared table, and machines the spec never declares). Output order is
deterministic: spec order, then sorted ids.

## hiker never extracts — you do

hiker is language-agnostic; it consumes `facts.json`, it does not read TS/Rust/
Python. Extraction lives in the consuming repo, using whatever already knows
your code: `madge --json`, `dependency-cruiser`, `cargo-modules`, or a grep.
Three shapes, all just "emit JSON":

- **import graph → `depends_on` edges** (give each module a `layer` field too),
  e.g. walk the files, read each import, and write one tuple per edge;
- **banned import → a `forbidden relation`'s tuples**, e.g.
  `grep -rl 'from "fs"' src/routers/` — each hit becomes a tuple;
- **state assignments → `transitions`**, e.g. every `status = "x"` guarded by a
  `status === "y"` check becomes one `{ "from": "y", "to": "x", "at": "..." }`.

None has to live in this repo or be written in any particular language:
hiker only ever reads the JSON you hand it.

## Fact format (JSON)

```json
{
  "instances": {
    "Module": [
      { "id": "core",    "fields": { "layer": 0 } },
      { "id": "cms-api", "fields": { "layer": 1 } },
      { "id": "cli",     "fields": { "layer": 2 } }
    ]
  },
  "tuples": {
    "depends_on": [ ["cli", "cms-api"], ["cms-api", "core"] ]
  },
  "transitions": {
    "order_status": [
      { "from": "placed", "to": "paid",    "at": "src/order.ts:41" },
      { "from": "paid",   "to": "shipped", "at": "src/order.ts:58" }
    ]
  }
}
```

- `instances[Sort]` — one object per real entity. `fields` carry the **Int**
  values laws read; identity/no-field sorts may omit `fields`.
- `tuples[Relation]` — arrays of instance `id`s, **positional** to the relation's
  params. Optional (a relation may have no extracted edges).
- `transitions[Machine]` — state moves extracted from code, in the order they
  appear. `at` (e.g. `"src/pay.ts:12"`) is optional and only used to point at
  the offending line. This is what a `machine` is checked against.
- Identity is the `id` string; `==` on whole entities compares ids.

### Type-check (before evaluation, collects all errors)

1. every `instances` key is a declared sort; every `tuples` key a declared relation;
2. each instance supplies every **Int** field its sort declares;
3. each tuple's arity matches its relation, and each element is an id present in
   the population of the matching param's sort;
4. `tuples` are rejected for a **derived** relation (`= base+`) — supply the
   base's tuples; the closure is computed, never supplied.

`transitions` is deliberately *not* type-checked here: a machine name the spec
never declares is a finding, not a fact error (`verify` reports it as a hidden
state machine, below).

A failure here prints `facts do not match spec (N error(s)):` and exits 1.

## Population modes (inferred — no grammar change)

| Facts supply… | Mode | What's checked |
|---|---|---|
| tuples for the law's relation | **tuple-driven** | each tuple is one binding |
| no tuples | **cross-product** | the cartesian product of each param sort's instances |
| the base of a derived relation | **derived** | every pair in its transitive closure (below) |

Cross-product is the common `single_source(a, b)` pair case over one sort. It is
**capped at 10,000 combinations**; past that, `verify` refuses and tells you to
supply explicit tuples.

## `acyclic` relations

```
acyclic relation imports(a: Module, b: Module)
```

Acyclic means the facts may form **no cycle**. `verify` reports each cycle once
— one violation per strongly connected component (a self-loop counts) — as the
walk that closes it:

```
  imports (line 7): ast, parser — cycle: ast -> parser -> ast
```

No law is needed: the shape of the graph is the rule.

## Derived relations (`= base+`)

```
relation imports(a: Module, b: Module)
relation reaches(a: Module, b: Module) = imports+
law reaches(a, b) { a.front == 1 => b.front == 1 }
```

`reaches` is the **transitive closure** of `imports`: `verify` computes its pairs
from the base's tuples, so the law holds over indirect chains too, and names the
witness on failure:

```
  reaches (line 12): ast, backend — law violated by these facts (via ast -> parser -> backend)
```

- Never emit `reaches` tuples yourself — `check_facts` rejects them.
- No base tuples means no pairs, so the law holds trivially. A derived relation
  **never** falls back to cross-product: lack of evidence is not evidence.
- Cyclic bases terminate (the walk keeps a visited set). A node on a cycle
  reaches itself, so `(a, a)` is a closure pair with the cycle as its witness: a
  strict law like `b.layer < a.layer` catches the cycle even without `acyclic`.

Use the closure when the rule is about chains — "the front end reaches nothing
target-specific", "a router never transitively depends on the database". A law on
the single relation can't see `a → x → b`.

## Machine conformance

```
machine order_status {
  states placed, paid, shipped
  initial placed
  terminal shipped
  placed -> paid
  paid -> shipped
}
```

Given `transitions` facts, `verify` compares code against the table:

| Finding | Detail |
|---|---|
| machine name not declared in the spec | `hidden state machine: code moves \`<name>\` through states the spec never declares` — one per name, args = every state seen |
| declared machine, state not in `states` | `undeclared state \`refunded\` (hidden state)` — one per state |
| declared machine, `from -> to` not allowed | `undeclared transition \`paid -> pending\` at <at>` — one per pair, first `at` wins |

Both states must be declared before a pair counts as an undeclared *transition*;
otherwise the state findings already cover it.

## Finding hidden state machines

Agents: when a module has state, extract it before changing it. Look for

- a `status` / `state` / `phase` / `stage` field typed as an enum or a string
  union (`"idle" | "running" | "done"`);
- a **cluster of booleans** that really encode one lifecycle (`isPaid`,
  `isShipped`, `isRefunded` — at most one should be true);
- **nullable timestamps** marking progress (`paid_at`, `shipped_at`,
  `refunded_at`): `null → some` is a transition.

Then:

1. list the values the field actually holds — those are the `states`;
2. for every assignment, note the current-state check that guards it
   (`if (order.status === "paid") order.status = "shipped"`) and emit one entry
   per distinct `from -> to` with `at` pointing at that line — the guardless ones
   are precisely the bugs;
3. declare the machine as the code behaves *today* (so `check` gives you the
   graph: unreachable states, dead ends, skipped `require` steps), then `verify`
   against the extracted `transitions`;
4. only then change code and spec together — a new transition becomes a spec
   change a human can review.

The checker warns when a sort has a `status`/`state`/`phase`/`stage`/`step`
field and no machine declares it; treat that warning as the work item.

## `forbidden relation`

A structural negative: the relation carries **no law** (a law on it is a `check`
error), and `verify` flags **any** matching fact.

```
sort File
forbidden relation fs_import_under_routers(f: File)
```

Pair it with a grep extractor (above): a clean tree emits zero tuples → exit
0; one banned import → a violation → exit 1.

## Worked example

A single-sort spec with a dependency-direction law:

```
sort Module { layer: Int }
relation depends_on(a: Module, b: Module)
law depends_on(a, b) { b.layer <= a.layer }
```

Facts extracted from a tree whose edges all point inward:

```json
{
  "instances": {
    "Module": [
      { "id": "core", "fields": { "layer": 0 } },
      { "id": "cli",  "fields": { "layer": 2 } }
    ]
  },
  "tuples": { "depends_on": [ ["cli", "core"] ] }
}
```

```sh
hiker verify arch.tent --facts arch.facts.json
# OK: 0 violations across 1 laws
```

Add one outward edge (`["core", "cli"]`) to `depends_on` and re-run → one
violation, exit 1:

```
verify FAILED: 1 violation(s):
  depends_on (line 3): core, cli — law violated by these facts
```

## Verify the loop

Confirm `verify` actually catches drift: add one outward edge to the facts (an
inner module depending on an outer one) and watch the violation appear. Revert.
