# hiker

A tiny DSL for stating **architectural intent** that *compiles* — plus a bridge
that turns that intent into property tests (Rust, TypeScript, Python) so your
real code can't quietly drift away from it.

> **Why.** AI agents preserve the *local* shape of a module but get creative with
> the *global* semantics of an architecture — collapsing a distinction to make a
> test pass, in a diff that looks reasonable. hiker puts the intent in a compiled
> artifact so that collapse becomes a **compile error** and a **failing test**
> instead of silent drift.

You *pitch a tent* — intent files use the `.tent` extension (in-**tent** →
intent) and live in `.hiker/`.

## Three safety nets

1. **Intent compiles.** Incoherent intent is a *type error*. Feed a latitude
   into a longitude bound and `hiker check` rejects it — the collapse can't even
   be stated.
2. **Intent is enforced.** Generated property tests (oracle = the law) fail when
   the real code contradicts a law over *random* inputs.
3. **Intent conforms.** `hiker verify` evaluates the *same* laws over *facts
   extracted from the real codebase* (an import graph, a banned-import grep), so
   **structural** invariants (dependency direction, "no fs under routers/") fail
   on a real violation, not just a generated one. See
   [`crates/hiker/skills/hiker/reference/verify.md`](crates/hiker/skills/hiker/reference/verify.md).

## The language (4 concepts)

| Concept | What it is | Example |
|---|---|---|
| **sort** | a kind of entity | `sort GeoBox { south: Int, north: Int, west: Int, east: Int }` |
| **relation** | a named, *typed* relationship | `relation contains(b: GeoBox, p: Place)` |
| **law** | the predicate(s) that must hold | `b.south <= p.lat`, `p.lat <= b.north` |
| **well-formedness** | when a relation is valid to state | enforced via the relation's parameter sorts |

A law body is comparisons, implicitly AND-ed. A clause may be an implication
`a => b` (lowers to `!a || b` in every backend) — useful for conditional
invariants like determinism: `a.tag == b.tag => a.status == b.status`.

### Graphs and flows

Architecture rules often only hold across **chains**, and many bugs live in
**hidden state machines**: a `status` field every handler assigns, which an
agent can "fix" by adding a shortcut nobody reviews.

```
acyclic relation imports(a: Module, b: Module)    // verify reports any cycle
relation reaches(a: Module, b: Module) = imports+ // laws over indirect chains

machine order_status {
  states cart, placed, paid, shipped, cancelled
  initial cart
  terminal shipped, cancelled
  cart -> placed
  placed -> paid, cancelled
  paid -> shipped
  require paid before shipped   // check prints the path that skips it
}
```

`check` proves the machine is coherent (reachable, no dead ends, `require`
holds on every path). `gen` pins `order_status_can_transition(from, to)` to
the table. `verify` flags code transitions the table lacks, states it doesn't
list, and state machines the spec never declares. `check` also warns about a
`status`/`state`/`phase` field with no machine.

hiker checks itself this way: [`.hiker/hiker.tent`](.hiker/hiker.tent) pins its
own import direction and CLI pipeline flow, over facts from
[`scripts/extract_hiker_facts.py`](scripts/extract_hiker_facts.py).

Full grammar + type rules: [`crates/hiker/skills/hiker/reference/grammar.md`](crates/hiker/skills/hiker/reference/grammar.md).
Worked specs: [`.hiker/geofence.tent`](.hiker/geofence.tent),
[`.hiker/checkout.tent`](.hiker/checkout.tent).

## Pipeline

```
.tent text ─lexer→ tokens ─parser→ AST ─checker→ "intent compiles" ✅/❌
                                     │            (language-agnostic front end)
                                     ├─backend→ rust   → proptest
                                     │          ts     → fast-check    → catches drift
                                     │          python → Hypothesis        (random)
                                     └─verify─→ facts.json → conformance    (structural)
```

