//! Checker — stage 3 of the compiler. This is what "intent compiles" means.
//!
//! The parser proved the file is *shaped* like a spec. The checker proves the
//! spec is *coherent*: every name resolves, every relation is well-typed, and
//! every comparison makes sense. If this passes, your architectural intent is
//! at least internally consistent — it cannot quietly contradict itself.
//!
//! This is the stage that defeats the "collapse" bug from the videos:
//!   * A relation's parameters are typed, so a law's arguments have known sorts.
//!   * `p.t0` is rejected if `p` is a TemporalPoint (it has no `t0`).
//!   * `a.media <= b.media` is rejected because `<=` needs integers.
//!   * `p.media == i.t0` is rejected (comparing a MediaItem with an Int).
//!
//! We collect *all* errors rather than stopping at the first, so one run tells
//! you everything that is wrong.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::ast::*;

/// The type of an expression inside a law: either the built-in integer, or an
/// instance of some sort.
#[derive(Debug, Clone, PartialEq)]
enum ExprTy {
    Int,
    Sort(String),
}

/// Check a spec for coherence. `Ok(())` means intent compiles.
pub fn check(spec: &Spec) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();

    // Index sorts and relations by name for quick lookup. Flag duplicates.
    let mut sorts: HashMap<&str, &Sort> = HashMap::new();
    for s in &spec.sorts {
        if sorts.insert(s.name.as_str(), s).is_some() {
            errors.push(format!("line {}: sort `{}` declared twice", s.line, s.name));
        }
    }
    let mut relations: HashMap<&str, &Relation> = HashMap::new();
    for r in &spec.relations {
        if relations.insert(r.name.as_str(), r).is_some() {
            errors.push(format!(
                "line {}: relation `{}` declared twice",
                r.line, r.name
            ));
        }
    }

    // Rule 0: every sort field whose type is another sort must reference a
    // declared sort.
    for s in &spec.sorts {
        for f in &s.fields {
            if let Ty::Sort(name) = &f.ty {
                if !sorts.contains_key(name.as_str()) {
                    errors.push(format!(
                        "line {}: field `{}.{}` has unknown type `{}`",
                        s.line, s.name, f.name, name
                    ));
                }
            }
        }
    }

    // Rule 1: every relation parameter sort must be declared.
    for r in &spec.relations {
        for p in &r.params {
            if !sorts.contains_key(p.sort.as_str()) {
                errors.push(format!(
                    "line {}: relation `{}` parameter `{}` has unknown sort `{}`",
                    r.line, r.name, p.name, p.sort
                ));
            }
        }
    }

    // Rule 1b: `acyclic` and derived (`= base+`) relations are graphs over one
    // sort, so they must be binary and homogeneous.
    for r in &spec.relations {
        check_graph_relation(r, &relations, &mut errors);
    }

    // Rules 2-5: check each law against its relation.
    for law in &spec.laws {
        check_law(law, &sorts, &relations, &mut errors);
    }

    // Rule 6: every state machine is coherent.
    let mut machine_names = HashSet::new();
    for m in &spec.machines {
        if !machine_names.insert(m.name.as_str()) {
            errors.push(format!(
                "line {}: machine `{}` declared twice",
                m.line, m.name
            ));
        }
        check_machine(m, &mut errors);
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// `true` when `r` is binary over a single sort: `r(a: S, b: S)`.
fn is_homogeneous_pair(r: &Relation) -> bool {
    matches!(r.params.as_slice(), [a, b] if a.sort == b.sort)
}

/// Shape rules for `acyclic` and derived relations.
fn check_graph_relation(
    r: &Relation,
    relations: &HashMap<&str, &Relation>,
    errors: &mut Vec<String>,
) {
    if r.acyclic && !is_homogeneous_pair(r) {
        errors.push(format!(
            "line {}: `acyclic` relation `{}` must take two parameters of the same sort",
            r.line, r.name
        ));
    }
    let Some(base_name) = &r.closure_of else {
        return;
    };
    if r.forbidden {
        errors.push(format!(
            "line {}: derived relation `{}` cannot be `forbidden` \u{2014} forbid the base relation instead",
            r.line, r.name
        ));
    }
    if !is_homogeneous_pair(r) {
        errors.push(format!(
            "line {}: derived relation `{}` must take two parameters of the same sort",
            r.line, r.name
        ));
    }
    let Some(base) = relations.get(base_name.as_str()) else {
        errors.push(format!(
            "line {}: derived relation `{}` is the closure of unknown relation `{base_name}`",
            r.line, r.name
        ));
        return;
    };
    if base.closure_of.is_some() {
        errors.push(format!(
            "line {}: derived relation `{}` closes over `{base_name}`, which is itself derived \u{2014} close over its base",
            r.line, r.name
        ));
    }
    if base.forbidden {
        errors.push(format!(
            "line {}: derived relation `{}` closes over `forbidden` relation `{base_name}`, which allows no facts",
            r.line, r.name
        ));
    }
    let same_sorts = base.params.len() == r.params.len()
        && base
            .params
            .iter()
            .zip(&r.params)
            .all(|(b, d)| b.sort == d.sort);
    if !same_sorts {
        errors.push(format!(
            "line {}: derived relation `{}` must have the same parameter sorts as `{base_name}`",
            r.line, r.name
        ));
    }
}

/// Coherence of one state machine. Every rule collects; none stops the rest,
/// except that graph rules (reachability, `require`) need a known initial.
fn check_machine(m: &Machine, errors: &mut Vec<String>) {
    let name = &m.name;
    let mut states = HashSet::new();
    for s in &m.states {
        if !states.insert(s.as_str()) {
            errors.push(format!(
                "line {}: machine `{name}` lists state `{s}` twice",
                m.line
            ));
        }
    }
    if states.is_empty() {
        errors.push(format!(
            "line {}: machine `{name}` declares no `states`",
            m.line
        ));
        return;
    }
    let mut unknown = |what: &str, s: &str, line: usize| {
        if !states.contains(s) {
            errors.push(format!(
                "line {line}: machine `{name}` {what} unknown state `{s}` \u{2014} add it to `states`"
            ));
        }
    };
    for t in &m.terminal {
        unknown("marks terminal", t, m.line);
    }
    for t in &m.transitions {
        unknown("has a transition from", &t.from, t.line);
        unknown("has a transition to", &t.to, t.line);
    }
    for r in &m.requires {
        unknown("requires", &r.first, r.line);
        unknown("requires", &r.then, r.line);
    }
    let initial = match &m.initial {
        Some(i) => {
            unknown("starts at", i, m.line);
            i.as_str()
        }
        None => {
            errors.push(format!(
                "line {}: machine `{name}` has no `initial` state",
                m.line
            ));
            return;
        }
    };

    let mut seen = HashSet::new();
    for t in &m.transitions {
        if !seen.insert((t.from.as_str(), t.to.as_str())) {
            errors.push(format!(
                "line {}: machine `{name}` declares `{} -> {}` twice",
                t.line, t.from, t.to
            ));
        }
    }

    // Graph rules only make sense once names resolve.
    let resolves = |s: &String| states.contains(s.as_str());
    if !states.contains(initial)
        || !m
            .transitions
            .iter()
            .all(|t| resolves(&t.from) && resolves(&t.to))
    {
        return;
    }

    // Every state is reachable from the initial state.
    let reachable = reach(m, initial, None);
    for s in &m.states {
        if !reachable.contains_key(s.as_str()) {
            errors.push(format!(
                "line {}: machine `{name}` state `{s}` is unreachable from `{initial}`",
                m.line
            ));
        }
    }
    // No dead ends: a run may only stop in a terminal state.
    for s in &m.states {
        let stops_here = !m.transitions.iter().any(|t| t.from == *s);
        if stops_here && !m.terminal.contains(s) {
            errors.push(format!(
                "line {}: machine `{name}` state `{s}` is a dead end \u{2014} mark it `terminal` or add a transition out of it",
                m.line
            ));
        }
    }
    // `require a before b`: with `a` removed, `b` must be unreachable.
    for r in &m.requires {
        if r.first == r.then {
            errors.push(format!(
                "line {}: machine `{name}` requires `{}` before itself",
                r.line, r.first
            ));
            continue;
        }
        if !resolves(&r.first) || !resolves(&r.then) || initial == r.first {
            continue;
        }
        let parents = reach(m, initial, Some(&r.first));
        if parents.contains_key(r.then.as_str()) {
            errors.push(format!(
                "line {}: machine `{name}` reaches `{}` without passing `{}`: {}",
                r.line,
                r.then,
                r.first,
                path_to(&parents, &r.then).join(" -> ")
            ));
        }
    }
}

/// Breadth-first search from `start`, never entering `avoid`. Returns each
/// reached state mapped to the state it was first reached from (start → None),
/// so a witness path can be rebuilt with `path_to`.
fn reach<'m>(
    m: &'m Machine,
    start: &'m str,
    avoid: Option<&str>,
) -> HashMap<&'m str, Option<&'m str>> {
    let mut parents = HashMap::from([(start, None)]);
    let mut queue = VecDeque::from([start]);
    while let Some(state) = queue.pop_front() {
        for t in m.transitions.iter().filter(|t| t.from == state) {
            let next = t.to.as_str();
            if Some(next) == avoid || parents.contains_key(next) {
                continue;
            }
            parents.insert(next, Some(state));
            queue.push_back(next);
        }
    }
    parents
}

