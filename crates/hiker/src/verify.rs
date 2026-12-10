//! Verify — conformance of a spec's laws against extracted facts.
//!
//! This is hiker's third safety net. `check` proves intent compiles; `gen` emits
//! property tests over *random* inputs (behavioral laws). `verify` evaluates the
//! *same laws* over a *finite population of facts* a consuming repo extracted —
//! catching **structural** violations (dependency direction, "no fs in adapters")
//! that a generated test cannot see because they describe the codebase graph, not
//! a callable function.
//!
//! Quantification is inferred, no grammar change:
//! - **Tuple-driven** — if facts supply tuples for a law's relation (e.g.
//!   `depends_on` edges), each tuple is one binding to check.
//! - **Cross-product** — otherwise, enumerate the cartesian product of the
//!   instance populations of the law's parameter sorts (the common case is pairs
//!   over one sort, e.g. `single_source(a, b)`). Capped to avoid blow-up.
//! - **Derived** — a relation declared `= base+` has no facts of its own: its
//!   tuples are the transitive closure of the base's, so the law is checked over
//!   indirect chains too. A derived law never falls back to cross-product.
//!
//! Three further passes, in this order: `acyclic` relations (no cycle in the
//! facts), laws (forbidden / tuple-driven / cross-product / derived), and state
//! machines (code may only move a machine along its declared table — anything
//! else is hidden state). Output is deterministic: spec order, then sorted ids.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use crate::ast::*;
use crate::eval::{eval_law, Binding, Instance};
use crate::facts::{self, FactTransition, Facts};

/// One law failure: which law, on which line, the instance ids involved, and a
/// human-readable detail (the violated law, or the fact gap that broke eval).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub relation: String,
    pub law_line: usize,
    pub args: Vec<String>,
    pub detail: String,
}

/// Cross-product safety valve: past this many combinations we refuse and tell
/// the user to supply explicit tuples instead.
const MAX_COMBINATIONS: usize = 10_000;

/// Evaluate every law in `spec` against `facts`, returning all violations.
///
/// Assumes `facts` already passed `facts::check_facts` (so ids resolve and arity
/// matches); it still never panics on a gap — an unresolved binding becomes a
/// violation rather than a crash.
pub fn verify(spec: &Spec, facts: &Facts) -> Vec<Violation> {
    let mut out = Vec::new();

    // Forbidden relations carry no law: their rule is "zero matching facts", so
    // any extracted tuple is a violation.
    for relation in &spec.relations {
        if !relation.forbidden {
            continue;
        }
        if let Some(tuples) = facts.tuples.get(&relation.name) {
            for tuple in tuples {
                out.push(Violation {
                    relation: relation.name.clone(),
                    law_line: relation.line,
                    args: tuple.clone(),
                    detail: "forbidden relation has a matching fact".to_string(),
                });
            }
        }
    }

    // `acyclic` relations: their facts must form no cycle.
    for relation in &spec.relations {
        if relation.acyclic {
            check_acyclic(relation, facts, &mut out);
        }
    }

    for law in &spec.laws {
        let Some(relation) = spec.relations.iter().find(|r| r.name == law.relation) else {
            continue; // checker guarantees the relation exists; be defensive
        };
        match &relation.closure_of {
            // Derived relations are checked over the base's closure, never over
            // their own (nonexistent) tuples or a cross-product.
            Some(base) => verify_derived(law, relation, base, facts, &mut out),
            None => match facts.tuples.get(&law.relation) {
                Some(tuples) => verify_tuples(law, relation, tuples, facts, &mut out),
                None => verify_cross_product(law, relation, facts, &mut out),
            },
        }
    }

    // State machines: code may only move a machine along its declared table.
    check_machines(spec, facts, &mut out);
    out
}

/// Report every cycle in an `acyclic` relation's facts: one violation per
/// strongly connected component that holds a cycle (or a self-loop).
fn check_acyclic(relation: &Relation, facts: &Facts, out: &mut Vec<Violation>) {
    let graph = graph(facts.tuples.get(&relation.name).map(Vec::as_slice));
    for component in components(&graph) {
        let Some(cycle) = cycle_in(&graph, &component) else {
            continue; // a single node with no self-loop is not a cycle
        };
        let mut walk = cycle.clone();
        walk.push(cycle[0].clone()); // the closing step: a -> b -> a
        out.push(Violation {
            relation: relation.name.clone(),
            law_line: relation.line,
            args: cycle,
            detail: format!("cycle: {}", walk.join(" -> ")),
        });
    }
}

