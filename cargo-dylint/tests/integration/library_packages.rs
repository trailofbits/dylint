use assert_cmd::cargo::cargo_bin_cmd;
use dylint_internal::{
    CommandExt, cargo, env, library_path_with_toolchain, library_plain_filename,
    packaging::isolate,
    rustup::active_toolchain,
    testing::{copy_dir, new_template},
};
use predicates::prelude::*;
use std::{
    fs::{OpenOptions, create_dir, read_to_string, write},
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::{tempdir, tempdir_in};

// smoelius: "Separate lints into categories" commit
const REV: &str = "402fc24351c60a3c474e786fd76aa66aa8638d55";

#[test]
fn array_pattern() {
    let assert = cargo_bin_cmd!("cargo-dylint")
        .current_dir("../fixtures/array_pattern")
        .args(["dylint", "list"])
        .assert()
        .success();
    let stdout = std::str::from_utf8(&assert.get_output().stdout).unwrap();
    let lines = stdout.lines().collect::<Vec<_>>();
    assert_eq!(2, lines.len());
    assert!(lines[0].starts_with("clippy "));
    assert!(lines[1].starts_with("question_mark_in_expression "));
}

#[cfg(unix)]
#[test]
fn edition_2021() {
    use assert_cmd::assert::OutputAssertExt;
    use dylint_internal::rustup::SanitizeEnvironment;
    use std::os::unix::fs::symlink;

    let cargo_home = tempdir().unwrap();
    let cargo_home_bin = cargo_home.path().join("bin");
    create_dir(&cargo_home_bin).unwrap();
    let cargo_dylint = env!("CARGO_BIN_EXE_cargo-dylint");
    symlink(cargo_dylint, cargo_home_bin.join("cargo-dylint")).unwrap();

    // smoelius: Sanity. Because this test is likely to have been run by `cargo test`, the
    // environment variables `CARGO`, etc. will have already been set. Thus, we must call
    // `sanitize_environment` to clear them.
    std::process::Command::new("rustup")
        .sanitize_environment()
        .current_dir("../fixtures/edition_2021")
        .args(["which", "cargo"])
        .assert()
        .success()
        .stdout(predicate::str::contains("1.84"));

    let path = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../examples/general/crate_wide_allow"
    ));

    // smoelius: The next command must be `cargo` so that we invoke the `rustup` proxy. The command
    // cannot be `cargo-dylint`.
    std::process::Command::new("cargo")
        .sanitize_environment()
        .current_dir("../fixtures/edition_2021")
        .env("CARGO_HOME", cargo_home.path())
        .args(["dylint", "--path", &path.to_string_lossy()])
        .assert()
        .success()
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("2024").not());
}

#[test]
fn invalid_pattern() {
    for pattern in ["/*", "../*"] {
        let tempdir = tempdir().unwrap();

        cargo::init("package `invalid_pattern_test`")
            .build()
            .current_dir(&tempdir)
            .args(["--name", "invalid_pattern_test"])
            .success()
            .unwrap();

        let mut file = OpenOptions::new()
            .append(true)
            .open(tempdir.path().join("Cargo.toml"))
            .unwrap();

        // smoelius: For the `../*` test to be effective, there must be multiple copies of Dylint in
        // Cargo's `checkouts` directory.
        write!(
            file,
            r#"
[workspace.metadata.dylint]
libraries = [
    {{ git = "https://github.com/trailofbits/dylint", pattern = "examples/general/crate_wide_allow", rev = "{REV}" }},
    {{ git = "https://github.com/trailofbits/dylint", pattern = "{pattern}" }},
]
"#,
        )
        .unwrap();

        cargo_bin_cmd!("cargo-dylint")
            .current_dir(&tempdir)
            .args(["dylint", "--all"])
            .assert()
            .failure()
            .stderr(
                predicate::str::is_match(r#"Could not canonicalize "[^"]*""#)
                    .unwrap()
                    .or(predicate::str::is_match(
                        r"Pattern `[^`]*` could refer to `[^`]*`, which is outside of `[^`]*`",
                    )
                    .unwrap()),
            );
    }
}

#[test]
fn library_packages_in_dylint_toml() {
    let temp_fixture = tempdir_in("../fixtures").unwrap();
    copy_dir(
        Path::new("../fixtures/library_packages_in_dylint_toml"),
        temp_fixture.path(),
    )
    .unwrap();
    let target_directory = temp_fixture.path().join("target");

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&temp_fixture)
        .env(env::CARGO_TARGET_DIR, &target_directory)
        .env_remove(env::DYLINT_LIBRARIES_DIR)
        .args(["dylint", "--all"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "\nwarning: `unwrap`s that could be combined\n",
        ));

    let library_path = library_path(
        target_directory.join("dylint/libraries"),
        "../examples/restriction/collapsible_unwrap",
        None,
    );
    assert!(library_path.is_file(), "{}", library_path.display());
}

