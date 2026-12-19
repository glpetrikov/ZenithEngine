use std::cmp::Ordering;

use serde::Serialize;

use crate::{
	HubError, Result,
	manifest::{self, Channel, Manifest},
	paths,
};

/// Written last when a version is extracted: a folder without it is not a full
/// install.
pub const INSTALLED_MARKER: &str = ".zenith-installed";

/// Manifest version that has a build for the current platform.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableVersion {
	pub version: String,
	pub channel: Channel,
	pub released: String,
	pub size: u64,
}

/// Version already extracted into versions/<version>/.
#[derive(Debug, Clone, Serialize)]
pub struct InstalledVersion {
	pub version: String,
	pub path: String,
}

/// Versions become folder names, so only plain characters are allowed.
///
/// # Errors
/// The version has a character a folder name should not have.
pub fn validate(version: &str) -> Result<()> {
	let ok = !version.is_empty()
		&& !version.starts_with('.')
		&& version
			.chars()
			.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'));
	if ok {
		Ok(())
	} else {
		Err(HubError::InvalidVersion(version.to_string()))
	}
}

/// Semver-like order: 0.10.0 > 0.9.0, and 1.0.0 > 1.0.0-beta.
pub fn compare(a: &str, b: &str) -> Ordering {
	let (a_core, a_pre) = a.split_once('-').map_or((a, None), |(c, p)| (c, Some(p)));
	let (b_core, b_pre) = b.split_once('-').map_or((b, None), |(c, p)| (c, Some(p)));
	let parts = |s: &str| s.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
	parts(a_core).cmp(&parts(b_core)).then_with(|| match (a_pre, b_pre) {
		(None, None) => Ordering::Equal,
		(None, Some(_)) => Ordering::Greater,
		(Some(_), None) => Ordering::Less,
		(Some(x), Some(y)) => x.cmp(y),
	})
}

/// Tells if a version is installed.
///
/// # Errors
/// The folder of the versions cannot be found.
pub fn is_installed(version: &str) -> Result<bool> {
	validate(version)?;
	Ok(paths::version_dir(version)?.join(INSTALLED_MARKER).is_file())
}

/// Newest first.
///
/// # Errors
/// The folder of the versions cannot be read.
pub fn list_installed() -> Result<Vec<InstalledVersion>> {
	let dir = paths::versions_dir()?;
	if !dir.is_dir() {
		return Ok(Vec::new());
	}
	let mut list = Vec::new();
	for entry in std::fs::read_dir(&dir)? {
		let path = entry?.path();
		let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
			continue;
		};
		if validate(name).is_ok() && path.join(INSTALLED_MARKER).is_file() {
			list.push(InstalledVersion {
				version: name.to_string(),
				path: path.display().to_string(),
			});
		}
	}
	list.sort_by(|a, b| compare(&b.version, &a.version));
	Ok(list)
}

/// Removes an installed version.
///
/// # Errors
/// The folder cannot be removed.
pub fn uninstall(version: &str) -> Result<()> {
	if !is_installed(version)? {
		return Err(HubError::VersionNotInstalled(version.to_string()));
	}
	let dir = paths::version_dir(version)?;
	// Marker first: if deleting stops halfway, the rest doesn't look installed.
	std::fs::remove_file(dir.join(INSTALLED_MARKER))?;
	std::fs::remove_dir_all(dir)?;
	Ok(())
}

/// Versions with a build for this platform, newest first.
pub fn available(manifest: &Manifest) -> Vec<AvailableVersion> {
	let platform = manifest::current_platform();
	let mut list: Vec<_> = manifest
		.versions
		.iter()
		.filter(|v| validate(&v.version).is_ok())
		.filter_map(|v| {
			v.builds.get(&platform).map(|build| AvailableVersion {
				version: v.version.clone(),
				channel: v.channel,
				released: v.released.clone(),
				size: build.size,
			})
		})
		.collect();
	list.sort_by(|a, b| compare(&b.version, &a.version));
	list
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn versions_sort_like_semver() {
		assert_eq!(compare("0.10.0", "0.9.0"), Ordering::Greater);
		assert_eq!(compare("1.0.0", "1.0.0-beta"), Ordering::Greater);
		assert_eq!(compare("1.0.0-alpha", "1.0.0-beta"), Ordering::Less);
		assert_eq!(compare("0.1.0", "0.1.0"), Ordering::Equal);
	}

	#[test]
	fn version_names_cannot_escape_the_folder() {
		assert!(validate("0.1.0-beta+2").is_ok());
		assert!(validate("../evil").is_err());
		assert!(validate("a/b").is_err());
		assert!(validate("").is_err());
	}
}
