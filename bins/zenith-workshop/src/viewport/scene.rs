//! The world the viewport shows until the editor opens scenes of its own:
//! the sample project with a cube, seen by the editor camera.

use std::sync::Arc;

use glam::{DVec3, Quat};
use zenith_components::Transform;
use zenith_filesystem::{Project, ZPath};
use zenith_renderer::{
	RenderSettings, Renderer,
	assets::AssetRegistry,
	components::{ClearMode, Model, Projection},
	extract::{ExtraViews, ExtractedView, ViewSource, ViewTarget},
	graph::GraphId,
	targets::{RenderTargetId, RenderTargets},
	wgpu,
};

use super::gpu::FORMAT;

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
/// Opens the sample project and puts a cube at the origin. If the project
/// cannot be read, the viewport still shows the grid.
pub fn add_sample(world: &mut zenith_world::World) {
	let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Sandbox/Test");
	let project = match Project::open(path) {
		Ok(project) => Arc::new(project),
		Err(error) => {
			eprintln!("the sample project cannot be opened: {error}");
			return;
		}
	};
	if let Err(error) = zenith_renderer::install_project(world, project) {
		eprintln!("the assets of the sample cannot be listed: {error}");
		return;
	}
	let registry = world.world().resource::<AssetRegistry>();
	let id = |path: &str| ZPath::new(path).ok().and_then(|path| registry.id_of(&path));
	let (Some(mesh), Some(material)) = (
		id("Assets://Models/Cube/cube.zenithmodel"),
		id("Assets://Models/Cube/Brick.zenithmaterial"),
	) else {
		eprintln!("the sample has no cube");
		return;
	};
	let transform = Transform {
		position: DVec3::new(0.0, 0.5, 0.0),
		..Transform::default()
	};
	world.world_mut().spawn((Model { mesh, material }, transform));
}
