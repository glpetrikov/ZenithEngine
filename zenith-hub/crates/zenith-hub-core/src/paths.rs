// <data_local_dir>/ZenithHub/
//   config.toml
//   projects.json
//   versions/<version>/
//   downloads/

use std::path::PathBuf;

use crate::{HubError, Result};

/// The folder of the hub.
///
/// # Errors
/// The system has no local data folder.
pub fn hub_dir() -> Result<PathBuf> {
	dirs::data_local_dir()
		.map(|d| d.join("ZenithHub"))
		.ok_or(HubError::NoDataDir)
}

/// The file of the settings.
///
/// # Errors
/// The system has no local data folder.
pub fn config_file() -> Result<PathBuf> {
	Ok(hub_dir()?.join("config.toml"))
}

/// The file with the list of projects.
///
/// # Errors
/// The system has no local data folder.
pub fn projects_file() -> Result<PathBuf> {
	Ok(hub_dir()?.join("projects.json"))
}

/// The folder with the installed versions.
///
/// # Errors
/// The system has no local data folder.
pub fn versions_dir() -> Result<PathBuf> {
	Ok(hub_dir()?.join("versions"))
}

/// The folder of one installed version.
///
/// # Errors
/// The system has no local data folder.
pub fn version_dir(version: &str) -> Result<PathBuf> {
	Ok(versions_dir()?.join(version))
}

/// The folder of the files being downloaded.
///
/// # Errors
/// The system has no local data folder.
pub fn downloads_dir() -> Result<PathBuf> {
	Ok(hub_dir()?.join("downloads"))
}
