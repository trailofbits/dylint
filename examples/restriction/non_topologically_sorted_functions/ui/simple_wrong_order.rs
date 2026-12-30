fn main() {
    foo();
}

fn bar() {}

fn foo() {
    bar();
}

//@check-pass
//@compile-flags: -Aunused
