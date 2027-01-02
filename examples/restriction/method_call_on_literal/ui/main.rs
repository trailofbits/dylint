// run-rustfix

fn main() {
    let _ = true.then_some(1);
    let _ = 1_u32.count_ones();
    let _ = (1.5_f64).round();

    let _ = 'a'.is_ascii();
    'a'.make_ascii_uppercase();

    let _ = b"abc".len();

    let _ = "hello".to_owned();
    let _: String = "abc".into();
    let _ = "1".parse::<u32>();
    let _ = "a b".replace("a", "c");
    let _ = "input".trim().is_empty();

    // The receiver is not a literal.
    const INPUT: &str = "input";
    let _ = INPUT.is_empty();
    let input = "input";
    let _ = input.is_empty();
    let _ = (1_u32 + 2).count_ones();
    let _ = input.contains("a");

    // Ignore generated literals and calls.
    let _ = stringify!(a).is_empty();

    macro_rules! check {
        () => {
            "a".is_empty()
        };
    }
    let _ = check!();
}

//@check-pass
//@compile-flags: -Aunused
