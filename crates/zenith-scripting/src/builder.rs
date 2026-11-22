use std::process::Command;

use serde::{Deserialize, Serialize};
use tracing::instrument;
use zenith_error::{ZResult, ZenithError};
use zenith_filesystem::{Project, ZPath};

const SETTINGS_PATH: &str = "Settings://Build.toml";

pub const TARGET_OS: TargetOs = {
	if cfg!(target_os = "windows") {
		TargetOs::Windows
	} else if cfg!(target_os = "linux") {
		TargetOs::Linux
	} else if cfg!(target_os = "macos") {
		TargetOs::MacOs
	} else {
		TargetOs::Unknown
	}
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
	Windows,
	Linux,
	MacOs,
	Unknown,
}
#[derive(Deserialize, Serialize, Default)]
pub struct BuildSettings {
	#[serde(default, rename = "target")]
	pub targets: Vec<BuildTarget>,
}

impl BuildSettings {
	/// ## Reads Build.toml, creates a default one if missing
	///
	/// ## Errors
	/// if Build.toml cannot be read, written or parsed
	pub fn load_or_create(project: &Project) -> ZResult<Self> {
		let path = ZPath::new(SETTINGS_PATH)?;

		if !project.exists(&path)? {
			let text = toml::to_string(&Self::default()).map_err(|e| ZenithError::Toml(e.to_string()))?;
			project.write(&path, &text.into_bytes())?;
		}

		toml::from_str(&project.read_string(&path)?).map_err(|e| ZenithError::Toml(e.to_string()))
	}
}

#[derive(Deserialize, Serialize, Default)]
pub struct BuildTarget {
	pub name: String,
	pub wasm_output_path: String,
	#[serde(default)]
	command: Vec<String>,
	#[serde(default)]
	windows_command: Vec<String>,
	#[serde(default)]
	linux_command: Vec<String>,
	#[serde(default)]
	macos_command: Vec<String>,
}

impl BuildTarget {
	fn command(&self) -> &[String] {
		let os_command = match TARGET_OS {
			TargetOs::Windows => &self.windows_command,
			TargetOs::Linux => &self.linux_command,
			TargetOs::MacOs => &self.macos_command,
			TargetOs::Unknown => &self.command,
		};

		if os_command.is_empty() {
			&self.command
		} else {
			os_command
		}
	}
}

/// ## Builds every target in Build.toml. Runs ANY command from it.
///
/// ## Errors
/// if Build.toml is invalid or a build command fails
#[instrument(skip(project))]
pub fn build_trusted(project: &Project) -> ZResult<()> {
	let build = BuildSettings::load_or_create(project)?;

	let project_path = project
		.disk_path(&ZPath::new("Root://")?)
		.ok_or_else(|| ZenithError::InvalidProject("Cannot get Root://".to_string()))?;

	for target in &build.targets {
		let (program, args) = target
			.command()
			.split_first()
			.ok_or_else(|| ZenithError::Other(format!("Build command of {} is empty", target.name)))?;

		zenith_log::info!(target: "zenith_script", build_target = %target.name, "Building scripts");

		let status = Command::new(program).args(args).current_dir(&project_path).status()?;

		if !status.success() {
			return Err(ZenithError::Other(format!("Build of {} failed: {status}", target.name)));
		}
	}

	Ok(())
}

// TODO: add build
