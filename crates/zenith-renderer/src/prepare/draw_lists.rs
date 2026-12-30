//! `prepare_draw_lists`: what each view draws, sorted and batched.
//!
//! Opaque meshes are sorted so what shares a material and a mesh is one
//! batch; transparent ones from far to near, so they blend right. Every
//! instance of the frame (of every view) goes into one buffer, and a batch
//! names its range in it: a buffer written once is no trap, as it is for the
//! uniform buffers of the views.

use std::{collections::HashMap, ops::Range, sync::Arc};

use bevy_ecs::{
	entity::Entity,
	resource::Resource,
	system::{Res, ResMut},
};
use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat3, Mat4, Vec3, Vec4};
use zenith_components::Time;

use crate::{
	assets::{AssetId, json::BlendMode},
	cache::{Bounds, GpuCache, GpuPart, PosedMesh},
	extract::{ExtractedMesh, ExtractedMeshes, ExtractedViews},
	graph::ViewKey,
	prepare::{
		culling::{Frustum, transformed_box},
		lods::{Eye, Fade, Levels, LodMemory},
		views::{PreparedView, PreparedViews},
	},
	renderer::Renderer,
	settings::RenderSettings,
	stats::RenderStats,
};

/// What differs between the instances of a mesh: where it stands, relative to
/// the camera.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct InstanceData {
	/// Model space to world space, relative to the camera.
	pub model: [[f32; 4]; 4],
	/// Normals to world space: the three columns of a 3x3 matrix, each padded
	/// to a `vec4`. The padding of the first column carries the number of the
	/// entity plus 1 (0: none) as a float, for the picking buffer: exact up to
	/// 16 million entities. That of the second one says which pixels a model
	/// has while it goes over to another level of detail (0: all).
	pub normal: [[f32; 4]; 3],
	/// The model matrix of the last frame, relative to where the camera was
	/// then (the same as `model` for a model that is new).
	pub prev_model: [[f32; 4]; 4],
}

impl InstanceData {
	/// How the vertex shader reads an instance (slot 1, after the mesh):
	/// `@location(5..=8)` the model matrix, `9..=11` the normal matrix,
	/// `12..=15` the matrix of the last frame (the locations stop at 15).
	pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
		array_stride: size_of::<Self>() as wgpu::BufferAddress,
		step_mode: wgpu::VertexStepMode::Instance,
		attributes: &wgpu::vertex_attr_array![
			5 => Float32x4,
			6 => Float32x4,
			7 => Float32x4,
			8 => Float32x4,
			9 => Float32x4,
			10 => Float32x4,
			11 => Float32x4,
			12 => Float32x4,
			13 => Float32x4,
			14 => Float32x4,
			15 => Float32x4,
		],
	};

	/// Model space to world space, relative to the camera: the subtraction is
	/// in `f64`, the rest is small enough for `f32`.
	pub fn model_matrix(place: Standing, camera: DVec3) -> Mat4 {
		Mat4::from_mat3_translation(place.linear, (place.position - camera).as_vec3())
	}

	/// The same with the part of its pixels that are drawn
	/// ([`Levels::fade_of`]).
	#[must_use]
	pub const fn faded(mut self, fade: f32) -> Self {
		self.normal[1][3] = fade;
		self
	}

	/// `prev`: where the model was the frame before, if it was there.
	/// `prev_camera`: where the camera was.
	pub fn of(entity: Entity, now: Standing, camera: DVec3, prev: Option<Standing>, prev_camera: DVec3) -> Self {
		let model = Self::model_matrix(now, camera);
		let linear = Mat3::from_mat4(model);
		// A scale of zero has no inverse: the mesh is a flat thing anyway.
		let normal = if linear.determinant().abs() > f32::EPSILON {
			linear.inverse().transpose()
		} else {
			Mat3::IDENTITY
		};
		let column = |column: Vec3| Vec4::from((column, 0.0)).to_array();
		// Exact for the first 2^24 numbers.
		#[allow(clippy::cast_precision_loss)]
		let id = (entity.index_u32() + 1) as f32;
		Self {
			model: model.to_cols_array_2d(),
			normal: [
				Vec4::from((normal.x_axis, id)).to_array(),
				column(normal.y_axis),
				column(normal.z_axis),
			],
			// Relative to the camera of that frame. A model that is new stood
			// still: only the camera moved.
			prev_model: Self::model_matrix(prev.unwrap_or(now), prev_camera).to_cols_array_2d(),
		}
	}
}

