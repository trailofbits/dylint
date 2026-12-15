use crate::{error::warn, opts};
use anyhow::{Context, Result, anyhow, bail};
use dylint_internal::{
    clippy_utils::{
        Revs, clippy_utils_version_from_rust_version, read_rust_toolchain_file,
        set_clippy_utils_dependency_revision, set_toolchain_channel, toolchain_channel,
    },
    find_and_replace,
    packaging::new_template,
    rustup::parse_channel_as_nightly,
};
use heck::{ToKebabCase, ToShoutySnakeCase, ToSnakeCase, ToUpperCamelCase};
use rewriter::Backup;
use std::{
    env::current_dir,
    fs::{copy, create_dir_all, read_to_string, write},
    path::Path,
};
use tempfile::tempdir;
use toml_edit::{Array, DocumentMut, Item, Table, Value, value};
use walkdir::WalkDir;

mod auto_correct;
use auto_correct::auto_correct;

pub fn new_package(_opts: &opts::Dylint, new_opts: &opts::New) -> Result<()> {
    let path = Path::new(&new_opts.path);

    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .ok_or_else(|| anyhow!("Could not determine library name from `{}`", path.display()))?;

    let tempdir = tempdir().with_context(|| "`tempdir` failed")?;

    new_template(tempdir.path())?;

    // smoelius: Isolation is now the default.
    if !new_opts.isolate {
        find_and_replace(
            &tempdir.path().join("Cargo.toml"),
            r"\r?\n\[workspace\]\r?\n",
            "",
        )?;
    }

    // smoelius: So is warning about unused extern crates.
    find_and_replace(
        &tempdir.path().join("src/lib.rs"),
        r"(?m)^.. (#!\[warn\(unused_extern_crates\)\])$",
        "${1}",
    )?;

    fill_in(&name, tempdir.path(), path)?;

    Ok(())
}

fn fill_in(name: &str, from: &Path, to: &Path) -> Result<()> {
    let lower_snake_case = name.to_snake_case();
    let upper_snake_case = name.to_shouty_snake_case();
    let kebab_case = name.to_kebab_case();
    let camel_case = name.to_upper_camel_case();

    for entry in WalkDir::new(from) {
        let entry = entry?;
        let abs_path = entry.path();
        let rel_path = abs_path.strip_prefix(from)?;

        if !abs_path.is_file() {
            continue;
        }

        find_and_replace(&from.join(rel_path), r"\bfill_me_in\b", &lower_snake_case)?;
        find_and_replace(&from.join(rel_path), r"\bFILL_ME_IN\b", &upper_snake_case)?;
        find_and_replace(&from.join(rel_path), r"\bfill-me-in\b", &kebab_case)?;
        find_and_replace(&from.join(rel_path), r"\bFillMeIn\b", &camel_case)?;

        let from_path = from.join(rel_path);
        let to_path = to.join(rel_path);
        let parent = to_path
            .parent()
            .ok_or_else(|| anyhow!("Could not get parent directory"))?;
        create_dir_all(parent).with_context(|| {
            format!("`create_dir_all` failed for `{}`", parent.to_string_lossy())
        })?;
        copy(&from_path, &to_path).with_context(|| {
            format!(
                "Could not copy `{}` to `{}`",
                from_path.to_string_lossy(),
                to_path.to_string_lossy()
            )
        })?;
    }

    Ok(())
}