#[test]
fn library_packages_with_configured_build_directory_and_dylint_link() {
    let temp_fixture = tempdir_in("../fixtures").unwrap();
    copy_dir(
        Path::new("../fixtures/library_packages_in_dylint_toml"),
        temp_fixture.path(),
    )
    .unwrap();
    let build_directory = tempdir().unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&temp_fixture)
        .env(env::CARGO_BUILD_BUILD_DIR, build_directory.path())
        .env(env::DYLINT_LINK_ENABLE_COPY_LIBRARY, "1")
        .args(["dylint", "--all"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "\nwarning: `unwrap`s that could be combined\n",
        ));
}

#[test]
fn libraries_dir_shared_across_workspaces() {
    libraries_dir_shared_across_workspaces_inner(false);
}

#[test]
fn libraries_dir_with_configured_build_directory_and_dylint_link() {
    libraries_dir_shared_across_workspaces_inner(true);
}

fn libraries_dir_shared_across_workspaces_inner(copy_with_dylint_link: bool) {
    let libraries_dir = tempdir().unwrap();
    let build_directory = tempdir().unwrap();
    let library_path = library_path(
        &libraries_dir,
        "../examples/restriction/collapsible_unwrap",
        None,
    );
    let library_plain_path =
        library_path.with_file_name(library_plain_filename("collapsible_unwrap"));
    for first_build in [true, false] {
        let temp_fixture = tempdir_in("../fixtures").unwrap();
        copy_dir(
            Path::new("../fixtures/library_packages_in_dylint_toml"),
            temp_fixture.path(),
        )
        .unwrap();
        let target_directory = temp_fixture.path().join("target");
        let dylint_libraries_dir = target_directory.join("dylint/libraries");
        assert!(
            !dylint_libraries_dir.exists(),
            "copied fixture already contains a `target/dylint/libraries` directory"
        );

        let mut command = cargo_bin_cmd!("cargo-dylint");
        command
            .current_dir(&temp_fixture)
            .env(env::CARGO_TARGET_DIR, &target_directory)
            .env(env::DYLINT_LIBRARIES_DIR, libraries_dir.path())
            .env(
                env::DYLINT_LINK_ENABLE_COPY_LIBRARY,
                if copy_with_dylint_link { "1" } else { "0" },
            )
            .env_remove(env::CARGO_BUILD_BUILD_DIR);
        if copy_with_dylint_link {
            command.env(env::CARGO_BUILD_BUILD_DIR, build_directory.path());
        }
        let assert =
            command
                .args(["dylint", "--all"])
                .assert()
                .success()
                .stderr(predicate::str::contains(
                    "\nwarning: `unwrap`s that could be combined\n",
                ));
        if first_build {
            assert.stderr(predicate::str::contains("Compiling collapsible_unwrap"));
        } else {
            assert.stderr(predicate::str::contains("Compiling").not());
        }

        assert!(!dylint_libraries_dir.exists());

        assert!(library_path.is_file(), "{}", library_path.display());
        assert!(
            library_plain_path.is_file(),
            "{}",
            library_plain_path.display()
        );
    }
}

#[test]
fn libraries_dir_separates_git_revisions() {
    libraries_dir_separates_git_revisions_inner(false);
}

#[test]
fn libraries_dir_separates_git_revisions_with_dylint_link() {
    libraries_dir_separates_git_revisions_inner(true);
}

