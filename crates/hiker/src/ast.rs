//! The AST — Abstract Syntax Tree.
//!
//! This is the structured, in-memory shape of a parsed `.tent` file. The lexer
//! gave us a flat list of tokens; the parser (next stage) turns that list into
//! this tree. Every later stage (checker, codegen) reads *this*, never the raw
//! text or tokens.
//!
//! A whole spec is four lists: the sorts, the relations, the laws, and the
//! state machines.

/// A complete parsed spec.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Spec {
    pub sorts: Vec<Sort>,
    pub relations: Vec<Relation>,
    pub laws: Vec<Law>,
    pub machines: Vec<Machine>,
}

/// `sort MediaItem` or `sort TemporalPoint { media: MediaItem, t: Int }`.
#[derive(Debug, Clone, PartialEq)]
pub struct Sort {
    pub name: String,
    pub fields: Vec<Field>,
    pub line: usize,
}

/// A single field inside a sort, e.g. `t: Int`.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub ty: Ty,
}

/// A field's type: either the built-in `Int` or a reference to another sort.
#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    Int,
    Sort(String),
}

/// `relation point_in_interval(p: TemporalPoint, i: TemporalInterval)`.
///
/// A `forbidden` relation flips the meaning: it states a structural negative
/// ("this must never happen"), so any extracted fact for it is a violation and
/// it may carry no law. See `verify.rs`.
///
/// An `acyclic` relation must form no cycle over its facts (e.g. imports).
///
/// A **derived** relation (`relation reaches(a: M, b: M) = imports+`) has no
/// facts of its own: `verify` computes it as the transitive closure of
/// `closure_of`, so its law holds over every indirect chain too. It is
/// structural only, so backends never emit a test for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Relation {
    pub name: String,
    pub params: Vec<Param>,
    pub forbidden: bool,
    pub acyclic: bool,
    /// `Some(base)` when declared as `= base+`.
    pub closure_of: Option<String>,
    pub line: usize,
}

/// One parameter of a relation, e.g. `p: TemporalPoint`.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub sort: String,
}

/// `law point_in_interval(p, i) { ...clauses... }`.
#[derive(Debug, Clone, PartialEq)]
pub struct Law {
    pub relation: String,
    pub args: Vec<String>,
    pub clauses: Vec<Clause>,
    pub line: usize,
}

/// One line inside a law body. All clauses in a law are implicitly AND-ed.
///
/// A clause is either a single comparison, or an implication
/// `antecedent => consequent` between two comparisons. Implication lets a law
/// state conditional invariants, e.g. determinism: `a.tag == b.tag => a.status
/// == b.status`.
#[derive(Debug, Clone, PartialEq)]
pub enum Clause {
    Compare(Pred),
    Implies { ante: Pred, cons: Pred, line: usize },
}

/// One comparison, e.g. `i.t0 <= p.t`.
#[derive(Debug, Clone, PartialEq)]
pub struct Pred {
    pub lhs: Expr,
    pub op: CmpOp,
    pub rhs: Expr,
    pub line: usize,
}

/// A comparison operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq, // ==
    Le, // <=
    Lt, // <
    Ge, // >=
    Gt, // >
}

/// An expression appearing on either side of a comparison.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    /// `p.media` — access a field of a law argument.
    Field { arg: String, field: String },
    /// An integer literal.
    Int(i64),
    /// A bare argument name, e.g. comparing `a == b` whole-entity.
    Arg(String),
}

/// `machine order { ... }` — an explicit state machine (or flow).
///
/// It surfaces state that code would otherwise mutate ad hoc (a `status`
/// field). The checker proves it is coherent (every state reachable, no dead
/// ends, `require` orderings hold); `gen` pins the implementation's transition
/// function to the table; `verify` flags code transitions the table lacks.
#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    pub name: String,
    /// Declared states, in order. Every state must be listed here.
    pub states: Vec<String>,
    /// The start state. `None` only if the spec omitted it (a check error).
    pub initial: Option<String>,
    /// States where a run may stop. They may still have outgoing transitions.
    pub terminal: Vec<String>,
    pub transitions: Vec<Transition>,
    pub requires: Vec<Require>,
    pub line: usize,
}

/// `from -> to`: one allowed step.
#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub from: String,
    pub to: String,
    pub line: usize,
}

/// `require first before then`: every path from the initial state to `then`
/// passes through `first`.
#[derive(Debug, Clone, PartialEq)]
pub struct Require {
    pub first: String,
    pub then: String,
    pub line: usize,
}

impl Machine {
    /// Whether `from -> to` is a declared transition.
    pub fn allows(&self, from: &str, to: &str) -> bool {
        self.transitions
            .iter()
            .any(|t| t.from == from && t.to == to)
    }
}
