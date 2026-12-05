#![cfg_attr(dylint_lib = "general", allow(crate_wide_allow))]
#![cfg_attr(dylint_lib = "supplementary", allow(nonexistent_path_in_comment))]
#![deny(clippy::expect_used)]
#![deny(clippy::unwrap_used)]
#![deny(clippy::panic)]

use anyhow::{Context, Result, anyhow, bail, ensure};
use cargo_metadata::{Metadata, MetadataCommand};
use dylint_internal::{
    CommandExt, cargo, driver as dylint_driver, env, parse_path_with_toolchain,
    rustup::SanitizeEnvironment,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    env::{consts, current_dir},
    ffi::OsStr,
    fs::{OpenOptions, read},
    hash::{DefaultHasher, Hasher},
    path::{MAIN_SEPARATOR, Path, PathBuf},
    sync::LazyLock,
};

type Object = serde_json::Map<String, serde_json::Value>;

pub mod driver_builder;

mod error;
use error::warn;
#[doc(hidden)]
pub use error::warn as __warn;
pub use error::{ColorizedError, ColorizedResult};

mod name_toolchain_map;
pub use name_toolchain_map::{Lazy as NameToolchainMap, ToolchainMap};
use name_toolchain_map::{LazyToolchainMap, MaybeLibrary};

#[cfg(__library_packages)]
pub(crate) mod library_packages;
#[cfg(__library_packages)]
use library_packages::dylint_metadata;
#[cfg(__library_packages)]
#[doc(hidden)]
pub use library_packages::{
    library_package_target_directory as __library_package_target_directory,
    library_package_target_directory_inner as __library_package_target_directory_inner,
};

pub mod opts;

#[cfg(feature = "package_options")]
mod package_options;

static REQUIRED_FORM: LazyLock<String> = LazyLock::new(|| {
    format!(
        r#""{}" LIBRARY_NAME "@" TOOLCHAIN "{}""#,
        consts::DLL_PREFIX,
        consts::DLL_SUFFIX
    )
});

#[cfg_attr(dylint_lib = "general", allow(non_local_effect_before_unhandled_error))]
pub fn run(opts: &opts::Dylint) -> Result<()> {
    let opts = {
        let mut opts = opts.clone();

        if matches!(
            opts.operation,
            opts::Operation::Check(_) | opts::Operation::List(_)
        ) {
            let lib_sel = opts.library_selection_mut();

            migrate_deprecated_paths(lib_sel)?;

            // smoelius: Use of `--git` or `--path` implies `--all`.
            //
            // smoelius: The intuition is as follows. Option `--git` or `--path` creates an
            // alternative namespace of library packages, i.e., alternative to the one built
            // from workspace metadata. The alternative namespace consists of just the
            // library packages in the `--git`-named repository, or the `--path`-named
            // directory.
            //
            // It would seem silly to require the user to pass `--lib` in addition to `--git` or
            // `--path`. For this reason, all of the libraries in the alternative namespace are
            // loaded.
            lib_sel.all |= lib_sel.git_or_path();

            #[allow(deprecated)]
            lib_sel.patterns.extend(lib_sel.pattern.take());
        }

        opts
    };

    if opts.has_library_selection()
        && !opts.library_selection().patterns.is_empty()
        && !opts.git_or_path()
    {
        bail!("`--pattern` can be used only with `--git` or `--path`");
    }

    // HardMax71: Libraries named with `--git` or `--path` are built in the workspace's target
    // directory, which requires the workspace's metadata.
    if opts.has_library_selection() && opts.library_selection().no_metadata && opts.git_or_path() {
        bail!("`--git` or `--path` cannot be used with `--no-metadata`");
    }

    if opts.has_library_selection()
        && opts.library_selection().fail_on_no_libraries
        && !opts.library_selection().selects_libraries()
    {
        bail!(
            "`--fail-on-no-libraries` requires `--all`, `--git`, `--lib`, `--lib-path`, or \
             `--path`"
        );
    }

    if opts.pipe_stderr.is_some() {
        warn(&opts, "`--pipe-stderr` is experimental");
    }

    if opts.pipe_stdout.is_some() {
        warn(&opts, "`--pipe-stdout` is experimental");
    }

    match &opts.operation {
        opts::Operation::Check(_) | opts::Operation::List(_) => {
            let name_toolchain_map = NameToolchainMap::new(&opts);
            run_with_name_toolchain_map(&opts, &name_toolchain_map)
        }
        #[cfg(feature = "package_options")]
        opts::Operation::New(new_opts) => package_options::new_package(&opts, new_opts),
        #[cfg(feature = "package_options")]
        opts::Operation::Upgrade(upgrade_opts) => {
            package_options::upgrade_package(&opts, upgrade_opts)
        }
    }
}

