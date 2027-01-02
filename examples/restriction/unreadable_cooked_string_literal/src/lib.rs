#![feature(rustc_private)]
#![warn(unused_extern_crates)]

extern crate rustc_ast;
extern crate rustc_errors;
extern crate rustc_hir;
extern crate rustc_lexer;
extern crate rustc_span;

use clippy_utils::{diagnostics::span_lint_and_sugg, source::snippet_opt};
use regex::Regex;
use rustc_ast::ast::{LitKind, StrStyle};
use rustc_errors::Applicability;
use rustc_hir::{Expr, HirId, Lit};
use rustc_lexer::{FrontmatterAllowed, LiteralKind, TokenKind, tokenize};
use rustc_lint::{LateContext, LateLintPass};
use rustc_span::{BytePos, ExpnKind, MacroKind, Span};
use std::{collections::HashSet, sync::LazyLock};

dylint_linting::impl_late_lint! {
    /// ### What it does
    ///
    /// Checks for cooked string literals that would be more readable as raw string literals.
    /// Specifically, the lint checks for a cooked string literal that:
    ///
    /// - contains '\n' or '\"' not at the beginning or end of the literal
    /// - contains no escaped characters besides '\n', '\"', or '\\'
    ///
    /// ### Why is this bad?
    ///
    /// Such literals are more readable as raw string literals.
    ///
    /// ### Example
    ///
    /// ```rust
    /// println!("fn main() {{\n    println!(\"Hello, world!\");\n}}");
    /// ```
    ///
    /// Use instead:
    ///
    /// ```rust
    /// println!(r#"fn main() {{
    ///     println!("Hello, world!");
    /// }}"#);
    /// ```
    pub UNREADABLE_COOKED_STRING_LITERAL,
    Warn,
    "cooked string literals that would be more readable as raw string literals",
    UnreadableCookedStringLiteral::default()
}

#[derive(Default)]
struct UnreadableCookedStringLiteral {
    macro_call_sites: HashSet<Span>,
    linted_spans: HashSet<(BytePos, BytePos)>,
}

#[cfg_attr(
    dylint_lib = "unreadable_cooked_string_literal",
    allow(unreadable_cooked_string_literal)
)]
#[test]
fn sanity() {
    assert_eq!(
        "fn main() {{\n    println!(\"Hello, world!\");\n}}",
        r#"fn main() {{
    println!("Hello, world!");
}}"#
    );
}

impl<'tcx> LateLintPass<'tcx> for UnreadableCookedStringLiteral {
    fn check_lit(
        &mut self,
        cx: &LateContext<'tcx>,
        _hir_id: HirId,
        lit: Lit,
        _is_negated_pat: bool,
    ) {
        if let LitKind::Str(_symbol, StrStyle::Cooked) = lit.node {
            self.check_cooked_str(cx, lit.span, Applicability::MachineApplicable);
        }
    }

    // sharmis-tp: Some macros (e.g., `format!`) lower their string literal arguments into forms
    // that `check_lit` does not see. So, for each macro invocation, find the cooked string
    // literals among its arguments and check them directly.
    fn check_expr(&mut self, cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
        let Some(call_site) = outermost_bang_macro_call_site(expr.span) else {
            return;
        };
        if !self.macro_call_sites.insert(call_site) {
            return;
        }
        let Some(snippet) = snippet_opt(cx, call_site) else {
            return;
        };
        let mut offset = 0;
        for token in tokenize(&snippet, FrontmatterAllowed::No) {
            let lo = offset;
            offset += token.len;
            if let TokenKind::Literal {
                kind: LiteralKind::Str { terminated: true },
                suffix_start,
            } = token.kind
                && suffix_start == token.len
            {
                let span = call_site
                    .with_lo(call_site.lo() + BytePos(lo))
                    .with_hi(call_site.lo() + BytePos(offset));
                // sharmis-tp: For some macros, e.g., `stringify!`, the distinction between cooked
                // and raw string literals matters. So suggestions for macro arguments are
                // `MaybeIncorrect`.
                self.check_cooked_str(cx, span, Applicability::MaybeIncorrect);
            }
        }
    }
}

/// Returns the call site of the outermost function-like macro invocation that `span` was expanded
/// from, if any.
fn outermost_bang_macro_call_site(mut span: Span) -> Option<Span> {
    let mut call_site = None;
    while span.from_expansion() {
        let expn_data = span.ctxt().outer_expn_data();
        if matches!(expn_data.kind, ExpnKind::Macro(MacroKind::Bang, _)) {
            call_site = Some(expn_data.call_site);
        }
        span = expn_data.call_site;
    }
    call_site
}

