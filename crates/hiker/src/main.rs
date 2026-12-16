//! hiker CLI — wires the four compiler stages into two commands.
//!
//!   hiker check [<path>...]
//!       Lex + parse + check. Each path may be a `.tent` file or a directory,
//!       which is searched recursively for `.tent` files. With no paths, reads
//!       `.hikerconf` (JSON: `{ "files": ["<glob>", ...] }`) from the current
//!       directory. Prints a summary per file and exits 0 if every spec
//!       compiles, or prints the errors and exits 1.
//!
//!   hiker gen <file.tent> [--target <t>] [-o <out>] [--module <name>]
//!       Checks first (refuses to generate from incoherent intent), then writes
//!       the test bridge for the chosen target. `--module` is the
//!       system-under-test crate/import/module name (default: sut).
//!       With no `-o`, output goes to `.hiker-cache/<target>/<default-name>`.
//!       `--crate` is accepted as an alias for `--module`.
//!
//!       The target may be a built-in backend (`rust`, `ts`, `python`) or any
//!       external **backend plugin**: an executable resolved as
//!       `.hiker/backends/<target>` or `hiker-backend-<target>` on `PATH`. A
//!       plugin reads the checked spec as JSON on stdin and writes
//!       `{"filename", "code"}` to stdout — see `backends/plugin.rs`.
//!
//!   hiker verify <file.tent> --facts <facts.json>
//!       Checks first, then evaluates the spec's laws against facts extracted
//!       from a real codebase (the JSON `--facts` file): import cycles, laws
//!       over derived (`= base+`) relations, and code transitions against each
//!       declared `machine`. Exits 0 if everything holds, or prints each
//!       violation and exits 1.
//!
//!   hiker skill [--project | --user] [--dir <path>]
//!       Installs the bundled agent skill (SKILL.md + reference/) into
//!       `.agents/skills/hiker` in the current project or the user's home
//!       directory. With no target flag it prompts for project vs user.
//!
//!   hiker init [<path>]
//!       Prepares a folder (default: current directory) to use hiker: creates
//!       `.hiker/`, writes `.hikerconf` with the default `.tent` glob, and
//!       ensures `.hiker-cache/` is in `.gitignore`. Existing files are kept.

// Tests write temp files and use `.unwrap()` for brevity; production code may not
// (see the disallowed-methods ban in clippy.toml).
#![cfg_attr(test, allow(clippy::disallowed_methods))]

use std::io::{IsTerminal, Write};
use std::process::ExitCode;

use hiker::backends::{self, EmitOptions};
use hiker::skill::Layout;
use hiker::{checker, facts, init, parser, skill, verify};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => cmd_check(&args[1..]),
        Some("gen") => cmd_gen(&args[1..]),
        Some("verify") => cmd_verify(&args[1..]),
        Some("skill") => cmd_skill(&args[1..]),
        Some("init") => cmd_init(&args[1..]),
        Some("--version" | "-V" | "version") => {
            println!("hiker {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("usage:");
            eprintln!(
                "  hiker check <path>...           (files or directories searched for .tent)"
            );
            eprintln!("  hiker gen   <file.tent> [--target <t>] [-o <out>] [--module <name>]");
            eprintln!(
                "              (built-ins: {}; any other name is an external plugin)",
                backends::TARGETS.join("|")
            );
            eprintln!("  hiker verify <file.tent> --facts <facts.json>");
            eprintln!("  hiker skill [--project | --user] [--dir <path>]");
            eprintln!("              (install the bundled agent skill)");
            eprintln!("  hiker init [<path>]");
            eprintln!("              (create .hiker/, .hikerconf, and gitignore .hiker-cache/)");
            ExitCode::FAILURE
        }
    }
}

/// Read + parse a file into a checked Spec. Returns the spec or exits with the
/// errors printed.
fn load_checked(path: &str) -> Result<hiker::ast::Spec, ExitCode> {
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read `{path}`: {e}");
            return Err(ExitCode::FAILURE);
        }
    };
    let spec = match parser::parse(&src) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("parse error: {e}");
            return Err(ExitCode::FAILURE);
        }
    };
    if let Err(errors) = checker::check(&spec) {
        eprintln!("intent does not compile ({} error(s)):", errors.len());
        for e in &errors {
            eprintln!("  {e}");
        }
        return Err(ExitCode::FAILURE);
    }
    // Non-fatal lints (e.g. a relation with no law): surface but don't fail.
    for w in checker::warnings(&spec) {
        eprintln!("  {w}");
    }
    Ok(spec)
}

/// The `.hikerconf` shape: a JSON object with a `files` list of glob patterns
/// (e.g. `".hiker/**/*.tent"`). Patterns may also match directories, which are
/// searched recursively for `.tent` files.
#[derive(serde::Deserialize)]
struct HikerConf {
    files: Vec<String>,
}

