//! External backend plugins — backends that live outside the crate.
//!
//! A target hiker doesn't ship is looked up as an executable:
//!
//!   1. `.hiker/backends/<target>` in the current directory (repo-local), then
//!   2. `hiker-backend-<target>` on `PATH`.
//!
//! The plugin is invoked once per `gen`. It reads a JSON **request** on stdin
//! (the checked `Spec`, plus the target name and `--module`) and writes a JSON
//! **response** on stdout (the file name and its contents). Anything on stderr
//! is surfaced verbatim when the plugin exits non-zero.
//!
//! ```text
//! stdin : { "version": 2, "target": "go", "module": "geofence", "spec": { ... } }
//! stdout: { "filename": "generated.go", "code": "package geofence\n..." }
//! ```
//!
//! The wire shape in this module **is the plugin ABI**: the `Wire*` types below
//! describe it, `PROTOCOL_VERSION` tracks it, and `wire_shape_is_stable` pins it.
//! It is deliberately *not* the internal `ast` serialization — plugins get a
//! clean, documented document, and an AST refactor doesn't silently move the
//! contract under them.
//!
//! # Version history
//!
//! **v2** — `spec.machines` (state machines with their transitions and
//! `require` orderings), and the two new relation flags `acyclic` (the base
//! facts must form no cycle) and `closure_of` (`null`, or the base relation
//! this one is the transitive closure of). One consequence a plugin **must**
//! honour: a law whose relation has a non-null `closure_of` is *derived* —
//! there are no facts of its own and no implementation to call, so skip it
//! rather than emitting a test against a function that cannot exist.
//!
//! **v1** — sorts, relations, laws.

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::ast::{Clause, CmpOp, Expr, Law, Machine, Pred, Spec, Ty};

use super::{EmitOptions, Generated};

/// Version of the request/response shape. A plugin may refuse one it doesn't
/// know; hiker refuses nothing — the field exists so plugins can evolve.
///
/// 2 added `spec.machines` and the relation flags `acyclic` / `closure_of`
/// (see the module docs).
pub const PROTOCOL_VERSION: u32 = 2;

/// The system-under-test-agnostic way to find an external backend for `target`.
/// Returns `None` when no executable matches (or the name isn't a bare name).
pub fn resolve(target: &str) -> Option<Plugin> {
    let path = std::env::var_os("PATH");
    resolve_in(target, Path::new(".hiker/backends"), path.as_deref())
}

/// `resolve` with the local dir and `PATH` injected, so tests don't have to
/// touch the process cwd or environment.
fn resolve_in(target: &str, local_dir: &Path, path: Option<&OsStr>) -> Option<Plugin> {
    if !is_valid_name(target) {
        return None;
    }
    if let Some(program) = executable_in(local_dir, target) {
        return Some(Plugin::new(target, program));
    }
    let name = format!("hiker-backend-{target}");
    let dirs = path.map(std::env::split_paths).into_iter().flatten();
    for dir in dirs {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if let Some(program) = executable_in(&dir, &name) {
            return Some(Plugin::new(target, program));
        }
    }
    None
}

