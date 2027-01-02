fn main() {
    bar();
}

fn bar() {
    foo();
}

fn foo() {
    bar();
}

//@check-pass
//@compile-flags: -Aunused