fn libraries_dir_separates_git_revisions_inner(copy_with_dylint_link: bool) {
    let libraries_dir = tempdir().unwrap();
    let library_dir = tempdir().unwrap();
    new_template(library_dir.path()).unwrap();
    let repository = git2::Repository::init(&library_dir).unwrap();
    let url = url::Url::from_directory_path(&library_dir)
        .unwrap()
        .to_string();

    let first = commit_all(&repository);
    let first_path = library_path(&libraries_dir, &library_dir, Some(&url));
    let object = repository.find_object(first, None).unwrap();
    repository.tag_lightweight("first", &object, false).unwrap();

    let lib_rs_path = library_dir.path().join("src/lib.rs");
    let contents = read_to_string(&lib_rs_path).unwrap();
    write(
        &lib_rs_path,
        contents.replace("description goes here", "second revision"),
    )
    .unwrap();
    let second = commit_all(&repository);
    let second_path = library_path(&libraries_dir, &library_dir, Some(&url));

    for (flag, reference, description, fresh) in [
        ("--rev", first.to_string(), "description goes here", true),
        (
            "--tag",
            String::from("first"),
            "description goes here",
            false,
        ),
        ("--rev", second.to_string(), "second revision", true),
        ("--rev", first.to_string(), "description goes here", false),
    ] {
        let temp_fixture = tempdir_in("../fixtures").unwrap();
        copy_dir(
            Path::new("../fixtures/library_packages_in_dylint_toml"),
            temp_fixture.path(),
        )
        .unwrap();
        let command = || {
            let mut command = cargo_bin_cmd!("cargo-dylint");
            command
                .current_dir(&temp_fixture)
                .env(env::CARGO_TARGET_DIR, temp_fixture.path().join("target"))
                .env(env::DYLINT_LIBRARIES_DIR, libraries_dir.path())
                .env(
                    env::DYLINT_LINK_ENABLE_COPY_LIBRARY,
                    if copy_with_dylint_link { "1" } else { "0" },
                )
                // Cargo can reuse the wrong revision when different targets share a build
                // directory. See https://github.com/rust-lang/cargo/issues/12516.
                .env_remove(env::CARGO_BUILD_BUILD_DIR)
                .args(["dylint", "list", "--git", &url, flag, &reference]);
            command
        };
        let assert = command()
            .assert()
            .success()
            .stdout(predicate::str::contains(description));
        if !fresh {
            assert.stderr(predicate::str::contains("Compiling").not());
        }
        command()
            .arg("--no-build")
            .assert()
            .success()
            .stdout(predicate::str::contains(description));
    }

    assert_ne!(first_path, second_path);
    for path in [first_path, second_path] {
        assert!(path.is_file(), "{}", path.display());
    }
}

#[test]
fn git_library_path_depends_on_package_subdirectory() {
    let libraries_dir = tempdir().unwrap();
    let repository_dir = tempdir().unwrap();
    let repository = git2::Repository::init(&repository_dir).unwrap();
    for name in ["first", "second"] {
        let package_root = repository_dir.path().join(name);
        create_dir(&package_root).unwrap();
        write(
            package_root.join("Cargo.toml"),
            r#"
[package]
name = "library"
version = "0.1.0"

[lib]
path = "lib.rs"
crate-type = ["cdylib"]
"#,
        )
        .unwrap();
        write(package_root.join("lib.rs"), "").unwrap();
        cargo::generate_lockfile(name)
            .build()
            .current_dir(&package_root)
            .success()
            .unwrap();
    }
    commit_all(&repository);
    let url = url::Url::from_directory_path(&repository_dir).unwrap();
    let checkout = tempdir().unwrap();
    git2::Repository::clone(url.as_str(), &checkout).unwrap();

    let path =
        |root: &Path, name: &str| library_path(&libraries_dir, root.join(name), Some(url.as_str()));
    let first = path(repository_dir.path(), "first");
    let second = path(repository_dir.path(), "second");

    // Identical packages in different subdirectories of a Git repository should have distinct
    // library paths.
    assert_ne!(first, second);

    // The same package should have the same library path across checkouts of the same revision.
    assert_eq!(first, path(checkout.path(), "first"));

    // Changing one package should leave the other package's library path unchanged.
    write(repository_dir.path().join("second/lib.rs"), "pub fn f() {}").unwrap();
    commit_all(&repository);
    assert_eq!(first, path(repository_dir.path(), "first"));
    assert_ne!(second, path(repository_dir.path(), "second"));
}

fn commit_all(repository: &git2::Repository) -> git2::Oid {
    let signature = git2::Signature::now("Test", "test@example.com").unwrap();
    let mut index = repository.index().unwrap();
    index
        .add_all(["."], git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    let oid = index.write_tree().unwrap();
    let tree = repository.find_tree(oid).unwrap();
    let parent = repository
        .head()
        .ok()
        .map(|head| head.peel_to_commit().unwrap());
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Test library revision",
            &tree,
            &parent.iter().collect::<Vec<_>>(),
        )
        .unwrap()
}

