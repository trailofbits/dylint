//! This crate provides convenient access to the [`ui_test`][`oli-obk/ui_test`] package for testing
//! [Dylint] libraries.
//!
//! **Note: If your test has dependencies, you must use `ui_test_example` or `ui_test_examples`.**
//! See the [`question_mark_in_expression`] example in this repository.
//!
//! This crate provides the following three functions:
//!
//! - [`ui_test`] - test a library on all source files in a directory
//! - [`ui_test_example`] - test a library on one example target
//! - [`ui_test_examples`] - test a library on all example targets
//!
//! For most situations, you can add the following to your library's `lib.rs` file:
//!
//! ```rust,ignore
//! #[test]
//! fn ui() -> dylint_testing::Result<()> {
//!     dylint_testing::ui_test(env!("CARGO_CRATE_NAME"), "ui")
//! }
//! ```
//!
//! And include one or more `.rs` and `.stderr` files in a `ui` directory alongside your library's
//! `src` directory. See the [examples] in this repository.
//!
//! # Test builder
//!
//! In addition to the above three functions, [`ui::Test`] is a test "builder." Currently, the main
//! advantage of using `Test` over the above functions is that `Test` allows flags to be passed to
//! `rustc`. For an example of its use, see [`non_thread_safe_call_in_test`] in this repository.
//!
//! `Test` has three constructors, which correspond to the above three functions as follows:
//!
//! - [`ui::Test::src_base`] <-> [`ui_test`]
//! - [`ui::Test::example`] <-> [`ui_test_example`]
//! - [`ui::Test::examples`] <-> [`ui_test_examples`]
//!
//! In each case, the constructor's arguments are exactly those of the corresponding function.
//!
//! A `Test` instance has the following methods:
//!
//! - `dylint_toml` - set the `dylint.toml` file's contents (for testing [configurable libraries])
//! - `rustc_flags` - pass flags to the compiler when running the test
//! - `run` - run the test
//!
//! # Updating `.stderr` files
//!
//! If the standard error that results from running your `.rs` file differs from the contents of
//! your `.stderr` file, [`ui_test`][`oli-obk/ui_test`] will fail.
//!
//! You can update `.stderr` files automatically by running tests with `BLESS=1`:
//!
//! ```sh
//! BLESS=1 cargo test
//! ```
//!
//! Additional documentation on [`ui_test`][`oli-obk/ui_test`] can be found in [its repository].
//!
//! [Dylint]: https://github.com/trailofbits/dylint/tree/main
//! [`oli-obk/ui_test`]: https://github.com/oli-obk/ui_test
//! [`non_thread_safe_call_in_test`]:
//!   https://github.com/trailofbits/dylint/tree/main/examples/general/non_thread_safe_call_in_test/src/lib.rs
//! [`question_mark_in_expression`]:
//!   https://github.com/trailofbits/dylint/tree/main/examples/restriction/question_mark_in_expression/Cargo.toml
//! [`ui::Test::example`]:
//!   https://docs.rs/dylint_testing/latest/dylint_testing/ui/struct.Test.html#method.example
//! [`ui::Test::examples`]:
//!   https://docs.rs/dylint_testing/latest/dylint_testing/ui/struct.Test.html#method.examples
//! [`ui::Test::src_base`]:
//!   https://docs.rs/dylint_testing/latest/dylint_testing/ui/struct.Test.html#method.src_base
//! [`ui::Test`]: https://docs.rs/dylint_testing/latest/dylint_testing/ui/struct.Test.html
//! [`ui_test_example`]:
//!   https://docs.rs/dylint_testing/latest/dylint_testing/fn.ui_test_example.html
//! [`ui_test_examples`]:
//!   https://docs.rs/dylint_testing/latest/dylint_testing/fn.ui_test_examples.html
//! [`ui_test`]: https://docs.rs/dylint_testing/latest/dylint_testing/fn.ui_test.html
//! [configurable libraries]: https://github.com/trailofbits/dylint/tree/main#configurable-libraries
//! [docs.rs documentation]: https://docs.rs/dylint_testing/latest/dylint_testing/
//! [examples]: https://github.com/trailofbits/dylint/tree/main/examples
//! [its repository]: https://github.com/oli-obk/ui_test