#[allow(deprecated)]
fn migrate_deprecated_paths(lib_sel: &mut opts::LibrarySelection) -> Result<()> {
    let mut paths = lib_sel.paths.split_off(0).into_iter();

    let paths_first = paths.next();

    if (lib_sel.path.is_some() && paths_first.is_some()) || paths.next().is_some() {
        bail!("At most one library package can be named with `--path`");
    }

    if lib_sel.path.is_none() {
        lib_sel.path = paths_first;
    }

    Ok(())
}

fn run_with_name_toolchain_map(
    opts: &opts::Dylint,
    name_toolchain_map: &NameToolchainMap,
) -> Result<()> {
    let lib_sel = opts.library_selection();

    if !lib_sel.selects_libraries() {
        if matches!(opts.operation, opts::Operation::List(_)) {
            warn_if_empty(opts, name_toolchain_map)?;
            return list_libs(name_toolchain_map);
        }

        warn(opts, "Nothing to do. Did you forget `--all`?");
        return Ok(());
    }

    let resolved = resolve(opts, name_toolchain_map)?;

    if resolved.is_empty() {
        assert_eq!(&[] as &[String], lib_sel.libs);
        assert_eq!(&[] as &[String], lib_sel.lib_paths);

        if lib_sel.fail_on_no_libraries {
            bail!("No libraries were found");
        }

        let name_toolchain_map_is_empty = warn_if_empty(opts, name_toolchain_map)?;

        // smoelius: If `name_toolchain_map` is NOT empty, then it had better be the case that
        // `--all` was not passed.
        assert!(name_toolchain_map_is_empty || !lib_sel.all);
    }

    match &opts.operation {
        opts::Operation::Check(check_opts) => check_or_fix(opts, check_opts, &resolved),
        opts::Operation::List(_) => list_lints(opts, &resolved),
        #[allow(unreachable_patterns)]
        _ => unreachable!(),
    }
}

fn warn_if_empty(opts: &opts::Dylint, name_toolchain_map: &NameToolchainMap) -> Result<bool> {
    let name_toolchain_map = name_toolchain_map.get_or_try_init()?;

    Ok(if name_toolchain_map.is_empty() {
        warn(opts, "No libraries were found.");
        true
    } else {
        false
    })
}

fn list_libs(name_toolchain_map: &NameToolchainMap) -> Result<()> {
    let name_toolchain_map = name_toolchain_map.get_or_try_init()?;

    let name_width = name_toolchain_map
        .keys()
        .map(String::len)
        .max()
        .unwrap_or_default();

    let toolchain_width = name_toolchain_map
        .values()
        .flat_map(LazyToolchainMap::keys)
        .map(String::len)
        .max()
        .unwrap_or_default();

    for (name, toolchain_map) in name_toolchain_map {
        for (toolchain, maybe_libraries) in toolchain_map {
            for maybe_library in maybe_libraries {
                let location = display_location(&maybe_library.path())?;
                println!("{name:<name_width$}  {toolchain:<toolchain_width$}  {location}");
            }
        }
    }

    Ok(())
}

#[cfg_attr(
    dylint_lib = "question_mark_in_expression",
    allow(question_mark_in_expression)
)]
fn resolve(opts: &opts::Dylint, name_toolchain_map: &NameToolchainMap) -> Result<ToolchainMap> {
    let lib_sel = opts.library_selection();

    let mut toolchain_map = ToolchainMap::new();

    if lib_sel.all {
        let name_toolchain_map = name_toolchain_map.get_or_try_init()?;

        for other in name_toolchain_map.values() {
            for (toolchain, maybe_libraries) in other {
                detect_collisions(maybe_libraries)?;

                let paths = maybe_libraries
                    .iter()
                    .map(|maybe_library| maybe_library.build(opts))
                    .collect::<Result<Vec<_>>>()?;
                toolchain_map
                    .entry(toolchain.clone())
                    .or_default()
                    .extend(paths);
            }
        }
    }

    for name in &lib_sel.libs {
        ensure!(!lib_sel.all, "`--lib` cannot be used with `--all`");
        let (toolchain, maybe_library) =
            name_as_lib(name_toolchain_map, name, true)?.unwrap_or_else(|| unreachable!());
        let path = maybe_library.build(opts)?;
        toolchain_map.entry(toolchain).or_default().insert(path);
    }

    for name in &lib_sel.lib_paths {
        let (toolchain, path) = name_as_path(name, true)?.unwrap_or_else(|| unreachable!());
        toolchain_map.entry(toolchain).or_default().insert(path);
    }

    Ok(toolchain_map)
}