fn library_path(
    libraries_dir: impl AsRef<Path>,
    package_root: impl AsRef<Path>,
    git: Option<&str>,
) -> PathBuf {
    let package_root = dunce::canonicalize(package_root).unwrap();
    let metadata = cargo::metadata(&package_root).unwrap();
    let package = cargo::package_with_root(&metadata, &package_root).unwrap();
    let toolchain = active_toolchain(&package_root).unwrap();
    let target_directory = dylint::__library_package_target_directory_inner(
        libraries_dir,
        &package,
        &toolchain,
        package_root,
        git,
    )
    .unwrap();
    library_path_with_toolchain(&target_directory, "release", &package.name, &toolchain)
}

#[test]
fn libraries_dir_must_be_absolute() {
    for path in ["", "relative/path"] {
        cargo_bin_cmd!("cargo-dylint")
            .current_dir("../fixtures/library_packages_in_dylint_toml")
            .env(env::DYLINT_LIBRARIES_DIR, path)
            .args(["dylint", "list"])
            .assert()
            .failure()
            .stderr(predicate::str::contains(format!(
                "DYLINT_LIBRARIES_DIR contains `{path}`, which is not absolute"
            )));
    }
}

#[test]
fn library_packages_with_rust_toolchain() {
    let tempdir = tempdir().unwrap();

    let assert = cargo_bin_cmd!("cargo-dylint")
        .current_dir("../fixtures/library_packages_with_rust_toolchain")
        .env(env::RUST_LOG, "debug")
        // smoelius: Use a temporary target directory to shorten build directory paths for Windows.
        .env(env::CARGO_TARGET_DIR, &*tempdir.path().to_string_lossy())
        .args(["dylint", "--all"])
        .assert()
        .success();

    if cfg!(all(target_arch = "x86_64", not(target_os = "windows"))) {
        assert.stderr(predicate::str::contains(
            r#"/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/cargo" "fetch""#,
        ));
    }
}

#[test]
fn list() {
    let tempdir = tempdir().unwrap();

    cargo::init("package `list_test`")
        .build()
        .current_dir(&tempdir)
        .args(["--name", "list_test"])
        .success()
        .unwrap();

    let mut file = OpenOptions::new()
        .append(true)
        .open(tempdir.path().join("Cargo.toml"))
        .unwrap();

    write!(
        file,
        r#"
[[workspace.metadata.dylint.libraries]]
git = "https://github.com/trailofbits/dylint"
pattern = "examples/general/crate_wide_allow"
"#,
    )
    .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .env_remove(env::DYLINT_LIBRARIES_DIR)
        .args(["dylint", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("<unbuilt>"));
}

/// Verify that changes to workspace metadata cause the lints to be rerun.
#[test]
fn metadata_change() {
    let tempdir = tempdir().unwrap();

    cargo::init("package `metadata_change_test`")
        .build()
        .current_dir(&tempdir)
        .args(["--name", "metadata_change_test"])
        .success()
        .unwrap();

    isolate(tempdir.path()).unwrap();

    let mut file = OpenOptions::new()
        .append(true)
        .open(tempdir.path().join("Cargo.toml"))
        .unwrap();

    let path_spec = toml::Value::String(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../examples/general/crate_wide_allow"
        )
        .to_owned(),
    );

    write!(
        file,
        r"
    [[workspace.metadata.dylint.libraries]]
    path = {path_spec}
    "
    )
    .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .args(["dylint", "--all"])
        .assert()
        .success()
        .stderr(predicate::str::contains("Checking metadata_change_test"));

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .args(["dylint", "--all"])
        .assert()
        .success()
        .stderr(predicate::str::contains("Checking metadata_change_test").not());

    let path_spec = toml::Value::String(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../examples/restriction/question_mark_in_expression"
        )
        .to_owned(),
    );

    write!(
        file,
        r"
        [[workspace.metadata.dylint.libraries]]
        path = {path_spec}
        "
    )
    .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .args(["dylint", "--all"])
        .assert()
        .success()
        .stderr(predicate::str::contains("Checking metadata_change_test"));
}