/// Rebuild the path from the search start to `end` out of `reach`'s parents.
fn path_to<'m>(parents: &HashMap<&'m str, Option<&'m str>>, end: &'m str) -> Vec<&'m str> {
    let mut path = vec![end];
    let mut cur = end;
    while let Some(Some(prev)) = parents.get(cur) {
        path.push(prev);
        cur = prev;
    }
    path.reverse();
    path
}

fn check_law(
    law: &Law,
    sorts: &HashMap<&str, &Sort>,
    relations: &HashMap<&str, &Relation>,
    errors: &mut Vec<String>,
) {
    // Rule 2: the law's relation must exist, with matching arity.
    let relation = match relations.get(law.relation.as_str()) {
        Some(r) => *r,
        None => {
            errors.push(format!(
                "line {}: law refers to unknown relation `{}`",
                law.line, law.relation
            ));
            return;
        }
    };
    // A `forbidden` relation means "no fact may match"; it has no behavior to
    // constrain, so attaching a law to it is meaningless — reject it.
    if relation.forbidden {
        errors.push(format!(
            "line {}: law on `forbidden` relation `{}` — forbidden relations allow no facts, so a law is meaningless",
            law.line, law.relation
        ));
        return;
    }
    if law.args.len() != relation.params.len() {
        errors.push(format!(
            "line {}: law `{}` has {} argument(s) but the relation takes {}",
            law.line,
            law.relation,
            law.args.len(),
            relation.params.len()
        ));
        return;
    }

    // Bind each law argument to the sort declared in the relation's signature.
    // THIS is the contract that pins meaning: `p` is a TemporalPoint because the
    // relation said so, not because of how it's used.
    let mut arg_sort: HashMap<&str, &str> = HashMap::new();
    for (arg, param) in law.args.iter().zip(&relation.params) {
        arg_sort.insert(arg.as_str(), param.sort.as_str());
    }

    // An empty body constrains nothing: the generated test's oracle would be
    // `true`, so the implementation could do anything and still pass. That is a
    // silent enforcement hole, so reject it loudly.
    if law.clauses.is_empty() {
        errors.push(format!(
            "line {}: law `{}` has an empty body (constrains nothing)",
            law.line, law.relation
        ));
    }

    // Check every clause. An implication type-checks both of its comparisons.
    for clause in &law.clauses {
        match clause {
            Clause::Compare(p) => check_pred(p, &arg_sort, sorts, errors),
            Clause::Implies { ante, cons, .. } => {
                check_pred(ante, &arg_sort, sorts, errors);
                check_pred(cons, &arg_sort, sorts, errors);
            }
        }
    }
}

