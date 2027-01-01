use std::path::Path;

use bevy_ecs::entity::Entity;
use wasmtime::{
	Engine, Store,
	component::{Component, Linker, ResourceAny},
};
use zenith_error::ZResult;

use crate::{
	FUEL_FOR_LOAD, FUEL_PER_CALL, IntoZenithWasm, Script,
	state::{State, SteamSlot},
};

/// A lifecycle hook of a script
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hook {
	ReadyToGo,
	Frame,
	FixedFrame,
	LateFrame,
	OnEnable,
	OnDisable,
	OnDestroy,
}

impl Hook {
	const fn name(self) -> &'static str {
		match self {
			Self::ReadyToGo => "ready_to_go",
			Self::Frame => "frame",
			Self::FixedFrame => "fixed_frame",
			Self::LateFrame => "late_frame",
			Self::OnEnable => "on_enable",
			Self::OnDisable => "on_disable",
			Self::OnDestroy => "on_destroy",
		}
	}
}

/// One WASM file: its Store and the names of the scripts it can create.
/// The instances belong to entities, the module only runs them.
pub struct ScriptModule {
	pub name: String,
	store: Store<State>,
	bindings: Script,
	#[allow(dead_code)]
	names: Vec<String>,
}

impl ScriptModule {
	/// ## Loads a WASM module and lists its scripts
	///
	/// ## Errors
	/// if the component cannot be loaded or instantiated
	pub fn load(
		name: String,
		engine: &Engine,
		linker: &Linker<State>,
		steam: SteamSlot,
		wasm_path: impl AsRef<Path>,
	) -> ZResult<Self> {
		let mut store = Store::new(engine, State::new(steam));
		store.set_fuel(FUEL_FOR_LOAD).into_wasm_err()?;

		let component = Component::from_file(engine, wasm_path).into_wasm_err()?;
		let bindings = Script::instantiate(&mut store, &component, linker).into_wasm_err()?;
		let names = bindings
			.zenith_main_zenith_script()
			.call_list_scripts(&mut store)
			.into_wasm_err()?;

		Ok(Self {
			name,
			store,
			bindings,
			names,
		})
	}

	/// ## Creates the script `name` for `entity`
	///
	/// ## Errors
	/// if the guest traps or runs out of fuel
	pub fn create(&mut self, name: &str, entity: Entity) -> ZResult<Option<ResourceAny>> {
		self.store.data_mut().entity = Some(entity);
		self.store.set_fuel(FUEL_FOR_LOAD).into_wasm_err()?;
		let api = self.bindings.zenith_main_zenith_script();
		api.call_create(&mut self.store, name).into_wasm_err()
	}

	pub fn push_time(&mut self, delta: f32, fixed_delta: f32) {
		let state = self.store.data_mut();
		state.delta = delta;
		state.fixed_delta = fixed_delta;

		let api = self.bindings.zenith_main_zenith_script();
		call(&mut self.store, "<module>", "update_time", |s| {
			api.call_update_time(s, delta, fixed_delta)
		});
	}

	/// Runs one hook of one script, logs instead of failing
	pub fn run(&mut self, name: &str, entity: Entity, resource: ResourceAny, hook: Hook) {
		self.store.data_mut().entity = Some(entity);
		let api = self.bindings.zenith_main_zenith_script().zenith_script();

		call(&mut self.store, name, hook.name(), |s| match hook {
			Hook::ReadyToGo => api.call_ready_to_go(s, resource),
			Hook::Frame => api.call_frame(s, resource),
			Hook::FixedFrame => api.call_fixed_frame(s, resource),
			Hook::LateFrame => api.call_late_frame(s, resource),
			Hook::OnEnable => api.call_on_enable(s, resource),
			Hook::OnDisable => api.call_on_disable(s, resource),
			Hook::OnDestroy => api.call_on_destroy(s, resource),
		});
		self.store.data_mut().entity = None;
	}

	pub fn drop_script(&mut self, name: &str, resource: ResourceAny) {
		if let Err(e) = resource.resource_drop(&mut self.store) {
			zenith_log::error!(target: "zenith_script", script = %name, error = %format!("{e:#}"), "resource drop failed");
		}
	}
}

/// Calls one script hook with fresh fuel, logs instead of failing
fn call(store: &mut Store<State>, name: &str, hook: &str, f: impl FnOnce(&mut Store<State>) -> wasmtime::Result<()>) {
	let result = store.set_fuel(FUEL_PER_CALL).and_then(|()| f(store));

	if let Err(e) = result {
		zenith_log::error!(target: "zenith_script", script = %name, hook, error = %format!("{e:#}"), "script hook failed");
	}
}
