use anyhow::{Context, Result, bail};
use assert_cmd::cargo::{cargo_bin, cargo_bin_cmd};
use dylint_internal::{
    CommandExt, cargo,
    clippy_utils::{
        set_clippy_utils_dependency_revision, set_toolchain_channel, toolchain_channel,
    },
    env, library_plain_filename, msrv, packaging,
    rustup::SanitizeEnvironment,
    testing::{new_filled_in_template, new_template},
};
use glob::glob;
use predicates::prelude::*;
use semver::Version;
use std::fs::{read_to_string, write};
use tempfile::tempdir;

#[test]
fn new_package() {
    for (change_build_dir_location, use_dylint_link) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        #[deny(clippy::unwrap_used)]
        || -> Result<()> {
            let build_dir = if change_build_dir_location {
                let build_dir =
                    tempdir().with_context(|| "Could not create temporary directory")?;
                Some(build_dir)
            } else {
                None
            };

            let tempdir = tempdir().with_context(|| "Could not create temporary directory")?;

            let path_buf =
                new_filled_in_template(cargo_bin!("cargo-dylint"), tempdir.path(), "filled_in")?;

            let mut command = cargo::build("filled-in dylint-template").build();
            command.sanitize_environment();
            if let Some(build_dir) = &build_dir {
                command.env(env::CARGO_BUILD_BUILD_DIR, build_dir.path());
            }
            if use_dylint_link {
                command.env(env::DYLINT_LINK_ENABLE_COPY_LIBRARY, "1");
            }
            command.current_dir(&path_buf);
            command.success()?;

            // smoelius: Check that the library was actually built in the configured build
            // directory.
            if let Some(build_dir) = &build_dir {
                let maybe_path_buf = glob(
                    &build_dir
                        .path()
                        .join("debug/build/filled_in/*/out")
                        .join(library_plain_filename("filled_in"))
                        .to_string_lossy(),
                )
                .ok()
                .as_mut()
                .and_then(Iterator::next)
                .transpose()?;
                if maybe_path_buf.is_none() {
                    bail!("Could not find filled-in dylint-template library");
                }
            }

            let mut command = cargo::test("filled-in dylint-template").build();
            command.sanitize_environment();
            if let Some(build_dir) = &build_dir {
                command.env(env::CARGO_BUILD_BUILD_DIR, build_dir.path());
            }
            if use_dylint_link {
                command.env(env::DYLINT_LINK_ENABLE_COPY_LIBRARY, "1");
            }
            command.current_dir(&path_buf);
            command.success()?;

            if let Some(build_dir) = build_dir {
                drop(build_dir);
            } else {
                assert!(!change_build_dir_location);
            }

            Ok(())
        }()
        .unwrap_or_else(|error| {
            panic!(
                "failed with change_build_dir_location={change_build_dir_location:?}, \
                 use_dylint_link={use_dylint_link:?}: {error:?}"
            );
        });
    }
}

#[test]
fn upgrade_with_default_field_values_rustflags() {
    let tempdir = tempdir().unwrap();
    let path = tempdir.path();
    packaging::new_template(path).unwrap();
    packaging::use_local_dylint_linting(path).unwrap();
    set_toolchain_channel(path, "nightly-2026-11-12").unwrap();
    set_clippy_utils_dependency_revision(path, "2dd71153b54873bce06a89b65653f346fb528d13").unwrap();

    // Older libraries enabled `default_field_values` for all crates, including `dylint_linting`.
    let config = path.join(".cargo/config.toml");
    let contents = r#"[build]
rustflags = ["-Zcrate-attr=feature(default_field_values)", "-Aunused-features"]

[target.'cfg(all())']
linker = "dylint-link"
"#;
    write(&config, contents).unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .args(["dylint", "upgrade", "--rust-version", "1.103.0"])
        .arg(path)
        .assert()
        .success();
    assert_eq!("nightly-2026-12-24", toolchain_channel(path).unwrap());
    assert_eq!(contents, read_to_string(config).unwrap());

    cargo::build("upgraded library with existing rustflags")
        .build()
        .sanitize_environment()
        .current_dir(path)
        .success()
        .unwrap();
}

#[cfg_attr(dylint_lib = "supplementary", allow(commented_out_code))]
#[test]
fn downgrade_upgrade_package() {
    let tempdir = tempdir().unwrap();

    new_template(tempdir.path()).unwrap();

    // smoelius: I broke this downgrading code when I switched dylint-template from using a git tag
    // to a git revision to refer to `clippy_utils`. For now, just hardcode the downgrade version.
    /* let mut rust_version = rust_version(tempdir.path()).unwrap();
    assert!(rust_version.minor != 0);
    rust_version.minor -= 1; */
    let rust_version = Version::parse(msrv::MSRV).unwrap();

    let upgrade = || {
        let mut command = cargo_bin_cmd!("cargo-dylint");
        command.args([
            "dylint",
            "upgrade",
            &tempdir.path().to_string_lossy(),
            "--rust-version",
            &rust_version.to_string(),
        ]);
        command
    };

    upgrade()
        .assert()
        .failure()
        .stderr(predicate::str::contains("Refusing to downgrade toolchain"));

    upgrade().args(["--allow-downgrade"]).assert().success();

    cargo::build("downgraded dylint-template")
        .build()
        .sanitize_environment()
        .current_dir(&tempdir)
        .success()
        .unwrap();

    cargo::test("downgraded dylint-template")
        .build()
        .sanitize_environment()
        .current_dir(&tempdir)
        .success()
        .unwrap();

    cargo_bin_cmd!("cargo-dylint")
        .args(["dylint", "upgrade", &tempdir.path().to_string_lossy()])
        .assert()
        .success();

    // smoelius: Temporarily disable the rest of this test because of:
    // https://github.com/dtolnay/proc-macro2/issues/451
    if cfg!(all()) {
        return;
    }

    cargo::build("upgraded dylint-template")
        .build()
        .sanitize_environment()
        .current_dir(&tempdir)
        .success()
        .unwrap();

    cargo::test("upgraded dylint-template")
        .build()
        .sanitize_environment()
        .current_dir(&tempdir)
        .success()
        .unwrap();
}