The front end (lexer/parser/checker) is language-agnostic; only the backend is
target-specific. A target hiker doesn't ship is resolved as an **external
backend plugin**, so a new language is an out-of-tree executable, not a crate
change:

```sh
# ships in the box
hiker gen .hiker/geofence.tent --target rust|ts|python

# any other language: put `hiker-backend-go` on PATH, or `.hiker/backends/go`
# in the repo. It reads the checked spec as JSON on stdin and writes
# {"filename", "code"} to stdout.
hiker gen .hiker/geofence.tent --target go
```

## Install

**macOS / Linux:**

```sh
# stable (default)
curl -fsSL https://raw.githubusercontent.com/jalbarrang/hiker/stable/install | sh
# latest beta
curl -fsSL https://raw.githubusercontent.com/jalbarrang/hiker/stable/install | sh -s -- --channel beta
```

**Windows (PowerShell):**

```powershell
# stable (default)
irm https://raw.githubusercontent.com/jalbarrang/hiker/stable/install.ps1 | iex
# latest beta (pass options via a scriptblock)
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jalbarrang/hiker/stable/install.ps1))) -Channel beta
```

The installer drops `hiker.exe` in `%USERPROFILE%\.hiker\bin` and adds it to your
user PATH (restart the terminal to pick it up).

Or build from source: `cargo build --release -p hiker` → `target/release/hiker`.

**GitHub Actions (no install step):**

```yaml
- uses: jalbarrang/hiker@v0
  with:
    spec: .hiker/geofence.tent          # runs `hiker check`
```

```yaml
- uses: jalbarrang/hiker@v0
  with:
    spec: .hiker/geofence.tent          # with facts: runs `hiker verify`
    facts: facts.json                   # path to your extractor's output
```

Omit `spec` to just install the binary onto `PATH` and run `hiker` yourself
(e.g. `hiker gen` before your test step). Inputs: `version` (exact, e.g.
`1.2.3`), `channel` (`stable` | `beta`), `spec`, `facts`. Pinning the action to
an exact release tag (`@v1.2.3`) installs that same hiker version; the moving
major tag (`@v0`) tracks the latest stable. Linux, macOS, and Windows runners
are supported.

## Commands

```sh
hiker check  .hiker/geofence.tent                   # does intent compile?
hiker check  .hiker                                 # dirs recurse for .tent files
hiker check                                         # no args: reads .hikerconf globs
hiker gen    .hiker/geofence.tent --target rust --module geofence   # emit the test bridge
hiker gen    .hiker/geofence.tent --target ts --module ../src/geo
hiker verify .hiker/geofence.tent --facts facts.json   # conformance over extracted facts
hiker init                                         # create .hiker/, .hikerconf, gitignore cache
hiker skill  --project                              # install the agent skill in this repo
hiker skill  --user                                 # install it for your user account
hiker --version
```

- `check` accepts files and/or directories (searched recursively for `.tent`).
  With no paths it reads `.hikerconf` from the current directory:
  `{ "files": [".hiker/**/*.tent"] }`.
