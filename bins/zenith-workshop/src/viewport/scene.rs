//! The world the viewport shows until the editor opens scenes of its own:
//! the sample project (`Sandbox/House`), seen by the editor camera.

use std::sync::Arc;

use bevy_ecs::query::With;
use glam::{DVec3, Quat};
use zenith_components::{IsActive, Transform};
use zenith_error::ZResult;
use zenith_filesystem::{Project, ZPath};
use zenith_renderer::{
	RenderSettings, Renderer,
	components::{Camera, ClearMode, Environment, Projection},
	extract::{ExtraViews, ExtractedView, ViewSource, ViewTarget},
	graph::GraphId,
	targets::{RenderTargetId, RenderTargets},
	wgpu,
};

use super::{camera::EditorCamera, gpu::FORMAT};

/// The number of the editor camera among the views of the host.
pub const CAMERA: u32 = 1;

/// A world with the renderer on `device`, a target of `size` and the editor
/// camera drawing into it with the editor graph (grid, gizmos).
pub fn world(device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32)) -> (zenith_world::World, RenderTargetId) {
	let mut world = zenith_world::World::new("Viewport");
	let renderer = Renderer::from_device(device.clone(), queue.clone(), FORMAT);
	zenith_renderer::install(&mut world, renderer, RenderSettings::default());
	let ecs = world.world_mut();
	let target = ecs.resource_mut::<RenderTargets>().create(device, size, FORMAT);
	ecs.resource_mut::<ExtraViews>().0.push(ExtractedView {
		source: ViewSource::Host(CAMERA),
		position: DVec3::new(0.0, 2.0, 4.0),
		rotation: Quat::from_rotation_x(-0.45),
		projection: Projection::default(),
		target: ViewTarget::Target(target),
		viewport: None,
		order: 0,
		clear: ClearMode::default(),
		graph: Some(GraphId::EDITOR),
		environment: None,
	});
	(world, target)
}

/// Opens the sample project and its world. The view starts where the active
/// camera of the world stands and shows its sky. If something cannot be read,
/// the viewport still shows the grid.
pub fn open_sample(world: &mut zenith_world::World) -> EditorCamera {
	if let Err(error) = load_sample(world) {
		eprintln!("the sample cannot be opened: {error}");
	}
	let ecs = world.world_mut();
	let mut cameras = ecs.query_filtered::<(&Transform, Option<&IsActive>, Option<&Environment>), With<Camera>>();
	let Some((place, sky)) = cameras
		.iter(ecs)
		.find(|(_, is_active, _)| is_active.is_none_or(IsActive::is_active))
		.map(|(place, _, sky)| (place.clone(), sky.map(|sky| (sky.sky, sky.intensity))))
	else {
		return EditorCamera::default();
	};
	for view in &mut ecs.resource_mut::<ExtraViews>().0 {
		view.environment = sky;
	}
	EditorCamera::at(place.position, place.orientation)
}

pub fn load_sample(world: &mut zenith_world::World) -> ZResult<()> {
	let project = Arc::new(Project::open(concat!(
		env!("CARGO_MANIFEST_DIR"),
		"/../../Sandbox/House"
	))?);
	zenith_renderer::register_components(world.registry_mut());
	zenith_renderer::install_project(world, Arc::clone(&project))?;
	world.restore_bytes(&project.read_bytes(&ZPath::new("Worlds://world.zenith")?)?)
}
