/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Prints every change to a graph as it happens, whoever makes it: edit in the app and watch.
//
//     cargo run -p kastalia --example watch -- <graph folder>

use kastalia::{Client, proto};

#[tokio::main(flavor = "current_thread")]
async fn main() -> kastalia::Result<()> {
    let folder = std::env::args().nth(1).unwrap_or_else(|| "graphs/default".into());
    let mut graph = Client::builder().principal("agent:watch").connect_to_graph(&folder).await?;
    let start = graph.changes_since(0).await?.last().map_or(0, |change| change.seq);
    let mut watch = graph.watch(start).await?;
    while let Some(batch) = watch.next().await? {
        for change in batch {
            let op = proto::OpKind::try_from(change.op).map_or("unknown", |op| op.as_str_name());
            println!("{:>6} {:<16} {:<20} {}", change.seq, change.actor, op, change.node);
        }
    }
    Ok(())
}