/// Type-check a single comparison.
fn check_pred(
    pred: &Pred,
    arg_sort: &HashMap<&str, &str>,
    sorts: &HashMap<&str, &Sort>,
    errors: &mut Vec<String>,
) {
    let lhs = type_of(&pred.lhs, arg_sort, sorts, pred.line, errors);
    let rhs = type_of(&pred.rhs, arg_sort, sorts, pred.line, errors);
    // If a name failed to resolve, the error is already recorded; skip.
    let (Some(lhs), Some(rhs)) = (lhs, rhs) else {
        return;
    };

    match pred.op {
        // Ordering operators require integers on both sides.
        CmpOp::Le | CmpOp::Lt | CmpOp::Ge | CmpOp::Gt => {
            if lhs != ExprTy::Int || rhs != ExprTy::Int {
                errors.push(format!(
                    "line {}: comparison `{}` needs integers, got {} and {}",
                    pred.line,
                    op_str(pred.op),
                    ty_str(&lhs),
                    ty_str(&rhs),
                ));
            }
        }
        // Equality requires both sides to be the *same* type.
        CmpOp::Eq => {
            if lhs != rhs {
                errors.push(format!(
                    "line {}: `==` compares mismatched types {} and {}",
                    pred.line,
                    ty_str(&lhs),
                    ty_str(&rhs),
                ));
            }
        }
    }
}

