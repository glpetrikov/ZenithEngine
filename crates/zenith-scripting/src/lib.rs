mod api;
mod builder;
mod components;
mod module;
mod scripting;
mod state;
mod systems;

pub use builder::{BuildSettings, TARGET_OS, TargetOs};
pub use components::{PendingDestroy, ScriptRef, Scripts, ScriptsCreated, register_components};
pub use scripting::{ScriptRuntime, Scripting, install};
pub use systems::{FixedFrame, ScriptSet, add_systems, fixed_schedule};
use zenith_error::{ZResult, ZenithError};

wasmtime::component::bindgen!({
	path: "../../api/wit",
	world: "zenith:main/script",
});

/// Fuel for one script hook call, protects against endless loops
pub const FUEL_PER_CALL: u64 = 50_000_000;
/// Fuel for loading a module: instantiation, listing and creating scripts
pub const FUEL_FOR_LOAD: u64 = 10_000_000_000;

pub(crate) trait IntoZenithWasm<T> {
	fn into_wasm_err(self) -> ZResult<T>;
}

impl<T> IntoZenithWasm<T> for wasmtime::Result<T> {
	fn into_wasm_err(self) -> ZResult<T> {
		self.map_err(|e| ZenithError::Wasm(format!("{e:#}")))
	}
}
