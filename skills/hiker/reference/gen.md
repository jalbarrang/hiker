# `gen` — wire property tests from a spec

Goal: turn the laws into runnable property tests against the real implementation,
so a violation fails loudly. Output is a **gitignored artifact** under
`.hiker-cache/`; the `.tent` stays the source of truth.

```sh
hiker gen .hiker/tents/<slug>/<slug>.tent --target rust|ts|python --module <import>
```

- `--module` is the system-under-test the tests call into: a Rust crate name, a
  TS import path, or a Python module name.
- No `-o` → writes `.hiker-cache/<target>/<default-name>`.
- `gen` refuses to emit from intent that doesn't `check`.
- `--target` may also name an **external backend plugin** for a language hiker
  doesn't ship — see below.

## Correspondence (by convention)

The SUT must expose a **type per sort**, a **function per relation**, and a
**transition function per machine**, with names and fields matching the spec.
The generated test builds random sort values, calls the relation function, and
asserts it equals the law's oracle.

| spec | Rust | TypeScript | Python |
|---|---|---|---|
| sort w/ fields | `struct` | object / interface | dataclass (kwargs) |
| no-field sort | `u32` id | `number` | `int` |
| relation | `fn r(&a,&b)->bool` | `r(a,b):boolean` | `r(a,b)->bool` |
| machine | `fn m_can_transition(from:&str,to:&str)->bool` | `m_can_transition(from,to):boolean` | `m_can_transition(from,to)->bool` |
| framework | proptest | fast-check / vitest | Hypothesis / pytest |

## Derived relations are skipped

A **derived** relation (`relation reaches(a: M, b: M) = imports+`) has no facts
and no implementation — it is the transitive closure of its base relation, and
`verify` computes it. So `gen` emits **no test** for a law on it (there is no
function to call); the law is enforced at `verify` time over the base facts.
Derived laws therefore never appear in generated output — don't look for them,
and don't stub a `reaches` function to satisfy a test that isn't there.

## Machines (transition tables)

A `machine` is an explicit state set plus the transitions it allows, so `gen`
emits one **exhaustive** test per machine instead of a random property test:

| | emitted |
|---|---|
| Rust | `#[test] fn machine_<name>()` after the `proptest! { }` block |
| TypeScript | `test("machine <name>", ...)` |
| Python | `def test_machine_<name>():` |

Each test asserts, for **every** `(from, to)` pair in `states x states`, that
`<machine>_can_transition(from, to)` equals the spec's `Machine::allows`, and
that the undeclared state `"__hiker_undeclared__"` is rejected both as `from`
and as `to` for every declared state (an implementation that quietly accepts a
hidden state fails here). Failures name the pair:

```text
order: pending -> shipped expected false
```

State names are strings in all three targets, so the mapping from your enum (or
whatever the SUT really uses) to the spec's names lives in the SUT, in that one
function. A spec with machines and no laws still emits a valid file: the
proptest/fast-check/Hypothesis import and block are omitted when nothing uses
them.

## Discovery (all runners skip dotted dirs — wire a bridge)

The cache dir starts with a dot, which every test runner skips during globbing.
Add a committed shim once:

- **Rust** — `tests/<name>.rs` containing
  `include!("../.hiker-cache/rust/generated.rs");`. cargo discovers `tests/`.
- **TypeScript** — `tests/<name>.test.ts` containing
  `import "../.hiker-cache/ts/generated.test.ts";`. Point vitest `include` at
  `tests/**`.
- **Python** — pass the explicit file path to pytest:
  `pytest .hiker-cache/python/test_generated.py`. Add a `conftest.py` that puts
  the SUT dir on `sys.path`.

## External backends (languages hiker doesn't ship)

Any target other than `rust | ts | python` is looked up as an executable:
`.hiker/backends/<target>` in the repo, or `hiker-backend-<target>` on `PATH`.
No crate change is needed to target a new language.

The plugin is run once per `gen`. It reads a JSON **request** on stdin —
`{ "version": 2, "target", "module", "spec" }` — and writes a JSON
**response** on stdout: `{ "filename": "generated_test.go", "code": "..." }`.
A non-zero exit fails `gen` and prints the plugin's stderr. The full wire shape
(the ABI) is in `crates/hiker/src/backends/plugin.rs` and the README.

Wire **v2** (`spec` fields):

- `relations[].acyclic: bool` — the relation's own facts must form no cycle.
- `relations[].closure_of: string | null` — `null` for a base relation, the base
  relation's name for a derived one (`= base+`).
- `machines[]: { name, states, initial, terminal, transitions: [{from, to}],
  requires: [{first, then}] }` — `initial` is `null` if the spec omitted it.

Two obligations that come with v2: a plugin **must skip** any law whose relation
has a non-null `closure_of` (derived relations are structural, so there is no
implementation function to call — see the in-tree backends), and should emit the
equivalent of the `<machine>_can_transition` table test above for each machine.

When wiring a new language, prefer shipping the plugin as a committed (or
installed) executable and pointing `--target` at it — don't fork hiker.

## Gen-first

A fresh checkout has no generated tests. Run `gen` before the test command (CI
does it as a pre-test step). A typical `package.json`:

```json
{
  "scripts": {
    "intent": "hiker check .hiker",
    "pretest": "hiker gen .hiker/tents/<slug>/<slug>.tent --target ts --module <import>"
  }
}
```

## Verify the loop

Confirm the test actually catches drift: temporarily break the implementation so
it contradicts a law (e.g. collapse the distinction the spec forbids) and watch
the generated property test fail with a shrunk counterexample. Revert.
