use std::path::Path;

use wasmtime::{
	Engine, Store,
	component::{Component, Linker, ResourceAny},
};
use zenith_error::ZResult;

use crate::{FUEL_FOR_LOAD, FUEL_PER_CALL, IntoZenithWasm, Script, state::State};

pub struct ScriptInstance {
	name: String,
	resource: ResourceAny,
	enabled: bool,
	started: bool,
}

/// One WASM file and every script created from it
pub struct ScriptModule {
	store: Store<State>,
	bindings: Script,
	instances: Vec<ScriptInstance>,
}

impl ScriptModule {
	/// ## Loads a WASM module and creates every script it contains
	///
	/// ## Errors
	/// if the component cannot be loaded or instantiated
	pub fn load(engine: &Engine, linker: &Linker<State>, wasm_path: impl AsRef<Path>) -> ZResult<Self> {
		let mut store = Store::new(engine, State::default());
		store.set_fuel(FUEL_FOR_LOAD).into_wasm_err()?;

		let component = Component::from_file(engine, wasm_path).into_wasm_err()?;
		let bindings = Script::instantiate(&mut store, &component, linker).into_wasm_err()?;

		let api = bindings.zenith_main_zenith_script();
		let names = api.call_list_scripts(&mut store).into_wasm_err()?;

		let mut instances = Vec::new();
		for name in names {
			store.set_fuel(FUEL_FOR_LOAD).into_wasm_err()?;

			let Some(resource) = api.call_create(&mut store, &name).into_wasm_err()? else {
				zenith_log::warn!(target: "zenith_script", script = %name, "listed but not created");
				continue;
			};

			call(&mut store, &name, "on_enable", |s| {
				api.zenith_script().call_on_enable(s, resource)
			});
			instances.push(ScriptInstance {
				name,
				resource,
				enabled: true,
				started: false,
			});
		}

		Ok(Self {
			store,
			bindings,
			instances,
		})
	}

	fn push_time(&mut self) {
		let (delta, fixed_delta) = {
			let state = self.store.data();
			(state.delta, state.fixed_delta)
		};

		let api = self.bindings.zenith_main_zenith_script();
		call(&mut self.store, "<module>", "update_time", |s| {
			api.call_update_time(s, delta, fixed_delta)
		});
	}

	pub fn frame(&mut self, delta: f32) {
		self.store.data_mut().delta = delta;
		self.push_time();
		let api = self.bindings.zenith_main_zenith_script().zenith_script();

		for instance in self.instances.iter_mut().filter(|i| i.enabled) {
			let resource = instance.resource;

			if !instance.started {
				instance.started = true;
				call(&mut self.store, &instance.name, "ready_to_go", |s| {
					api.call_ready_to_go(s, resource)
				});
			}

			call(&mut self.store, &instance.name, "frame", |s| {
				api.call_frame(s, resource)
			});
		}
	}

	pub fn late_frame(&mut self) {
		let api = self.bindings.zenith_main_zenith_script().zenith_script();

		for instance in self.instances.iter().filter(|i| i.enabled && i.started) {
			let resource = instance.resource;
			call(&mut self.store, &instance.name, "late_frame", |s| {
				api.call_late_frame(s, resource)
			});
		}
	}

	pub fn fixed_frame(&mut self, fixed_delta: f32) {
		self.store.data_mut().fixed_delta = fixed_delta;
		self.push_time();
		let api = self.bindings.zenith_main_zenith_script().zenith_script();

		for instance in self.instances.iter().filter(|i| i.enabled && i.started) {
			let resource = instance.resource;
			call(&mut self.store, &instance.name, "fixed_frame", |s| {
				api.call_fixed_frame(s, resource)
			});
		}
	}

	pub fn destroy_all(&mut self) {
		let api = self.bindings.zenith_main_zenith_script().zenith_script();

		for instance in self.instances.drain(..) {
			let resource = instance.resource;
			call(&mut self.store, &instance.name, "on_destroy", |s| {
				api.call_on_destroy(s, resource)
			});

			if let Err(e) = resource.resource_drop(&mut self.store) {
				zenith_log::error!(target: "zenith_script", script = %instance.name, error = %format!("{e:#}"), "resource drop failed");
			}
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
