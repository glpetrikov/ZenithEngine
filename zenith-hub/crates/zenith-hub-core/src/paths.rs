// <data_local_dir>/ZenithHub/
//   config.toml
//   projects.json
//   versions/<version>/
//   downloads/

use std::path::PathBuf;

use crate::{HubError, Result};

pub fn hub_dir() -> Result<PathBuf> {
	dirs::data_local_dir()
		.map(|d| d.join("ZenithHub"))
		.ok_or(HubError::NoDataDir)
}

pub fn config_file() -> Result<PathBuf> {
	Ok(hub_dir()?.join("config.toml"))
}

pub fn projects_file() -> Result<PathBuf> {
	Ok(hub_dir()?.join("projects.json"))
}

pub fn versions_dir() -> Result<PathBuf> {
	Ok(hub_dir()?.join("versions"))
}

pub fn version_dir(version: &str) -> Result<PathBuf> {
	Ok(versions_dir()?.join(version))
}

pub fn downloads_dir() -> Result<PathBuf> {
	Ok(hub_dir()?.join("downloads"))
}
