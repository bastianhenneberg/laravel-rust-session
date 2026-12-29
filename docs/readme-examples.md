# The README's examples, compiled

The README shows each example as you would write it. Here each one has what it needs around it to compile, in lines
starting with `#` that rustdoc hides: `cargo test --doc` compiles them, and `tests/readme.rs` checks that both READMEs
show the same code as these.

## Example 1 – Quick start

```rust,no_run
# use laravel::Application;
use laravel_rust_session::SessionServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(SessionServiceProvider);
    })
# ;
```