/// Where a model stands in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Standing {
	pub position: DVec3,
	pub linear: Mat3,
}

impl Standing {
	pub const fn of(mesh: &ExtractedMesh) -> Self {
		Self {
			position: mesh.position,
			linear: mesh.linear,
		}
	}

	/// Where a part of the model stands whose origin is at `origin` in the
	/// space of the model.
	#[must_use]
	pub fn part(self, origin: DVec3) -> Self {
		Self {
			position: self.position + self.linear.as_dmat3() * origin,
			..self
		}
	}
}

/// A model, or what of a part of one ([`GpuPart`]) has the same material: what
/// is culled, sorted and drawn as one thing.
#[derive(Clone)]
struct Piece<'a> {
	mesh: &'a ExtractedMesh,
	material: AssetId,
	part: u32,
	submeshes: Range<u32>,
	/// `None` while the mesh is not loaded.
	gpu: Option<&'a GpuPart>,
	/// The box around it as it is now.
	bounds: Option<Bounds>,
	/// The entity, if its vertices are its own (it has a pose).
	posed: Option<Entity>,
	stands: Standing,
	/// It goes over to another level of detail.
	fade: Fade,
	share: f32,
}

/// The pieces of the model `mesh` at the levels of detail `view` sees it at.
#[allow(clippy::cast_possible_truncation)] // a model has far fewer than 2^32 parts
fn pieces<'a>(
	mesh: &'a ExtractedMesh,
	cache: &'a GpuCache,
	(view, eye): (ViewKey, Eye),
	lods: &mut LodMemory,
) -> impl Iterator<Item = Piece<'a>> + use<'a> {
	let model = cache.mesh(mesh.mesh);
	let parts = model.map_or(&[][..], |gpu| &gpu.parts);
	let levels = model.map_or_else(Levels::default, |gpu| {
		lods.levels(view, eye, (mesh.entity, mesh.mesh), gpu, Standing::of(mesh))
	});
	let posed: Option<&PosedMesh> = cache.posed(mesh.entity);
	(0..parts.len().max(1)).flat_map(move |at| {
		let gpu = parts.get(at);
		let drawn = gpu.map_or(Some((Fade::Whole, 0.0)), |part| {
			levels.fade_of(|level| part.levels.contains(&level))
		});
		let runs = match (model, gpu) {
			_ if drawn.is_none() => Vec::new(),
			(Some(model), Some(part)) => model.by_material(part, |submesh| mesh.material_of(submesh)),
			_ => vec![(mesh.material, 0..0)],
		};
		let (fade, share) = drawn.unwrap_or_default();
		let bounds = posed.and_then(|posed| posed.parts.get(at).copied());
		let stands = Standing::of(mesh).part(gpu.map_or(DVec3::ZERO, |part| part.origin));
		runs.into_iter().map(move |(material, submeshes)| Piece {
			mesh,
			material,
			part: at as u32,
			submeshes,
			gpu,
			bounds: bounds.or_else(|| gpu.map(|part| part.bounds)),
			posed: posed.map(|_| mesh.entity),
			stands,
			fade,
			share,
		})
	})
}

/// Instances of one mesh with one material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeshBatch {
	pub material: AssetId,
	pub mesh: AssetId,
	/// The part of the mesh, by its number in `GpuMesh::parts`: 0 but for a
	/// large model that was cut and one with levels of detail.
	pub part: u32,
	/// The meshes of the part that have the material (what to give
	/// [`GpuMesh::drawn`](crate::cache::GpuMesh::drawn)).
	pub submeshes: Range<u32>,
	/// The entity whose pose it is drawn in: it is alone in its batch.
	pub posed: Option<Entity>,
	/// Its instances go over to another level of detail: they are drawn with
	/// the shaders that know it.
	pub fade: Fade,
	/// The range in the instance buffer.
	pub instances: Range<u32>,
}

/// The batches of one phase, in the order they are drawn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MeshList {
	pub batches: Vec<MeshBatch>,
}

