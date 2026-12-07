#[derive(Debug, thiserror::Error)]
pub enum HubError {
	#[error("network: {0}")]
	Network(#[from] reqwest::Error),
	#[error("io: {0}")]
	Io(#[from] std::io::Error),
	#[error("bad manifest: {0}")]
	Manifest(#[from] serde_json::Error),
	#[error("bad toml: {0}")]
	TomlRead(#[from] toml::de::Error),
	#[error("can't write toml: {0}")]
	TomlWrite(#[from] toml::ser::Error),
	#[error("bad archive: {0}")]
	Zip(#[from] zip::result::ZipError),
	#[error("checksum mismatch for {0}")]
	Checksum(String),
	#[error("version {0} not found")]
	VersionNotFound(String),
	#[error("version {0} has no build for {1}")]
	NoBuild(String, String),
	#[error("version {0} is not installed")]
	VersionNotInstalled(String),
	#[error("version {0} is being installed")]
	Installing(String),
	#[error("invalid version name: {0}")]
	InvalidVersion(String),
	#[error("invalid project name: {0}")]
	InvalidName(String),
	#[error("{0} is not a folder")]
	NotAFolder(String),
	#[error("folder {0} already exists and is not empty")]
	FolderNotEmpty(String),
	#[error("install an engine version first")]
	NoVersionsInstalled,
	#[error("editor not found in {0}")]
	EditorNotFound(String),
	#[error("can't find local data directory")]
	NoDataDir,
}

// Tauri requires command errors to be serializable
impl serde::Serialize for HubError {
	fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
		s.serialize_str(&self.to_string())
	}
}

pub type Result<T> = std::result::Result<T, HubError>;
