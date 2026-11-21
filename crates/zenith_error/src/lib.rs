use std::path::PathBuf;

// Re-exported so binaries (editor, runtime, cli) call zenith_error::install()
// once at startup instead of adding color-eyre as a direct dependency
// themselves. Library crates should never call this -- it's a global
// panic/eyre hook, valid once per process.
pub use color_eyre::install;
pub use eyre::{Report, WrapErr, bail, ensure, eyre};
pub use thiserror::Error;

/// `ZenithEngine` Errors
#[derive(Debug, Error)]
pub enum ZenithError {
	// === Scripting ===
	#[error("Wasm error: {0}")]
	Wasm(String),

	// === Project Errors ===
	#[error("Unsupported project version")]
	UnsupportedProjectVersion,
	#[error("Invalid project: {0}")]
	InvalidProject(String),
	#[error("Invalid project path: {0}")]
	InvalidProjectPath(PathBuf),
	#[error("Bad project name: {0}")]
	BadProjectName(String),
	#[error("Path escapes root: {0}")]
	PathEscapesRoot(PathBuf),

	// === Package Errors ===
	#[error("unknown palette reference '{0}' in colors.{1}")]
	UnknownPaletteReference(String, String),

	// === World Errors ===
	#[error("Invalid world: {0}")]
	InvalidWorld(String),

	// === ECS Errors ===
	#[error("failed to load component while restoring snapshot: {0}")]
	ComponentLoadFailed(String),
	#[error("unknown component type: {0}")]
	UnknownComponentType(String),

	// === Render Errors ===
	#[error("SurfaceCreationFailed: {0}")]
	SurfaceCreationFailed(String),
	#[error("NoSuitableSurfaceFormat: {0}")]
	NoSuitableSurfaceFormat(String),
	#[error("RequestAdapterError: {0}")]
	RequestAdapterError(String),
	#[error("RequestDeviceError: {0}")]
	RequestDeviceError(String),
	#[error("LostDevice: {0}")]
	LostDevice(String),
	#[error("Image decode failed: {0}")]
	ImageDecodeFailed(String),

