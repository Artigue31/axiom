use axiom::ast::{BinOp, Expr, Stmt};
use axiom::compiler::Compiler;

#[test]
fn parse_let_statement() {
    let mut compiler = Compiler::new("");
    let stmt = compiler.parse_single_statement("let x = 5").unwrap().unwrap();
    assert!(matches!(stmt, Stmt::Let(var, Expr::Number(5.0)) if var == "x"));
}

#[test]
fn parse_bool_literal_statement() {
    let mut compiler = Compiler::new("");
    let stmt = compiler
        .parse_single_statement("let ready = true")
        .unwrap()
        .unwrap();
    assert!(matches!(stmt, Stmt::Let(var, Expr::Bool(true)) if var == "ready"));
}

#[test]
fn parse_precedence_expression_statement() {
    let mut compiler = Compiler::new("");
    let stmt = compiler
        .parse_single_statement("let x = 1 + 2 * 3 > 6")
        .unwrap()
        .unwrap();
    assert!(matches!(stmt, Stmt::Let(_, Expr::BinaryOp(_, BinOp::Gt, _))));
}