/// Expand `.hikerconf` glob patterns into concrete paths. Returns an error
/// string suitable for printing.
fn conf_paths(conf_src: &str) -> Result<Vec<String>, String> {
    let conf: HikerConf =
        serde_json::from_str(conf_src).map_err(|e| format!("invalid .hikerconf: {e}"))?;
    let mut paths = Vec::new();
    for pattern in &conf.files {
        let entries = glob::glob(pattern).map_err(|e| format!("invalid glob `{pattern}`: {e}"))?;
        for entry in entries {
            let p = entry.map_err(|e| format!("cannot read `{pattern}` match: {e}"))?;
            paths.push(p.to_string_lossy().into_owned());
        }
    }
    if paths.is_empty() {
        return Err("no files matched the globs in .hikerconf".to_string());
    }
    Ok(paths)
}

fn cmd_check(args: &[String]) -> ExitCode {
    // With no paths, fall back to `.hikerconf` in the current directory.
    let paths: Vec<String> = if args.is_empty() {
        match std::fs::read_to_string(".hikerconf") {
            Ok(src) => match conf_paths(&src) {
                Ok(paths) => paths,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            },
            Err(_) => {
                eprintln!(
                    "usage: hiker check <path>...   (each path is a .tent file or a directory)"
                );
                eprintln!(
                    "       with no paths, reads .hikerconf: {{ \"files\": [\"<glob>\", ...] }}"
                );
                return ExitCode::FAILURE;
            }
        }
    } else {
        args.to_vec()
    };

    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for arg in &paths {
        let p = std::path::Path::new(arg);
        if p.is_dir() {
            let before = files.len();
            if let Err(e) = collect_tents(p, &mut files) {
                eprintln!("error: cannot read `{arg}`: {e}");
                return ExitCode::FAILURE;
            }
            if files.len() == before {
                eprintln!("error: no .tent files found under `{arg}`");
                return ExitCode::FAILURE;
            }
        } else {
            files.push(p.to_path_buf());
        }
    }
    files.sort();
    files.dedup();

    let many = files.len() > 1;
    let mut failed = 0usize;
    for file in &files {
        let path = file.to_string_lossy();
        match load_checked(&path) {
            Ok(spec) => {
                let prefix = if many {
                    format!("{path}: ")
                } else {
                    String::new()
                };
                println!(
                    "{prefix}OK: {} sorts, {} relations, {} laws, {} machines",
                    spec.sorts.len(),
                    spec.relations.len(),
                    spec.laws.len(),
                    spec.machines.len()
                );
            }
            Err(_) => {
                if many {
                    eprintln!("{path}: FAILED");
                }
                failed += 1;
            }
        }
    }
    if many {
        println!("checked {} files, {failed} failed", files.len());
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Recursively collect every `.tent` file under `dir` (depth-first, sorted by
/// the caller). Hidden directories are descended into — `.hiker/` is the
/// conventional home for specs.
fn collect_tents(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_tents(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "tent") {
            out.push(path);
        }
    }
    Ok(())
}

fn cmd_gen(args: &[String]) -> ExitCode {
    // Parse: <file> [--target <t>] [-o <out>] [--module <name>]
    let mut path: Option<&str> = None;
    let mut out: Option<String> = None;
    let mut module = "sut".to_string();
    let mut target = "rust".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => {
                i += 1;
                out = args.get(i).cloned();
            }
            "--target" => {
                i += 1;
                if let Some(t) = args.get(i) {
                    target = t.clone();
                }
            }
            "--module" | "--crate" => {
                i += 1;
                if let Some(m) = args.get(i) {
                    module = m.clone();
                }
            }
            other if path.is_none() => path = Some(other),
            other => {
                eprintln!("unexpected argument `{other}`");
                return ExitCode::FAILURE;
            }
        }
        i += 1;
    }

    let Some(path) = path else {
        eprintln!(
            "usage: hiker gen <file.tent> [--target {}] [-o <out>] [--module <name>]",
            backends::TARGETS.join("|")
        );
        return ExitCode::FAILURE;
    };

    // Resolve the target up front: a built-in backend, else an external plugin.
    let Some(backend) = backends::resolve(&target) else {
        eprintln!(
            "unknown target `{target}`. built-in targets: {}",
            backends::TARGETS.join(", ")
        );
        eprintln!(
            "external backends are discovered as `.hiker/backends/{target}` \
             or `hiker-backend-{target}` on PATH"
        );
        return ExitCode::FAILURE;
    };

    let spec = match load_checked(path) {
        Ok(s) => s,
        Err(code) => return code,
    };

    // A plugin reports its own file name, so generation runs before the default
    // output path can be derived.
    let generated = match backend.generate(&spec, &EmitOptions { module }) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    // Default output: .hiker-cache/<target>/<backend's file name>.
    let out = out.unwrap_or_else(|| format!(".hiker-cache/{target}/{}", generated.filename));
    // Create the output directory (e.g. .hiker-cache/rust/) if needed.
    if let Some(parent) = std::path::Path::new(&out).parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                eprintln!("error: cannot create `{}`: {e}", parent.display());
                return ExitCode::FAILURE;
            }
        }
    }
    if let Err(e) = std::fs::write(&out, &generated.code) {
        eprintln!("error: cannot write `{out}`: {e}");
        return ExitCode::FAILURE;
    }
    println!(
        "wrote {out} ({} laws, {} machines -> {target} tests)",
        spec.laws.len(),
        spec.machines.len()
    );
    ExitCode::SUCCESS
}

