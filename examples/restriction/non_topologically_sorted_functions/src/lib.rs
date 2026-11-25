#![feature(rustc_private)]
#![warn(unused_extern_crates)]

extern crate rustc_hir;
extern crate rustc_middle;
extern crate rustc_span;

use clippy_utils::{diagnostics::span_lint_and_then, is_test_function};
use daggy::{Dag, NodeIndex};
use rustc_hir::{
    BodyId, Expr, ExprKind, ImplItemKind, Item, ItemKind, Mod,
    def_id::{DefId, LocalDefId, LocalModId},
    intravisit::{self, Visitor},
};
use rustc_lint::{LateContext, LateLintPass};
use rustc_span::Span;
use serde::Deserialize;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

dylint_linting::impl_late_lint! {
    /// ### What it does
    ///
    /// It enforces a relative order among module-level functions and associated functions and
    /// methods in `impl` blocks. Callers must precede their module-local callees. Functions called
    /// by the same caller should appear in call order. A constraint is rejected if it would create
    /// a cycle when combined with previously accepted constraints.
    ///
    /// ### Why is this bad?
    ///
    /// Without a certain order, it can be difficult to navigate through the module's functions.
    ///
    /// ### Example
    ///
    /// ```rust
    /// fn bar() {}
    ///
    /// fn foo() {
    ///     bar();
    /// }
    /// ```
    ///
    /// Use instead:
    ///
    /// ```rust
    /// fn foo() {
    ///     bar();
    /// }
    ///
    /// fn bar() {}
    /// ```
    ///
    /// ### Configuration
    ///
    /// - `check_test_functions: bool` (default `false`): Include functions marked with `#[test]` in
    ///   the ordering checks.
    ///
    /// ### Known problems
    ///
    /// - While the lint may seem strict, its rules do not completely dictate the order of a
    ///   module's functions. Judgement must often be exercised to address the lint's warnings.
    /// - Calls through trait methods may not constrain the position of their concrete
    ///   implementation.
    pub NON_TOPOLOGICALLY_SORTED_FUNCTIONS,
    Warn,
    "Enforce callers before callees and compatible call ordering among module-local functions",
    NonTopologicallySortedFunctions::new()
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    check_test_functions: bool,
}

struct NonTopologicallySortedFunctions {
    config: Config,
}

struct Callee {
    pub callee_local_def_id: LocalDefId,
    pub call_span: Span,
}

/// Explains why function `foo` must come before function `bar`.
#[derive(Clone, Copy)]
enum ConstraintReason {
    /// `foo` calls `bar` at the given span.
    CallerCallee { call_span: Span },
    /// `foo` and `bar` are both called by `caller`, with `foo` called first.
    CallOrder {
        caller: LocalDefId,
        first_call_span: Span,
        second_call_span: Span,
    },
}

#[derive(Default)]
struct ConstraintGraph {
    /// Stores function `LocalDefId`s as nodes and accepted ordering constraints as edges whose
    /// weights explain why the constraint exists.
    dag: Dag<LocalDefId, ConstraintReason>,
    /// Maps each function's `LocalDefId` to the `NodeIndex` required by `daggy`, ensuring that all
    /// constraints involving the same function use the same node.
    node_indices: HashMap<LocalDefId, NodeIndex>,
}

impl ConstraintGraph {
    fn add(&mut self, before: LocalDefId, after: LocalDefId, reason: ConstraintReason) -> bool {
        let before_index = *self
            .node_indices
            .entry(before)
            .or_insert_with(|| self.dag.add_node(before));
        let after_index = *self
            .node_indices
            .entry(after)
            .or_insert_with(|| self.dag.add_node(after));

        self.dag.find_edge(before_index, after_index).is_some()
            || self.dag.add_edge(before_index, after_index, reason).is_ok()
    }
}

struct Finder<'a, 'tcx> {
    cx: &'a LateContext<'tcx>,
    seen: HashSet<LocalDefId>,
    #[rustfmt::skip] // https://github.com/rust-lang/rustfmt/issues/6180
    /// The list of callees encountered during a preorder traversal of the body.
    ///
    /// Each element stores:
    ///
    /// - The `LocalDefId` of the callee
    /// - The `Span` of the call site
    ///
    /// This ordering is significant: the first occurrence of a callee defines how constraints
    /// between callees are derived. For example, if calls appear in the order `bar()`, then
    /// `baz()`, this produces the ordering constraint `bar` must come before `baz` when functions
    /// are arranged in the module.
    ///
    /// The `Span` is later used to produce more precise diagnostics; if a function is out of order,
    /// we can point to the exact call site that implies the constraint.
    order: Vec<Callee>,
}

impl<'tcx> Visitor<'tcx> for Finder<'_, 'tcx> {
    type NestedFilter = rustc_middle::hir::nested_filter::OnlyBodies;

    fn maybe_tcx(&mut self) -> Self::MaybeTyCtxt {
        self.cx.tcx
    }