impl MeshList {
	#[allow(clippy::cast_possible_truncation)] // a batch has far fewer than 2^32 instances
	pub fn instance_count(&self) -> u32 {
		self.batches.iter().map(|batch| batch.instances.len() as u32).sum()
	}
}

/// What one view draws.
///
/// `opaque` and `transparent` hold every model; the
/// `seen_` lists only the ones the camera of the view can see. The shadow
/// pass needs the whole list (a caster out of sight still shades what is in
/// sight), the passes that draw to the camera can take the `seen_` one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewDrawLists {
	pub opaque: MeshList,
	pub transparent: MeshList,
	pub seen_opaque: MeshList,
	pub seen_transparent: MeshList,
}

/// The draw lists of the frame, by view, and the buffer of the instances.
#[derive(Resource, Default)]
pub struct DrawLists {
	views: HashMap<ViewKey, ViewDrawLists>,
	/// Where every model stood the frame before, in the world and in `f64`:
	/// each view takes off the place its own camera had then.
	models: HashMap<Entity, Standing>,
	/// The levels of detail each view drew.
	lods: LodMemory,
	instances: Option<wgpu::Buffer>,
	capacity: u64,
	spheres: Option<wgpu::Buffer>,
	sphere_capacity: u64,
	/// The same spheres on the processor (the shadow pass culls with them).
	sphere_data: Arc<Vec<[f32; 4]>>,
}

impl DrawLists {
	pub fn get(&self, key: ViewKey) -> Option<&ViewDrawLists> {
		self.views.get(&key)
	}

	/// The level of detail the view `key` draws the model of `entity` at.
	pub(crate) fn level(&self, key: ViewKey, entity: Entity) -> u8 {
		self.lods.get(key, entity).map_or(0, |levels| levels.now)
	}

	/// The buffer every batch counts its instances in (a vertex buffer).
	pub const fn instance_buffer(&self) -> Option<&wgpu::Buffer> {
		self.instances.as_ref()
	}

	/// For each instance of [`instance_buffer`](Self::instance_buffer), in the
	/// same order: the sphere around it (a `vec4`: the center relative to the
	/// camera, the radius; a radius below 0 means no bounds).
	pub const fn sphere_buffer(&self) -> Option<&wgpu::Buffer> {
		self.spheres.as_ref()
	}

	/// The spheres of [`sphere_buffer`](Self::sphere_buffer), on the processor.
	pub fn sphere_data(&self) -> Arc<Vec<[f32; 4]>> {
		Arc::clone(&self.sphere_data)
	}
}

/// How far and how small a model may be to be given to the camera.
#[derive(Clone, Copy, Debug, Default)]
pub struct Limits {
	/// Meters from the camera; 0: no limit.
	pub distance: f32,
	/// The share of the height of the view; 0: no limit.
	pub min_size: f32,
}

impl Limits {
	pub const fn of(settings: &RenderSettings) -> Self {
		Self {
			distance: settings.cull_distance,
			min_size: settings.cull_min_size,
		}
	}
}

/// What `build` fills in for all the views of a frame.
struct Gathered<'a> {
	instances: &'a mut Vec<InstanceData>,
	/// For each instance: the sphere around it (the center relative to the
	/// camera, the radius; a radius below 0: no bounds yet, never culled).
	spheres: &'a mut Vec<[f32; 4]>,
	before: &'a HashMap<Entity, Standing>,
	lods: &'a mut LodMemory,
}