/// A bare target name — alphanumerics, `-`, `_`. Keeps `--target ../../x` from
/// turning into a path traversal against `.hiker/backends/`.
fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn executable_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let candidate = dir.join(name);
    if candidate.is_file() {
        return Some(candidate);
    }
    #[cfg(windows)]
    {
        let candidate = dir.join(format!("{name}.exe"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// A discovered external backend, ready to run.
#[derive(Debug, Clone)]
pub struct Plugin {
    target: String,
    program: PathBuf,
}

impl Plugin {
    fn new(target: &str, program: PathBuf) -> Self {
        Plugin {
            target: target.to_string(),
            program,
        }
    }

    /// The executable hiker will run.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Run the plugin: send the checked spec as JSON on stdin, read the
    /// generated file back as JSON on stdout. Every failure — spawn, non-zero
    /// exit, bad JSON — is an `Err` carrying the plugin's own stderr when it
    /// has any.
    pub fn generate(&self, spec: &Spec, opts: &EmitOptions) -> Result<Generated, String> {
        let request = Request {
            version: PROTOCOL_VERSION,
            target: &self.target,
            module: &opts.module,
            spec: SpecWire::from(spec),
        };
        let payload = serde_json::to_string(&request).map_err(|e| {
            format!(
                "cannot serialize spec for backend `{}`: {e}",
                self.program.display()
            )
        })?;
        let response = self.run(&payload)?;
        Ok(Generated {
            filename: response.filename,
            code: response.code,
        })
    }

    fn run(&self, payload: &str) -> Result<Response, String> {
        let mut child = Command::new(&self.program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run backend `{}`: {e}", self.program.display()))?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("backend `{}` has no stdin", self.program.display()))?;

        // Write the request on its own thread. A plugin that streams output
        // before draining stdin would otherwise deadlock against us. A write
        // error just means it stopped reading — the exit status is the signal.
        let output = std::thread::scope(|scope| {
            scope.spawn(move || {
                let _ = stdin.write_all(payload.as_bytes());
            });
            child.wait_with_output()
        })
        .map_err(|e| format!("backend `{}` failed: {e}", self.program.display()))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stderr = stderr.trim();
            let base = format!(
                "backend `{}` exited with {}",
                self.program.display(),
                output.status
            );
            return Err(match stderr.is_empty() {
                true => base,
                false => format!("{base}: {stderr}"),
            });
        }

        let stdout = String::from_utf8(output.stdout).map_err(|_| {
            format!(
                "backend `{}` wrote non-UTF-8 output",
                self.program.display()
            )
        })?;
        serde_json::from_str(&stdout).map_err(|e| {
            format!(
                "backend `{}` returned an invalid response (expected \
                 {{\"filename\": <str>, \"code\": <str>}}): {e}",
                self.program.display()
            )
        })
    }
}

/// The JSON request written to a plugin's stdin.
#[derive(Serialize)]
struct Request<'a> {
    version: u32,
    target: &'a str,
    module: &'a str,
    spec: SpecWire<'a>,
}

/// The JSON response read from a plugin's stdout.
#[derive(Deserialize)]
struct Response {
    filename: String,
    code: String,
}

// ---------------------------------------------------------------------------
// Wire types — the plugin ABI. See the module docs.
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct SpecWire<'a> {
    sorts: Vec<SortWire<'a>>,
    relations: Vec<RelationWire<'a>>,
    laws: Vec<LawWire<'a>>,
    machines: Vec<MachineWire<'a>>,
}

#[derive(Serialize)]
struct SortWire<'a> {
    name: &'a str,
    fields: Vec<FieldWire<'a>>,
}

#[derive(Serialize)]
struct FieldWire<'a> {
    name: &'a str,
    #[serde(rename = "type")]
    ty: TyWire<'a>,
}

/// `{ "kind": "int" }` or `{ "kind": "sort", "name": "Team" }`.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TyWire<'a> {
    Int,
    Sort { name: &'a str },
}

#[derive(Serialize)]
struct RelationWire<'a> {
    name: &'a str,
    forbidden: bool,
    acyclic: bool,
    /// `null` for a base relation; the base's name for a derived (`= base+`) one.
    closure_of: Option<&'a str>,
    params: Vec<ParamWire<'a>>,
}

#[derive(Serialize)]
struct ParamWire<'a> {
    name: &'a str,
    sort: &'a str,
}

#[derive(Serialize)]
struct MachineWire<'a> {
    name: &'a str,
    states: &'a [String],
    /// `null` when the spec declared no `initial` (a check error, but wire data
    /// must still round-trip).
    initial: Option<&'a str>,
    terminal: &'a [String],
    transitions: Vec<TransitionWire<'a>>,
    requires: Vec<RequireWire<'a>>,
}

#[derive(Serialize)]
struct TransitionWire<'a> {
    from: &'a str,
    to: &'a str,
}

#[derive(Serialize)]
struct RequireWire<'a> {
    first: &'a str,
    then: &'a str,
}

#[derive(Serialize)]
struct LawWire<'a> {
    relation: &'a str,
    args: &'a [String],
    clauses: Vec<ClauseWire<'a>>,
}

