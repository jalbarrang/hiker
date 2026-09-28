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
item      := sort | relation | law
sort      := "sort" Ident ( "{" field ("," field)* "}" )?
field     := Ident ":" Ident                 // type: "Int" or a sort name
relation  := "forbidden"? "relation" Ident "(" param ("," param)* ")"
param     := Ident ":" Ident                 // name : sort
law       := "law" Ident "(" Ident ("," Ident)* ")" "{" clause* "}"
clause    := pred ( "=>" pred )?             // optional implication
pred      := expr op expr
expr      := Int | Ident ( "." Ident )?      // literal | arg | arg.field
op        := "==" | "<=" | "<" | ">=" | ">"
```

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

## Type rules ("intent compiles")

The checker rejects:

1. a relation parameter whose sort is undeclared;
2. a sort field whose type is an undeclared sort;
3. a law referencing an unknown relation, or with the wrong number of arguments;
4. `x.field` where `x` isn't a law argument or the field doesn't exist on its sort;
5. an ordering comparison (`<= < >= >`) on non-`Int` operands;
6. `==` between mismatched sorts;
7. a law attached to a `forbidden` relation (it allows no facts, so a law is meaningless).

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
| framework | proptest | fast-check (vitest) | Hypothesis (pytest) |

Names and field names must match the `.tent` spec exactly.

## Generated tests, cache, and discovery

Everything `gen` writes lands under `.hiker-cache/` (gitignore it); the `.tent`
file is the single source of truth. Each runner needs a small committed shim to
find the dotted cache dir. Full per-language wiring is in `gen.md`.

## Limits

- Laws are comparisons + implication only: no arithmetic, no enumerated literals.
- **Totality** (every case covered, fallback behavior) is not expressible — cover
  it with a normal test.
- `check` proves internal coherence, not implementation conformance.
