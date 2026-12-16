# hiker grammar reference

The `.tent` language: grammar, type rules, CLI, and the codegen model. Read this
before writing or editing any spec. Per-command flows live next to this file
(`create.md`, `gen.md`).

## CLI

```sh
hiker check  [<path>...]
hiker gen    <file.tent> [--target <name>] [-o <out>] [--module <name>]
hiker verify <file.tent> --facts <facts.json>
```

- `check` paths may be `.tent` files or directories (searched recursively for
  `.tent`). With no paths it reads `.hikerconf` from the current directory —
  JSON: `{ "files": [".hiker/**/*.tent"] }` (glob patterns).
- `--target` defaults to `rust`. Built-in targets: `rust`, `ts`, `python`; any
  other name resolves to an external backend plugin (see `gen.md`).
- `--module` is the system-under-test import the tests call into: a Rust crate
  name, a TS import path, or a Python module name (default `sut`).
- With no `-o`, output goes to `.hiker-cache/<target>/<default-name>`
  (`generated.rs` / `generated.test.ts` / `test_generated.py`).
- `gen` refuses to emit from intent that does not `check`.
- `verify` evaluates the spec's laws against extracted facts (structural
  conformance). See `verify.md` for the fact format and population modes.

## Grammar (v0)

```
spec      := item*
item      := sort | relation | law | machine
sort      := "sort" Ident ( "{" field ("," field)* "}" )?
field     := Ident ":" Ident                 // type: "Int" or a sort name
relation  := ("forbidden" | "acyclic")? "relation" Ident
             "(" param ("," param)* ")" ( "=" Ident "+" )?
param     := Ident ":" Ident                 // name : sort
law       := "law" Ident "(" Ident ("," Ident)* ")" "{" clause* "}"
clause    := pred ( "=>" pred )?             // optional implication
pred      := expr op expr
expr      := Int | Ident ( "." Ident )?      // literal | arg | arg.field
op        := "==" | "<=" | "<" | ">=" | ">"
machine   := "machine" Ident "{" mitem* "}"
mitem     := "states" names | "initial" Ident | "terminal" names
           | "require" Ident "before" Ident | Ident "->" names
names     := Ident ("," Ident)*
```

`acyclic`, `machine`, and the words inside a machine body are contextual: they
are ordinary names everywhere else. Inside a machine, `x -> ...` always means
`x` is a state.

- Comments: `//` to end of line.
- A law body's clauses are implicitly AND-ed.
- `a => b` (implication) lowers to `!a || b` (`not a or b` in Python).
- A **`forbidden` relation** states a structural negative: it carries **no law**
  (a law on it is a check error), and `verify` treats *any* matching fact as a
  violation. Unary relations (predicates) like `is_adapter(m: Module)` already
  parse — a relation may take 0..n params. Example:

  ```
  sort File
  forbidden relation fs_import_under_routers(f: File)
  ```

## Graphs: `acyclic` and derived relations

Architecture is a graph, and many rules only hold over *chains*:

```
sort Module { layer: Int, front: Int }

acyclic relation imports(a: Module, b: Module)   // no import cycles, ever
law imports(a, b) { b.layer <= a.layer }          // each edge points down

relation reaches(a: Module, b: Module) = imports+ // every indirect chain
law reaches(a, b) { a.front == 1 => b.front == 1 } // front end never reaches out
```

- `acyclic` — `verify` reports every cycle in the relation's facts, as a path.
- `= base+` — a **derived** relation: `verify` computes it as the transitive
  closure of `base`'s facts (never supply its tuples yourself) and checks its
  laws over every pair, naming the chain on failure. A law on a single edge
  can't see `a → x → b`; a law on the closure can.
- Both must be binary over one sort; a derived relation's sorts must match its
  base. Derived relations are structural only: `gen` emits no test for them.

## Flows: `machine`

A field like `status` that code assigns freely is a **hidden state machine**.
Declare it so the allowed moves are written down:

```
machine order_status {
  states cart, placed, paid, shipped, delivered, cancelled, refunded
  initial cart
  terminal delivered, cancelled, refunded   // a run may stop here
  cart -> placed
  placed -> paid, cancelled
  paid -> shipped, refunded
  shipped -> delivered
  delivered -> refunded
  require paid before shipped               // every path to shipped visits paid
}
```