/// Derived relation: evaluate the law over the transitive closure of the base's
/// tuples, so an indirect chain `checker -> eval -> facts` cannot slip past.
fn verify_derived(
    law: &Law,
    relation: &Relation,
    base: &str,
    facts: &Facts,
    out: &mut Vec<Violation>,
) {
    let graph = graph(facts.tuples.get(base).map(Vec::as_slice));
    // No base tuples means no closure pairs, so the law holds trivially.
    for &start in graph.keys() {
        // Breadth-first, so the witness is a shortest chain; the visited set is
        // what makes a cyclic base terminate.
        let mut parent: HashMap<&str, &str> = HashMap::new();
        let mut visited: HashSet<&str> = HashSet::from([start]);
        let mut queue = VecDeque::from([start]);
        // The first node (in BFS order) with an edge back to `start`: `start`
        // lies on a cycle, so `(start, start)` is in the closure too.
        let mut closes_cycle: Option<&str> = None;
        while let Some(node) = queue.pop_front() {
            for &next in &graph[node] {
                if next == start && closes_cycle.is_none() {
                    closes_cycle = Some(node);
                }
                if visited.insert(next) {
                    parent.insert(next, node);
                    queue.push_back(next);
                }
            }
        }
        let mut targets: Vec<&str> = visited.iter().copied().collect();
        targets.sort_unstable();
        for target in targets {
            let path = if target == start {
                // A self pair exists only through a cycle; its witness is the
                // cycle `start -> ... -> start`.
                let Some(last) = closes_cycle else {
                    continue;
                };
                let mut path = chain(&parent, start, last);
                path.push(start.to_string());
                path
            } else {
                chain(&parent, start, target)
            };
            let ids = vec![start.to_string(), target.to_string()];
            check_tuple(law, relation, &ids, facts, Some(&path), out);
        }
    }
}

/// Rebuild the witness chain `start ... end` from a BFS parent map.
fn chain(parent: &HashMap<&str, &str>, start: &str, end: &str) -> Vec<String> {
    let mut path = vec![end.to_string()];
    let mut cur = end;
    while let Some(&prev) = parent.get(cur) {
        path.push(prev.to_string());
        if prev == start {
            break;
        }
        cur = prev;
    }
    path.reverse();
    path
}

/// Tuple-driven: each extracted tuple is one binding.
fn verify_tuples(
    law: &Law,
    relation: &Relation,
    tuples: &[Vec<String>],
    facts: &Facts,
    out: &mut Vec<Violation>,
) {
    for tuple in tuples {
        check_tuple(law, relation, tuple, facts, None, out);
    }
}

/// Bind one tuple of instance ids, and push a violation if the law fails on it.
/// `via` is an optional witness chain appended to the detail.
fn check_tuple(
    law: &Law,
    relation: &Relation,
    ids: &[String],
    facts: &Facts,
    via: Option<&[String]>,
    out: &mut Vec<Violation>,
) {
    let mut insts: Vec<Instance> = Vec::with_capacity(ids.len());
    for (id, param) in ids.iter().zip(&relation.params) {
        match facts::resolve_id(facts, &param.sort, id) {
            Some(fi) => insts.push(fi.to_instance()),
            None => {
                out.push(Violation {
                    relation: law.relation.clone(),
                    law_line: law.line,
                    args: ids.to_vec(),
                    detail: format!("tuple references unknown id `{id}`"),
                });
                return;
            }
        }
    }
    let refs: Vec<&Instance> = insts.iter().collect();
    let Some(mut detail) = law_detail(law, &refs) else {
        return;
    };
    if let Some(path) = via {
        detail.push_str(&format!(" (via {})", path.join(" -> ")));
    }
    out.push(Violation {
        relation: law.relation.clone(),
        law_line: law.line,
        args: ids.to_vec(),
        detail,
    });
}

