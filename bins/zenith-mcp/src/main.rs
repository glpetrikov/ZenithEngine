mod bridge;
mod params;
mod tools;

use rmcp::{ServiceExt, transport::stdio};
use tools::ZenithMcp;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	let server = ZenithMcp::new().serve(stdio()).await?;

	server.waiting().await?;

	Ok(())
}
