use std::{
	path::Path,
	time::{SystemTime, UNIX_EPOCH},
};

use crate::Result;

/// Writes through a temporary file, so a crash never leaves a half-written
/// file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
	if let Some(parent) = path.parent() {
		std::fs::create_dir_all(parent)?;
	}
	let mut temp = path.as_os_str().to_owned();
	temp.push(".tmp");
	std::fs::write(&temp, bytes)?;
	std::fs::rename(&temp, path)?;
	Ok(())
}

/// Reads a file, `None` if it doesn't exist.
pub fn read_optional(path: &Path) -> Result<Option<String>> {
	match std::fs::read_to_string(path) {
		Ok(text) => Ok(Some(text)),
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
		Err(e) => Err(e.into()),
	}
}

/// Unix seconds.
pub fn now() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_secs())
		.unwrap_or(0)
}
