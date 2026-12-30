fn main() {}

fn foo() {
    bar();
    baz();
}

fn qux() {
    baz();
    bar();
}

fn baz() {}

fn bar() {}

//@check-pass
//@compile-flags: -Aunused
