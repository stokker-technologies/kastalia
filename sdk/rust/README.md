# Kastalia Rust SDK

`kastalia` reads and edits Kastalia graphs from Rust, through the graph service that the desktop
app runs for the graph it has open, or that `kastalia serve` runs without the app.

## Install

The SDK is on crates.io from Kastalia 0.1.13 on:

```sh
cargo add kastalia
cargo add tokio --features macros,rt
```

This adds the SDK only. The application comes from the
[releases](https://github.com/stokker-technologies/kastalia/releases).

## Quick Start

A client talks to the server of one graph: the app serves the graph it has open, and
`kastalia serve <graph folder> --create` serves one without the app. Pass the graph's folder; the
app shows it in View > Panels > Agent Edits under Pair an Agent.

```rust,no_run
use kastalia::{Client, Outline, Position, Value};

#[tokio::main(flavor = "current_thread")]
async fn main() -> kastalia::Result<()> {
    let mut graph = Client::builder().principal("agent:notes").connect_to_graph("path/to/graph").await?;
    let page = graph.create_page("Reading List", &[Outline::new("Books").child("The Odyssey".into())]).await?;
    graph.insert_block(&page, Position::Last, "Articles #todo").await?;
    graph.set_property(&page, "due", Value::date(2026, 12, 24)).await?;

    for hit in graph.search("odyssey", 10).await? {
        println!("{:?} {}", hit.kind(), hit.text);
    }
    Ok(())
}
```

[examples/tour.rs](examples/tour.rs) builds and reads back a small page, and
[examples/watch.rs](examples/watch.rs) prints changes by anyone as they happen with `watch`.

`connect_to_graph` finds the server from the endpoint file (`graph.db.endpoint`) beside the graph;
`connect_to_url` with `token` reaches a server elsewhere. Every edit is made for the client's
principal (`agent:sdk` unless named), and `undo` takes back only that principal's edits.

See [docs/sdk.md](https://github.com/stokker-technologies/kastalia/blob/dev/docs/sdk.md) for the
design and the full list of calls.