/// Sorts and batches the meshes of every prepared view.
#[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)] // a system takes its parameters by value
pub fn prepare_draw_lists(
	views: Res<ExtractedViews>,
	meshes: Res<ExtractedMeshes>,
	prepared: Res<PreparedViews>,
	cache: Res<GpuCache>,
	renderer: Res<Renderer>,
	settings: Option<Res<RenderSettings>>,
	stats: Option<Res<RenderStats>>,
	time: Option<Res<Time>>,
	mut lists: ResMut<DrawLists>,
) {
	let lists = &mut *lists;
	lists.views.clear();
	lists.sphere_data = Arc::default();
	let limits = settings.as_deref().map_or_else(Limits::default, Limits::of);
	let now = meshes.0.iter().map(|mesh| (mesh.entity, Standing::of(mesh))).collect();
	let before = std::mem::replace(&mut lists.models, now);
	let fade = settings
		.as_deref()
		.map_or_else(|| RenderSettings::default().lod_fade, |settings| settings.lod_fade);
	lists.lods.begin(time.map_or(0.0, |time| time.delta), fade);
	let mut instances = Vec::new();
	let mut spheres = Vec::new();
	for view in &views.0 {
		let Some(prepared) = prepared.get(view.key()) else {
			continue;
		};

		let view_lists = build(
			&meshes.0,
			prepared,
			&cache,
			limits,
			&mut Gathered {
				instances: &mut instances,
				spheres: &mut spheres,
				before: &before,
				lods: &mut lists.lods,
			},
		);
		if let Some(stats) = &stats {
			stats.update(prepared.key, |counts| {
				counts.models = u32::try_from(meshes.0.len()).unwrap_or(u32::MAX);
				counts.in_view = view_lists.seen_opaque.instance_count() + view_lists.seen_transparent.instance_count();
			});
		}
		lists.views.insert(prepared.key, view_lists);
	}
	lists.lods.end();
	if let Some(stats) = &stats {
		let keys: Vec<ViewKey> = lists.views.keys().copied().collect();
		stats.retain(|key| keys.contains(key));
	}
	let spheres = Arc::new(spheres);
	lists.sphere_data = Arc::clone(&spheres);
	if instances.is_empty() {
		return;
	}
	let device = renderer.device();
	let queue = renderer.queue();
	let bytes: &[u8] = bytemuck::cast_slice(&instances);
	let needed = bytes.len() as u64;
	if lists.instances.is_none() || lists.capacity < needed {
		lists.capacity = needed.next_power_of_two().max(4096);
		// A storage buffer too: the occlusion pass reads the instances and
		// copies the ones that stay.
		lists.instances = Some(device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("Zenith Instances"),
			size: lists.capacity,
			usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
			mapped_at_creation: false,
		}));
		lists.sphere_capacity = lists.capacity / size_of::<InstanceData>() as u64 * 16;
		lists.spheres = Some(device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("Zenith Instance Spheres"),
			size: lists.sphere_capacity.max(16),
			usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
			mapped_at_creation: false,
		}));
	}
	if let Some(buffer) = &lists.instances {
		queue.write_buffer(buffer, 0, bytes);
	}
	if let Some(buffer) = &lists.spheres {
		queue.write_buffer(buffer, 0, bytemuck::cast_slice(spheres.as_slice()));
	}
}

/// What the camera is given: the model touches the frustum and is not too far
/// or too small.
struct Seen {
	frustum: Frustum,
	camera: DVec3,
	/// Where the camera was the frame before.
	prev_camera: DVec3,
	limits: Limits,
	/// The slope of the field of view (the projection's y scale); 0 for an
	/// orthographic view.
	proj_y: f32,
}

