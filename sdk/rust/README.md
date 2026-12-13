# Kastalia Rust SDK

`kastalia` reads and edits Kastalia graphs from Rust, through the graph service that the desktop
app runs for the graph it has open, or that `kastalia-serve` runs without the app.

## Quick Start

```rust
use kastalia::{Client, Outline, Position, Value};

#[tokio::main]
async fn main() -> kastalia::Result<()> {
    // The app serves its open graph; or run `kastalia-serve <graph folder>`.
    let mut graph = Client::builder().principal("agent:notes").connect_to_graph("graphs/default").await?;
    let page = graph.create_page("Reading List", &[Outline::new("Books").child("The Odyssey".into())]).await?;
    graph.insert_block(&page, Position::Last, "Articles #todo").await?;
    graph.set_property(&page, "due", Value::date(2026, 12, 24)).await?;

    let mut watch = graph.watch(0).await?;
    while let Some(batch) = watch.next().await? {
        for change in batch {
            println!("{} {:?} {}", change.actor, change.op(), change.node);
        }
    }
    Ok(())
}
```

`connect_to_graph` finds the server from the endpoint file (`graph.db.endpoint`) beside the graph;
`connect_to_url` with `token` reaches a server elsewhere. Every edit is made for the client's
principal (`agent:sdk` unless named), and `undo` takes back only that principal's edits.

See [docs/sdk.md](https://github.com/stokker-technologies/kastalia/blob/dev/docs/sdk.md) for the
design and the full list of calls.
