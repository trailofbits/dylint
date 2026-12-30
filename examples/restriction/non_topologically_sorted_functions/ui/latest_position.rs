fn main() {}

fn misplaced() {}

fn earlier_predecessor() {
    misplaced();
}

fn latest_predecessor() {
    misplaced();
}

//@check-pass
//@compile-flags: -Aunused
