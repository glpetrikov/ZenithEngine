use std::{
	path::{Path, PathBuf},
	process::Command,
};

use crate::{HubError, Result, paths, projects, versions};

/// Editor executable name inside a version folder (without .exe).
pub const EDITOR_NAME: &str = "zenith_editor";

/// Looks for the editor in the version root, then in bin/.
///
/// # Errors
/// The version folder cannot be found or has no editor.
pub fn editor_path(version: &str) -> Result<PathBuf> {
	let dir = paths::version_dir(version)?;
	let exe = format!("{EDITOR_NAME}{}", std::env::consts::EXE_SUFFIX);
	[dir.join(&exe), dir.join("bin").join(&exe)]
		.into_iter()
		.find(|p| p.is_file())
		.ok_or_else(|| HubError::EditorNotFound(dir.display().to_string()))
}

/// Starts the editor of the project's pinned version: `zenith_editor --path
/// <project>`.
///
/// # Errors
/// The project has no pinned version, the version is not installed, or the
/// editor cannot be started.
pub fn open_project(path: &str) -> Result<()> {
	let project = Path::new(path);
	let engine = projects::engine_of(project)?;
	if !versions::is_installed(&engine)? {
		return Err(HubError::VersionNotInstalled(engine));
	}
	let editor = editor_path(&engine)?;
	make_executable(&editor)?;
	let mut command = Command::new(&editor);
	command.arg("--path").arg(project);
	if let Some(dir) = editor.parent() {
		// Relative engine assets resolve next to the editor.
		command.current_dir(dir);
	}
	command.spawn()?;
	projects::touch(project)
}

/// Zip archives made on Windows lose the executable bit on Unix.
#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
	use std::os::unix::fs::PermissionsExt;
	let mut permissions = std::fs::metadata(path)?.permissions();
	if permissions.mode() & 0o111 == 0 {
		permissions.set_mode(permissions.mode() | 0o755);
		std::fs::set_permissions(path, permissions)?;
	}
	Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps, clippy::missing_const_for_fn)] // the same signature as on Unix
fn make_executable(_path: &Path) -> Result<()> {
	Ok(())
}

/// Opens a folder in the system file manager.
///
/// # Errors
/// The file manager cannot be started.
pub fn reveal(path: &Path) -> Result<()> {
	let program = if cfg!(windows) {
		"explorer"
	} else if cfg!(target_os = "macos") {
		"open"
	} else {
		"xdg-open"
	};
	Command::new(program).arg(path).spawn()?;
	Ok(())
}
