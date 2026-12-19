use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
	pub schema: u32,
	pub versions: Vec<EngineVersion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineVersion {
	pub version: String,
	pub channel: Channel,
	pub released: String,
	/// Key: "windows-x86_64", "linux-x86_64", "macos-aarch64"
	pub builds: HashMap<String, Build>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
	Stable,
	Beta,
	Nightly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Build {
	pub url: String,
	pub sha256: String,
	pub size: u64,
}

pub fn current_platform() -> String {
	format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Downloads and reads the manifest.
///
/// # Errors
/// The request fails or the answer is not a valid manifest.
pub async fn fetch(url: &str) -> crate::Result<Manifest> {
	let text = reqwest::get(url).await?.error_for_status()?.text().await?;
	Ok(serde_json::from_str(&text)?)
}
