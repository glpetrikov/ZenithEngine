use serde::{Deserialize, Serialize};

use crate::{Result, fsutil, paths};

pub const DEFAULT_MANIFEST_URL: &str = "http://localhost:9000/zenith/manifest.json";

/// config.toml in the hub folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
	#[serde(default = "default_manifest_url")]
	pub manifest_url: String,
}

fn default_manifest_url() -> String {
	DEFAULT_MANIFEST_URL.to_string()
}

impl Default for Config {
	fn default() -> Self {
		Self {
			manifest_url: default_manifest_url(),
		}
	}
}

impl Config {
	/// A missing file gives the defaults.
	///
	/// # Errors
	/// The file cannot be read or is not valid TOML.
	pub fn load() -> Result<Self> {
		match fsutil::read_optional(&paths::config_file()?)? {
			Some(text) => Ok(toml::from_str(&text)?),
			None => Ok(Self::default()),
		}
	}

	/// Writes the settings to their file.
	///
	/// # Errors
	/// The settings cannot be written.
	pub fn save(&self) -> Result<()> {
		let text = toml::to_string(self)?;
		fsutil::write_atomic(&paths::config_file()?, text.as_bytes())
	}
}
