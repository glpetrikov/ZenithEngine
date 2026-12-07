use serde::Serialize;
use tauri::State;
use zenith_hub_core::{Result, launch, paths};

use crate::state::HubState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
	pub manifest_url: String,
	pub data_dir: String,
}

#[tauri::command]
pub async fn get_settings(state: State<'_, HubState>) -> Result<Settings> {
	Ok(Settings {
		manifest_url: state.config().manifest_url.clone(),
		data_dir: paths::hub_dir()?.display().to_string(),
	})
}

#[tauri::command]
pub async fn set_manifest_url(state: State<'_, HubState>, url: String) -> Result<()> {
	let mut config = state.config().clone();
	config.manifest_url = url.trim().to_string();
	config.save()?;
	*state.config() = config;
	Ok(())
}

#[tauri::command]
pub async fn open_data_dir() -> Result<()> {
	let dir = paths::hub_dir()?;
	std::fs::create_dir_all(&dir)?;
	launch::reveal(&dir)
}
