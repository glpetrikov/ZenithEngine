mod api;
mod builder;
mod module;
mod scripting;
mod state;

pub use builder::{BuildSettings, TARGET_OS, TargetOs};
pub use scripting::Scripting;
use zenith_error::{ZResult, ZenithError};

wasmtime::component::bindgen!({
	path: "../../api/wit",
	world: "zenith:main/script",
});

pub(crate) const FUEL_PER_CALL: u64 = 42_000;

pub(crate) trait IntoZenithWasm<T> {
	fn into_wasm_err(self) -> ZResult<T>;
}

impl<T> IntoZenithWasm<T> for wasmtime::Result<T> {
	fn into_wasm_err(self) -> ZResult<T> {
		self.map_err(|e| ZenithError::Wasm(format!("{e:#}")))
	}
}
