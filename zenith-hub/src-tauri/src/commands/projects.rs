use std::path::Path;

use zenith_hub_core::{
	Result, launch,
	projects::{self, ProjectDescription},
};

#[tauri::command]
pub async fn list_projects() -> Result<Vec<ProjectDescription>> {
	projects::list()
}

#[tauri::command]
pub async fn create_project(name: String, location: String, engine: String) -> Result<ProjectDescription> {
	projects::create(&name, &location, &engine)
}

/// Add an existing folder to the list (creates Zenith.toml if there is none)
#[tauri::command]
pub async fn add_project(path: String) -> Result<ProjectDescription> {
	projects::add(&path)
}

/// Launch the editor and update `last_opened`
#[tauri::command]
pub async fn open_project(path: String) -> Result<()> {
	launch::open_project(&path)
}

/// Remove from the list, leave files untouched
#[tauri::command]
pub async fn remove_project(path: String) -> Result<()> {
	projects::remove(&path)
}

#[tauri::command]
pub async fn set_project_engine(path: String, engine: String) -> Result<ProjectDescription> {
	projects::set_engine(&path, &engine)
}

/// Show the project folder in the file manager
#[tauri::command]
pub async fn reveal_project(path: String) -> Result<()> {
	launch::reveal(Path::new(&path))
}