/// `{ "kind": "compare", "lhs": ..., "op": "<=", "rhs": ... }` or
/// `{ "kind": "implies", "antecedent": ..., "consequent": ... }`.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ClauseWire<'a> {
    Compare(PredWire<'a>),
    Implies {
        antecedent: PredWire<'a>,
        consequent: PredWire<'a>,
    },
}

#[derive(Serialize)]
struct PredWire<'a> {
    lhs: ExprWire<'a>,
    op: &'static str,
    rhs: ExprWire<'a>,
}

/// `{ "kind": "field", "arg": "b", "field": "layer" }`,
/// `{ "kind": "int", "value": 0 }`, or `{ "kind": "arg", "name": "a" }`.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ExprWire<'a> {
    Field { arg: &'a str, field: &'a str },
    Int { value: i64 },
    Arg { name: &'a str },
}

impl<'a> From<&'a Spec> for SpecWire<'a> {
    fn from(spec: &'a Spec) -> Self {
        SpecWire {
            sorts: spec
                .sorts
                .iter()
                .map(|s| SortWire {
                    name: &s.name,
                    fields: s
                        .fields
                        .iter()
                        .map(|f| FieldWire {
                            name: &f.name,
                            ty: match &f.ty {
                                Ty::Int => TyWire::Int,
                                Ty::Sort(name) => TyWire::Sort { name },
                            },
                        })
                        .collect(),
                })
                .collect(),
            relations: spec
                .relations
                .iter()
                .map(|r| RelationWire {
                    name: &r.name,
                    forbidden: r.forbidden,
                    acyclic: r.acyclic,
                    closure_of: r.closure_of.as_deref(),
                    params: r
                        .params
                        .iter()
                        .map(|p| ParamWire {
                            name: &p.name,
                            sort: &p.sort,
                        })
                        .collect(),
                })
                .collect(),
            laws: spec.laws.iter().map(LawWire::from).collect(),
            machines: spec.machines.iter().map(MachineWire::from).collect(),
        }
    }
}

impl<'a> From<&'a Machine> for MachineWire<'a> {
    fn from(machine: &'a Machine) -> Self {
        MachineWire {
            name: &machine.name,
            states: &machine.states,
            initial: machine.initial.as_deref(),
            terminal: &machine.terminal,
            transitions: machine
                .transitions
                .iter()
                .map(|t| TransitionWire {
                    from: &t.from,
                    to: &t.to,
                })
                .collect(),
            requires: machine
                .requires
                .iter()
                .map(|r| RequireWire {
                    first: &r.first,
                    then: &r.then,
                })
                .collect(),
        }
    }
}

impl<'a> From<&'a Law> for LawWire<'a> {
    fn from(law: &'a Law) -> Self {
        LawWire {
            relation: &law.relation,
            args: &law.args,
            clauses: law.clauses.iter().map(ClauseWire::from).collect(),
        }
    }
}

impl<'a> From<&'a Clause> for ClauseWire<'a> {
    fn from(clause: &'a Clause) -> Self {
        match clause {
            Clause::Compare(pred) => ClauseWire::Compare(pred.into()),
            Clause::Implies { ante, cons, .. } => ClauseWire::Implies {
                antecedent: ante.into(),
                consequent: cons.into(),
            },
        }
    }
}

impl<'a> From<&'a Pred> for PredWire<'a> {
    fn from(pred: &'a Pred) -> Self {
        PredWire {
            lhs: (&pred.lhs).into(),
            op: op_symbol(pred.op),
            rhs: (&pred.rhs).into(),
        }
    }
}

impl<'a> From<&'a Expr> for ExprWire<'a> {
    fn from(expr: &'a Expr) -> Self {
        match expr {
            Expr::Field { arg, field } => ExprWire::Field { arg, field },
            Expr::Int(value) => ExprWire::Int { value: *value },
            Expr::Arg(name) => ExprWire::Arg { name },
        }
    }
}

