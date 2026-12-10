//! Backends — stage 4, generalized.
//!
//! The front end (lexer → parser → checker) is language-agnostic: it produces a
//! checked `Spec`. A **backend** turns that one `Spec` into a property-test file
//! for a specific target language and framework. Adding a language = adding a
//! backend; the front end never changes.
//!
//! Every backend emits, per law, a test that:
//!   1. generates random values per field,
//!   2. builds the argument values,
//!   3. computes the law as an ORACLE (AND of its predicates),
//!   4. calls the implementation of the same name,
//!   5. asserts implementation == oracle.
//!
//! Two spec constructs are structural, so they get no law test:
//!   - a **derived** relation (`relation reaches(a: M, b: M) = imports+`) has
//!     no facts and no implementation; `verify` computes its closure. A law on
//!     it is skipped (see `is_derived`).
//!   - a **machine** is an explicit transition table, so each backend emits an
//!     exhaustive test pinning `<machine>_can_transition(from, to)` to all
//!     `states x states` pairs plus an undeclared state in either position.
//!
//! A language hiker doesn't ship doesn't need a crate change: `resolve` falls
//! back to an external **plugin** (see `plugin.rs`). Built-in targets win, so
//! `rust`/`ts`/`python` always mean the in-tree backends.

use crate::ast::Spec;

pub mod plugin;
pub mod python;
pub mod rust;
pub mod typescript;

/// Knobs a backend needs that aren't in the spec itself.
pub struct EmitOptions {
    /// The system-under-test module the generated tests import from:
    /// a Rust crate name, a TS import path, or a Python module name.
    pub module: String,
}

/// A code generator for one target language.
pub trait Backend {
    /// Emit a complete, ready-to-run test file as a string.
    fn emit(&self, spec: &Spec, opts: &EmitOptions) -> String;

    /// The conventional file name for this target's generated tests,
    /// e.g. `generated.rs`. Used to build default cache paths.
    fn default_filename(&self) -> &'static str;
}

/// Resolve a `--target` name to a backend. Returns `None` for unknown targets.
pub fn for_target(target: &str) -> Option<Box<dyn Backend>> {
    match target {
        "rust" => Some(Box::new(rust::RustBackend)),
        "ts" => Some(Box::new(typescript::TypeScriptBackend)),
        "python" => Some(Box::new(python::PythonBackend)),
        _ => None,
    }
}

/// Whether `relation` is derived (`= base+`), and so structural: `verify`
/// computes its closure and no implementation exists to call. Backends skip any
/// law on such a relation — emitting one would look for a function that cannot
/// exist.
pub(crate) fn is_derived(spec: &Spec, relation: &str) -> bool {
    spec.relations
        .iter()
        .any(|r| r.name == relation && r.closure_of.is_some())
}

/// The state every machine test must see rejected: it is declared nowhere, so
/// an implementation that accepts it carries hidden state the spec cannot see.
pub(crate) const UNDECLARED_STATE: &str = "__hiker_undeclared__";

/// The list of built-in target names (for help text and validation). Targets
/// outside this list are resolved as external plugins by `resolve`.
pub const TARGETS: &[&str] = &["rust", "ts", "python"];

/// The outcome of code generation: the file's conventional name and its code.
/// A plugin reports both; a built-in backend derives the name from the trait.
#[derive(Debug)]
pub struct Generated {
    /// The backend's conventional file name, e.g. `generated.rs`.
    pub filename: String,
    /// The complete generated file contents.
    pub code: String,
}

/// A resolved `--target`: an in-tree backend or an external plugin.
pub enum Resolved {
    Builtin(Box<dyn Backend>),
    Plugin(plugin::Plugin),
}

impl Resolved {
    /// Produce this target's test file for `spec`. Only plugins can fail (a
    /// process that won't run, exits non-zero, or answers with bad JSON);
    /// in-tree backends always emit.
    pub fn generate(&self, spec: &Spec, opts: &EmitOptions) -> Result<Generated, String> {
        match self {
            Resolved::Builtin(backend) => Ok(Generated {
                filename: backend.default_filename().to_string(),
                code: backend.emit(spec, opts),
            }),
            Resolved::Plugin(plugin) => plugin.generate(spec, opts),
        }
    }
}

/// Resolve a `--target` name: a built-in backend if the name matches one, else
/// an external plugin found on disk or `PATH` (see `plugin::resolve`).
pub fn resolve(target: &str) -> Option<Resolved> {
    if let Some(backend) = for_target(target) {
        return Some(Resolved::Builtin(backend));
    }
    plugin::resolve(target).map(Resolved::Plugin)
}