pub use ui_test::Result;
use ui_test::{
    Config, Match, bless_output_files,
    color_eyre::eyre::{Context, ensure, eyre},
    error_on_output_conflict, run_tests,
};

use cargo_metadata::{Metadata, Package, Target, TargetKind};
use dylint_internal::{
    CommandExt, cargo,
    env::{self},
    link::dylint_libs,
    rustup::is_rustc,
};
use once_cell::sync::OnceCell;
use regex::Regex;
use std::{
    env::set_var,
    ffi::OsString,
    io::BufRead,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub mod ui;

static DRIVER: OnceCell<Result<PathBuf>> = OnceCell::new();
static LINKING_FLAGS: OnceCell<Vec<String>> = OnceCell::new();

/// Test a library on all source files in a directory.
///
/// - `name` is the name of a Dylint library to be tested. (Often, this is the same as the package
///   name.)
/// - `src_base` is a directory containing:
///   - source files on which to test the library (`.rs` files), and
///   - the output those files should produce (`.stderr` files).
pub fn ui_test(name: &str, src_base: impl AsRef<Path>) -> Result<()> {
    ui::Test::src_base(name, src_base).run()
}

/// Test a library on one example target.
///
/// - `name` is the name of a Dylint library to be tested.
/// - `example` is an example target on which to test the library.
pub fn ui_test_example(name: &str, example: &str) -> Result<()> {
    ui::Test::example(name, example).run()
}

/// Test a library on all example targets.
///
/// - `name` is the name of a Dylint library to be tested.
pub fn ui_test_examples(name: &str) -> Result<()> {
    ui::Test::examples(name).run()
}

trait IntoEyre<T> {
    fn into_eyre(self) -> Result<T>;
}

impl<T, E> IntoEyre<T> for Result<T, E>
where
    E: Into<Box<dyn std::error::Error + Send + Sync + 'static>>,
{
    fn into_eyre(self) -> Result<T> {
        self.map_err(|err| eyre!(err.into()))
    }
}

fn initialize(name: &str) -> &Result<PathBuf> {
    DRIVER.get_or_init(|| {
        let _ = env_logger::try_init();

        // smoelius: Try to order failures by how informative they are: failure to build the
        // library, failure to find the library, failure to build/find the driver.

        cargo::build(&format!("library `{name}`"))
            .build()
            .success()
            .into_eyre()?;

        let dylint_libs = dylint_libs(name, env!("RUSTUP_TOOLCHAIN")).into_eyre()?;
        let driver =
            dylint::driver_builder::get(&dylint::opts::Dylint::default(), env!("RUSTUP_TOOLCHAIN"))
                .into_eyre()?;

        unsafe {
            set_var(env::CLIPPY_DISABLE_DOCS_LINKS, "true");
            set_var(env::DYLINT_LIBS, dylint_libs);
        }

        Ok(driver)
    })
}

fn example_target(package: &Package, example: &str) -> Result<Target> {
    package
        .targets
        .iter()
        .find(|target| target.kind == [TargetKind::Example] && target.name == example)
        .cloned()
        .ok_or_else(|| eyre!("Could not find example `{example}`"))
}

#[allow(clippy::unnecessary_wraps)]
fn example_targets(package: &Package) -> Result<Vec<Target>> {
    Ok(package
        .targets
        .iter()
        .filter(|target| target.kind == [TargetKind::Example])
        .cloned()
        .collect())
}

fn run_example_test(
    driver: &Path,
    metadata: &Metadata,
    package: &Package,
    target: &Target,
    config: &ui::Config,
) -> Result<()> {
    let linking_flags = linking_flags(metadata, package, target)?;

    let mut config = config.clone();
    config.rustc_flags.extend(linking_flags.iter().cloned());

    run_tests_(driver, target.src_path.as_std_path(), &config)
}

fn linking_flags(
    metadata: &Metadata,
    package: &Package,
    target: &Target,
) -> Result<&'static [String]> {
    LINKING_FLAGS
        .get_or_try_init(|| {
            let rustc_flags = rustc_flags(metadata, package, target)?;

            let mut linking_flags = Vec::new();

            let mut iter = rustc_flags.into_iter();
            while let Some(flag) = iter.next() {
                if flag == "--extern" || flag == "-L" {
                    let arg = next(&flag, &mut iter)?;
                    linking_flags.extend([flag, arg.trim_matches('\'').to_owned()]);
                }
            }

            Ok(linking_flags)
        })
        .map(Vec::as_slice)
}