/// The source-level spelling of a comparison, so a plugin reads `"<="` rather
/// than a Rust variant name.
fn op_symbol(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "==",
        CmpOp::Le => "<=",
        CmpOp::Lt => "<",
        CmpOp::Ge => ">=",
        CmpOp::Gt => ">",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    /// A spec exercising every wire shape: typed + int fields, a forbidden
    /// relation, an acyclic one, a derived (`= base+`) one, a comparison
    /// clause, an implication with an int literal, and a machine.
    const SPEC: &str = "\
sort Team
sort Module { layer: Int, owner: Team }
forbidden relation imports_banned(a: Module, b: Module)
relation depends_on(a: Module, b: Module)
acyclic relation imports(a: Module, b: Module)
relation reaches(a: Module, b: Module) = imports+
law depends_on(a, b) { b.layer <= a.layer }
law depends_on(a, b) { a.owner == b.owner => b.layer <= 0 }
machine order {
  states pending, shipped, cancelled
  initial pending
  terminal shipped, cancelled
  pending -> shipped, cancelled
  require pending before shipped
}
";

    fn spec() -> Spec {
        parser::parse(SPEC).unwrap()
    }

    /// Only the unix-only tests below use these; gating keeps the test build
    /// warning-free on Windows.
    #[cfg(unix)]
    fn opts() -> EmitOptions {
        EmitOptions {
            module: "geofence".to_string(),
        }
    }

    #[cfg(unix)]
    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hiker_plugin_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    fn write_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).unwrap();
    }

    #[test]
    fn wire_shape_is_stable() {
        let json = serde_json::to_value(SpecWire::from(&spec())).unwrap();

        assert_eq!(json["sorts"][0]["name"], "Team");
        assert_eq!(json["sorts"][0]["fields"].as_array().unwrap().len(), 0);
        assert_eq!(json["sorts"][1]["fields"][0]["type"]["kind"], "int");
        assert_eq!(json["sorts"][1]["fields"][1]["type"]["kind"], "sort");
        assert_eq!(json["sorts"][1]["fields"][1]["type"]["name"], "Team");

        assert_eq!(json["relations"][0]["name"], "imports_banned");
        assert_eq!(json["relations"][0]["forbidden"], true);
        assert_eq!(json["relations"][0]["params"][0]["name"], "a");
        assert_eq!(json["relations"][0]["params"][0]["sort"], "Module");

        // v2 relation flags: a plain base relation is neither acyclic nor derived
        assert_eq!(json["relations"][0]["acyclic"], false);
        assert_eq!(json["relations"][0]["closure_of"], serde_json::Value::Null);
        assert_eq!(json["relations"][2]["name"], "imports");
        assert_eq!(json["relations"][2]["acyclic"], true);
        assert_eq!(json["relations"][2]["closure_of"], serde_json::Value::Null);
        // a derived relation points at its base
        assert_eq!(json["relations"][3]["name"], "reaches");
        assert_eq!(json["relations"][3]["closure_of"], "imports");

        let law = &json["laws"][0];
        assert_eq!(law["relation"], "depends_on");
        assert_eq!(law["args"], serde_json::json!(["a", "b"]));

        let compare = &law["clauses"][0];
        assert_eq!(compare["kind"], "compare");
        assert_eq!(compare["op"], "<=");
        assert_eq!(compare["lhs"]["kind"], "field");
        assert_eq!(compare["lhs"]["arg"], "b");
        assert_eq!(compare["lhs"]["field"], "layer");
        assert_eq!(compare["rhs"]["kind"], "field");
        assert_eq!(compare["rhs"]["arg"], "a");

        let implies_law = &json["laws"][1];
        let implies = &implies_law["clauses"][0];
        assert_eq!(implies["kind"], "implies");
        assert_eq!(implies["antecedent"]["op"], "==");
        assert_eq!(implies["antecedent"]["lhs"]["kind"], "field");
        assert_eq!(implies["antecedent"]["lhs"]["arg"], "a");
        assert_eq!(implies["antecedent"]["lhs"]["field"], "owner");
        assert_eq!(implies["antecedent"]["rhs"]["kind"], "field");
        assert_eq!(implies["antecedent"]["rhs"]["field"], "owner");

        let consequent = &implies["consequent"];
        assert_eq!(consequent["op"], "<=");
        assert_eq!(consequent["lhs"]["field"], "layer");
        assert_eq!(consequent["rhs"]["kind"], "int");
        assert_eq!(consequent["rhs"]["value"], 0);

        // v2: machines, with their table and orderings
        let machine = &json["machines"][0];
        assert_eq!(machine["name"], "order");
        assert_eq!(
            machine["states"],
            serde_json::json!(["pending", "shipped", "cancelled"])
        );
        assert_eq!(machine["initial"], "pending");
        assert_eq!(
            machine["terminal"],
            serde_json::json!(["shipped", "cancelled"])
        );
        assert_eq!(machine["transitions"].as_array().unwrap().len(), 2);
        assert_eq!(machine["transitions"][0]["from"], "pending");
        assert_eq!(machine["transitions"][0]["to"], "shipped");
        assert_eq!(machine["transitions"][1]["to"], "cancelled");
        assert_eq!(machine["requires"][0]["first"], "pending");
        assert_eq!(machine["requires"][0]["then"], "shipped");
    }

    #[test]
    #[cfg(unix)]
    fn resolves_repo_local_before_path() {
        let dir = tmp_dir("resolve");
        let local = dir.join("backends");
        std::fs::create_dir_all(&local).unwrap();
        let local_prog = local.join("go");
        write_script(&local_prog, "#!/bin/sh\nexit 0\n");

        // Local `.hiker/backends/<target>` wins.
        let found = resolve_in("go", &local, None).unwrap();
        assert_eq!(found.program(), local_prog);

        // Falls back to `hiker-backend-<target>` on PATH.
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let on_path = bin.join("hiker-backend-go");
        write_script(&on_path, "#!/bin/sh\nexit 0\n");
        let path = std::env::join_paths([bin.as_path()]).unwrap();
        let found = resolve_in("go", &dir.join("nope"), Some(&path)).unwrap();
        assert_eq!(found.program(), on_path);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_unknown_and_traversal_names() {
        let missing = Path::new("/nonexistent_hiker_xyz");
        assert!(resolve_in("nope", missing, None).is_none());
        assert!(resolve_in("../evil", missing, None).is_none());
        assert!(resolve_in("", missing, None).is_none());
    }

    #[test]
    #[cfg(unix)]
    fn generate_round_trips_request_and_response() {
        let dir = tmp_dir("roundtrip");
        let received = dir.join("request.json");
        let prog = dir.join("hiker-backend-go");
        // Save stdin for inspection, then answer with the ABI envelope. The
        // heredoc is quoted so the `\n` stays a JSON escape, not a real newline.
        let response = r#"{"filename":"generated.go","code":"package geofence\n"}"#;
        write_script(
            &prog,
            &format!(
                "#!/bin/sh\ncat > \"{}\"\ncat <<'EOF'\n{response}\nEOF\n",
                received.display()
            ),
        );
        let plugin = Plugin::new("go", prog);

        let out = plugin.generate(&spec(), &opts()).unwrap();
        assert_eq!(out.filename, "generated.go");
        assert_eq!(out.code, "package geofence\n");

        let sent: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&received).unwrap()).unwrap();
        assert_eq!(sent["version"], PROTOCOL_VERSION);
        assert_eq!(sent["version"], 2);
        assert_eq!(sent["target"], "go");
        assert_eq!(sent["module"], "geofence");
        assert_eq!(sent["spec"]["relations"][1]["name"], "depends_on");
        assert_eq!(sent["spec"]["machines"][0]["name"], "order");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn generate_surfaces_plugin_stderr() {
        let dir = tmp_dir("stderr");
        let prog = dir.join("hiker-backend-go");
        write_script(
            &prog,
            "#!/bin/sh\ncat >/dev/null\necho 'go: unknown sort Module' >&2\nexit 3\n",
        );
        let plugin = Plugin::new("go", prog);

        let err = plugin.generate(&spec(), &opts()).unwrap_err();
        assert!(err.contains("exited with"), "{err}");
        assert!(err.contains("unknown sort Module"), "{err}");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn generate_rejects_a_malformed_response() {
        let dir = tmp_dir("badjson");
        let prog = dir.join("hiker-backend-go");
        write_script(&prog, "#!/bin/sh\ncat >/dev/null\necho 'not json'\n");
        let plugin = Plugin::new("go", prog);

        let err = plugin.generate(&spec(), &opts()).unwrap_err();
        assert!(err.contains("invalid response"), "{err}");
        assert!(err.contains("filename"), "{err}");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
