//! Définition des structures de l'AST Axiom.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f64),
    Bool(bool),
    StringLit(String),
    Variable(String),
    BinaryOp(Box<Expr>, BinOp, Box<Expr>),
    Call(String, Vec<Expr>),
    StructLiteral(String, Vec<(String, Expr)>),
    ListLiteral(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    FieldAccess(Box<Expr>, String),
    Try(Box<Expr>),
    /// Arithmetic negation (`-x`). Previously unwritable directly at all — the
    /// parser had no unary operator support, so `-5` was a parse error and the
    /// only workaround was `0 - 5`.
    Neg(Box<Expr>),
    /// Logical negation (`!x`). Previously unwritable — there was no boolean
    /// negation operator anywhere in the language.
    Not(Box<Expr>),
    Qubit,
    H(Box<Expr>),
    CNOT(Box<Expr>, Box<Expr>),
    Measure(Box<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Gt,
    Lt,
    Ge,
    Le,
    Eq,
    Ne,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Number,
    Bool,
    String,
    Void,
    Struct(String),
    List(Box<Type>),
    Qubit,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Target {
    #[default]
    Cpu,
    Gpu(u32),
    Quantum,
    Distributed,
}


/// How a channel's mailbox behaves once full. Declarable per channel (`output
/// c: number keep_latest`); a channel with no explicit policy uses the runtime's
/// configured default (see `RuntimeConfig::mailbox_policy`, `DropOldest` unless
/// overridden). Mirrors `runtime::MailboxPolicy` one-for-one — this is the
/// canonical definition; `runtime.rs` re-uses it via `use crate::ast::*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailboxPolicy {
    Fifo,
    DropOldest,
    KeepLatest,
}

#[derive(Debug, Clone)]
pub struct Stratum {
    pub name: String,
    pub period_ms: Option<u64>,
    pub inputs: Vec<(String, Type)>,
    pub outputs: Vec<(String, Type)>,
    pub target: Target,
    /// Per-channel mailbox policy override, keyed by channel name. Only channels
    /// with an explicit trailing policy keyword in their declaration appear here.
    pub channel_policies: HashMap<String, MailboxPolicy>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let(String, Expr),
    Assign(String, Expr),
    Print(Expr),
    Return(Expr),
    For(String, Box<Expr>, Box<Expr>, Vec<Stmt>),
    ParFor(String, Box<Expr>, Box<Expr>, Vec<Stmt>),
    While(Box<Expr>, Vec<Stmt>),
    If(Box<Expr>, Vec<Stmt>),
    Send(String, Expr),
    Receive(String, String),
    Meta(Box<Expr>, Vec<Stmt>),
    SetPeriod(Expr),
    GpuKernel(String, Vec<Expr>),
    Function(String, Vec<(String, Type)>, Type, Vec<Stmt>),
    Struct(String, Vec<(String, Type)>),
    TryCatch(Box<Expr>, Box<Expr>, Vec<Stmt>),
    SetTarget(Target),
    Spawn(Vec<Stmt>),
    QuantumCircuit(Vec<Stmt>),
}
