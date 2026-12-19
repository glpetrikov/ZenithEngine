use std::{
	path::Path,
	sync::{Mutex, PoisonError},
};

use bevy_ecs::{entity::Entity, resource::Resource};
use tracing::instrument;
use wasmtime::{
	Config, Engine,
	component::{Linker, ResourceAny},
};
use zenith_error::{ZResult, ZenithError};
use zenith_filesystem::{Project, ZPath};

use crate::{
	IntoZenithWasm, PendingDestroy, Script,
	builder::{self, BuildSettings},
	module::{Hook, ScriptModule},
	state::State,
};

/// One script on one entity
pub struct Instance {
	pub entity: Entity,
	/// Index into `ScriptRuntime::modules`
	pub module: usize,
	pub name: String,
	pub resource: ResourceAny,
	pub enabled: bool,
	pub started: bool,
}

pub struct ScriptRuntime {
	engine: Engine,
	linker: Linker<State>,
	pub modules: Vec<ScriptModule>,
	pub instances: Vec<Instance>,
}

impl ScriptRuntime {
	/// ## Builds scripts with `build_trusted` and loads every target
	///
	/// ## Errors
	/// if the build fails or a WASM cannot be loaded
	#[instrument(skip(project))]
	pub fn new(project: &Project) -> ZResult<Self> {
		// TODO: add Pre-compiled WASM (cwasm)
		let build = BuildSettings::load_or_create(project)?;
		builder::build_trusted(project)?;

		let mut config = Config::new();
		config.consume_fuel(true);
		config.wasm_function_references(true);
		config.wasm_gc(true);
		config.strategy(wasmtime::Strategy::Cranelift);
		config.signals_based_traps(true);

		let engine = Engine::new(&config).into_wasm_err()?;

		let mut linker = Linker::new(&engine);
		wasmtime_wasi::p2::add_to_linker_sync(&mut linker).into_wasm_err()?;
		Script::add_to_linker::<_, wasmtime::component::HasSelf<_>>(&mut linker, |state| state).into_wasm_err()?;

		let mut runtime = Self {
			engine,
			linker,
			modules: Vec::new(),
			instances: Vec::new(),
		};

		for target in &build.targets {
			let wasm_path = project
				.disk_path(&ZPath::new(&target.wasm_output_path)?)
				.ok_or_else(|| ZenithError::InvalidProject(format!("Cannot resolve WASM path of {}", target.name)))?;

			runtime.load_module(&wasm_path)?;
		}

		Ok(runtime)
	}

	/// ## Loads one WASM file with all its scripts
	///
	/// ## Errors
	/// if the component cannot be loaded or instantiated
	pub fn load_module(&mut self, wasm_path: impl AsRef<Path>) -> ZResult<()> {
		let module = ScriptModule::load(&self.engine, &self.linker, wasm_path)?;
		self.modules.push(module);
		Ok(())
	}
	/// Creates the scripts `names` for `entity` and enables them
	pub fn spawn(&mut self, entity: Entity, names: &[String]) {
		for name in names {
			let Some((index, module)) = self.modules.iter_mut().enumerate().find(|(_, m)| m.has(name)) else {
				zenith_log::error!(target: "zenith_script", script = %name, "no module has this script");
				continue;
			};

			let resource = match module.create(name, entity) {
				Ok(Some(resource)) => resource,
				Ok(None) => {
					zenith_log::warn!(target: "zenith_script", script = %name, "listed but not created");
					continue;
				}
				Err(e) => {
					zenith_log::error!(target: "zenith_script", script = %name, error = %e, "create failed");
					continue;
				}
			};

			module.run(name, entity, resource, Hook::OnEnable);
			self.instances.push(Instance {
				entity,
				module: index,
				name: name.clone(),
				resource,
				enabled: true,
				started: false,
			});
		}
	}

	/// Destroys every script of `entity`
	pub fn despawn(&mut self, entity: Entity) {
		let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.instances)
			.into_iter()
			.partition(|i| i.entity == entity);
		self.instances = kept;
		for instance in gone {
			self.destroy(&instance);
		}
	}

	fn destroy(&mut self, instance: &Instance) {
		let Some(module) = self.modules.get_mut(instance.module) else {
			return;
		};
		if instance.enabled {
			module.run(&instance.name, instance.entity, instance.resource, Hook::OnDisable);
		}
		module.run(&instance.name, instance.entity, instance.resource, Hook::OnDestroy);
		module.drop_script(&instance.name, instance.resource);
	}
}

/// The scripting runtime as a bevy resource.
/// A `Store` is not `Sync`, so it sits behind a `Mutex`; it is only reached
/// through `&mut`, so the lock is never actually taken.
#[derive(Resource)]
pub struct Scripting(Mutex<ScriptRuntime>);

impl Scripting {
	pub const fn new(runtime: ScriptRuntime) -> Self {
		Self(Mutex::new(runtime))
	}

	pub fn get(&mut self) -> &mut ScriptRuntime {
		self.0.get_mut().unwrap_or_else(PoisonError::into_inner)
	}
}

impl Drop for ScriptRuntime {
	fn drop(&mut self) {
		for instance in std::mem::take(&mut self.instances) {
			self.destroy(&instance);
		}
	}
}

/// Puts the runtime into a world
pub fn install(world: &mut bevy_ecs::world::World, runtime: ScriptRuntime) {
	world.insert_resource(Scripting::new(runtime));
	world.init_resource::<PendingDestroy>();
}
