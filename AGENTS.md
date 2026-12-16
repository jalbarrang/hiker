# AGENTS.md

## What this is

hiker is a Rust workspace: a tiny DSL compiler + CLI that turns architectural
intent (`.tent` files) into property tests for Rust/TS/Python. The compiler is a
classic four-stage pipeline (lexer → parser → checker → backend); each stage
reads the previous stage's output and nothing earlier. The authoritative list of
backend targets lives in `crates/hiker/src/backends/mod.rs` (`TARGETS`), not here.

Dependency direction: `crates/hiker` is the tool; `examples/geofence` is a
system-under-test that consumes generated output — it never feeds back into the
crate.

## Stack

| Area | Tech |
|---|---|
| Compiler + CLI | Rust (edition 2021, MSRV pinned in `clippy.toml`) |
| Rust test bridge | `proptest` |
| TS test bridge | `fast-check` + `vitest` |
| Python test bridge | `Hypothesis` + `pytest` |
| Commit linting | cocogitto (`cog`), config in `cog.toml` |
| CI / release | GitHub Actions (`.github/workflows/`) |

## Commands

| Task | Command |
|---|---|
| Check intent | `cargo run -p hiker -- check .hiker/geofence.tent` |
| Generate tests | `cargo run -p hiker -- gen .hiker/geofence.tent --target rust --module geofence -o .hiker-cache/rust/generated.rs` |
| Verify conformance | `cargo run -p hiker -- verify <spec.tent> --facts <facts.json>` |
| hiker verifies hiker | `python3 scripts/extract_hiker_facts.py > .hiker-cache/hiker-facts.json && cargo run -p hiker -- verify .hiker/hiker.tent --facts .hiker-cache/hiker-facts.json` |
| Unit tests | `cargo test -p hiker` |
| Lint (must be clean) | `cargo clippy --all-targets -- -D warnings` (gen both rust bridges first: geofence + `checkout.tent -o .hiker-cache/rust/checkout.rs`, see ci.yml) |
| Format check | `cargo fmt --check` |
| Resolve a release version | `scripts/release-version.sh --channel stable --bump minor` |
| Cut a release | push to `stable` / `beta`, or run the `release` workflow |

## Rules

- **No `unwrap()` in non-test code.** Banned via `disallowed-methods` in
  `clippy.toml`; tests opt out with the crate-level `#![cfg_attr(test, allow(...))]`
  in `lib.rs`. Use `?` / `.expect("reason")`.
- **Conventional Commits are enforced.** `commit-msg` hook (`.githooks/`,
  activated by `core.hooksPath`) runs `cog verify`. A plain YAML scalar with
  `": "` in it breaks `cog.toml`-adjacent parsing — unrelated, but see Gotchas.
- **`.tent` is the source of truth; generated tests are disposable.** Everything
  `gen` emits lands in `.hiker-cache/` (gitignored). Never commit generated
  tests. Run `gen` **before** any test command — a fresh checkout has none.
