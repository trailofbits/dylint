fn main() {
    let _ = std::fs::write("x", vec![0]);
}

//@check-pass
//@compile-flags: -Aunused
