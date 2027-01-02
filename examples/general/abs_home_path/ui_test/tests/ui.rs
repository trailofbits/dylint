#[test]
fn test() {
    let _ = assert_cmd::cargo_bin!("ui_test");
}

//@check-pass
//@compile-flags: -Aunused
