/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A tour of the client: builds a small reading list in the graph and reads it back.
//
//     kastalia-serve /tmp/tour --create &      # or open the graph in the app
//     cargo run -p kastalia --example tour -- /tmp/tour

use kastalia::{Client, Outline, Position, Value, properties};

#[tokio::main(flavor = "current_thread")]
async fn main() -> kastalia::Result<()> {
    let folder = std::env::args().nth(1).unwrap_or_else(|| "graphs/default".into());
    let mut graph = Client::builder().principal("agent:tour").connect_to_graph(&folder).await?;
    println!("connected to graph {}", graph.graph().await?.id);

    let page = match graph.page("Reading List").await? {
        Some(page) => page.id,
        None => {
            let books = Outline::new("Books #reading").child("The Odyssey".into()).child("The Iliad".into());
            graph.create_page("Reading List", &[books]).await?
        }
    };
    graph.insert_block(&page, Position::Last, "Articles about [[Homer]]").await?;
    graph.set_property(&page, "due", Value::date(2026, 12, 24)).await?;

    let tree = graph.tree(&page).await?;
    for block in &tree.blocks {
        println!("- {}", block.content);
        for child in &block.children {
            println!("  - {}", child.content);
        }
    }
    println!("properties: {:?}", properties(&tree.info.unwrap_or_default().properties));
    println!("tagged #reading: {}", graph.tagged("reading").await?.len());
    Ok(())
}