- `--target` is a built-in backend (`rust | ts | python`, default `rust`) or an
  external backend plugin — `.hiker/backends/<target>` or `hiker-backend-<target>`
  on `PATH`. See [External backends](#external-backends).
- `--module` sets the system-under-test import (crate / import path / module).
- `gen` refuses to emit from intent that does not `check`.
- `verify` evaluates laws over extracted `--facts` (structural conformance); a
  `forbidden relation` flags any matching fact.
- `check` **warns** on a relation with no law (declared but unenforced) and
  **errors** on an empty law body (constrains nothing).
- `init [<path>]` prepares a folder (default: current directory) to use hiker:
  creates `.hiker/`, writes `.hikerconf` with
  `{ "files": [".hiker/**/*.tent"] }`, and adds `.hiker-cache/` to
  `.gitignore`. Existing files are left untouched, so it is safe to re-run.
- `skill` writes the bundled agent skill (`SKILL.md` + `reference/`) to
  `.agents/skills/hiker` — under the current project (`--project`) or your home
  directory (`--user`). With no flag it prompts; `--dir <path>` installs to a
  custom location. The files are embedded in the binary, so no network is
  needed and the skill always matches the hiker version.

## Generated tests are disposable

`gen` writes to **`.hiker-cache/`** (gitignored). The `.tent` file is the single
source of truth; tests are regenerated, never committed — so **run `hiker gen`
before running tests** (CI does this as a pre-test step). Each runner skips
dotted dirs, so the examples wire discovery explicitly:

| Target | Discovery | Runner |
|---|---|---|
| rust | committed `include!` shim in `tests/` | `cargo test` |
| ts | committed shim in `tests/` imports the cache file | `vitest` |
| python | pass the cache file path to pytest | `pytest` |

## External backends

Any target that isn't `rust`, `ts`, or `python` is looked up as an executable:

1. `.hiker/backends/<target>` in the current directory (repo-local), then
2. `hiker-backend-<target>` on `PATH`.

hiker runs it once per `gen`, sends a JSON **request** on stdin, and reads a JSON
**response** from stdout:

```jsonc
// stdin  — the checked spec, the target, and `--module`
{ "version": 1, "target": "go", "module": "geofence",
  "spec": {
    "sorts":     [ { "name": "Module", "fields": [ { "name": "layer", "type": { "kind": "int" } } ] } ],
    "relations": [ { "name": "depends_on", "forbidden": false,
                     "params": [ { "name": "a", "sort": "Module" }, { "name": "b", "sort": "Module" } ] } ],
    "laws":      [ { "relation": "depends_on", "args": ["a", "b"],
                     "clauses": [ { "kind": "compare",
                                    "lhs": { "kind": "field", "arg": "b", "field": "layer" },
                                    "op": "<=",
                                    "rhs": { "kind": "field", "arg": "a", "field": "layer" } } ] } ]
  }
}

// stdout — where to write, and what
{ "filename": "generated_test.go", "code": "package geofence\n..." }
```

- A non-zero exit fails `gen`; the plugin's stderr is printed verbatim.
- Anything on stdout that isn't the response envelope is an error.
- The shape is the ABI (`version: 1`); a plugin may refuse a version it doesn't know.

A new language is therefore an out-of-tree executable — no crate change. Only
the built-in backends live in `crates/hiker/src/backends/`.

## See it catch the bug

`examples/geofence` reproduces the exact mistake: to reuse the box-overlap
code, an agent turns a place into a zero-area box — but crosses the axes,
writing longitude into the latitude slots. The diff looks reasonable and passes
square-box tests, yet `contains` now answers yes for points plainly outside.
The generated property test catches it every time while `overlaps` keeps
passing.

```sh
hiker gen .hiker/geofence.tent --target rust --module geofence
cargo test -p geofence                    # correct: 2 property tests pass
cargo test -p geofence --features buggy   # buggy: law_contains FAILS
```

The same spec drives the other shipped backends: `--target ts` emits a
fast-check/vitest test and `--target python` a Hypothesis/pytest test — point
them at a system-under-test of the same shape and the law is enforced there too.

## Releases

Channel = branch: push `stable` for a semver release, `beta` for a prerelease.
See [`docs/RELEASING.md`](docs/RELEASING.md).

## Layout

```
crates/hiker/         the compiler + CLI (lexer, parser, checker, backends + plugin ABI)
crates/hiker/skills/  the agent skill (SKILL.md + reference/), embedded in the binary
.hiker/geofence.tent  the worked-example intent spec
examples/geofence/    system-under-test the generated tests run against (Rust)
scripts/ + install    release-version resolver + channel-aware installer (install.ps1 = Windows)
action.yml            composite GitHub Action: install hiker + check/verify in CI
docs/RELEASING.md     the release/channel model
```

Status: all three backends working, CI green (fmt → clippy `-D warnings` →
test), channel-based releases wired.
