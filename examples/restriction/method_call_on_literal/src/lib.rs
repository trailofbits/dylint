#![feature(rustc_private)]
#![warn(unused_extern_crates)]

extern crate rustc_errors;
extern crate rustc_hir;
extern crate rustc_middle;

use clippy_utils::{diagnostics::span_lint_and_then, source::snippet_opt};
use rustc_errors::Applicability;
use rustc_hir::{Expr, ExprKind, def_id::DefId};
use rustc_lint::{LateContext, LateLintPass};
use rustc_middle::ty::{self, adjustment::Adjust};

dylint_linting::declare_late_lint! {
    /// ### What it does
    ///
    /// Checks for method calls whose receiver is a literal.
    ///
    /// ### Why is this bad?
    ///
    /// It's not, really. It's just a stylistic preference.
    ///
    /// ### Example
    ///
    /// ```rust
    /// let _ = "hello".to_owned();
    /// ```
    ///
    /// Use instead:
    ///
    /// ```rust
    /// let _ = str::to_owned("hello"); // or
    /// let _ = String::from("hello");
    /// ```
    pub METHOD_CALL_ON_LITERAL,
    Warn,
    "method calls on literals"
}

impl<'tcx> LateLintPass<'tcx> for MethodCallOnLiteral {
    fn check_expr(&mut self, cx: &LateContext<'tcx>, expr: &Expr<'tcx>) {
        if let ExprKind::MethodCall(method, receiver, args, call_span) = expr.kind
            && let ExprKind::Lit(lit) = receiver.kind
            && !expr.span.from_expansion()
            && !receiver.span.from_expansion()
        {
            span_lint_and_then(
                cx,
                METHOD_CALL_ON_LITERAL,
                expr.span,
                "method call on a literal",
                |diag| {
                    let method_span = method.args.map_or(method.ident.span, |generic_args| {
                        method.ident.span.to(generic_args.span_ext)
                    });
                    if let Some(literal) = snippet_opt(cx, lit.span)
                        && let Some(name) = snippet_opt(cx, method_span)
                        && let Some(args_with_parens) =
                            snippet_opt(cx, call_span.with_lo(method_span.hi()))
                        && let Some(args_with_closing_paren) =
                            args_with_parens.trim().strip_prefix('(')
                        && let Some(method_def_id) =
                            cx.typeck_results().type_dependent_def_id(expr.hir_id)
                    {
                        let (ty, borrow) = receiver_type_and_borrow(cx, method_def_id, receiver);
                        let separator = if args.is_empty() { "" } else { ", " };
                        diag.span_suggestion(
                            expr.span,
                            "use",
                            format!(
                                "{ty}::{name}({borrow}{literal}{separator}{args_with_closing_paren}"
                            ),
                            Applicability::MaybeIncorrect,
                        );
                    } else {
                        diag.help("use function call syntax");
                    }
                },
            );
        }
    }
}

fn receiver_type_and_borrow(
    cx: &LateContext<'_>,
    method_def_id: DefId,
    receiver: &Expr<'_>,
) -> (String, &'static str) {
    let typeck = cx.typeck_results();
    let adjusted = typeck.expr_ty_adjusted(receiver);
    // A reborrow can occur even for by-value `self`, as in `"abc".into()` with `Self = &str`.
    // Check the declared receiver before substituting `Self`.
    let sig = cx.tcx.fn_sig(method_def_id).skip_binder().skip_binder();
    let (ty, borrow) = if sig.inputs()[0].is_ref()
        && let ty::Ref(_, inner, mutability) = *adjusted.kind()
    {
        let borrow = if !typeck
            .expr_adjustments(receiver)
            .first()
            .is_some_and(|adjustment| matches!(adjustment.kind, Adjust::Borrow(_)))
        {
            ""
        } else if mutability.is_mut() {
            "&mut "
        } else {
            "&"
        };
        (inner, borrow)
    } else {
        (adjusted, "")
    };
    let ty = match ty.kind() {
        ty::Ref(..) | ty::Array(..) | ty::Slice(..) => format!("<{ty}>"),
        _ => ty.to_string(),
    };
    (ty, borrow)
}

#[test]
fn ui() -> dylint_testing::Result<()> {
    dylint_testing::ui_test(env!("CARGO_PKG_NAME"), "ui")
}