/// Work out the type of an expression, recording an error and returning `None`
/// if a name does not resolve.
fn type_of(
    expr: &Expr,
    arg_sort: &HashMap<&str, &str>,
    sorts: &HashMap<&str, &Sort>,
    line: usize,
    errors: &mut Vec<String>,
) -> Option<ExprTy> {
    match expr {
        Expr::Int(_) => Some(ExprTy::Int),
        Expr::Arg(name) => match arg_sort.get(name.as_str()) {
            Some(sort) => Some(ExprTy::Sort((*sort).to_string())),
            None => {
                errors.push(format!("line {line}: unknown argument `{name}`"));
                None
            }
        },
        Expr::Field { arg, field } => {
            let sort_name = match arg_sort.get(arg.as_str()) {
                Some(s) => *s,
                None => {
                    errors.push(format!("line {line}: unknown argument `{arg}`"));
                    return None;
                }
            };
            // The sort must exist (it will, since relation params were checked)
            // and must actually have this field. This rejects `p.t0` on a point.
            let sort = sorts.get(sort_name)?;
            match sort.fields.iter().find(|f| f.name == *field) {
                Some(f) => Some(match &f.ty {
                    Ty::Int => ExprTy::Int,
                    Ty::Sort(s) => ExprTy::Sort(s.clone()),
                }),
                None => {
                    errors.push(format!(
                        "line {line}: sort `{sort_name}` has no field `{field}` (in `{arg}.{field}`)"
                    ));
                    None
                }
            }
        }
    }
}

/// Non-fatal lints: things that compile but probably aren't what you meant.
///
/// Currently one rule: a relation with no law is *declared intent that is never
/// enforced* (no test is generated for it). hiker's whole point is that drift
/// fails loudly, so we surface this rather than let it pass silently. It is a
/// warning, not an error, because declaring a relation before writing its law
/// is a legitimate work-in-progress state.
pub fn warnings(spec: &Spec) -> Vec<String> {
    let mut out = hidden_state_warnings(spec);
    for r in &spec.relations {
        // A `forbidden` relation is *defined* to have no law — its enforcement is
        // "zero matching facts", checked by verify — so don't warn about it.
        if r.forbidden {
            continue;
        }
        if !spec.laws.iter().any(|law| law.relation == r.name) {
            out.push(format!(
                "warning: relation `{}` has no law \u{2014} declared intent is not enforced",
                r.name
            ));
        }
    }
    out
}

/// Field names that usually mean "this entity moves through states".
const STATE_FIELD_NAMES: &[&str] = &["status", "state", "phase", "stage", "step"];

