# method_call_on_literal

### What it does

Checks for method calls whose receiver is a literal.

### Why is this bad?

It's not, really. It's just a stylistic preference.

### Example

```rust
let _ = "hello".to_owned();
```

Use instead:

```rust
let _ = str::to_owned("hello"); // or
let _ = String::from("hello");
```