#[test]
fn multiple_patterns() {
    cargo_bin_cmd!("cargo-dylint")
        .args([
            "dylint",
            "list",
            "--path",
            "../examples/general",
            "--pattern",
            "abs_home_path",
            "--pattern",
            "crate_wide_allow",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("abs_home_path")
                .and(predicate::str::contains("crate_wide_allow")),
        );
}

#[test]
fn no_metadata_with_path() {
    cargo_bin_cmd!("cargo-dylint")
        .args([
            "dylint",
            "list",
            "--no-metadata",
            "--path",
            "../examples/general",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "`--git` or `--path` cannot be used with `--no-metadata`",
        ));
}

#[test]
fn nonexistent_git_library() {
    let tempdir = tempdir().unwrap();

    cargo::init("package `nonexistent_git_library_test`")
        .build()
        .current_dir(&tempdir)
        .args(["--name", "nonexistent_git_library_test"])
        .success()
        .unwrap();

    let mut file = OpenOptions::new()
        .append(true)
        .open(tempdir.path().join("Cargo.toml"))
        .unwrap();

    write!(
        file,
        r#"
[[workspace.metadata.dylint.libraries]]
git = "https://github.com/trailofbits/dylint"
pattern = "examples/general/crate_wide_allow"
"#
    )
    .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .args(["dylint", "--all"])
        .assert()
        .success();

    write!(
        file,
        r#"
[[workspace.metadata.dylint.libraries]]
git = "https://github.com/trailofbits/dylint"
pattern = "examples/general/nonexistent_library"
"#
    )
    .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .args(["dylint", "--all"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No paths matched"));
}

#[test]
fn nonexistent_path_library() {
    let tempdir = tempdir().unwrap();

    cargo::init("package `nonexistent_path_library_test`")
        .build()
        .current_dir(&tempdir)
        .args(["--name", "nonexistent_path_library_test"])
        .success()
        .unwrap();

    isolate(tempdir.path()).unwrap();

    let mut file = OpenOptions::new()
        .append(true)
        .open(tempdir.path().join("Cargo.toml"))
        .unwrap();

    let path_spec = toml::Value::String(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../examples/general/crate_wide_allow"
        )
        .to_owned(),
    );

    write!(
        file,
        r"
[[workspace.metadata.dylint.libraries]]
path = {path_spec}
"
    )
    .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .args(["dylint", "--all"])
        .assert()
        .success();

    let path_spec = toml::Value::String(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../examples/general/nonexistent_library"
        )
        .to_owned(),
    );

    write!(
        file,
        r"
[[workspace.metadata.dylint.libraries]]
path = {path_spec}
"
    )
    .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .args(["dylint", "--all"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No library packages found in"));
}

/// Verify that changes to `RUSTFLAGS` do not cause workspace metadata entries to be rebuilt.
#[test]
fn rustflags_change() {
    let tempdir = tempdir().unwrap();

    cargo::init("package `rustflags_change_test`")
        .build()
        .current_dir(&tempdir)
        .args(["--name", "rustflags_change_test"])
        .success()
        .unwrap();

    isolate(tempdir.path()).unwrap();

    let mut file = OpenOptions::new()
        .append(true)
        .open(tempdir.path().join("Cargo.toml"))
        .unwrap();

    let path_spec = toml::Value::String(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../examples/general/crate_wide_allow"
        )
        .to_owned(),
    );

    write!(
        file,
        r"
[[workspace.metadata.dylint.libraries]]
path = {path_spec}
"
    )
    .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .env_remove(env::DYLINT_LIBRARIES_DIR)
        .args(["dylint", "--all"])
        .assert()
        .success()
        .stderr(predicate::str::contains("Compiling"));

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .env_remove(env::DYLINT_LIBRARIES_DIR)
        .env(env::RUSTFLAGS, "--verbose")
        .args(["dylint", "--all"])
        .assert()
        .success()
        .stderr(predicate::str::contains("Compiling").not());
}

#[test]
fn unknown_keys() {
    let tempdir = tempdir().unwrap();

    cargo::init("package `unknown_keys_test`")
        .build()
        .current_dir(&tempdir)
        .args(["--name", "unknown_keys_test"])
        .success()
        .unwrap();

    let mut file = OpenOptions::new()
        .append(true)
        .open(tempdir.path().join("Cargo.toml"))
        .unwrap();

    write!(
        file,
        r#"
[[workspace.metadata.dylint.libraries]]
git = "https://github.com/trailofbits/dylint"
pattern = "examples/general/crate_wide_allow"
"#,
    )
    .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .args(["dylint", "--all"])
        .assert()
        .success();

    writeln!(file, r#"revision = "{REV}""#).unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .current_dir(&tempdir)
        .args(["dylint", "--all"])
        .assert()
        .failure()
        .stderr(predicate::str::is_match(r"Unknown library keys:\r?\n\s*revision\r?\n").unwrap());
}