/// A sort field like `Order.status` is a state machine hiding in plain sight:
/// code will assign it ad hoc unless the allowed moves are written down. Warn
/// unless a machine named `<sort>_<field>` (snake case, e.g. `order_status`)
/// makes it explicit.
fn hidden_state_warnings(spec: &Spec) -> Vec<String> {
    let mut out = Vec::new();
    for sort in &spec.sorts {
        for field in &sort.fields {
            if !STATE_FIELD_NAMES.contains(&field.name.as_str()) {
                continue;
            }
            let expected = format!("{}_{}", snake_case(&sort.name), field.name);
            if !spec.machines.iter().any(|m| m.name == expected) {
                out.push(format!(
                    "warning: field `{}.{}` looks like a hidden state machine \u{2014} declare `machine {expected} {{ ... }}` to make its transitions explicit",
                    sort.name, field.name
                ));
            }
        }
    }
    out
}

/// `OrderLine` → `order_line`.
fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn op_str(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "==",
        CmpOp::Le => "<=",
        CmpOp::Lt => "<",
        CmpOp::Ge => ">=",
        CmpOp::Gt => ">",
    }
}

fn ty_str(t: &ExprTy) -> String {
    match t {
        ExprTy::Int => "Int".to_string(),
        ExprTy::Sort(s) => s.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;

    fn check_src(src: &str) -> Result<(), Vec<String>> {
        check(&parse(src).unwrap())
    }

    #[test]
    fn real_spec_compiles() {
        let src = include_str!("../../../.hiker/geofence.tent");
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn rejects_unknown_param_sort() {
        let errs = check_src("relation r(a: Ghost)").unwrap_err();
        assert!(errs.iter().any(|e| e.contains("unknown sort `Ghost`")));
    }

    #[test]
    fn rejects_unknown_relation_in_law() {
        let errs = check_src("law nope(a) { }").unwrap_err();
        assert!(errs.iter().any(|e| e.contains("unknown relation `nope`")));
    }

    #[test]
    fn rejects_arity_mismatch() {
        let src = "\
sort P
relation r(a: P, b: P)
law r(a) { }";
        let errs = check_src(src).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("argument(s)")));
    }

    #[test]
    fn rejects_collapsing_point_into_interval() {
        // The video's bug, as a type error: `p` is a point, it has no `t0`.
        let src = "\
sort MediaItem
sort TemporalPoint { media: MediaItem, t: Int }
sort TemporalInterval { media: MediaItem, t0: Int, t1: Int }
relation point_in_interval(p: TemporalPoint, i: TemporalInterval)
law point_in_interval(p, i) {
  p.t0 <= i.t1
}";
        let errs = check_src(src).unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("has no field `t0`")),
            "got: {errs:?}"
        );
    }

    #[test]
    fn rejects_empty_law_body() {
        let src = "\
sort P
relation r(a: P)
law r(a) { }";
        let errs = check_src(src).unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("empty body")),
            "got: {errs:?}"
        );
    }

    #[test]
    fn rejects_law_on_forbidden_relation() {
        let src = "\
sort File
forbidden relation fs(f: File)
law fs(f) { }";
        let errs = check_src(src).unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("forbidden")),
            "got: {errs:?}"
        );
    }

    #[test]
    fn no_unlawed_warning_for_forbidden_relation() {
        let spec = parse("sort File\nforbidden relation fs(f: File)").unwrap();
        assert!(warnings(&spec).is_empty(), "got: {:?}", warnings(&spec));
    }

    #[test]
    fn warns_on_unlawed_relation() {
        let spec = parse("sort P\nrelation r(a: P, b: P)").unwrap();
        let warns = warnings(&spec);
        assert!(
            warns.iter().any(|w| w.contains("relation `r` has no law")),
            "got: {warns:?}"
        );
    }

    #[test]
    fn real_spec_has_no_warnings() {
        let spec = parse(include_str!("../../../.hiker/geofence.tent")).unwrap();
        assert!(warnings(&spec).is_empty(), "got: {:?}", warnings(&spec));
    }

    #[test]
    fn hiker_self_spec_compiles_without_warnings() {
        let spec = parse(include_str!("../../../.hiker/hiker.tent")).unwrap();
        assert_eq!(check(&spec), Ok(()));
        assert!(warnings(&spec).is_empty(), "got: {:?}", warnings(&spec));
    }

    #[test]
    fn graph_relations_must_be_homogeneous_pairs() {
        let src = "\
sort A
sort B
acyclic relation x(a: A, b: B)
relation y(a: A) = x+";
        let errs = check_src(src).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("`acyclic` relation `x`")));
        assert!(errs
            .iter()
            .any(|e| e.contains("derived relation `y` must take two")));
    }

    #[test]
    fn derived_relation_needs_a_real_base() {
        let src = "\
sort M
forbidden relation banned(a: M, b: M)
relation r1(a: M, b: M) = ghost+
relation r2(a: M, b: M) = banned+";
        let errs = check_src(src).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("unknown relation `ghost`")));
        assert!(errs
            .iter()
            .any(|e| e.contains("`forbidden` relation `banned`")));
    }

    const ORDER: &str = "\
machine order {
  states pending, paid, shipped, cancelled
  initial pending
  terminal shipped, cancelled
  pending -> paid, cancelled
  paid -> shipped, cancelled
  require paid before shipped
}";

    #[test]
    fn coherent_machine_compiles() {
        assert_eq!(check_src(ORDER), Ok(()));
    }

    #[test]
    fn machine_unknown_states_are_named() {
        let src = "\
machine m {
  states a, b
  initial z
  terminal b
  a -> c
}";
        let errs = check_src(src).unwrap_err();
        assert!(errs
            .iter()
            .any(|e| e.contains("starts at unknown state `z`")));
        assert!(errs
            .iter()
            .any(|e| e.contains("transition to unknown state `c`")));
    }

    #[test]
    fn machine_without_initial_is_rejected() {
        let errs = check_src("machine m {\n states a\n terminal a\n}").unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("no `initial`")),
            "got: {errs:?}"
        );
    }

    #[test]
    fn machine_flags_unreachable_and_dead_end_states() {
        let src = "\
machine m {
  states a, b, orphan
  initial a
  terminal orphan
  a -> b
}";
        let errs = check_src(src).unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("`orphan` is unreachable")),
            "got: {errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("`b` is a dead end")),
            "got: {errs:?}"
        );
    }

    #[test]
    fn machine_require_reports_the_bypass_path() {
        // An agent adds a shortcut that skips payment.
        let src = ORDER.replace(
            "pending -> paid, cancelled",
            "pending -> paid, cancelled, shipped",
        );
        let errs = check_src(&src).unwrap_err();
        assert!(
            errs.iter()
                .any(|e| e.contains("reaches `shipped` without passing `paid`: pending -> shipped")),
            "got: {errs:?}"
        );
    }

    #[test]
    fn machine_rejects_duplicate_transitions() {
        let src = ORDER.replace(
            "paid -> shipped, cancelled",
            "paid -> shipped, shipped, cancelled",
        );
        let errs = check_src(&src).unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("`paid -> shipped` twice")),
            "got: {errs:?}"
        );
    }

    #[test]
    fn warns_on_hidden_state_field_until_a_machine_declares_it() {
        let hidden = parse("sort OrderLine { status: Int }").unwrap();
        let warns = warnings(&hidden);
        assert!(
            warns.iter().any(|w| w
                .contains("`OrderLine.status` looks like a hidden state machine")
                && w.contains("machine order_line_status")),
            "got: {warns:?}"
        );

        let declared = parse(
            "\
sort OrderLine { status: Int }
machine order_line_status {
  states open
  initial open
  terminal open
}",
        )
        .unwrap();
        assert!(
            warnings(&declared).is_empty(),
            "got: {:?}",
            warnings(&declared)
        );
    }

    #[test]
    fn rejects_ordering_on_non_int() {
        let src = "\
sort MediaItem
sort P { media: MediaItem }
relation r(a: P, b: P)
law r(a, b) {
  a.media <= b.media
}";
        let errs = check_src(src).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("needs integers")));
    }

    #[test]
    fn rejects_eq_type_mismatch() {
        let src = "\
sort MediaItem
sort P { media: MediaItem, t: Int }
relation r(a: P)
law r(a) {
  a.media == a.t
}";
        let errs = check_src(src).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("mismatched types")));
    }
}