fn detect_collisions<'a>(
    maybe_libraries: impl IntoIterator<Item = &'a MaybeLibrary>,
) -> Result<()> {
    let mut paths = BTreeSet::new();
    for maybe_library in maybe_libraries {
        let path = maybe_library.path();
        ensure!(
            paths.insert(path.clone()),
            "Multiple libraries would use the same output path `{}`",
            path.display()
        );
    }
    Ok(())
}

pub fn name_as_lib(
    name_toolchain_map: &NameToolchainMap,
    name: &str,
    as_lib_only: bool,
) -> Result<Option<(String, MaybeLibrary)>> {
    if !is_valid_lib_name(name) {
        ensure!(!as_lib_only, "`{name}` is not a valid library name");
        return Ok(None);
    }

    let name_toolchain_map = name_toolchain_map.get_or_try_init()?;

    if let Some(toolchain_map) = name_toolchain_map.get(name) {
        let mut toolchain_maybe_libraries = flatten_toolchain_map(toolchain_map);

        return match toolchain_maybe_libraries.len() {
            0 => Ok(None),
            1 => Ok(Some(toolchain_maybe_libraries.remove(0))),
            _ => Err(anyhow!(
                "Found multiple libraries matching `{name}`: {:?}",
                toolchain_maybe_libraries
                    .iter()
                    .map(|(_, path)| path)
                    .collect::<Vec<_>>()
            )),
        };
    }

    ensure!(!as_lib_only, "Could not find `--lib {name}`");

    Ok(None)
}

fn is_valid_lib_name(name: &str) -> bool {
    Path::new(name).file_name() == Some(OsStr::new(name))
}

fn flatten_toolchain_map<I, T>(toolchain_map: &BTreeMap<String, I>) -> Vec<(String, T)>
where
    for<'a> &'a I: IntoIterator<Item = &'a T>,
    T: Clone,
{
    let mut result = Vec::new();
    for (toolchain, values) in toolchain_map {
        for value in values {
            result.push((toolchain.clone(), value.clone()));
        }
    }
    result
}

fn name_as_path(name: &str, as_path_only: bool) -> Result<Option<(String, PathBuf)>> {
    if let Ok(path) = dunce::canonicalize(name) {
        if let Some((_, toolchain)) = parse_path_with_toolchain(&path) {
            return Ok(Some((toolchain, path)));
        }

        ensure!(
            !as_path_only,
            "`--lib-path {name}` was used, but the filename does not have the required form: {}",
            *REQUIRED_FORM
        );

        // smoelius: If `name` contains a path separator, then it was clearly meant to be a
        // path.
        ensure!(
            !name.contains(MAIN_SEPARATOR),
            "`{name}` is a valid path, but the filename does not have the required form: {}",
            *REQUIRED_FORM
        );

        ensure!(
            !as_path_only,
            "`--lib-path {name}` was used, but it is invalid"
        );
    }

    ensure!(!as_path_only, "Could not find `--path {name}`");

    Ok(None)
}