fn cmd_skill(args: &[String]) -> ExitCode {
    let mut scope: Option<Layout> = None;
    let mut custom_dir: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--project" => scope = Some(Layout::Project),
            "--user" | "--global" => scope = Some(Layout::User),
            "--dir" => {
                i += 1;
                match args.get(i) {
                    Some(path) => custom_dir = Some(path.clone()),
                    None => {
                        eprintln!("error: --dir requires a path");
                        return ExitCode::FAILURE;
                    }
                }
            }
            other => {
                eprintln!("unexpected argument `{other}`");
                eprintln!("usage: hiker skill [--project | --user] [--dir <path>]");
                return ExitCode::FAILURE;
            }
        }
        i += 1;
    }

    let dir = if let Some(dir) = custom_dir {
        if scope.is_some() {
            eprintln!("error: --dir cannot be combined with --project or --user");
            return ExitCode::FAILURE;
        }
        std::path::PathBuf::from(dir)
    } else {
        let scope = match scope {
            Some(s) => s,
            None => match prompt_scope() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            },
        };
        let cwd = match std::env::current_dir() {
            Ok(cwd) => cwd,
            Err(e) => {
                eprintln!("error: cannot determine current directory: {e}");
                return ExitCode::FAILURE;
            }
        };
        match scope.dir(&cwd) {
            Ok(dir) => dir,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        }
    };

    match skill::install_to(&dir) {
        Ok(count) => {
            println!("installed hiker skill ({count} files) -> {}", dir.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Ask the user whether to install for this project or their user account.
fn prompt_scope() -> Result<Layout, String> {
    if !std::io::stdin().is_terminal() {
        return Err("no install target given; pass --project, --user, or --dir <path>".to_string());
    }
    println!("Install the hiker agent skill:");
    println!("  [p] project  .agents/skills/hiker   (this repository)");
    println!("  [u] user     ~/.agents/skills/hiker  (all repositories)");
    print!("choice [p/u]: ");
    std::io::stdout()
        .flush()
        .map_err(|e| format!("cannot write prompt: {e}"))?;
    let mut input = String::new();
    std::io::stdin()
        .read_line(&mut input)
        .map_err(|e| format!("cannot read choice: {e}"))?;
    match input.trim().to_ascii_lowercase().as_str() {
        "p" | "project" => Ok(Layout::Project),
        "u" | "user" => Ok(Layout::User),
        other => Err(format!("unknown choice `{other}` (expected p or u)")),
    }
}

fn cmd_init(args: &[String]) -> ExitCode {
    let mut path: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            other if path.is_none() && !other.starts_with('-') => path = Some(other),
            other => {
                eprintln!("unexpected argument `{other}`");
                eprintln!("usage: hiker init [<path>]");
                return ExitCode::FAILURE;
            }
        }
    }
    let root = path.map_or_else(|| std::path::PathBuf::from("."), std::path::PathBuf::from);

    match init::init(&root) {
        Ok(report) => {
            let (dir, config, gitignore) = init::paths(&root);
            if report.created_dir {
                println!("created {}", dir.display());
            } else {
                println!("exists  {} (left unchanged)", dir.display());
            }
            if report.wrote_config {
                println!("wrote   {} (files: .hiker/**/*.tent)", config.display());
            } else {
                println!("exists  {} (left unchanged)", config.display());
            }
            if report.updated_gitignore {
                println!("updated {} (+ .hiker-cache/)", gitignore.display());
            } else {
                println!(
                    "exists  {} (already ignores .hiker-cache/)",
                    gitignore.display()
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_verify(args: &[String]) -> ExitCode {
    // Parse: <file.tent> --facts <facts.json>
    let mut path: Option<&str> = None;
    let mut facts_path: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--facts" => {
                i += 1;
                facts_path = args.get(i).map(String::as_str);
            }
            other if path.is_none() => path = Some(other),
            other => {
                eprintln!("unexpected argument `{other}`");
                return ExitCode::FAILURE;
            }
        }
        i += 1;
    }

    let (Some(path), Some(facts_path)) = (path, facts_path) else {
        eprintln!("usage: hiker verify <file.tent> --facts <facts.json>");
        return ExitCode::FAILURE;
    };

    ExitCode::from(run_verify(path, facts_path))
}

/// The verify pipeline, returning a process exit code (0 = ok, 1 = failure).
/// Split out from `cmd_verify` so it can be unit-tested without spawning a
/// process (`ExitCode` is opaque and not comparable).
fn run_verify(spec_path: &str, facts_path: &str) -> u8 {
    let Ok(spec) = load_checked(spec_path) else {
        return 1;
    };

    let facts = match facts::load(facts_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };

    if let Err(errors) = facts::check_facts(&spec, &facts) {
        eprintln!("facts do not match spec ({} error(s)):", errors.len());
        for e in &errors {
            eprintln!("  {e}");
        }
        return 1;
    }

    let violations = verify::verify(&spec, &facts);
    if violations.is_empty() {
        println!(
            "OK: 0 violations across {} laws, {} machines",
            spec.laws.len(),
            spec.machines.len()
        );
        0
    } else {
        eprintln!("verify FAILED: {} violation(s):", violations.len());
        for v in &violations {
            eprintln!(
                "  {} (line {}): {} \u{2014} {}",
                v.relation,
                v.law_line,
                v.args.join(", "),
                v.detail
            );
        }
        1
    }
}

#[cfg(test)]
mod tests {
    use super::{collect_tents, conf_paths, run_verify};

    fn write_temp(tag: &str, contents: &str) -> String {
        let mut p = std::env::temp_dir();
        p.push(format!("hiker_verify_{}_{tag}", std::process::id()));
        std::fs::write(&p, contents).unwrap();
        p.to_string_lossy().into_owned()
    }

    const SPEC: &str = "\
sort Module { layer: Int }
relation depends_on(a: Module, b: Module)
law depends_on(a, b) { b.layer <= a.layer }
";

    const INSTANCES: &str = r#""instances": { "Module": [
        { "id": "cli",  "fields": { "layer": 2 } },
        { "id": "core", "fields": { "layer": 0 } }
    ] }"#;

    #[test]
    fn conf_paths_expands_globs() {
        let mut root = std::env::temp_dir();
        root.push(format!("hiker_conf_{}", std::process::id()));
        let nested = root.join("tents").join("deep");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(root.join("a.tent"), "").unwrap();
        std::fs::write(nested.join("b.tent"), "").unwrap();

        let conf = format!(r#"{{ "files": ["{}/**/*.tent"] }}"#, root.display());
        let mut paths = conf_paths(&conf).unwrap();
        paths.sort();
        assert_eq!(paths.len(), 2);
        assert!(paths[0].ends_with("a.tent"));
        assert!(paths[1].ends_with("b.tent"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn conf_paths_rejects_bad_json_and_empty_matches() {
        assert!(conf_paths("not json")
            .unwrap_err()
            .contains("invalid .hikerconf"));
        let err = conf_paths(r#"{ "files": ["/nonexistent_hiker_xyz/**/*.tent"] }"#).unwrap_err();
        assert!(err.contains("no files matched"));
    }

    #[test]
    fn collect_tents_recurses_and_filters() {
        let mut root = std::env::temp_dir();
        root.push(format!("hiker_collect_{}", std::process::id()));
        let nested = root.join("tents").join("deep");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(root.join("a.tent"), "").unwrap();
        std::fs::write(nested.join("b.tent"), "").unwrap();
        std::fs::write(nested.join("ignored.txt"), "").unwrap();

        let mut found = Vec::new();
        collect_tents(&root, &mut found).unwrap();
        found.sort();
        assert_eq!(found, vec![root.join("a.tent"), nested.join("b.tent")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn verify_succeeds_on_inward_facts() {
        let spec = write_temp("ok.tent", SPEC);
        let facts = write_temp(
            "ok.json",
            &format!(r#"{{ {INSTANCES}, "tuples": {{ "depends_on": [ ["cli","core"] ] }} }}"#),
        );
        assert_eq!(run_verify(&spec, &facts), 0);
    }

    #[test]
    fn verify_fails_on_violating_edge() {
        let spec = write_temp("bad.tent", SPEC);
        // core (layer 0) depends on cli (layer 2): 2 <= 0 is false.
        let facts = write_temp(
            "bad.json",
            &format!(r#"{{ {INSTANCES}, "tuples": {{ "depends_on": [ ["core","cli"] ] }} }}"#),
        );
        assert_eq!(run_verify(&spec, &facts), 1);
    }
}
