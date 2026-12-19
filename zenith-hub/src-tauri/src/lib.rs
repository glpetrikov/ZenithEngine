mod commands;
mod state;

use commands::{projects, settings, versions};

/// Starts the hub window and runs until it closes.
///
/// # Panics
/// The window cannot be started.
#[allow(clippy::expect_used)] // the app cannot go on without its window
pub fn run() {
	tauri::Builder::default()
		.plugin(tauri_plugin_dialog::init())
		.manage(state::HubState::load())
		.invoke_handler(tauri::generate_handler![
			versions::list_available,
			versions::list_installed,
			versions::install,
			versions::uninstall,
			projects::list_projects,
			projects::create_project,
			projects::add_project,
			projects::open_project,
			projects::remove_project,
			projects::set_project_engine,
			projects::reveal_project,
			settings::get_settings,
			settings::set_manifest_url,
			settings::open_data_dir,
		])
		.run(tauri::generate_context!())
		.expect("failed to run Zenith Hub");
}