/// The draw lists of one view; its instances are added to `gathered`.
fn build(
	meshes: &[ExtractedMesh],
	view: &PreparedView,
	cache: &GpuCache,
	limits: Limits,
	gathered: &mut Gathered<'_>,
) -> ViewDrawLists {
	let forward = (view.rotation * Vec3::NEG_Z).as_dvec3();
	let eye = Eye::of(view);
	let mut opaque: Vec<Piece<'_>> = Vec::new();
	let mut transparent: Vec<(f64, Piece<'_>)> = Vec::new();
	let lods = &mut *gathered.lods;
	for piece in meshes
		.iter()
		.flat_map(|mesh| pieces(mesh, cache, (view.key, eye), lods))
	{
		// A material that is not loaded yet is drawn as the stand-in: opaque.
		let see_through = cache
			.material(piece.material)
			.is_some_and(|material| material.blend == BlendMode::Blend || material.is_glass());
		if see_through {
			transparent.push(((middle_of(&piece) - view.position).dot(forward), piece));
		} else {
			opaque.push(piece);
		}
	}
	// By material and mesh, so equal ones are next to each other. The entity
	// keeps the order the same every frame.
	opaque.sort_by_key(|piece| {
		(
			piece.material,
			piece.mesh.mesh,
			piece.submeshes.start,
			piece.part,
			piece.fade,
			piece.mesh.entity,
		)
	});
	// Far to near.
	transparent.sort_by(|a, b| {
		b.0.total_cmp(&a.0)
			.then(a.1.mesh.entity.cmp(&b.1.mesh.entity))
			.then(a.1.part.cmp(&b.1.part))
			.then(a.1.submeshes.start.cmp(&b.1.submeshes.start))
	});
	let transparent: Vec<Piece<'_>> = transparent.into_iter().map(|(_, piece)| piece).collect();
	let seen = Seen {
		frustum: Frustum::from_view_proj(Mat4::from_cols_array_2d(&view.uniform.view_proj)),
		camera: view.position,
		prev_camera: view.prev_position,
		limits,
		// An orthographic matrix has 1 in the corner, a perspective one 0.
		proj_y: if view.uniform.proj[3][3] == 0.0 {
			view.uniform.proj[1][1]
		} else {
			0.0
		},
	};
	let seen_opaque = seen_of(&opaque, &seen);
	let seen_transparent = seen_of(&transparent, &seen);
	let mut lists = ViewDrawLists {
		opaque: batch(&opaque, &seen, gathered),
		transparent: batch(&transparent, &seen, gathered),
		..ViewDrawLists::default()
	};
	// Nothing cut: the same instances serve both.
	lists.seen_opaque = if seen_opaque.len() == opaque.len() {
		lists.opaque.clone()
	} else {
		batch(&seen_opaque, &seen, gathered)
	};
	lists.seen_transparent = if seen_transparent.len() == transparent.len() {
		lists.transparent.clone()
	} else {
		batch(&seen_transparent, &seen, gathered)
	};
	lists
}

/// The middle of a piece in the world: what the ones light goes through are
/// ordered by. The place of a model may be far from it (the panes of a house
/// stand at the origin of the house).
fn middle_of(piece: &Piece<'_>) -> DVec3 {
	let middle = piece
		.bounds
		.map_or(Vec3::ZERO, |(min, max)| (Vec3::from(min) + Vec3::from(max)) * 0.5);
	piece.stands.position + (piece.stands.linear * middle).as_dvec3()
}

/// The models of `list` the camera is given.
fn seen_of<'a>(list: &[Piece<'a>], seen: &Seen) -> Vec<Piece<'a>> {
	list.iter().filter(|piece| is_seen(piece, seen)).cloned().collect()
}

/// Whether a model is given to the camera: it touches the frustum, and is not
/// beyond the distance or under the size of the settings. A model whose mesh
/// is not loaded yet has no bounds, and is kept.
fn is_seen(piece: &Piece<'_>, seen: &Seen) -> bool {
	let Some(bounds) = piece.bounds else {
		return true;
	};
	let model = InstanceData::model_matrix(piece.stands, seen.camera);
	let (center, half) = transformed_box(model, bounds);
	// A box that is not a number (a scale of NaN) is drawn: the GPU decides.
	if !(center.is_finite() && half.is_finite()) {
		return true;
	}
	if !seen.frustum.intersects_box(center, half) {
		return false;
	}
	let radius = half.length();
	let distance = center.length();
	if seen.limits.distance > 0.0 && distance - radius > seen.limits.distance {
		return false;
	}
	// The share of the height of the view the sphere covers.
	if seen.limits.min_size > 0.0 && seen.proj_y > 0.0 && distance > radius {
		let size = radius * seen.proj_y / distance;
		if size < seen.limits.min_size {
			return false;
		}
	}
	true
}

