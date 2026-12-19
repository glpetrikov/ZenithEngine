use bevy_ecs::entity::Entity;
use wasmtime_wasi::{ResourceTable, WasiCtx, WasiCtxView, WasiView};

pub struct State {
	pub wasi_ctx: WasiCtx,
	pub resource_table: ResourceTable,
	pub delta: f32,
	pub fixed_delta: f32,
	/// The entity whose script runs right now
	pub entity: Option<Entity>,
}

impl Default for State {
	fn default() -> Self {
		Self {
			wasi_ctx: WasiCtx::builder().inherit_stdio().inherit_args().build(),
			resource_table: ResourceTable::new(),
			delta: 0.0,
			fixed_delta: 1.0 / 60.0,
			entity: None,
		}
	}
}

impl WasiView for State {
	fn ctx(&mut self) -> WasiCtxView<'_> {
		WasiCtxView {
			ctx: &mut self.wasi_ctx,
			table: &mut self.resource_table,
		}
	}
}
