//! `prepare_assets`: asks the `GpuCache` for what the frame draws, loads some
//! of it and marks it as used.

use std::{collections::HashMap, sync::Arc};

use bevy_ecs::{
	entity::Entity,
	resource::Resource,
	system::{Res, ResMut},
};
use zenith_filesystem::Project;

use crate::{
	assets::{AssetId, AssetRegistry, builtin},
	cache::GpuCache,
	components::Pose,
	extract::{ExtractedDecals, ExtractedMeshes, ExtractedSprites, ExtractedViews},
	settings::RenderSettings,
};

/// The project the assets are read from.
#[derive(Resource, Clone)]
pub struct ProjectRes(pub Arc<Project>);

/// Requests what the frame draws and loads some of it.
///
/// The cache loads what is missing within its time budget; what is not loaded
/// yet is drawn with a stand-in. Without a project or its registry nothing can
/// be loaded: everything is drawn with stand-ins.
///
/// What is loaded already is read as the settings say now (their anisotropic
/// filtering), and loaded again if they are to be compressed now or not any
/// more.
#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn prepare_assets(
	meshes: Res<ExtractedMeshes>,
	decals: Res<ExtractedDecals>,
	sprites: Res<ExtractedSprites>,
	views: Res<ExtractedViews>,
	project: Option<Res<ProjectRes>>,
	registry: Option<Res<AssetRegistry>>,
	settings: Option<Res<RenderSettings>>,
	mut cache: ResMut<GpuCache>,
) {
	let settings = settings.as_deref();
	cache.set_anisotropy(settings.map_or_else(|| RenderSettings::default().anisotropy(), RenderSettings::anisotropy));
	cache.set_compression(settings.is_none_or(|settings| settings.texture_compression));
	for mesh in &meshes.0 {
		cache.request_mesh(mesh.mesh);
		// Which materials the parts have is known when the model is there.
		let parts: Vec<AssetId> = cache.mesh(mesh.mesh).map_or_else(Vec::new, |model| {
			model.submeshes.iter().map(|part| mesh.material_of(part)).collect()
		});
		if mesh.material != builtin::OWN_MATERIALS {
			cache.request_material(mesh.material);
		}
		for material in parts {
			if material != mesh.material {
				cache.request_material(material);
			}
		}
	}
	for decal in &decals.list {
		cache.request_material(decal.material);
	}
	for sprite in &sprites.0 {
		cache.request_texture(sprite.texture);
	}
	for view in &views.0 {
		if let Some((sky, _)) = view.environment {
			cache.request_texture(sky);
		}
	}
	if let (Some(project), Some(registry)) = (project, registry) {
		let budget = cache.settings().load_budget;
		cache.load(&project.0, &registry, Some(budget));
	}
}

/// Gives the cache the poses of the frame, after the models are loaded: it
/// writes the vertices of those that moved before anything is drawn.
#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn prepare_poses(meshes: Res<ExtractedMeshes>, mut cache: ResMut<GpuCache>) {
	let posed: HashMap<Entity, (AssetId, &Pose)> = meshes
		.0
		.iter()
		.filter_map(|mesh| Some((mesh.entity, (mesh.mesh, mesh.pose.as_ref()?))))
		.collect();
	cache.retain_posed(|entity| posed.contains_key(&entity));
	for (entity, (mesh, pose)) in posed {
		cache.pose_mesh(entity, mesh, pose);
	}
}

/// Asks [`load_shaders`] to read the shaders of the project again (the editor
/// does it when a file changed).
#[derive(Resource, Default)]
pub struct ReloadShaders(pub bool);

/// Reads the shaders of the project into the cache.
///
/// Once, when the project is there, and again when [`ReloadShaders`] says so.
/// What it finds wrong is in the log; a missing shader of the engine is stood
/// in for by the engine's copy.
#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn load_shaders(
	project: Option<Res<ProjectRes>>,
	reload: Option<ResMut<ReloadShaders>>,
	mut cache: ResMut<GpuCache>,
	mut loaded: bevy_ecs::system::Local<bool>,
) {
	let asked = reload.is_some_and(|mut reload| std::mem::take(&mut reload.0));
	let Some(project) = project else {
		return;
	};
	if *loaded && !asked {
		return;
	}
	*loaded = true;
	match crate::shaders::project::load_project_shaders(&project.0, cache.sources_mut()) {
		Ok(report) => {
			if !report.missing.is_empty() {
				zenith_log::warn!(
					"The project has no copy of {}: the engine's stands in",
					report.missing.join(", ")
				);
			}
			for (name, why) in &report.unreadable {
				zenith_log::warn!("Shader {name} cannot be read: {why}");
			}
		}
		Err(e) => zenith_log::warn!("The shaders of the project cannot be read: {e}"),
	}
}