fn check_or_fix(
    opts: &opts::Dylint,
    check_opts: &opts::Check,
    resolved: &ToolchainMap,
) -> Result<()> {
    let clippy_disable_docs_links = clippy_disable_docs_links()?;
    let dylint_toml_digest = dylint_toml_digest(opts)?;

    let mut failures = Vec::new();

    for (toolchain, paths) in resolved {
        let target_dir = target_dir(opts, toolchain)?;
        let target_dir_str = target_dir.to_string_lossy();
        let driver = driver_builder::get(opts, toolchain)?;
        let dylint_libs = serde_json::to_string(&paths)?;
        #[cfg(not(__library_packages))]
        let dylint_metadata = None;
        #[cfg(__library_packages)]
        let dylint_metadata = dylint_metadata(opts)?;
        let dylint_metadata_str = dylint_metadata
            .map_or(serde_json::Value::Null, |object: &Object| {
                serde_json::Value::from(object.clone())
            })
            .to_string();
        let description = format!("with toolchain `{toolchain}`");
        let mut command = if check_opts.fix {
            cargo::fix(&description)
        } else {
            cargo::check(&description)
        }
        .build();
        let mut args = vec!["--target-dir", &target_dir_str];
        if let Some(path) = &check_opts.lib_sel.manifest_path {
            args.extend(["--manifest-path", path]);
        }
        for spec in &check_opts.packages {
            args.extend(["-p", spec]);
        }
        if check_opts.workspace {
            args.extend(["--workspace"]);
        }
        args.extend(check_opts.args.iter().map(String::as_str));

        // smoelius: Set CLIPPY_DISABLE_DOCS_LINKS to prevent lints from accidentally linking to the
        // Clippy repository. But set it to the JSON-encoded original value so that the Clippy
        // library can unset the variable.
        // smoelius: This doesn't work if another library is loaded alongside Clippy.
        // smoelius: This was fixed in `clippy_utils`:
        // https://github.com/rust-lang/rust-clippy/commit/1a206fc4abae0b57a3f393481367cf3efca23586
        // But I am going to continue to set CLIPPY_DISABLE_DOCS_LINKS because it doesn't seem to
        // hurt and it provides a small amount of backward compatibility.
        command
            .sanitize_environment()
            .envs([
                (
                    env::CLIPPY_DISABLE_DOCS_LINKS,
                    clippy_disable_docs_links.as_str(),
                ),
                (env::DYLINT_LIBS, &dylint_libs),
                (env::DYLINT_METADATA, &dylint_metadata_str),
                (env::DYLINT_TOML_DIGEST, &dylint_toml_digest),
                (
                    env::DYLINT_NO_DEPS,
                    if check_opts.no_deps { "1" } else { "0" },
                ),
                (env::RUSTC_WORKSPACE_WRAPPER, &*driver.to_string_lossy()),
                (env::RUSTUP_TOOLCHAIN, toolchain),
            ])
            .args(args);

        // smoelius:: See: https://github.com/rust-lang/rustup/pull/3703 and
        // https://github.com/rust-lang/rustup/issues/3825
        #[cfg(windows)]
        {
            let new_path = dylint_internal::prepend_toolchain_path(toolchain)?;
            command.envs(vec![(crate::env::PATH, new_path)]);
        }

        if let Some(stderr_path) = &opts.pipe_stderr {
            let file = OpenOptions::new()
                .append(true)
                .create(true)
                .open(stderr_path)
                .with_context(|| format!("Failed to open `{stderr_path}` for stderr usage"))?;
            command.stderr(file);
        }

        if let Some(stdout_path) = &opts.pipe_stdout {
            let file = OpenOptions::new()
                .append(true)
                .create(true)
                .open(stdout_path)
                .with_context(|| format!("Failed to open `{stdout_path}` for stdout usage"))?;
            command.stdout(file);
        }

        let result = command.success();
        if result.is_err() {
            if !check_opts.keep_going {
                return result
                    .with_context(|| format!("Compilation failed with toolchain `{toolchain}`"));
            }
            failures.push(toolchain);
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(anyhow!(
            "Compilation failed with the following toolchains: {failures:?}"
        ))
    }
}

fn list_lints(opts: &opts::Dylint, resolved: &ToolchainMap) -> Result<()> {
    for (toolchain, paths) in resolved {
        for path in paths {
            let driver = driver_builder::get(opts, toolchain)?;
            let dylint_libs = serde_json::to_string(&[path])?;
            let (name, _) =
                parse_path_with_toolchain(path).ok_or_else(|| anyhow!("Could not parse path"))?;

            print!("{name}");
            if resolved.keys().len() >= 2 {
                print!("@{toolchain}");
            }
            if paths.len() >= 2 {
                let location = display_location(path)?;
                print!(" ({location})");
            }
            println!();

            // smoelius: `-W help` is the normal way to list lints, so we can be sure it
            // gets the lints loaded. However, we don't actually use it to list the lints.
            let mut command = dylint_driver(toolchain, &driver)?;
            command
                .envs([
                    (env::DYLINT_LIBS, dylint_libs.as_str()),
                    (env::DYLINT_LIST, "1"),
                ])
                .args(["rustc", "-W", "help"])
                .success()?;

            println!();
        }
    }

    Ok(())
}

fn display_location(path: &Path) -> Result<String> {
    let current_dir = current_dir().with_context(|| "Could not get current directory")?;
    let current_dir_canonicalized = current_dir
        .canonicalize()
        .with_context(|| format!("Could not canonicalize `{}`", current_dir.display()))?;
    let Ok(path_buf) = path.canonicalize() else {
        return Ok("<unbuilt>".to_owned());
    };
    let parent = path_buf
        .parent()
        .ok_or_else(|| anyhow!("Could not get parent directory"))?;
    let location = parent
        .strip_prefix(&current_dir_canonicalized)
        .unwrap_or(parent);
    Ok(dunce::simplified(location).to_string_lossy().to_string())
}

fn clippy_disable_docs_links() -> Result<String> {
    let val = env::var(env::CLIPPY_DISABLE_DOCS_LINKS).ok();
    serde_json::to_string(&val).map_err(Into::into)
}

/// Returns a value that changes when the workspace's `dylint.toml` changes or is created.
fn dylint_toml_digest(opts: &opts::Dylint) -> Result<String> {
    let metadata = metadata_from_library_selection(opts)?;
    let dylint_toml = metadata.workspace_root.join("dylint.toml");

    let mut hasher = DefaultHasher::new();
    hasher.write(b"dylint-toml-digest-v1");
    let exists = dylint_toml
        .try_exists()
        .with_context(|| format!("Could not determine whether {dylint_toml:?} exists"))?;
    if exists {
        hasher.write(b"\x07present");
        let contents =
            read(&dylint_toml).with_context(|| format!("Could not read {dylint_toml:?}"))?;
        hasher.write(&contents);
    } else {
        hasher.write(b"\x06absent");
    }

    Ok(format!("{:016x}", hasher.finish()))
}

fn target_dir(opts: &opts::Dylint, toolchain: &str) -> Result<PathBuf> {
    let metadata = metadata_from_library_selection(opts)?;
    Ok(metadata
        .target_directory
        .join("dylint/target")
        .join(toolchain)
        .into())
}

fn metadata_from_library_selection(opts: &opts::Dylint) -> Result<Metadata> {
    let mut command = MetadataCommand::new();
    if let Some(path) = &opts.library_selection().manifest_path {
        command.manifest_path(path);
    }
    command.no_deps().exec().map_err(Into::into)
}

#[allow(clippy::unwrap_used)]
#[cfg(all(test, __library_packages))]
mod tests {
    use super::*;
    use crate::library_packages::from_opts;
    use std::sync::Mutex;

    #[cfg_attr(dylint_lib = "general", allow(non_local_effect_before_unhandled_error))]
    #[test]
    #[allow(deprecated)]
    fn deprecated_paths_are_migrated() {
        let mut lib_sel = opts::LibrarySelection {
            paths: vec![String::from("library")],
            ..Default::default()
        };

        migrate_deprecated_paths(&mut lib_sel).unwrap();

        assert_eq!(Some("library"), lib_sel.path.as_deref());
        assert_eq!(&[] as &[String], lib_sel.paths);
    }

    #[cfg_attr(dylint_lib = "general", allow(non_local_effect_before_unhandled_error))]
    #[test]
    #[allow(deprecated)]
    fn multiple_deprecated_paths_are_rejected() {
        let mut lib_sel = opts::LibrarySelection {
            paths: vec![String::from("first"), String::from("second")],
            ..Default::default()
        };

        let error = migrate_deprecated_paths(&mut lib_sel).unwrap_err();

        assert_eq!(
            "At most one library package can be named with `--path`",
            error.to_string()
        );
    }

    #[cfg_attr(dylint_lib = "general", allow(non_local_effect_before_unhandled_error))]
    #[test]
    #[allow(deprecated)]
    fn path_and_deprecated_path_are_rejected() {
        let mut lib_sel = opts::LibrarySelection {
            path: Some(String::from("path")),
            paths: vec![String::from("paths")],
            ..Default::default()
        };

        let error = migrate_deprecated_paths(&mut lib_sel).unwrap_err();

        assert_eq!(
            "At most one library package can be named with `--path`",
            error.to_string()
        );
    }

    static OPTS: LazyLock<opts::Dylint> = LazyLock::new(|| opts::Dylint {
        operation: opts::Operation::Check(opts::Check {
            lib_sel: opts::LibrarySelection {
                manifest_path: Some(String::from("../fixtures/name_toolchain_map/Cargo.toml")),
                ..Default::default()
            },
            ..Default::default()
        }),
        ..Default::default()
    });

    /// Verify that `from_opts` honors deprecated `pattern` both alone and alongside `patterns`. The
    /// two patterns select different libraries so that ignoring either field causes a failure.
    #[cfg_attr(dylint_lib = "general", allow(non_thread_safe_call_in_test))]
    #[test]
    #[allow(deprecated)]
    fn from_opts_includes_deprecated_pattern() {
        for patterns in [vec![], vec![String::from("crate_wide_allow")]] {
            let mut expected = vec!["abs_home_path"];
            expected.extend(patterns.iter().map(String::as_str));

            let mut opts = OPTS.clone();
            let lib_sel = opts.library_selection_mut();
            lib_sel.path =
                Some(concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/general").to_owned());
            lib_sel.pattern = Some(String::from("abs_home_path"));
            lib_sel.patterns = patterns.clone();

            let packages = from_opts(&opts).unwrap();
            let mut actual = packages
                .iter()
                .map(|package| package.lib_name.as_str())
                .collect::<Vec<_>>();
            actual.sort_unstable();

            assert_eq!(expected, actual);
        }
    }

    // smoelius: With the upgrade to nightly-2023-03-10, I started running into this:
    // https://github.com/rust-lang/rustup/issues/988
    // The easiest solution is to just run the tests sequentially.
    static MUTEX: Mutex<()> = Mutex::new(());

    #[cfg_attr(dylint_lib = "general", allow(non_thread_safe_call_in_test))]
    #[test]
    fn multiple_libraries_multiple_toolchains() {
        let _lock = MUTEX.lock().unwrap();

        let name_toolchain_map = name_toolchain_map();

        let inited = name_toolchain_map.get_or_try_init().unwrap();

        let question_mark_in_expression = inited.get("question_mark_in_expression").unwrap();
        let straggler = inited.get("straggler").unwrap();

        assert_ne!(
            question_mark_in_expression.keys().collect::<Vec<_>>(),
            straggler.keys().collect::<Vec<_>>()
        );

        let opts = opts::Dylint {
            operation: opts::Operation::Check(opts::Check {
                lib_sel: opts::LibrarySelection {
                    libs: vec![
                        "question_mark_in_expression".to_owned(),
                        "straggler".to_owned(),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        };

        run_with_name_toolchain_map(&opts, &name_toolchain_map).unwrap();
    }

    // smoelius: Check that loading multiple libraries with the same Rust toolchain works. At one
    // point, I was getting this error from `libloading`:
    //
    //   cannot allocate memory in static TLS block
    //
    // The culprit turned out to be the `rand` crate, which uses a lot of thread local storage.
    // `rand` is used by `tempfile`, which is used by various Rust compiler crates. Essentially,
    // each library had its own copy of the Rust compiler, and therefore its own copy of the `rand`
    // crate, and this was eating up all the thread local storage.
    //
    // The solution was to add `extern crate rustc_driver` to each library. This causes the library
    // to link against `librust_driver.so`, which dylint-driver also links against. So, essentially,
    // each library now uses dylint-driver's copy of the `rand` crate.
    //
    // This thread was very helpful in diagnosing the problem:
    //
    //   https://bugzilla.redhat.com/show_bug.cgi?id=1722181
    //
    #[cfg_attr(dylint_lib = "general", allow(non_thread_safe_call_in_test))]
    #[test]
    fn multiple_libraries_one_toolchain() {
        let _lock = MUTEX.lock().unwrap();

        let name_toolchain_map = name_toolchain_map();

        let inited = name_toolchain_map.get_or_try_init().unwrap();

        let clippy = inited.get("clippy").unwrap();
        let question_mark_in_expression = inited.get("question_mark_in_expression").unwrap();

        assert_eq!(
            clippy.keys().collect::<Vec<_>>(),
            question_mark_in_expression.keys().collect::<Vec<_>>()
        );

        let opts = opts::Dylint {
            operation: opts::Operation::Check(opts::Check {
                lib_sel: opts::LibrarySelection {
                    libs: vec![
                        "clippy".to_owned(),
                        "question_mark_in_expression".to_owned(),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        };

        run_with_name_toolchain_map(&opts, &name_toolchain_map).unwrap();
    }

    fn name_toolchain_map() -> NameToolchainMap<'static> {
        NameToolchainMap::new(&OPTS)
    }
}
