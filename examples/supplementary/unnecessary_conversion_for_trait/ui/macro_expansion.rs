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

    // The caller borrows or converts the result of `bin_path!`.
    let _ = Command::new(&bin_path!("cargo-dylint"));
    let _ = Command::new(bin_path!("cargo-dylint").as_os_str());
    let _ = Command::new(Path::new(bin_path!("cargo-dylint")));

    // The macro can also supply the borrow around a conversion written by the caller.
    macro_rules! borrow_path {
        (path: $path:expr) => {
            &$path
        };
    }
    let _ = Command::new(borrow_path!(path: Path::new("cargo-dylint")));
}

//@check-pass
//@compile-flags: -Aunused