pub fn upgrade_package(opts: &opts::Dylint, upgrade_opts: &opts::Upgrade) -> Result<()> {
    let current_dir = current_dir().with_context(|| "Could not get current directory")?;

    let path = match &upgrade_opts.path {
        Some(path_str) => Path::new(path_str),
        None => &current_dir,
    };

    let rev = {
        let revs = Revs::new(opts.quiet)?;
        let mut iter = revs.version_iter()?;
        match &upgrade_opts.rust_version {
            Some(rust_version) => {
                let clippy_utils_version = clippy_utils_version_from_rust_version(rust_version)?;
                // smoelius: The next iterative search is a bottleneck. It should be a binary
                // search.
                iter.find(|result| {
                    result
                        .as_ref()
                        .map_or(true, |rev| rev.version == clippy_utils_version)
                })
                .unwrap_or_else(|| {
                    Err(anyhow!(
                        "Could not find `clippy_utils` version `{clippy_utils_version}`"
                    ))
                })?
            }
            None => iter.next().unwrap_or_else(|| {
                Err(anyhow!("Could not determine latest `clippy_utils` version"))
            })?,
        }
    };

    let old_channel = toolchain_channel(path)?;

    let nightlies =
        parse_channel_as_nightly(&old_channel).zip(parse_channel_as_nightly(&rev.channel));

    if !upgrade_opts.allow_downgrade
        && let Some((old_nightly, new_nightly)) = nightlies
        && new_nightly < old_nightly
    {
        bail!(
            "Refusing to downgrade toolchain from `{old_channel}` to `{}`. \
            Use `--allow-downgrade` to override.",
            rev.channel
        );
    }

    let Some((rust_toolchain_path, _)) = read_rust_toolchain_file(path)? else {
        bail!("Could not find rust-toolchain file at `{}`", path.display());
    };
    let cargo_toml_path = path.join("Cargo.toml");

    let mut rust_toolchain_backup = Backup::new(&rust_toolchain_path)
        .with_context(|| format!("Could not backup `{}`", rust_toolchain_path.display()))?;
    let mut cargo_toml_backup =
        Backup::new(cargo_toml_path).with_context(|| "Could not backup `Cargo.toml`")?;

    set_toolchain_channel(path, &rev.channel)?;
    set_clippy_utils_dependency_revision(path, &rev.oid.to_string())?;

    let config_backup = if let Some((old, new)) = nightlies
        && requires_config_update(old, new)
    {
        update_config(opts, &path.join(".cargo/config.toml"))
    } else {
        None
    };

    if upgrade_opts.auto_correct {
        auto_correct(opts, upgrade_opts, &old_channel, rev.oid)?;
    }

    if let Some(mut backup) = config_backup {
        backup
            .disable()
            .with_context(|| "Could not disable `.cargo/config.toml` backup")?;
        warn(
            opts,
            &format!(
                "Updated `{}` to enable `default_field_values`",
                backup.path().display()
            ),
        );
    }
    cargo_toml_backup
        .disable()
        .with_context(|| "Could not disable `Cargo.toml` backup")?;
    rust_toolchain_backup
        .disable()
        .with_context(|| "Could not disable `rust-toolchain` backup")?;

    Ok(())
}

// `declare_lint!` started using default field values in rust-lang/rust#164329.
const DEFAULT_FIELD_VALUES_SINCE: [u32; 3] = [2026, 10, 22];

fn requires_config_update(old: [u32; 3], new: [u32; 3]) -> bool {
    old < DEFAULT_FIELD_VALUES_SINCE && DEFAULT_FIELD_VALUES_SINCE <= new
}

fn update_config(opts: &opts::Dylint, config: &Path) -> Option<Backup> {
    let display = config.display();
    match try_update_config(config) {
        Ok(Some(backup)) => Some(backup),
        Ok(None) => {
            warn(
                opts,
                &format!("`{display}` already enables `default_field_values`"),
            );
            None
        }
        Err(error) => {
            warn(
                opts,
                &format!(
                    "Could not update `{display}` to enable `default_field_values`: {error:#}"
                ),
            );
            None
        }
    }
}

fn try_update_config(path: &Path) -> Result<Option<Backup>> {
    let contents = read_to_string(path).context("Could not read Cargo configuration")?;
    let Some(updated) = enable_default_field_values(&contents)? else {
        return Ok(None);
    };
    let backup = Backup::new(path).context("Could not backup Cargo configuration")?;
    write(path, updated).context("Could not write Cargo configuration")?;
    Ok(Some(backup))
}

fn enable_default_field_values(config: &str) -> Result<Option<String>> {
    let mut document = config.parse::<DocumentMut>()?;

    let mut changed = migrate_linker_flags(&mut document)?;

    let build = document
        .entry("build")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .context("Invalid `build` table")?;
    let flags = build
        .entry("rustflags")
        .or_insert(value(Array::new()))
        .as_array_mut()
        .context("Expected an array for `build.rustflags`")?;
    for flag in [
        "-Zcrate-attr=feature(default_field_values)",
        "-Aunused-features",
    ] {
        if !flags.iter().any(|arg| arg.as_str() == Some(flag)) {
            flags.push(flag);
            changed = true;
        }
    }
    Ok(changed.then(|| document.to_string()))
}

fn migrate_linker_flags(document: &mut DocumentMut) -> Result<bool> {
    // Target rustflags override build.rustflags. The old template used them solely to set the
    // linker, which Cargo can now configure directly.
    let Some(targets) = document.get_mut("target").and_then(Item::as_table_like_mut) else {
        return Ok(false);
    };

    let mut changed = false;

    for (name, target) in targets.iter_mut() {
        let Some(flags) = target.get("rustflags") else {
            continue;
        };
        let linker_only = flags.as_array().is_some_and(|array| {
            array
                .iter()
                .map(Value::as_str)
                .eq([Some("-C"), Some("linker=dylint-link")])
        });
        if name.get() != "cfg(all())" || target.get("linker").is_some() || !linker_only {
            bail!("target-specific rustflags override `build.rustflags`");
        }
        let table = target.as_table_like_mut().context("Invalid target table")?;
        table.remove("rustflags");
        table.insert("linker", value("dylint-link"));
        changed = true;
    }

    Ok(changed)
}