	// === Errors From Other Crates Or Std ===
	#[error("I/O error: {0}")]
	Io(#[from] std::io::Error),

	#[error("{0}")]
	Other(String),

	// === Archive Errors ===
	// Appended after `Other` on purpose: new variants only go to the end.
	#[error("Unsupported archive format version: {0}")]
	UnsupportedArchiveVersion(u16),
	#[error("Corrupt archive: {0}")]
	ArchiveCorrupt(String),
	#[error("Invalid archive entry path: {0}")]
	ArchiveInvalidPath(String),
	#[error("Archive limit exceeded: {0}")]
	ArchiveLimitExceeded(String),
	#[error("Archive is encrypted, but no key was provided")]
	ArchiveEncryptedNoKey,
	#[error("Wrong archive encryption key")]
	ArchiveWrongKey,
	#[error("Archive is not encrypted, but a key was provided")]
	ArchiveNotEncrypted,
	#[error("Archive entry not found: {0}")]
	ArchiveEntryNotFound(String),
	#[error("Archive write error: {0}")]
	ArchiveWrite(String),
	#[error("Invalid encryption key: {0}")]
	ArchiveInvalidKey(String),

	// === Project Backend Errors ===
	#[error("The project is read-only")]
	ReadOnly,
	#[error("Not supported by this kind of project: {0}")]
	Unsupported(String),
	#[error("Unknown project format: {0}")]
	UnknownProjectFormat(PathBuf),
	#[error("Scheme is not registered: {0}")]
	SchemeNotRegistered(String),
	#[error("Scheme is already registered: {0}")]
	SchemeAlreadyRegistered(String),
	#[error("Scheme is read-only: {0}")]
	ReadOnlyScheme(String),
	#[error("Invalid ZPath: {0}")]
	InvalidZPath(String),
	#[error("Not found: {0}")]
	ProjectNotFound(String),
	#[error("Already exists: {0}")]
	ProjectAlreadyExists(String),
	#[error("Wrong kind of entry: {0}")]
	ProjectWrongKind(String),
	#[error("Not valid UTF-8: {0}")]
	InvalidUtf8(String),
	#[error("Invalid trash id: {0}")]
	InvalidTrashId(String),
	#[error("Trash entry not found: {0}")]
	TrashEntryNotFound(String),
	#[error("Invalid .gitignore: {0}")]
	InvalidGitignore(String),
	#[error("Invalid settings: {0}")]
	InvalidSettings(String),
	#[error("File watcher error: {0}")]
	Watch(String),

	// === Build Errors ===
	#[error("Invalid build option: {0}")]
	InvalidBuildOption(String),
	#[error("Invalid build output: {0}")]
	InvalidBuildOutput(String),
	#[error("Not a build folder (and not empty): {0}")]
	NotABuildDir(PathBuf),
	#[error("A symlink cannot go into a build: {0}")]
	SymlinkInBuild(String),
	#[error("The existing build in the output folder cannot be read: {0}")]
	PreviousBuildUnreadable(String),

	// === Added later (still at the end) ===
	#[error("Invalid scheme: {0}")]
	InvalidScheme(String),
	#[error("File too large to load into memory: {0}")]
	FileTooLarge(String),
	#[error("The project is for engine {0}, this is engine {1}")]
	EngineVersionMismatch(String, String),
	#[error("The build in the output folder is incomplete: {0}")]
	BuildIncomplete(String),
	#[error("Build {0} was expected, this is build {1} (an older or another build?)")]
	BuildIdMismatch(String, String),

	// === Format errors ===
	// They carry the message only: this crate depends on no format library,
	// so that nobody who uses an error pays for TOML, JSON or YAML. The code
	// that meets them turns them in with `map_err`.
	#[error("TOML error: {0}")]
	Toml(String),
	#[error("JSON error: {0}")]
	Json(String),
	#[error("YAML error: {0}")]
	Yaml(String),
	#[error("Version error: {0}")]
	Version(String),

	// === Save errors ===
	#[error("Invalid save slot name: {0}")]
	InvalidSaveSlot(String),
	#[error("There is no save in slot {0}")]
	SaveNotFound(String),
	#[error("The save is damaged: {0}")]
	SaveDamaged(String),
	#[error("The save cannot be read by this engine: {0}")]
	SaveVersionMismatch(String),
	#[error("Invalid save data: {0}")]
	InvalidSaveData(String),
	#[error("The save has no section {0}")]
	SaveSectionNotFound(String),
	#[error("The save has no value {0}")]
	SaveKeyNotFound(String),
	#[error("The value in the save is not what was asked for: {0}")]
	SaveWrongType(String),

	// === Asset errors ===
	#[error("Invalid asset: {0}")]
	InvalidAsset(String),
	#[error("Asset not found: {0}")]
	AssetNotFound(String),
}

// Public API boundary: documented, matchable variants.
pub type ZResult<T> = std::result::Result<T, ZenithError>;

// Internal use: free-form propagation with .wrap_err() context.
pub type ZInternalResult<T> = eyre::Result<T>;

pub trait IntoZResult<T> {
	/// Converts an internal `ZInternalResult<T>` into a public `ZResult<T>`.
	///
	/// # Errors
	/// Returns `Err` whenever the wrapped internal result is `Err`; the
	/// internal error is mapped into `ZenithError` so callers outside the
	/// crate never see internal-only error variants.
	fn into_zresult(self) -> ZResult<T>;
}

impl<T> IntoZResult<T> for ZInternalResult<T> {
	fn into_zresult(self) -> ZResult<T> {
		self.map_err(|report| {
			report
				.downcast::<ZenithError>()
				.unwrap_or_else(|report| ZenithError::Other(format!("{report:#}")))
		})
	}
}