// smoelius: We need to recover the `rustc` flags used to build a target. I can see four options:
//
// * Use `cargo build --build-plan`
//   - Pros: Easily parsable JSON output
//   - Cons: Unstable and likely to be removed: https://github.com/rust-lang/cargo/issues/7614
// * Parse the output of `cargo build --verbose`
//   - Pros: ?
//   - Cons: Not as easily parsable, requires synchronization (see below)
// * Use a custom executor like Siderophile does: https://github.com/trailofbits/siderophile/blob/26c067306f6c2f66d9530dacef6b17dbf59cdf8c/src/trawl_source/mod.rs#L399
//   - Pros: Ground truth
//   - Cons: Seems a bit of a heavy lift (Note: I think Siderophile's approach was inspired by
//     `cargo-geiger`.)
// * Set `RUSTC_WORKSPACE_WRAPPER` to something that logs `rustc` invocations
//   - Pros: Ground truth
//   - Cons: Requires a separate executable/script, portability could be an issue
//
// I am going with the second option for now, because it seems to be the least of all evils. This
// decision may need to be revisited.

static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*Running\s*`(.*)`$").unwrap());

fn rustc_flags(_metadata: &Metadata, package: &Package, target: &Target) -> Result<Vec<String>> {
    // Previously, this function removed the example executable from `target/debug/examples` before
    // running `cargo build --verbose`. With Cargo's legacy layout, that forced the example to be
    // recompiled and exposed its rustc invocation in Cargo's verbose output. With the new
    // build-directory layout, Cargo can restore the removed executable from its cached build
    // artifact without invoking rustc, making removal ineffective as a way to force recompilation.
    // So, use `cargo rustc` with a process-specific `-C metadata` value instead. The changed
    // metadata forces rustc to run for the selected example without removing artifacts or relying
    // on Cargo's internal layout.
    let rustc_metadata = format!("metadata=dylint_testing_{}", std::process::id());
    let output = {
        // smoelius: Because of lazy initialization, `cargo rustc` is run only once. Seeing
        // "Building example `target`" for one example but not for others is confusing. So instead
        // say "Building `package` examples".
        cargo::rustc(&format!("`{}` examples", package.name))
            .build()
            .env_remove(env::CARGO_TERM_COLOR)
            .args([
                "--manifest-path",
                package.manifest_path.as_ref(),
                "--example",
                &target.name,
                "--verbose",
                "--",
                "-C",
                &rustc_metadata,
            ])
            .logged_output(true)
            .into_eyre()?
    };

    let matches = output
        .stderr
        .lines()
        .map(|line| {
            let line =
                line.with_context(|| format!("Could not read from `{}`", package.manifest_path))?;
            Ok(rustc_flags_from_line(&line, &target.name, &rustc_metadata))
        })
        .collect::<Result<Vec<Option<Vec<_>>>>>()?;

    let mut matches = matches.into_iter().flatten().collect::<Vec<Vec<_>>>();
    ensure!(
        matches.len() <= 1,
        "Found multiple `rustc` invocations for `{}`",
        target.name
    );
    matches
        .pop()
        .ok_or_else(|| eyre!("Found no `rustc` invocations for `{}`", target.name))
}

fn rustc_flags_from_line(
    line: &str,
    target_name: &str,
    rustc_metadata: &str,
) -> Option<Vec<String>> {
    (*RE).captures(line).and_then(|captures| {
        let args = captures[1]
            .split(' ')
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();
        let i = args.iter().position(is_rustc);
        if let Some(i) = i
            && !args[..i].iter().any(|arg| arg.starts_with('-'))
            && args[i + 1..]
                .windows(2)
                .any(|window| window == ["--crate-name", &snake_case(target_name)])
            && args[i + 1..]
                .windows(2)
                .any(|window| window == ["-C", rustc_metadata])
        {
            Some(args)
        } else {
            None
        }
    })
}