    fn visit_expr(&mut self, ex: &'tcx Expr<'tcx>) {
        let callee_def_id = match ex.kind {
            ExprKind::Call(callee, _) => {
                if let ExprKind::Path(ref qpath) = callee.kind {
                    self.cx.qpath_res(qpath, callee.hir_id).opt_def_id()
                } else {
                    None
                }
            }
            ExprKind::MethodCall(..) => self
                .cx
                .tcx
                .typeck(ex.hir_id.owner.def_id)
                .type_dependent_def_id(ex.hir_id),
            _ => None,
        };

        if let Some(local_def_id) = callee_def_id.and_then(DefId::as_local)
            && self.seen.insert(local_def_id)
        {
            self.order.push(Callee {
                callee_local_def_id: local_def_id,
                call_span: ex.span,
            });
        }

        // keep traversing
        intravisit::walk_expr(self, ex);
    }
}

impl NonTopologicallySortedFunctions {
    fn new() -> Self {
        Self {
            config: dylint_linting::config_or_default(env!("CARGO_PKG_NAME")),
        }
    }

    fn collect_callees_in_body(cx: &LateContext<'_>, body_id: BodyId) -> Vec<Callee> {
        let body = cx.tcx.hir_body(body_id);
        let mut finder = Finder {
            cx,
            seen: HashSet::new(),
            order: Vec::new(),
        };
        intravisit::walk_body(&mut finder, body);
        finder.order
    }

    /// Build caller-callee constraints: each caller must come before its callees.
    fn build_caller_callee_constraint(
        caller_id: LocalDefId,
        callees: &[Callee],
        constraints: &mut ConstraintGraph,
    ) {
        for &Callee {
            callee_local_def_id,
            call_span,
        } in callees
        {
            // If this constraint would introduce a cycle, keep the constraints added by
            // earlier callers (callers are visited in source order).
            let _: bool = constraints.add(
                caller_id,
                callee_local_def_id,
                ConstraintReason::CallerCallee { call_span },
            );
        }
    }

    /// Build call-order constraints: if a caller calls `foo` before `bar`, then `foo` must be
    /// defined before `bar`.
    fn build_call_order_constraints(
        caller_id: LocalDefId,
        callees: &[Callee],
        constraints: &mut ConstraintGraph,
    ) {
        for i in 0..callees.len() {
            for j in (i + 1)..callees.len() {
                let a = callees[i].callee_local_def_id;
                let b = callees[j].callee_local_def_id;
                // Caller-callee constraints take precedence over call-order constraints.
                // Skip this call-order constraint if adding it would close a cycle in the
                // constraints accumulated thus far.
                let _: bool = constraints.add(
                    a,
                    b,
                    ConstraintReason::CallOrder {
                        caller: caller_id,
                        first_call_span: callees[i].call_span,
                        second_call_span: callees[j].call_span,
                    },
                );
            }
        }
    }

    fn find_violations(
        cx: &LateContext<'_>,
        constraints: &ConstraintGraph,
        functions: &HashMap<LocalDefId, Span>,
    ) -> Vec<Violation> {
        let mut violations: Vec<Violation> = constraints
            .dag
            .raw_edges()
            .iter()
            .filter_map(|edge| {
                let a = constraints.dag[edge.source()];
                let b = constraints.dag[edge.target()];
                let span_a = functions.get(&a)?;
                let span_b = functions.get(&b)?;
                // Expanded definitions can have spans in the macro's source file. Compare their
                // invocation locations, while retaining the original spans for diagnostics.
                if span_a.source_callsite().lo() > span_b.source_callsite().hi() {
                    let name_a = cx.tcx.def_path_str(a.to_def_id());
                    let name_b = cx.tcx.def_path_str(b.to_def_id());
                    let violation = Violation {
                        span_first_fn: *span_a,
                        span_second_fn: *span_b,
                        id_second_fn: b,
                        name_first_fn: name_a,
                        name_second_fn: name_b,
                        reason: edge.weight,
                    };
                    Some(violation)
                } else {
                    None
                }
            })
            .collect();

        // Sort violations by the function that must move, then by the latest function
        // it must follow. This ensures that the first violation for each
        // misplaced function identifies its latest required position.
        violations.sort_by(Self::compare_violations);

        // A function can violate multiple incoming constraints, but moving it after the
        // latest function it must follow satisfies all of them. Retain only
        // that violation for each misplaced function.
        violations.dedup_by_key(|violation| violation.id_second_fn);

        violations
    }

    fn compare_violations(a: &Violation, b: &Violation) -> Ordering {
        a.span_second_fn
            .source_callsite()
            .lo()
            .cmp(&b.span_second_fn.source_callsite().lo())
            // Multiple functions can share an invocation span, so group by definition path before
            // ordering their predecessors.
            .then(a.name_second_fn.cmp(&b.name_second_fn))
            // Swap the comparison arguments so that, among the target function's required
            // predecessors, the latest appears first.
            .then(
                b.span_first_fn
                    .source_callsite()
                    .lo()
                    .cmp(&a.span_first_fn.source_callsite().lo()),
            )
            .then(a.name_first_fn.cmp(&b.name_first_fn))
    }

