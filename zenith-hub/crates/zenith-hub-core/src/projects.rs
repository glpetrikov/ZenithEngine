use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{HubError, Result, fsutil, paths, versions};

/// The hub's file in the root of a project: name and pinned engine version.
pub const PROJECT_FILE: &str = "Zenith.toml";

/// Lightweight project description for the hub's project list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDescription {
	pub name: String,
	pub path: String,
	/// Engine version from Zenith.toml, empty string if missing
	pub engine: String,
	/// Unix seconds
	pub last_opened: u64,
	/// Project folder or its Zenith.toml no longer exists
	pub missing: bool,
}

#[derive(Serialize, Deserialize)]
struct ProjectFile {
	project: ProjectSection,
}

#[derive(Serialize, Deserialize)]
struct ProjectSection {
	name: String,
	engine: String,
}

/// projects.json: the hub's list of projects.
#[derive(Default, Serialize, Deserialize)]
struct RecentList {
	projects: Vec<RecentEntry>,
}

#[derive(Clone, Serialize, Deserialize)]
struct RecentEntry {
	path: PathBuf,
	last_opened: u64,
}

fn read_project_file(dir: &Path) -> Result<ProjectSection> {
	let text = std::fs::read_to_string(dir.join(PROJECT_FILE))?;
	Ok(toml::from_str::<ProjectFile>(&text)?.project)
}

fn write_project_file(dir: &Path, name: &str, engine: &str) -> Result<()> {
	let file = ProjectFile {
		project: ProjectSection {
			name: name.to_string(),
			engine: engine.to_string(),
		},
	};
	fsutil::write_atomic(&dir.join(PROJECT_FILE), toml::to_string(&file)?.as_bytes())
}

fn load_list() -> Result<RecentList> {
	match fsutil::read_optional(&paths::projects_file()?)? {
		Some(text) => Ok(serde_json::from_str(&text)?),
		None => Ok(RecentList::default()),
	}
}

fn save_list(list: &RecentList) -> Result<()> {
	let text = serde_json::to_string_pretty(list)?;
	fsutil::write_atomic(&paths::projects_file()?, text.as_bytes())
}

fn folder_name(dir: &Path) -> String {
	dir.file_name()
		.map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn describe(entry: &RecentEntry) -> ProjectDescription {
	let (name, engine, missing) = match read_project_file(&entry.path) {
		Ok(file) => (file.name, file.engine, false),
		Err(_) => (folder_name(&entry.path), String::new(), true),
	};
	ProjectDescription {
		name,
		path: entry.path.display().to_string(),
		engine,
		last_opened: entry.last_opened,
		missing,
	}
}

/// Puts the project on top of the list (or updates its time) and saves the
/// list.
fn remember(dir: &Path) -> Result<RecentEntry> {
	let mut list = load_list()?;
	list.projects.retain(|e| e.path != dir);
	let entry = RecentEntry {
		path: dir.to_path_buf(),
		last_opened: fsutil::now(),
	};
	list.projects.push(entry.clone());
	save_list(&list)?;
	Ok(entry)
}

/// The name becomes a folder name, so it must be valid on every OS.
///
/// # Errors
/// The name is empty, too long or has a character a folder name cannot have.
pub fn validate_name(name: &str) -> Result<()> {
	let bad_char = |c: char| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
	let ok = !name.is_empty()
		&& name.len() <= 64
		&& !name.chars().any(bad_char)
		&& !name.ends_with(['.', ' '])
		&& name != "."
		&& name != "..";
	if ok {
		Ok(())
	} else {
		Err(HubError::InvalidName(name.to_string()))
	}
}

/// Most recently opened first.
///
/// # Errors
/// The list cannot be read.
pub fn list() -> Result<Vec<ProjectDescription>> {
	let list = load_list()?;
	let mut out: Vec<_> = list.projects.iter().map(describe).collect();
	out.sort_by_key(|p| std::cmp::Reverse(p.last_opened));
	Ok(out)
}

/// Creates `<location>/<name>/Zenith.toml`. The editor of that version
/// creates the rest of the project when it opens the folder.
///
/// # Errors
/// The name or the version is not valid, or the folder cannot be made.
pub fn create(name: &str, location: &str, engine: &str) -> Result<ProjectDescription> {
	let name = name.trim();
	validate_name(name)?;
	if !versions::is_installed(engine)? {
		return Err(HubError::VersionNotInstalled(engine.to_string()));
	}
	let location = Path::new(location);
	if !location.is_dir() {
		return Err(HubError::NotAFolder(location.display().to_string()));
	}
	let dir = location.join(name);
	if dir.exists() && std::fs::read_dir(&dir)?.next().is_some() {
		return Err(HubError::FolderNotEmpty(dir.display().to_string()));
	}
	std::fs::create_dir_all(&dir)?;
	write_project_file(&dir, name, engine)?;
	Ok(describe(&remember(&dir)?))
}

/// Adds an existing folder. A folder without Zenith.toml gets one, pinned to
/// the newest installed version.
///
/// # Errors
/// The folder cannot be read or no version is installed to pin it to.
pub fn add(path: &str) -> Result<ProjectDescription> {
	let dir = PathBuf::from(path);
	if !dir.is_dir() {
		return Err(HubError::NotAFolder(path.to_string()));
	}
	if dir.join(PROJECT_FILE).exists() {
		read_project_file(&dir)?;
	} else {
		let newest = versions::list_installed()?.into_iter().next();
		let engine = newest.ok_or(HubError::NoVersionsInstalled)?.version;
		write_project_file(&dir, &folder_name(&dir), &engine)?;
	}
	Ok(describe(&remember(&dir)?))
}

/// Pins the project to another engine version.
///
/// # Errors
/// The version is not valid or the project file cannot be written.
pub fn set_engine(path: &str, engine: &str) -> Result<ProjectDescription> {
	if !versions::is_installed(engine)? {
		return Err(HubError::VersionNotInstalled(engine.to_string()));
	}
	let dir = PathBuf::from(path);
	let file = read_project_file(&dir)?;
	write_project_file(&dir, &file.name, engine)?;
	let list = load_list()?;
	let entry = list
		.projects
		.into_iter()
		.find(|e| e.path == dir)
		.unwrap_or(RecentEntry {
			path: dir,
			last_opened: 0,
		});
	Ok(describe(&entry))
}

/// Engine version pinned in the project's Zenith.toml.
///
/// # Errors
/// The project file cannot be read or has no version.
pub fn engine_of(path: &Path) -> Result<String> {
	Ok(read_project_file(path)?.engine)
}

/// Marks the project as just opened.
///
/// # Errors
/// The list cannot be written.
pub fn touch(path: &Path) -> Result<()> {
	remember(path).map(|_| ())
}

/// Removes from the list, leaves files untouched.
///
/// # Errors
/// The list cannot be written.
pub fn remove(path: &str) -> Result<()> {
	let mut list = load_list()?;
	list.projects.retain(|e| e.path != Path::new(path));
	save_list(&list)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn project_names_must_be_folder_names() {
		assert!(validate_name("My Game").is_ok());
		assert!(validate_name("").is_err());
		assert!(validate_name("a/b").is_err());
		assert!(validate_name("what?").is_err());
		assert!(validate_name("dot.").is_err());
		assert!(validate_name("..").is_err());
	}
}