fn next<I, T>(flag: &str, iter: &mut I) -> Result<T>
where
    I: Iterator<Item = T>,
{
    iter.next()
        .ok_or_else(|| eyre!("Missing argument for `{flag}`"))
}

fn run_tests_(driver: &Path, src_base: &Path, dylint_config: &ui::Config) -> Result<()> {
    const BLESS: &str = "BLESS";

    let src_base = src_base
        .canonicalize()
        .with_context(|| format!("Path not found: `{}`", src_base.display()))?;

    let mut config = Config::rustc(src_base.clone());

    config.program.program = driver.to_path_buf();

    if let Some(value) = &dylint_config.dylint_toml {
        config
            .program
            .envs
            .push((env::DYLINT_TOML.into(), Some(value.into())));
    }

    config
        .program
        .args
        .extend(dylint_config.rustc_flags.iter().map(OsString::from));
    config.program.args.push(<&str>::into("--emit=metadata"));
    if cfg!(feature = "deny_warnings") {
        config.program.args.push(<&str>::into("-Dwarnings"));
    }
    config.program.args.push(<&str>::into("-Zui-testing"));

    config.output_conflict_handling = if env::var(BLESS).is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "y" | "on"
        )
    }) {
        bless_output_files
    } else {
        error_on_output_conflict
    };
    config.bless_command = Some(format!("{BLESS}=1 cargo test"));

    {
        let path_buf = if src_base.is_file() {
            src_base.parent().unwrap()
        } else {
            &src_base
        }
        .join("");

        let filters = vec![
            (Match::Exact(vec![b'\r']), <[u8]>::to_vec(b"")),
            (
                Match::Exact(path_buf.display().to_string().into_bytes()),
                <[u8]>::to_vec(b"$DIR/"),
            ),
            (Match::PathBackslash, <[u8]>::to_vec(b"/")),
        ];

        config
            .comment_defaults
            .base()
            .normalize_stdout
            .clone_from(&filters);
        config.comment_defaults.base().normalize_stderr = filters;
    };

    run_tests(config)
}

fn snake_case(name: &str) -> String {
    name.replace('-', "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    // smoelius: See: https://github.com/trailofbits/dylint/issues/1696#issuecomment-6432129817

    #[test]
    fn no_wrappers() {
        const LINE: &str = "\
     Running `/path/to/rustc --crate-name ui -C metadata_42 --edition=2024 ui/main.rs ...`";
        assert_eq!(
            [
                "/path/to/rustc",
                "--crate-name",
                "ui",
                "-C",
                "metadata_42",
                "--edition=2024",
                "ui/main.rs",
                "...",
            ],
            rustc_flags_from_line(LINE, "ui", "metadata_42")
                .unwrap()
                .as_slice()
        );
    }

    #[test]
    fn rustc_flags_with_wrapper() {
        const LINE: &str = "\
     Running `/tmp/wrapper.sh /path/to/rustc --crate-name ui -C metadata_42 --edition=2024 ui/main.rs ...`";
        assert_eq!(
            [
                "/tmp/wrapper.sh",
                "/path/to/rustc",
                "--crate-name",
                "ui",
                "-C",
                "metadata_42",
                "--edition=2024",
                "ui/main.rs",
                "...",
            ],
            rustc_flags_from_line(LINE, "ui", "metadata_42")
                .unwrap()
                .as_slice()
        );
    }

    #[test]
    fn rustc_flags_with_nested_wrappers() {
        const LINE: &str = "\
     Running `/tmp/wrapper.sh /tmp/workspace-wrapper.sh /path/to/rustc --crate-name ui \
-C metadata_42 --edition=2024 ui/main.rs ...`";
        assert_eq!(
            [
                "/tmp/wrapper.sh",
                "/tmp/workspace-wrapper.sh",
                "/path/to/rustc",
                "--crate-name",
                "ui",
                "-C",
                "metadata_42",
                "--edition=2024",
                "ui/main.rs",
                "...",
            ],
            rustc_flags_from_line(LINE, "ui", "metadata_42")
                .unwrap()
                .as_slice()
        );
    }
}