#[allow(clippy::unwrap_used)]
#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Error;
    use dylint_internal::packaging::new_template;
    use std::fs::read_to_string;
    use tempfile::tempdir;

    #[test]
    fn default_field_values_boundaries() {
        const DEFAULT_FIELD_VALUES_BEFORE_MINUS_1: [u32; 3] = [2026, 10, 20];
        const DEFAULT_FIELD_VALUES_BEFORE: [u32; 3] = [2026, 10, 21];
        const DEFAULT_FIELD_VALUES_SINCE_PLUS_1: [u32; 3] = [2026, 10, 23];

        assert!(requires_config_update(
            DEFAULT_FIELD_VALUES_BEFORE_MINUS_1,
            DEFAULT_FIELD_VALUES_SINCE
        ));
        assert!(requires_config_update(
            DEFAULT_FIELD_VALUES_BEFORE_MINUS_1,
            DEFAULT_FIELD_VALUES_SINCE_PLUS_1
        ));
        assert!(requires_config_update(
            DEFAULT_FIELD_VALUES_BEFORE,
            DEFAULT_FIELD_VALUES_SINCE
        ));
        assert!(requires_config_update(
            DEFAULT_FIELD_VALUES_BEFORE,
            DEFAULT_FIELD_VALUES_SINCE_PLUS_1
        ));

        // Upgrade before boundary
        assert!(!requires_config_update(
            DEFAULT_FIELD_VALUES_BEFORE_MINUS_1,
            DEFAULT_FIELD_VALUES_BEFORE
        ));
        // Upgrade after boundary
        assert!(!requires_config_update(
            DEFAULT_FIELD_VALUES_SINCE,
            DEFAULT_FIELD_VALUES_SINCE_PLUS_1
        ));
        // Downgrade
        assert!(!requires_config_update(
            DEFAULT_FIELD_VALUES_SINCE,
            DEFAULT_FIELD_VALUES_BEFORE
        ));
    }

    #[test]
    fn migrate_old_config() {
        let config = r#"[target.'cfg(all())']
rustflags = ["-C", "linker=dylint-link"]

# For Rust versions 1.74.0 and onward, the following alternative can be used
# (see https://github.com/rust-lang/cargo/pull/12535):
# linker = "dylint-link"
"#;
        compare_to_template_config(config);
    }

    #[test]
    fn migrate_linker_flags_while_preserving_build_flags() {
        let config = r#"[build]
rustflags = ["-Zcrate-attr=feature(default_field_values)", "-Aunused-features"]

[target.'cfg(all())']
rustflags = ["-C", "linker=dylint-link"]
"#;
        compare_to_template_config(config);
    }

    #[test]
    fn add_build_flags_while_preserving_linker() {
        let config = r#"[target.'cfg(all())']
linker = "dylint-link"
"#;
        compare_to_template_config(config);
    }

    #[test]
    fn add_missing_build_flag_while_preserving_existing_flags() {
        let config = r#"[build]
target-dir = "out"
rustflags = ["-Cdebuginfo=1", "-Aunused-features"] # keep
"#;
        let expected = config.replace(
            "] # keep",
            r#", "-Zcrate-attr=feature(default_field_values)"] # keep"#,
        );
        assert_eq!(Some(expected), enable_default_field_values(config).unwrap());
    }

    #[test]
    fn reject_conflicting_build_flags() {
        let config = r"[target.'cfg(unix)']
rustflags = ['-g']";
        let _: Error = enable_default_field_values(config).unwrap_err();
        let _: Error = enable_default_field_values("build.rustflags = 1").unwrap_err();
    }

    #[test]
    fn skip_migration_when_build_flags_are_present_and_target_is_absent() {
        let config = r#"[build]
rustflags = ["-Zcrate-attr=feature(default_field_values)", "-Aunused-features"]"#;
        assert_eq!(None, enable_default_field_values(config).unwrap());
    }

    fn compare_to_template_config(config: &str) {
        let updated = enable_default_field_values(config).unwrap().unwrap();
        let tempdir = tempdir().unwrap();
        new_template(tempdir.path()).unwrap();
        let template = read_to_string(tempdir.path().join(".cargo/config.toml")).unwrap();
        assert_eq!(
            template.parse::<toml::Table>().unwrap(),
            updated.parse::<toml::Table>().unwrap()
        );
        // smoelius: Check that the updated config does not require a migration.
        assert_eq!(None, enable_default_field_values(&updated).unwrap());
    }
}
