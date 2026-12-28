# Kastalia Plugin SDK

`kastalia-plugin` is the Rust SDK for [Kastalia](https://github.com/stokker-technologies/kastalia)
plugins: WebAssembly guests that add commands to the app and work on its graph through typed host
operations.

A plugin exports `harmos_register`, names its guest id and version, and registers a `Dependency` for
each host operation it calls:

```rust
use kastalia_plugin::{
    Context, Dependency, InvokeCommandRequest, InvokeCommandResponse, Registration, Result, Severity, ShowMessageRequest, register,
};

#[unsafe(no_mangle)]
pub fn harmos_register() -> Registration {
    register("org_example_hello", "0.1.0", |ctx| ctx.register(Dependency::<ShowMessageRequest>::new()), invoke)
        .expect("valid declarations")
}

async fn invoke(ctx: &Context, _request: InvokeCommandRequest) -> Result<InvokeCommandResponse> {
    ctx.operation(ShowMessageRequest { severity: Severity::Info as i32, text: "Hello".into() }).await?;
    Ok(InvokeCommandResponse {})
}
```

See [docs/plugins.md](https://github.com/stokker-technologies/kastalia/blob/dev/docs/plugins.md) for
the manifest, the permissions, and how to build and install a plugin.