The same shape models a **flow** (ordered steps, e.g. hiker's own pipeline in
`.hiker/hiker.tent`). Three nets apply:

| Net | Catches |
|---|---|
| `check` | unknown/duplicate states, no `initial`, a state unreachable from `initial`, a dead end (non-terminal state with no way out), a `require` that some path skips — printed as that path |
| `gen` | `<machine>_can_transition(from, to)` disagreeing with the table on any pair, or accepting an undeclared state |
| `verify` | code transitions (facts) not in the table, states the table lacks, and machines the spec doesn't declare at all |

`check` also **warns** when a sort has a field named `status`, `state`,
`phase`, `stage`, or `step` and no machine named `<sort_snake>_<field>`
declares it (`Order.status` → `machine order_status`).

## Type rules ("intent compiles")

The checker rejects:

1. a relation parameter whose sort is undeclared;
2. a sort field whose type is an undeclared sort;
3. a law referencing an unknown relation, or with the wrong number of arguments;
4. `x.field` where `x` isn't a law argument or the field doesn't exist on its sort;
5. an ordering comparison (`<= < >= >`) on non-`Int` operands;
6. `==` between mismatched sorts;
7. a law attached to a `forbidden` relation (it allows no facts, so a law is meaningless);
8. an `acyclic` or derived relation that isn't binary over one sort, or a derived
   relation whose base is unknown, derived, `forbidden`, or of other sorts;
9. an incoherent `machine` (see the table above).

Rule 4 is the anti-collapse guard: because relation parameters are typed, a law
argument has a known sort, and you cannot borrow a field it doesn't have.

## Worked shape (the canonical example)

```
sort Place { lat: Int, lon: Int }
sort GeoBox { south: Int, north: Int, west: Int, east: Int }

relation overlaps(a: GeoBox, b: GeoBox)
relation contains(b: GeoBox, p: Place)

law overlaps(a, b) {
  a.south <= b.north
  b.south <= a.north
  a.west <= b.east
  b.west <= a.east
}

law contains(b, p) {
  b.south <= p.lat
  p.lat <= b.north
  b.west <= p.lon
  p.lon <= b.east
}
```

The canonical spec lives at `.hiker/geofence.tent`; `examples/geofence` is a
Rust system-under-test of the same shape.

Implication, for a conditional invariant such as determinism:

```
relation same_classification(a: CoreError, b: CoreError)
law same_classification(a, b) {
  a.tag == b.tag => a.status == b.status
}
```

## Codegen model

Per law, one property test that:
1. generates random values per field (Int → small range; no-field sort → small
   identity id), 2. builds the argument values, 3. computes the law as an
   **oracle** (AND of clauses), 4. calls the SUT function of the same name,
   5. asserts the implementation equals the oracle.

The law is the source of truth; the implementation is on trial.

## Correspondence (by convention)

| Concept | Rust | TypeScript | Python |
|---|---|---|---|
| sort with fields | `struct` w/ matching fields | object / interface | class (kwargs) |
| no-field sort | `u32` identity | `number` | `int` |
| relation | `fn name(&a, &b) -> bool` | `name(a, b): boolean` | `name(a, b) -> bool` |
| machine `m` | `fn m_can_transition(from: &str, to: &str) -> bool` | `m_can_transition(from, to): boolean` | `m_can_transition(from, to) -> bool` |
| framework | proptest | fast-check (vitest) | Hypothesis (pytest) |

Names and field names must match the `.tent` spec exactly.

## Generated tests, cache, and discovery

Everything `gen` writes lands under `.hiker-cache/` (gitignore it); the `.tent`
file is the single source of truth. Each runner needs a small committed shim to
find the dotted cache dir. Full per-language wiring is in `gen.md`.

## Limits

- Laws are comparisons + implication only: no arithmetic, no enumerated literals.
- Machines check *which* moves are allowed, not *when* (no guards on data);
  pair a transition with a law or a normal test for its precondition.
- **Totality** (every case covered, fallback behavior) is not expressible — cover
  it with a normal test.
- `check` proves internal coherence, not implementation conformance.