/// Cross-product: enumerate the cartesian product of each param sort's population.
fn verify_cross_product(law: &Law, relation: &Relation, facts: &Facts, out: &mut Vec<Violation>) {
    let pops: Vec<&[facts::FactInstance]> = relation
        .params
        .iter()
        .map(|p| facts::instances_of(facts, &p.sort))
        .collect();

    // Checked product: overflow or exceeding the cap both refuse, with guidance.
    let total = pops
        .iter()
        .try_fold(1usize, |acc, p| acc.checked_mul(p.len()));
    match total {
        Some(n) if n <= MAX_COMBINATIONS => {}
        _ => {
            out.push(Violation {
                relation: law.relation.clone(),
                law_line: law.line,
                args: Vec::new(),
                detail: format!(
                    "cross-product population for `{}` exceeds cap {MAX_COMBINATIONS}; supply explicit tuples in facts",
                    law.relation
                ),
            });
            return;
        }
    }

    for combo in cartesian(&pops) {
        let insts: Vec<Instance> = combo.iter().map(|fi| fi.to_instance()).collect();
        let ids: Vec<String> = combo.iter().map(|fi| fi.id.clone()).collect();
        let refs: Vec<&Instance> = insts.iter().collect();
        if let Some(detail) = law_detail(law, &refs) {
            out.push(Violation {
                relation: law.relation.clone(),
                law_line: law.line,
                args: ids,
                detail,
            });
        }
    }
}

/// Evaluate the law under one binding: `None` if it holds, else the failure
/// detail (the violated law, or the fact gap that broke evaluation).
fn law_detail(law: &Law, insts: &[&Instance]) -> Option<String> {
    match Binding::new(&law.args, insts) {
        Ok(b) => match eval_law(law, &b) {
            Ok(true) => None,
            Ok(false) => Some("law violated by these facts".to_string()),
            Err(e) => Some(e),
        },
        Err(e) => Some(e),
    }
}

/// Cartesian product of the populations, as rows of borrowed instances. An empty
/// population yields no rows; an empty `pops` yields one empty row.
fn cartesian<'a>(pops: &[&'a [facts::FactInstance]]) -> Vec<Vec<&'a facts::FactInstance>> {
    let mut rows: Vec<Vec<&'a facts::FactInstance>> = vec![Vec::new()];
    for pop in pops {
        let mut next = Vec::new();
        for prefix in &rows {
            for item in *pop {
                let mut row = prefix.clone();
                row.push(item);
                next.push(row);
            }
        }
        rows = next;
    }
    rows
}

/// Machine conformance. A declared machine may only move `from -> to` along its
/// table, through its declared states; any machine name the spec never declares
/// is a hidden state machine.
fn check_machines(spec: &Spec, facts: &Facts, out: &mut Vec<Violation>) {
    // Declared machines first, in spec order.
    for machine in &spec.machines {
        if let Some(transitions) = facts.transitions.get(&machine.name) {
            check_machine(machine, transitions, out);
        }
    }
    // Anything left moves a machine the spec never declares: one finding each,
    // by name, listing every state code was seen in.
    let mut hidden: Vec<&str> = facts
        .transitions
        .keys()
        .map(String::as_str)
        .filter(|name| !spec.machines.iter().any(|m| m.name == *name))
        .collect();
    hidden.sort_unstable();
    for name in hidden {
        let mut states: BTreeSet<&str> = BTreeSet::new();
        for t in &facts.transitions[name] {
            states.insert(t.from.as_str());
            states.insert(t.to.as_str());
        }
        out.push(Violation {
            relation: name.to_string(),
            law_line: 0,
            args: states.into_iter().map(str::to_string).collect(),
            detail: format!(
                "hidden state machine: code moves `{name}` through states the spec never declares \u{2014} declare `machine {name} {{ ... }}`"
            ),
        });
    }
}

