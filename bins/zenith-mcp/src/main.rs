// The `tool_router` macro writes an `async` handler with no `.await`.
#![allow(clippy::unused_async_trait_impl)]

mod bridge;
mod params;
mod tools;

use rmcp::{ServiceExt, transport::stdio};
use tools::ZenithMcp;

#[tokio::main]
#[allow(clippy::significant_drop_tightening)] // `waiting` takes the server
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	let server = ZenithMcp::new().serve(stdio()).await?;

	server.waiting().await?;

	Ok(())
}
