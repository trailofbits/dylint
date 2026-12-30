fn main() {}

fn advance_chars() {}

struct Calculator;

impl Calculator {
    fn offset_from_line_column(&self) {
        advance_chars();
    }
}

//@check-pass
//@compile-flags: -Aunused