/// Undeclared states, then undeclared transitions of one declared machine.
fn check_machine(machine: &Machine, transitions: &[FactTransition], out: &mut Vec<Violation>) {
    let declared: BTreeSet<&str> = machine.states.iter().map(String::as_str).collect();

    let mut undeclared: BTreeSet<&str> = BTreeSet::new();
    for t in transitions {
        for state in [t.from.as_str(), t.to.as_str()] {
            if !declared.contains(state) {
                undeclared.insert(state);
            }
        }
    }
    for state in undeclared {
        out.push(Violation {
            relation: machine.name.clone(),
            law_line: machine.line,
            args: vec![state.to_string()],
            detail: format!("undeclared state `{state}` (hidden state)"),
        });
    }

    // One finding per distinct pair both states know, keeping the first `at`.
    let mut missing: BTreeMap<(&str, &str), &FactTransition> = BTreeMap::new();
    for t in transitions {
        let known = |s: &String| declared.contains(s.as_str());
        if !known(&t.from) || !known(&t.to) || machine.allows(&t.from, &t.to) {
            continue;
        }
        missing.entry((t.from.as_str(), t.to.as_str())).or_insert(t);
    }
    for ((from, to), t) in missing {
        let mut detail = format!("undeclared transition `{from} -> {to}`");
        if let Some(at) = &t.at {
            detail.push_str(&format!(" at {at}"));
        }
        out.push(Violation {
            relation: machine.name.clone(),
            law_line: machine.line,
            args: vec![from.to_string(), to.to_string()],
            detail,
        });
    }
}

/// The graph a binary relation's facts describe: `a -> b` for each tuple `[a, b]`.
/// Nodes with no outgoing edge are kept, so isolation is still observable.
fn graph(tuples: Option<&[Vec<String>]>) -> BTreeMap<&str, Vec<&str>> {
    let mut graph: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for tuple in tuples.unwrap_or(&[]) {
        let (Some(from), Some(to)) = (tuple.first(), tuple.get(1)) else {
            continue; // non-binary tuples cannot describe a graph
        };
        graph.entry(from.as_str()).or_default().push(to.as_str());
        graph.entry(to.as_str()).or_default();
    }
    for succs in graph.values_mut() {
        succs.sort_unstable();
        succs.dedup();
    }
    graph
}

/// Strongly connected components (Kosaraju), each sorted for determinism and the
/// list ordered by its lowest node.
fn components<'a>(graph: &BTreeMap<&'a str, Vec<&'a str>>) -> Vec<Vec<&'a str>> {
    // Pass 1: post-order over the forward graph.
    let mut seen: HashSet<&str> = HashSet::new();
    let mut order: Vec<&str> = Vec::new();
    for &start in graph.keys() {
        if !seen.insert(start) {
            continue;
        }
        let mut stack: Vec<(&str, usize)> = vec![(start, 0)];
        while let Some((node, index)) = stack.last().copied() {
            let succs = &graph[node];
            if index < succs.len() {
                stack.last_mut().expect("just peeked").1 += 1;
                let next = succs[index];
                if seen.insert(next) {
                    stack.push((next, 0));
                }
            } else {
                order.push(node);
                stack.pop();
            }
        }
    }

    // Pass 2: components are maximal runs in the reverse graph, in reverse order.
    let mut reverse: BTreeMap<&str, Vec<&str>> =
        graph.keys().map(|&node| (node, Vec::new())).collect();
    for (&node, succs) in graph {
        for &next in succs {
            reverse.entry(next).or_default().push(node);
        }
    }
    let mut assigned: HashSet<&str> = HashSet::new();
    let mut comps: Vec<Vec<&str>> = Vec::new();
    for &start in order.iter().rev() {
        if !assigned.insert(start) {
            continue;
        }
        let mut comp = vec![start];
        let mut stack = vec![start];
        while let Some(node) = stack.pop() {
            for &prev in &reverse[node] {
                if assigned.insert(prev) {
                    comp.push(prev);
                    stack.push(prev);
                }
            }
        }
        comp.sort_unstable();
        comps.push(comp);
    }
    comps.sort();
    comps
}

