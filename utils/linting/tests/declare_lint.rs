#![feature(rustc_private)]
#![cfg_attr(since_2026_10_21, feature(default_field_values))]

extern crate rustc_driver;
extern crate rustc_lint;
extern crate rustc_span;

mod rustc {
    rustc_lint::declare_lint! {
        pub EXAMPLE,
        Warn,
        "example lint",
    }
}

dylint_linting::declare_lint! {
    pub EXAMPLE,
    Warn,
    "example lint"
}

#[test]
fn declare_lint() {
    // Destructure exhaustively so new fields in `Lint` require a comparison.
    let rustc_lint::Lint {
        name,
        default_level,
        desc,
        edition_lint_opts,
        report_in_external_macro,
        future_incompatible,
        is_externally_loaded,
        feature_gate,
        crate_level_only,
        eval_always,
        ignore_deny_warnings,
        rust_version,
    } = *rustc::EXAMPLE;

    let actual = EXAMPLE;

    assert_eq!(name, actual.name);
    assert_eq!(default_level, actual.default_level);
    assert_eq!(desc, actual.desc);
    assert_eq!(edition_lint_opts, actual.edition_lint_opts);
    assert_eq!(report_in_external_macro, actual.report_in_external_macro);
    assert_eq!(
        future_incompatible.map(|_| ()),
        actual.future_incompatible.map(|_| ())
    );
    assert_eq!(is_externally_loaded, actual.is_externally_loaded);
    assert_eq!(feature_gate, actual.feature_gate);
    assert_eq!(crate_level_only, actual.crate_level_only);
    assert_eq!(eval_always, actual.eval_always);
    assert_eq!(ignore_deny_warnings, actual.ignore_deny_warnings);
    assert_eq!(rust_version, actual.rust_version);
}