/// Neighbours with the same material and mesh (and part of it) become one
/// batch.
#[allow(clippy::cast_possible_truncation)] // a frame has far fewer than 2^32 instances
fn batch(sorted: &[Piece<'_>], seen: &Seen, gathered: &mut Gathered<'_>) -> MeshList {
	let mut list = MeshList::default();
	for piece in sorted {
		let mesh = piece.mesh;
		let origin = piece.gpu.map_or(DVec3::ZERO, |part| part.origin);
		let at = gathered.instances.len() as u32;
		let instance = InstanceData::of(
			mesh.entity,
			piece.stands,
			seen.camera,
			gathered.before.get(&mesh.entity).map(|before| before.part(origin)),
			seen.prev_camera,
		)
		.faded(piece.share);
		let model = Mat4::from_cols_array_2d(&instance.model);

		gathered.instances.push(instance);
		gathered
			.spheres
			.push(piece.bounds.map_or([0.0, 0.0, 0.0, -1.0], |bounds| {
				let (center, half) = transformed_box(model, bounds);
				if center.is_finite() && half.is_finite() {
					[center.x, center.y, center.z, half.length()]
				} else {
					[0.0, 0.0, 0.0, -1.0]
				}
			}));
		match list.batches.last_mut() {
			Some(last)
				if last.material == piece.material
					&& last.mesh == mesh.mesh
					&& last.part == piece.part
					&& last.submeshes == piece.submeshes
					&& last.posed == piece.posed
					&& last.fade == piece.fade =>
			{
				last.instances.end = at + 1;
			}
			_ => list.batches.push(MeshBatch {
				material: piece.material,
				mesh: mesh.mesh,
				part: piece.part,
				submeshes: piece.submeshes.clone(),
				posed: piece.posed,
				fade: piece.fade,
				instances: at..at + 1,
			}),
		}
	}
	list
}

#[cfg(test)]
mod tests {
	use bevy_ecs::entity::Entity;

	use super::*;

	fn mesh_at(position: DVec3, scale: Vec3) -> ExtractedMesh {
		ExtractedMesh {
			entity: Entity::PLACEHOLDER,
			mesh: AssetId::from_bytes([1; 16]),
			material: AssetId::from_bytes([2; 16]),
			materials: Vec::new(),
			position,
			linear: Mat3::from_diagonal(scale),
			pose: None,
		}
	}

	#[test]
	fn an_instance_is_placed_relative_to_the_camera() {
		// Far from the origin, where an f32 position would lose the detail.
		let far = 1.0e7;
		let instance = InstanceData::of(
			Entity::PLACEHOLDER,
			Standing::of(&mesh_at(DVec3::new(far + 2.0, 0.0, 0.0), Vec3::ONE)),
			DVec3::new(far, 0.0, 0.0),
			None,
			DVec3::new(far, 0.0, 0.0),
		);
		assert_eq!(instance.model[3][..3], [2.0, 0.0, 0.0]);
	}

	#[test]
	fn the_last_frame_is_relative_to_the_camera_of_the_last_frame() {
		let far = DVec3::new(1.0e7, 0.0, -1.0e7);
		let mesh = mesh_at(far + DVec3::new(0.1, 0.2, 0.3), Vec3::ONE);
		let (camera, step) = (far, DVec3::new(0.001, 0.0, 0.0));
		// Still, seen by a camera that is still: not a bit differs.
		let still = InstanceData::of(
			mesh.entity,
			Standing::of(&mesh),
			camera,
			Some(Standing::of(&mesh)),
			camera,
		);
		assert_eq!(still.model, still.prev_model);
		// The camera made a small step: the model has not moved, the picture
		// has. That is so for a model that is new, too.
		for prev in [Some(Standing::of(&mesh)), None] {
			let seen = InstanceData::of(mesh.entity, Standing::of(&mesh), camera + step, prev, camera);
			let moved = seen.model[3][0] - seen.prev_model[3][0];
			assert!((moved + 0.001).abs() < 1e-7, "{moved}");
		}
	}

	#[test]
	fn a_scaled_instance_has_the_inverse_transpose_for_its_normals() {
		let instance = InstanceData::of(
			Entity::PLACEHOLDER,
			Standing::of(&mesh_at(DVec3::ZERO, Vec3::new(2.0, 1.0, 1.0))),
			DVec3::ZERO,
			None,
			DVec3::ZERO,
		);
		assert_eq!(instance.normal[0][0], 0.5);
		assert_eq!(instance.normal[1][1], 1.0);
	}

	#[test]
	fn a_flat_scale_does_not_make_nan() {
		let instance = InstanceData::of(
			Entity::PLACEHOLDER,
			Standing::of(&mesh_at(DVec3::ZERO, Vec3::new(0.0, 1.0, 1.0))),
			DVec3::ZERO,
			None,
			DVec3::ZERO,
		);
		assert!(instance.normal.iter().flatten().all(|value| value.is_finite()));
	}
}