impl UnreadableCookedStringLiteral {
    #[cfg_attr(dylint_lib = "supplementary", allow(commented_out_code))]
    fn check_cooked_str(&mut self, cx: &LateContext<'_>, span: Span, applicability: Applicability) {
        if !self.linted_spans.contains(&(span.lo(), span.hi()))
            // && let _ = dbg!(_symbol.as_str())
            // smoelius: `symbol.as_str()` gives us an unescaped string literal. But we need the
            // escaped string literal to check that it contains contains no escaped characters
            // besides '\n', '\"', or '\\'.
            && let Some(s) = snippet_opt(cx, span)
            // smoelius: Strip quotes.
            && 2 <= s.len()
            && s.as_bytes()[0] == b'\"'
            && s.as_bytes()[s.len() - 1] == b'\"'
            && let s = &s[1..s.len() - 1]
            // smoelius: 2 because an escaped character consists of two bytes.
            && 2 <= s.len()
            && let chars = escaped_chars(s).collect::<Vec<_>>()
            && chars
                .iter()
                .any(|&(i, x)| matches!(x, b'n' | b'"') && i != 0 && i != s.len() - 2)
            && chars
                .iter()
                .all(|&(_, x)| matches!(x, b'n' | b'"' | b'\\'))
        {
            self.linted_spans.insert((span.lo(), span.hi()));
            // smoelius: `symbol.as_str()` gives us an unescaped string literal, but the `{{` and
            // `}}` are also unescaped. We need to unescape the backslashed characters, but keep the
            // `{{` and `}}` escaped.
            let s_unescaped = unescape(s, chars);
            let n_hashes = required_hashes(&s_unescaped);
            span_lint_and_sugg(
                cx,
                UNREADABLE_COOKED_STRING_LITERAL,
                span,
                r"cooked string literal that would be more readable raw",
                r"use",
                format!(r#"r{:#>n_hashes$}"{s_unescaped}"{:#>n_hashes$}"#, "", ""),
                applicability,
            );
        }
    }
}

fn escaped_chars(s: &str) -> impl Iterator<Item = (usize, u8)> {
    let mut bytes = s.bytes().enumerate();
    std::iter::from_fn(move || {
        while let Some((i, x)) = bytes.next() {
            if x == b'\\' {
                return bytes.next().map(|(_, escaped)| (i, escaped));
            }
        }
        None
    })
}

fn unescape(s: &str, iter: impl IntoIterator<Item = (usize, u8)>) -> String {
    let mut buf = String::new();
    let mut end = 0;
    for (i, x) in iter {
        buf.push_str(&s[end..i]);
        buf.push(match x {
            b'n' => '\n',
            b'"' => '\"',
            b'\\' => '\\',
            _ => panic!("unexpected char: {:?}", x as char),
        });
        end = i + 2;
    }
    buf.push_str(&s[end..]);
    buf
}

static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r##""#*"##).unwrap());

fn required_hashes(s_unescaped: &str) -> usize {
    #[allow(clippy::len_zero)]
    RE.captures_iter(s_unescaped)
        .map(|caps| {
            assert_eq!(1, caps.len());
            let cap = &caps[0];
            // smoelius: 1 for the quote. Note that the full length of the capture is returned,
            // which is one more than the number of hashes. The maximum of all such values is the
            // required hashes.
            assert!(1 <= cap.len());
            cap.len()
        })
        .max()
        .unwrap_or_default()
}

#[test]
fn unescape_backslashes() {
    #[rustfmt::skip]
    const CASES: &[(&str, &str)] = &[
        (r"a\\n b", r"a\n b"),
        (r"a\\\n b", r"a\
 b"),
        (r"a\\\\n b", r"a\\n b"),
        (r"é\\n b", r"é\n b"),
        (r"é\\\n b", r"é\
 b"),
        (r"é\\\\n b", r"é\\n b"),
        (r#"a\\\" b"#, r#"a\" b"#),
    ];
    for &(source, expected) in CASES {
        assert_eq!(expected, unescape(source, escaped_chars(source)));
    }
}

#[test]
fn ui() -> dylint_testing::Result<()> {
    dylint_testing::ui_test(env!("CARGO_PKG_NAME"), "ui")
}
