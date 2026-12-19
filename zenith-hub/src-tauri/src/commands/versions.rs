use tauri::{AppHandle, Emitter, State};
use zenith_hub_core::{
	HubError, Result, download, manifest,
	versions::{self, AvailableVersion, InstalledVersion},
};

use crate::state::HubState;

pub const PROGRESS_EVENT: &str = "install-progress";

#[tauri::command]
pub async fn list_available(state: State<'_, HubState>) -> Result<Vec<AvailableVersion>> {
	let url = state.config().manifest_url.clone();
	let manifest = manifest::fetch(&url).await?;
	Ok(versions::available(&manifest))
}

#[tauri::command]
pub async fn list_installed() -> Result<Vec<InstalledVersion>> {
	versions::list_installed()
}

/// Progress goes out as `PROGRESS_EVENT`; the promise resolves when done.
#[tauri::command]
pub async fn install(app: AppHandle, state: State<'_, HubState>, version: String) -> Result<()> {
	let started = state.installing().insert(version.clone());
	if !started {
		return Err(HubError::Installing(version));
	}
	let url = state.config().manifest_url.clone();
	let result = download::install(&url, &version, move |progress| {
		let _ = app.emit(PROGRESS_EVENT, progress);
	})
	.await;
	state.installing().remove(&version);
	result
}

#[tauri::command]
pub async fn uninstall(state: State<'_, HubState>, version: String) -> Result<()> {
	if state.installing().contains(&version) {
		return Err(HubError::Installing(version));
	}
	versions::uninstall(&version)
}
