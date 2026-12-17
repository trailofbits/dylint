// sharmis-tp: Regression test for #2235. `bin_path!` mimics `assert_cmd`'s `cargo_bin!`: it does
// more than wrap its argument in `Path::new`, so removing the conversion inside its expansion would
// not leave the caller's argument. The lint should not fire on it.
use std::{path::Path, process::Command};

macro_rules! bin_path {
    ($name:literal) => {
        Path::new(concat!("/target/debug/", $name))
    };
}

fn main() {
    let _ = Command::new(bin_path!("cargo-dylint"));
    // sharmis-tp: `vec!` wraps its arguments directly, so it is still linted.
    let _ = std::fs::write("x", vec![0]);
}