/// The shortest cycle through the component's lowest node, as ids in walk order
/// (the start appears once; the caller closes the loop). `None` for a single
/// node with no self-loop.
fn cycle_in<'a>(
    graph: &BTreeMap<&'a str, Vec<&'a str>>,
    component: &[&'a str],
) -> Option<Vec<String>> {
    let start = *component.first()?;
    if graph.get(start).is_some_and(|succs| succs.contains(&start)) {
        return Some(vec![start.to_string()]);
    }
    if component.len() == 1 {
        return None;
    }
    let inside: HashSet<&str> = component.iter().copied().collect();
    let mut parent: HashMap<&str, &str> = HashMap::new();
    let mut visited: HashSet<&str> = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    while let Some(node) = queue.pop_front() {
        for &next in &graph[node] {
            if !inside.contains(next) {
                continue;
            }
            if next == start {
                return Some(chain(&parent, start, node));
            }
            if visited.insert(next) {
                parent.insert(next, node);
                queue.push_back(next);
            }
        }
    }
    // Unreachable for a real component (every node lies on a cycle); report the
    // members rather than silently dropping a cycle.
    Some(component.iter().map(ToString::to_string).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;

    fn facts(json: &str) -> Facts {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn dependency_direction_passes_inward_and_flags_the_outward_edge() {
        let spec = parse(
            "\
sort Module { layer: Int }
relation depends_on(a: Module, b: Module)
law depends_on(a, b) { b.layer <= a.layer }",
        )
        .unwrap();

        let inward = facts(
            r#"{ "instances": { "Module": [
                   { "id": "m0", "fields": { "layer": 0 } },
                   { "id": "m1", "fields": { "layer": 1 } },
                   { "id": "m2", "fields": { "layer": 2 } }
                 ] },
                 "tuples": { "depends_on": [ ["m2","m1"], ["m1","m0"] ] } }"#,
        );
        assert_eq!(verify(&spec, &inward), Vec::new());

        let outward = facts(
            r#"{ "instances": { "Module": [
                   { "id": "m0", "fields": { "layer": 0 } },
                   { "id": "m2", "fields": { "layer": 2 } }
                 ] },
                 "tuples": { "depends_on": [ ["m2","m0"], ["m0","m2"] ] } }"#,
        );
        let v = verify(&spec, &outward);
        assert_eq!(v.len(), 1, "exactly one violation, got: {v:?}");
        assert_eq!(v[0].args, vec!["m0".to_string(), "m2".to_string()]);
        assert_eq!(v[0].relation, "depends_on");
    }

    #[test]
    fn single_source_cross_product_flags_divergent_results() {
        let spec = parse(
            "\
sort Core { usecase: Int, result: Int }
relation single_source(a: Core, b: Core)
law single_source(a, b) { a.usecase == b.usecase => a.result == b.result }",
        )
        .unwrap();

        // Same usecase, different result → at least one ordered pair violates.
        let diverge = facts(
            r#"{ "instances": { "Core": [
                   { "id": "x", "fields": { "usecase": 1, "result": 10 } },
                   { "id": "y", "fields": { "usecase": 1, "result": 20 } }
                 ] } }"#,
        );
        let v = verify(&spec, &diverge);
        assert!(!v.is_empty(), "expected a violation");
        assert!(v.iter().all(|viol| viol.relation == "single_source"));
        assert!(
            v.iter()
                .any(|viol| viol.args.contains(&"x".to_string())
                    && viol.args.contains(&"y".to_string())),
            "violation should name x and y, got: {v:?}"
        );

        // Same usecase, same result → conformant.
        let agree = facts(
            r#"{ "instances": { "Core": [
                   { "id": "x", "fields": { "usecase": 1, "result": 10 } },
                   { "id": "y", "fields": { "usecase": 1, "result": 10 } }
                 ] } }"#,
        );
        assert_eq!(verify(&spec, &agree), Vec::new());
    }

    #[test]
    fn forbidden_relation_flags_each_matching_fact() {
        let spec = parse(
            "\
sort File
forbidden relation fs_import_in_adapter(f: File)",
        )
        .unwrap();

        let with_fact = facts(
            r#"{ "instances": {}, "tuples": { "fs_import_in_adapter": [ ["routers/a.ts"] ] } }"#,
        );
        let v = verify(&spec, &with_fact);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].relation, "fs_import_in_adapter");
        assert!(v[0].detail.contains("forbidden"), "got: {:?}", v[0]);

        let no_fact = facts(r#"{ "instances": {} }"#);
        assert_eq!(verify(&spec, &no_fact), Vec::new());
    }

    #[test]
    fn closure_includes_self_pairs_through_a_cycle() {
        // A strict "points down" law on the closure must see `a` reaching itself
        // through `a -> b -> a`, even when the base is not marked `acyclic`.
        let spec = parse(
            "\
sort M { layer: Int }
relation imports(a: M, b: M)
relation reaches(a: M, b: M) = imports+
law reaches(a, b) { b.layer < a.layer }",
        )
        .unwrap();
        let cyclic = facts(
            r#"{ "instances": { "M": [ {"id":"a","fields":{"layer":1}}, {"id":"b","fields":{"layer":0}} ] },
                 "tuples": { "imports": [ ["a","b"], ["b","a"] ] } }"#,
        );
        let v = verify(&spec, &cyclic);
        let self_pair = v
            .iter()
            .find(|viol| viol.args == ["a", "a"])
            .expect("(a, a) is in the closure");
        assert!(
            self_pair.detail.ends_with("(via a -> b -> a)"),
            "got: {self_pair:?}"
        );

        // Without the cycle, no self pair exists and the law holds.
        let dag = facts(
            r#"{ "instances": { "M": [ {"id":"a","fields":{"layer":1}}, {"id":"b","fields":{"layer":0}} ] },
                 "tuples": { "imports": [ ["a","b"] ] } }"#,
        );
        assert_eq!(verify(&spec, &dag), Vec::new());
    }

    const ARCH: &str = "\
sort M
acyclic relation imports(a: M, b: M)";

    #[test]
    fn acyclic_relation_reports_each_cycle_once_in_walk_order() {
        let spec = parse(ARCH).unwrap();
        let cyclic = facts(
            r#"{ "instances": { "M": [ {"id":"a"}, {"id":"b"}, {"id":"c"} ] },
                 "tuples": { "imports": [ ["a","b"], ["b","c"], ["c","a"] ] } }"#,
        );
        let v = verify(&spec, &cyclic);
        assert_eq!(v.len(), 1, "one violation per component, got: {v:?}");
        assert_eq!(v[0].relation, "imports");
        assert_eq!(v[0].law_line, 2);
        assert_eq!(v[0].args, vec!["a", "b", "c"]);
        assert_eq!(v[0].detail, "cycle: a -> b -> c -> a");

        // A self-loop is a cycle of one.
        let self_loop = facts(
            r#"{ "instances": { "M": [ {"id":"a"} ] },
                 "tuples": { "imports": [ ["a","a"] ] } }"#,
        );
        let v = verify(&spec, &self_loop);
        assert_eq!(v.len(), 1, "got: {v:?}");
        assert_eq!(v[0].detail, "cycle: a -> a");
    }

    #[test]
    fn acyclic_relation_passes_a_dag() {
        let spec = parse(ARCH).unwrap();
        let dag = facts(
            r#"{ "instances": { "M": [ {"id":"a"}, {"id":"b"}, {"id":"c"} ] },
                 "tuples": { "imports": [ ["a","b"], ["b","c"], ["a","c"] ] } }"#,
        );
        assert_eq!(verify(&spec, &dag), Vec::new());
    }

    #[test]
    fn derived_law_catches_an_indirect_chain_a_direct_check_misses() {
        // "A layer-2 module may only reach layer 1": every single import edge is
        // legal, but skipping layer 1 (2 -> 1 -> 0) is not.
        let spec = parse(
            "\
sort M { layer: Int }
relation imports(a: M, b: M)
relation reaches(a: M, b: M) = imports+
law reaches(a, b) { a.layer == 2 => b.layer == 1 }",
        )
        .unwrap();

        let indirect = facts(
            r#"{ "instances": { "M": [
                   { "id": "a",   "fields": { "layer": 2 } },
                   { "id": "mid", "fields": { "layer": 1 } },
                   { "id": "b",   "fields": { "layer": 0 } }
                 ] },
                 "tuples": { "imports": [ ["a","mid"], ["mid","b"] ] } }"#,
        );
        let v = verify(&spec, &indirect);
        assert_eq!(v.len(), 1, "got: {v:?}");
        assert_eq!(v[0].relation, "reaches");
        assert_eq!(v[0].args, vec!["a", "b"]);
        assert!(
            v[0].detail
                .contains("law violated by these facts (via a -> mid -> b)"),
            "detail must name the witness chain, got: {:?}",
            v[0].detail
        );

        // The same facts are invisible to the direct relation's law.
        let direct = parse(
            "\
sort M { layer: Int }
relation imports(a: M, b: M)
law imports(a, b) { a.layer == 2 => b.layer == 1 }",
        )
        .unwrap();
        assert_eq!(verify(&direct, &indirect), Vec::new());
    }

    #[test]
    fn derived_law_holds_when_the_base_has_no_facts() {
        // No `imports` tuples: no closure pairs, so no cross-product either.
        let spec = parse(
            "\
sort M { front: Int }
relation imports(a: M, b: M)
relation reaches(a: M, b: M) = imports+
law reaches(a, b) { a.front == 1 => b.front == 1 }",
        )
        .unwrap();
        let f = facts(
            r#"{ "instances": { "M": [
                   { "id": "a", "fields": { "front": 1 } },
                   { "id": "b", "fields": { "front": 0 } }
                 ] } }"#,
        );
        assert_eq!(verify(&spec, &f), Vec::new());
    }

    #[test]
    fn derived_law_terminates_on_a_cyclic_base() {
        let spec = parse(
            "\
sort M { front: Int }
relation imports(a: M, b: M)
relation reaches(a: M, b: M) = imports+
law reaches(a, b) { a.front == 1 => b.front == 1 }",
        )
        .unwrap();
        let cyclic = facts(
            r#"{ "instances": { "M": [
                   { "id": "a", "fields": { "front": 1 } },
                   { "id": "b", "fields": { "front": 1 } }
                 ] },
                 "tuples": { "imports": [ ["a","b"], ["b","a"] ] } }"#,
        );
        // Every closure pair stays inside the front end: the law holds, and the
        // walk terminates.
        assert_eq!(verify(&spec, &cyclic), Vec::new());
    }

    const ORDER: &str = "\
machine order {
  states pending, paid, shipped
  initial pending
  terminal shipped
  pending -> paid
  paid -> shipped
}";

    #[test]
    fn hidden_machine_is_one_finding_naming_its_states() {
        let spec = parse(ORDER).unwrap();
        let f = facts(
            r#"{ "instances": {},
                 "transitions": { "refund": [
                   { "from": "requested", "to": "settled" },
                   { "from": "settled",   "to": "review" }
                 ] } }"#,
        );
        let v = verify(&spec, &f);
        assert_eq!(v.len(), 1, "one finding per hidden machine, got: {v:?}");
        assert_eq!(v[0].relation, "refund");
        assert_eq!(v[0].law_line, 0);
        assert_eq!(v[0].args, vec!["requested", "review", "settled"]);
        assert_eq!(
            v[0].detail,
            "hidden state machine: code moves `refund` through states the spec never declares \u{2014} declare `machine refund { ... }`"
        );
    }

    #[test]
    fn undeclared_state_is_reported_once_per_state() {
        let spec = parse(ORDER).unwrap();
        let f = facts(
            r#"{ "instances": {},
                 "transitions": { "order": [
                   { "from": "pending", "to": "paid" },
                   { "from": "paid",    "to": "refunded" },
                   { "from": "paid",    "to": "refunded" }
                 ] } }"#,
        );
        let v = verify(&spec, &f);
        assert_eq!(v.len(), 1, "got: {v:?}");
        assert_eq!(v[0].relation, "order");
        assert_eq!(v[0].args, vec!["refunded"]);
        assert_eq!(v[0].detail, "undeclared state `refunded` (hidden state)");
    }

    #[test]
    fn undeclared_transition_names_the_pair_and_its_location() {
        let spec = parse(ORDER).unwrap();
        let f = facts(
            r#"{ "instances": {},
                 "transitions": { "order": [
                   { "from": "paid", "to": "pending", "at": "src/pay.ts:12" },
                   { "from": "paid", "to": "pending", "at": "src/pay.ts:40" }
                 ] } }"#,
        );
        let v = verify(&spec, &f);
        assert_eq!(v.len(), 1, "got: {v:?}");
        assert_eq!(v[0].args, vec!["paid", "pending"]);
        assert_eq!(
            v[0].detail,
            "undeclared transition `paid -> pending` at src/pay.ts:12"
        );

        // A declared transition with no `at` produces nothing.
        let clean = facts(
            r#"{ "instances": {},
                 "transitions": { "order": [
                   { "from": "pending", "to": "paid" },
                   { "from": "paid", "to": "shipped", "at": "src/pay.ts:30" }
                 ] } }"#,
        );
        assert_eq!(verify(&spec, &clean), Vec::new());
    }
}