    fn report_violation(cx: &LateContext<'_>, violation: Violation) {
        let Violation {
            name_first_fn,
            name_second_fn,
            span_second_fn,
            reason,
            ..
        } = violation;
        span_lint_and_then(
            cx,
            NON_TOPOLOGICALLY_SORTED_FUNCTIONS,
            span_second_fn,
            "function definitions are not topologically sorted",
            |diag| {
                diag.span_label(
                    span_second_fn,
                    format!(
                        "function `{name_second_fn}` should be defined after `{name_first_fn}`"
                    ),
                );

                diag.help(format!(
                    "move {name_second_fn}'s definition to later in the module"
                ));

                match reason {
                    ConstraintReason::CallerCallee { call_span } => {
                        diag.span_note(
                            call_span,
                            format!("`{name_second_fn}` is called from `{name_first_fn}` here"),
                        );
                    }
                    ConstraintReason::CallOrder {
                        caller,
                        first_call_span,
                        second_call_span,
                    } => {
                        let caller_name = cx.tcx.def_path_str(caller.to_def_id());
                        diag.span_note(
                            first_call_span,
                            format!("`{caller_name}` calls `{name_first_fn}` here"),
                        );
                        diag.span_note(
                            second_call_span,
                            format!("`{caller_name}` calls `{name_second_fn}` here"),
                        );
                    }
                }
            },
        );
    }
}

struct Violation {
    name_first_fn: String,
    name_second_fn: String,
    id_second_fn: LocalDefId,
    span_first_fn: Span,
    span_second_fn: Span,
    reason: ConstraintReason,
}

impl<'tcx> LateLintPass<'tcx> for NonTopologicallySortedFunctions {
    fn check_mod(
        &mut self,
        cx: &LateContext<'tcx>,
        module: &'tcx Mod<'tcx>,
        _module_id: LocalModId,
    ) {
        // Collect module-level functions and associated functions and methods from `impl` blocks
        // in source order.
        let mut def_order: Vec<LocalDefId> = vec![];
        let mut functions: HashMap<LocalDefId, Span> = HashMap::new();
        let mut add_function = |local_def_id, span| {
            if self.config.check_test_functions || !is_test_function(cx.tcx, local_def_id) {
                def_order.push(local_def_id);
                functions.insert(local_def_id, span);
            }
        };

        for item_id in module.item_ids {
            let item: &Item<'tcx> = cx.tcx.hir_item(*item_id);
            match item.kind {
                ItemKind::Fn { .. } => add_function(item.owner_id.def_id, item.span),
                ItemKind::Impl(impl_) => {
                    for impl_item_id in impl_.items {
                        let impl_item = cx.tcx.hir_impl_item(*impl_item_id);
                        if let ImplItemKind::Fn(..) = impl_item.kind {
                            add_function(impl_item.owner_id.def_id, impl_item.span);
                        }
                    }
                }
                _ => {}
            }
        }

        if def_order.len() < 2 {
            return;
        }

        let mut constraints = ConstraintGraph::default();
        let mut calls = Vec::new();

        for caller_id in def_order {
            let caller_body = cx.tcx.hir_maybe_body_owned_by(caller_id);

            if let Some(caller_body) = caller_body {
                let caller_body_id = caller_body.id();
                let callees: Vec<Callee> = Self::collect_callees_in_body(cx, caller_body_id);

                Self::build_caller_callee_constraint(caller_id, &callees, &mut constraints);

                calls.push((caller_id, callees));
            }
        }

        for (caller_id, callees) in calls {
            Self::build_call_order_constraints(caller_id, &callees, &mut constraints);
        }

        let violations = Self::find_violations(cx, &constraints, &functions);

        for violation in violations {
            Self::report_violation(cx, violation);
        }
    }
}

#[test]
fn ui() {
    dylint_testing::ui_test(env!("CARGO_PKG_NAME"), "ui");
}

// smoelius: False negative.
#[test]
fn ui_attr() {
    dylint_testing::ui_test_example(env!("CARGO_PKG_NAME"), "ui_attr");
}

#[test]
fn ui_ignore_test_functions() {
    dylint_testing::ui::Test::src_base(env!("CARGO_PKG_NAME"), "ui_ignore_test_functions")
        .rustc_flags(["--test"])
        .run();
}

#[test]
fn ui_check_test_functions() {
    dylint_testing::ui::Test::src_base(env!("CARGO_PKG_NAME"), "ui_check_test_functions")
        .rustc_flags(["--test"])
        .dylint_toml("non_topologically_sorted_functions.check_test_functions = true")
        .run();
}

#[test]
fn ui_main_rs_are_equal() {
    let ui_ignore_test_functions_main_rs =
        std::fs::read_to_string("ui_ignore_test_functions/main.rs").unwrap();

    let ui_check_test_functions_main_rs =
        std::fs::read_to_string("ui_check_test_functions/main.rs").unwrap();

    assert_eq!(
        ui_ignore_test_functions_main_rs,
        ui_check_test_functions_main_rs
    );
}