- **The checker owns "intent compiles".** `crates/hiker/src/checker.rs` is the
  only place that decides coherence. A relation with **no law** is a warning
  (`warnings()`); an **empty law body** is an error (`check_law`). Keep new
  coherence rules here, with a collect-all-errors style (don't stop at first).
- **Backends must agree on lowering.** Each backend in `crates/hiker/src/backends/`
  re-lowers clauses; implication `a => b` MUST lower to `!a || b` (`not a or b`
  in Python). The runtime interpreter (`eval.rs`) is bound by the same rule —
  diverging lowerings are a bug, and there are tests pinning it in each.
- **`verify` is conformance over EXTERNAL facts; hiker never extracts.** The
  extractors (import graph → `facts.json`, grep → forbidden tuples) live in the
  consuming repo, not the crate. Owner of the fact format + population modes:
  `crates/hiker/src/verify.rs` + `crates/hiker/skills/hiker/reference/verify.md`.
- **Spec↔code correspondence is by name convention** (documented in each
  backend). The generated tests call functions/structs that must match the
  `.tent` names; a mismatch fails at the target compiler, not in `check`.
- **Adding a language = adding a `Backend` — or, out-of-tree, a plugin.**
  In-tree: implement the trait in `backends/`, register it in `for_target` +
  `TARGETS` (`backends/mod.rs`, the owner of the target list). Out-of-tree: no
  crate change — `backends::resolve` falls back to `backends/plugin.rs`, which
  runs `.hiker/backends/<target>` or `hiker-backend-<target>` on `PATH`. The
  plugin wire format (`plugin.rs` `Wire*` + `PROTOCOL_VERSION`) **is the ABI**:
  it's deliberately not the `ast` serialization, and `wire_shape_is_stable` pins
  it. Built-in names always win, so `rust`/`ts`/`python` never hit a plugin.
- **Release channel = git branch.** `stable` → semver, `beta` → prerelease. The
  version is computed by `scripts/release-version.sh` and **stamped into
  `crates/hiker/Cargo.toml` by CI at build time** — do not hand-bump it. Every
  release publishes a GitHub Release with cross-compiled binaries; **stable**
  releases additionally publish the crate to crates.io (`publish-crate` job,
  gated on the GitHub Release; needs the `CARGO_REGISTRY_TOKEN` repo secret)
  and force-move the major tag (`v0`, `v1`, …) that pins the composite GitHub
  Action (`action.yml` at the repo root — it bundles `install`/`install.ps1`,
  so those scripts' flags are part of the action's contract).
- **hiker's own architecture is a spec.** `.hiker/hiker.tent` pins import
  direction (`layer`), no cycles, the front end never reaching target/fact code
  (`front`), and the CLI pipeline flow (no command acts on unchecked intent).
  Adding a module means adding it to `LAYERS` in `scripts/extract_hiker_facts.py`
  (the script fails loudly otherwise). CI's `self-verify` job enforces it.
- **Machines are flows.** `machine` (ast `Machine`) is checked in `checker.rs`
  (reachability, dead ends, `require` with a witness path), emitted as a
  transition-table test by every backend (`<name>_can_transition`), and
  conformance-checked by `verify` over `transitions` facts.
- **Renames keep `.tent`.** The extension is independent of the binary name; the
  pun (you *pitch a tent*) is deliberate. Don't rename it.

## Key paths

```
crates/hiker/src/
  lexer.rs parser.rs ast.rs   front end: text → tokens → AST
  checker.rs                  "intent compiles" — coherence + lints (warnings())
  eval.rs                     runtime law interpreter (verify's truth oracle)
  facts.rs                    JSON fact model + loader + type-check vs spec
  verify.rs                   conformance: eval laws over facts; forbidden negatives
  backends/mod.rs             Backend trait, for_target(), TARGETS, resolve() (owner)
  backends/plugin.rs          external-backend lookup + JSON wire ABI (plugin contract)
  backends/{rust,typescript,python}.rs   codegen per target
  skill.rs                    embedded agent skill installer (`hiker skill`)
  init.rs                     project scaffolding (`hiker init`)
  main.rs                     CLI: check / gen / verify / skill / --version
crates/hiker/skills/hiker/    the agent skill (SKILL.md + reference/), embedded in the binary
.hiker/geofence.tent          canonical worked-example spec
.hiker/checkout.tent          state-machine example (order lifecycle)
.hiker/hiker.tent             hiker's own architecture + pipeline flow
examples/geofence/            system-under-test the generated Rust tests run against
examples/checkout/            SUT for checkout.tent's transition-table test
scripts/extract_hiker_facts.py  extractor: hiker source → facts for hiker.tent
scripts/release-version.sh    channel + version resolver
install                       channel-aware installer (repo slug: jalbarrang/hiker)
.github/workflows/            ci.yml (fmt→clippy→test), release.yml (channels)
```
