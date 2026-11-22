use std::path::Path;

use tracing::instrument;
use wasmtime::{Config, Engine, component::Linker};
use zenith_error::{ZResult, ZenithError};
use zenith_filesystem::{Project, ZPath};

use crate::{
	IntoZenithWasm, Script,
	builder::{self, BuildSettings},
	module::ScriptModule,
	state::State,
};

pub struct Scripting<'a> {
	engine: Engine,
	linker: Linker<State>,
	modules: Vec<ScriptModule>,
	project: &'a Project,
}

impl<'a> Scripting<'a> {
	/// ## Builds scripts with `build_trusted` and loads every target
	///
	/// ## Errors
	/// if the build fails or a WASM cannot be loaded
	#[instrument(skip(project))]
	pub fn new(project: &'a Project) -> ZResult<Self> {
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

		let mut scripting = Self {
			engine,
			linker,
			modules: Vec::new(),
			project,
		};

		for target in &build.targets {
			let wasm_path = project
				.disk_path(&ZPath::new(&target.wasm_output_path)?)
				.ok_or_else(|| ZenithError::InvalidProject(format!("Cannot resolve WASM path of {}", target.name)))?;

			scripting.load_module(&wasm_path)?;
		}

		Ok(scripting)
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

	/// ## Builds scripts in project. Runs ANY command from Build.toml.
	///
	/// ## Errors
	/// if Build.toml is invalid or the build command fails
	pub fn build_trusted(&self) -> ZResult<()> {
		builder::build_trusted(self.project)
	}

	/// ## Every frame, before engine systems
	pub fn frame(&mut self, delta: f32) {
		for module in &mut self.modules {
			module.frame(delta);
		}
	}

	/// ## Every frame, after engine systems (camera follow and similar)
	pub fn late_frame(&mut self) {
		for module in &mut self.modules {
			module.late_frame();
		}
	}

	/// ## At a fixed rate (60 per second), before the physics step
	pub fn fixed_frame(&mut self, fixed_delta: f32) {
		for module in &mut self.modules {
			module.fixed_frame(fixed_delta);
		}
	}
}

impl Drop for Scripting<'_> {
	fn drop(&mut self) {
		for module in &mut self.modules {
			module.destroy_all();
		}
	}
}
