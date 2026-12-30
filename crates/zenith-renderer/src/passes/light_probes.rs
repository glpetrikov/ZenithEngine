//! `zenith.light_probes`: the light that goes from wall to wall, without ray
//! tracing hardware.
//!
//! The world around the camera is kept in three boxes, each three times as
//! large and as coarse as the one before. The meshes are drawn into the voxels
//! of a box when something in it changed or the camera went on
//! (`voxelize.wesl`), and the grid of probes in it is filled a few probes a
//! frame: each sends rays through the voxels and lights what they meet
//! (`probe_fill.wesl`). What the probes know goes on to the next rays, so the
//! light bounces more than once.
//!
//! The output is the field itself ([`LightFieldData`]); `zenith.bounced_light`
//! makes a picture of it for the pass that shades.

use std::hash::{DefaultHasher, Hash, Hasher};

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat3, Mat4, Quat, Vec3, Vec4};
use zenith_error::{ZResult, ZenithError};

use super::{
	environment_light::EnvironmentLightData,
	inputs::{CameraData, EnvironmentData, LightsData, MeshesData},
	light_shadows::LightShadowInfo,
	shadow_tiles::{ShadowTile, lit_ranges},
	shared_light_field::SharedField,
};
use crate::{
	assets::{AssetId, json::BlendMode},
	cache::{ComputeKey, ComputePipelineId, GpuMesh, LayoutId, PipelineId, PipelineKey, SamplerKey},
	extract::{ExtractedLights, ExtractedMesh, ExtractedMeshes},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, pass::data,
	},
	prepare::{
		Fade, InstanceData, MeshBatch,
		culling::{Frustum, transformed_box},
	},
	reflection::ReflectionProbes,
	shaders,
};

const BOXES: usize = 3;
/// How much larger a box is than the one before.
const LARGER: f32 = 3.0;
/// The probes of a box, and the voxels between two of them (twins of
/// `probes.wesl`).
const PROBES: [u8; 3] = [16, 8, 16];
const STEP: f32 = 8.0;
const VOXELS: u64 = 128 * 64 * 128;
/// The probes are filled by layers: those of a box with the same z.
const LAYER: u32 = 128;
const LAYERS: u32 = 16 * BOXES as u32;
const LIGHT_SIDE: u32 = 8;
const SIGHT_SIDE: u32 = 16;
const PROBE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The side of the picture the meshes are drawn into: two or four looks a
/// voxel. Nothing is written into it.
const LOOK_SIDE: u32 = 256;
const LOOK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// The bytes of a `Probe`.
const PROBE_BYTES: u64 = 32;
/// The most rays a probe sends.
const MAX_RAYS: u32 = 512;

/// The data `light_field`: group 0 of a shader that imports `Zenith/probes`.
#[derive(Clone, Debug)]
pub struct LightFieldData {
	pub layout: LayoutId,
	pub group: wgpu::BindGroup,
	/// The light or the things have just changed: what is remembered is wrong.
	pub changed: bool,
	/// The lights changed, and the probes are filled for the first time since:
	/// the picture of the last frame is lit by others.
	pub relit: bool,
}

/// `Box` of `probes.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(super) struct BoxUniform {
	pub corner: [f32; 4],
	first: [i32; 4],
}

/// `Field` of `probes.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(super) struct FieldUniform {
	pub boxes: [BoxUniform; BOXES],
	counts: [f32; 4],
	ambient: [f32; 4],
	work: [u32; 4],
	turn: [[f32; 4]; 3],
	limits: [f32; 4],
}

/// `Lamps` of `probe_fill.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct LampsUniform {
	shadows: [f32; 4],
	size: [f32; 4],
}

/// `Look` of `voxelize.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct LookUniform {
	corner: [f32; 4],
	axis: [f32; 4],
	origin: [f32; 4],
}

/// What a box holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Filled {
	/// The number of its first probe, counted from the origin of the world.
	first: [i32; 3],
	/// What was drawn into it.
	things: u64,
}

/// The buffers and the textures of a view.
struct Store {
	field: wgpu::Buffer,
	voxels: wgpu::Buffer,
	probes: wgpu::Buffer,
	placed: wgpu::Buffer,
	light: wgpu::TextureView,
	light_result: wgpu::TextureView,
	sight: wgpu::TextureView,
	sight_result: wgpu::TextureView,
	lamps: wgpu::Buffer,
	rays: wgpu::Buffer,
	looks: wgpu::Buffer,
	look_stride: u32,
	grid: wgpu::Buffer,
	gaps: wgpu::Buffer,
	gap_work: wgpu::Buffer,
	look: wgpu::TextureView,
}

/// How many times all the probes are filled in a hurry when the field is new,
/// and after a change.
const NEW_ROUNDS: u32 = 8;
const CHANGED_ROUNDS: u32 = 4;

/// What makes the light of the probes wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
	Things,
	Lights,
}

/// What a view keeps between frames.
#[derive(Default)]
struct ViewField {
	store: Option<std::sync::Arc<Store>>,
	boxes: [Option<Filled>; BOXES],
	/// The layer that is filled next.
	layer: u32,
	/// The layers that are still filled in a hurry, with a short memory: the
	/// field is new, or something changed.
	hurry: u32,
	/// The frames since something changed.
	calm: u32,
	/// Something changed again after the probes began to hurry: a part of them
	/// was filled too early.
	again: Option<Change>,
	/// The probes hurry since the lights changed.
	relit: bool,
	lit_by: u64,
	frame: u32,
}

struct Item {
	mesh: AssetId,
	submeshes: std::ops::Range<u32>,
	material: AssetId,
	instances: std::ops::Range<u32>,
}

/// The work of a frame.
struct Work {
	store: std::sync::Arc<Store>,
	field_group: wgpu::BindGroup,
	fill_group: wgpu::BindGroup,
	look_group: wgpu::BindGroup,
	gap_group: wgpu::BindGroup,
	/// The box that is drawn anew, with what is in it.
	drawn: Option<Vec<Item>>,
	first_layer: u32,
	layers: u32,
}

/// The pipelines that fill the field.
#[derive(Clone, Copy)]
struct Pipelines {
	voxelize: PipelineId,
	gaps: [ComputePipelineId; 3],
	place: ComputePipelineId,
	send: ComputePipelineId,
	keep: ComputePipelineId,
	keep_sight: ComputePipelineId,
}

struct Layouts {
	field: LayoutId,
	fill: LayoutId,
	look: LayoutId,
	gaps: LayoutId,
}

struct Defaults {
	picture: wgpu::TextureView,
	depth: wgpu::TextureView,
	tiles: wgpu::Buffer,
}

pub struct LightProbes {
	voxel: f32,
	probes_a_frame: u32,
	rays: u32,
	memory: u32,
	max_brightness: f32,
	layouts: Option<Layouts>,
	defaults: Option<Defaults>,
	pipelines: Option<Pipelines>,
	// The pass of one view is prepared and recorded before the next view's.
	work: Option<Work>,
}

impl Default for LightProbes {
	fn default() -> Self {
		Self {
			voxel: 0.125,
			probes_a_frame: 512,
			rays: 128,
			memory: 16,
			max_brightness: 16.0,
			layouts: None,
			defaults: None,
			pipelines: None,
			work: None,
		}
	}
}

const fn entry(binding: u32, visibility: wgpu::ShaderStages, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
	wgpu::BindGroupLayoutEntry {
		binding,
		visibility,
		ty,
		count: None,
	}
}

const fn buffer(ty: wgpu::BufferBindingType) -> wgpu::BindingType {
	wgpu::BindingType::Buffer {
		ty,
		has_dynamic_offset: false,
		min_binding_size: None,
	}
}

const fn storage(read_only: bool) -> wgpu::BindingType {
	buffer(wgpu::BufferBindingType::Storage { read_only })
}

const fn texture(sample_type: wgpu::TextureSampleType) -> wgpu::BindingType {
	wgpu::BindingType::Texture {
		sample_type,
		view_dimension: wgpu::TextureViewDimension::D2,
		multisampled: false,
	}
}

const FILTERED: wgpu::BindingType = texture(wgpu::TextureSampleType::Float { filterable: true });

/// A texture a compute shader writes into.
pub(super) const WRITTEN: wgpu::BindingType = wgpu::BindingType::StorageTexture {
	access: wgpu::StorageTextureAccess::WriteOnly,
	format: PROBE_FORMAT,
	view_dimension: wgpu::TextureViewDimension::D2,
};

const COMPUTE: wgpu::ShaderStages = wgpu::ShaderStages::COMPUTE;
const UNIFORM: wgpu::BindingType = buffer(wgpu::BufferBindingType::Uniform);

const fn field_entries() -> [wgpu::BindGroupLayoutEntry; 7] {
	[
		entry(0, COMPUTE, UNIFORM),
		entry(1, COMPUTE, storage(true)),
		entry(2, COMPUTE, storage(true)),
		entry(3, COMPUTE, FILTERED),
		entry(4, COMPUTE, FILTERED),
		entry(
			5,
			COMPUTE,
			wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
		),
		entry(6, COMPUTE, FILTERED),
	]
}

const fn fill_entries() -> [wgpu::BindGroupLayoutEntry; 10] {
	[
		entry(0, COMPUTE, UNIFORM),
		entry(1, COMPUTE, storage(true)),
		entry(2, COMPUTE, UNIFORM),
		entry(3, COMPUTE, texture(wgpu::TextureSampleType::Depth)),
		entry(
			4,
			COMPUTE,
			wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
		),
		entry(5, COMPUTE, storage(true)),
		entry(6, COMPUTE, storage(false)),
		entry(7, COMPUTE, storage(false)),
		entry(8, COMPUTE, WRITTEN),
		entry(9, COMPUTE, WRITTEN),
	]
}

const fn look_entries() -> [wgpu::BindGroupLayoutEntry; 2] {
	[
		entry(
			0,
			wgpu::ShaderStages::VERTEX_FRAGMENT,
			wgpu::BindingType::Buffer {
				ty: wgpu::BufferBindingType::Uniform,
				has_dynamic_offset: true,
				min_binding_size: wgpu::BufferSize::new(size_of::<LookUniform>() as u64),
			},
		),
		entry(1, wgpu::ShaderStages::FRAGMENT, storage(false)),
	]
}

const fn gap_entries() -> [wgpu::BindGroupLayoutEntry; 4] {
	[
		entry(0, COMPUTE, UNIFORM),
		entry(1, COMPUTE, storage(true)),
		entry(2, COMPUTE, storage(false)),
		entry(3, COMPUTE, storage(false)),
	]
}

/// The resources of a group, one a binding.
pub(super) fn entries<const N: usize>(resources: [wgpu::BindingResource<'_>; N]) -> [wgpu::BindGroupEntry<'_>; N] {
	let mut binding = 0;
	resources.map(|resource| {
		let entry = wgpu::BindGroupEntry { binding, resource };
		binding += 1;
		entry
	})
}

fn texture_of(
	device: &wgpu::Device,
	label: &str,
	size: (u32, u32),
	format: wgpu::TextureFormat,
	usage: wgpu::TextureUsages,
) -> wgpu::TextureView {
	device
		.create_texture(&wgpu::TextureDescriptor {
			label: Some(label),
			size: wgpu::Extent3d {
				width: size.0,
				height: size.1,
				depth_or_array_layers: 1,
			},
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format,
			usage,
			view_formats: &[],
		})
		.create_view(&wgpu::TextureViewDescriptor::default())
}

/// The size of a picture with a square of `side` texels for each probe.
const fn squares(side: u32) -> (u32, u32) {
	(16 * 16 * side, 8 * BOXES as u32 * side)
}

impl Store {
	fn new(device: &wgpu::Device) -> Self {
		use wgpu::{BufferUsages as Use, TextureUsages as TextureUse};
		let make = |label, size, usage| {
			device.create_buffer(&wgpu::BufferDescriptor {
				label: Some(label),
				size,
				usage,
				mapped_at_creation: false,
			})
		};
		let uniform = |label, size: usize| make(label, size as u64, Use::UNIFORM | Use::COPY_DST);
		let look_stride = u32::try_from(size_of::<LookUniform>())
			.unwrap_or(256)
			.next_multiple_of(device.limits().min_uniform_buffer_offset_alignment.max(16));
		let probes = PROBE_BYTES * u64::from(LAYER * LAYERS);
		let kept = TextureUse::TEXTURE_BINDING | TextureUse::COPY_DST;
		let result = TextureUse::STORAGE_BINDING | TextureUse::COPY_SRC;
		let picture = |label, side, usage| texture_of(device, label, squares(side), PROBE_FORMAT, usage);
		Self {
			field: uniform("Zenith Light Field", size_of::<FieldUniform>()),
			voxels: make("Zenith Voxels", VOXELS * 8 * BOXES as u64, Use::STORAGE),
			probes: make("Zenith Probes", probes, Use::STORAGE | Use::COPY_DST),
			placed: make("Zenith Placed Probes", probes, Use::STORAGE | Use::COPY_SRC),
			light: picture("Zenith Probe Light", LIGHT_SIDE, kept),
			light_result: picture("Zenith Probe Light Result", LIGHT_SIDE, result),
			sight: picture("Zenith Probe Sight", SIGHT_SIDE, kept),
			sight_result: picture("Zenith Probe Sight Result", SIGHT_SIDE, result),
			lamps: uniform("Zenith Probe Lamps", size_of::<LampsUniform>()),
			rays: make("Zenith Probe Rays", u64::from(LAYER * LAYERS * 16) * 64, Use::STORAGE),
			looks: uniform("Zenith Voxel Looks", look_stride as usize * 3),
			look_stride,
			grid: make("Zenith Voxel Grid", VOXELS * 8, Use::STORAGE | Use::COPY_DST),
			gaps: make("Zenith Voxel Gaps", VOXELS * 8, Use::STORAGE),
			gap_work: uniform("Zenith Voxel Work", 16),
			look: texture_of(
				device,
				"Zenith Voxel Look",
				(LOOK_SIDE, LOOK_SIDE),
				LOOK_FORMAT,
				TextureUse::RENDER_ATTACHMENT,
			),
		}
	}
}

impl ViewField {
	/// What the probes remember is wrong after a change, so they fill up anew,
	/// quickly: when it comes and when it is over. While something changes all
	/// the time (a thing that moves) they go on as always, or the light would
	/// never be calm.
	fn react(&mut self, change: Option<Change>) {
		const CALM: u32 = 8;
		if let Some(change) = change {
			if self.calm > CALM {
				self.hurry = LAYERS * CHANGED_ROUNDS;
				self.relit = change == Change::Lights;
			} else {
				self.again = self.again.max(Some(change));
			}
			self.calm = 0;
			return;
		}
		self.calm = self.calm.saturating_add(1);
		if self.calm == CALM
			&& let Some(change) = self.again.take()
		{
			self.hurry = LAYERS * CHANGED_ROUNDS;
			self.relit = change == Change::Lights;
		}
	}

	/// Whether the light the probes have is still that of other lamps, in the
	/// first round after they changed: nothing is lit by it, or it would go on
	/// from probe to probe for seconds.
	const fn is_of_before(&self) -> bool {
		self.relit && self.hurry > LAYERS * (CHANGED_ROUNDS - 1)
	}

	/// The most fillings a probe remembers in this frame, of the `most` it may.
	///
	/// After a change it forgets all it knew, once. What it gets in the next
	/// rounds is a mean again: with a short memory in all of them the light
	/// would jump with the rays of each frame.
	const fn memory(&self, most: u32) -> u32 {
		let rounds_left = self.hurry.div_ceil(LAYERS);
		let short = match CHANGED_ROUNDS.checked_sub(rounds_left) {
			None | Some(0) => 1,
			Some(1) => 2,
			_ => return most,
		};
		if short < most { short } else { most }
	}
}

/// The most layers of probes that send `rays` rays each into the buffer.
const fn most_layers(rays: u32) -> u32 {
	let room = LAYERS * 64;
	let layers = room / rays;
	if layers < LAYERS { layers } else { LAYERS }
}

/// The side of a voxel of the box `index`.
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // three boxes
fn voxel_of(voxel: f32, index: usize) -> f32 {
	voxel * LARGER.powi(index as i32)
}

/// The middle of a box, whose probes stand `spacing` apart: a box is only half
/// as high as wide, so it goes up or down with the look of the camera. From
/// above, the floor would be out of the fine box. (To the sides it stays: it
/// would be filled anew at every turn.)
fn middle_of(camera: &CameraData, spacing: f64) -> DVec3 {
	/// In probes. The camera itself stays well inside.
	const MOST: f64 = 3.0;
	let up = -camera.uniform.view[1][2];
	camera.position + DVec3::Y * f64::from(up) * MOST * spacing
}

/// The first probe of a box around `middle`. The box stays where it is until
/// the camera is well past the next step: one that stands on the border does
/// not make it jump to and fro.
#[allow(clippy::cast_possible_truncation)] // a number of 32 bits is as far as the grid goes
fn first_probe(middle: DVec3, spacing: f64, before: Option<[i32; 3]>) -> [i32; 3] {
	let half = DVec3::from_array(PROBES.map(|count| f64::from(count) / 2.0));
	let at = middle / spacing - half;
	if let Some(before) = before
		&& (at - DVec3::from_array(before.map(f64::from))).abs().max_element() <= 0.75
	{
		return before;
	}
	at.round().to_array().map(|at| at as i32)
}

/// The space relative to the camera to a cube the box fills, for the culling.
fn box_frustum(corner: Vec3, size: Vec3) -> Frustum {
	let scale = Vec3::new(2.0, 2.0, 1.0) / size;
	let offset = -corner * scale - Vec3::new(1.0, 1.0, 0.0);
	Frustum::from_view_proj(Mat4::from_cols(
		Vec4::X * scale.x,
		Vec4::Y * scale.y,
		Vec4::Z * scale.z,
		offset.extend(1.0),
	))
}

/// A turn for the rays of a frame, spread evenly over all turns.
#[allow(clippy::cast_precision_loss)] // the frame goes around at 4096
fn turn_of(frame: u32) -> Mat3 {
	let number = (frame % 4096) as f32 + 0.5;
	let share = |step: f32| (number * step).fract();
	let (part, first, second) = (
		share(0.819_172_5),
		share(0.671_043_6) * std::f32::consts::TAU,
		share(0.549_700_5) * std::f32::consts::TAU,
	);
	let (a, b) = ((1.0 - part).sqrt(), part.sqrt());
	let turn = Quat::from_xyzw(a * first.sin(), a * first.cos(), b * second.sin(), b * second.cos());
	Mat3::from_quat(turn.normalize())
}

fn hash_of(value: impl Hash) -> u64 {
	let mut hasher = DefaultHasher::new();
	value.hash(&mut hasher);
	hasher.finish()
}

/// A number that is another one when the light is. The order of the lights does
/// not matter: an entity that gets a component goes to another place in it.
fn hash_of_lights(lights: &ExtractedLights, field: &FieldUniform) -> u64 {
	let one = |light: &dyn std::fmt::Debug| hash_of(format!("{light:?}"));
	let suns = lights.directional.iter().map(|light| one(light));
	let points = lights.point.iter().map(|light| one(light));
	let spots = lights.spot.iter().map(|light| one(light));
	let areas = lights.area.iter().map(|light| one(light));
	let all = suns.chain(points).chain(spots).chain(areas).fold(0, u64::wrapping_add);
	hash_of((all, bytemuck::bytes_of(&field.ambient), field.counts[1].to_bits()))
}

/// A thing that may be in a box: where it is in the world, and a number that is
/// another one when it is moved or looks otherwise.
struct Thing {
	middle: DVec3,
	half: DVec3,
	hash: u64,
}

/// The things that go into the voxels.
///
/// Nothing here may depend on the camera: not the places relative to it, which
/// are rounded otherwise wherever it is, nor the level of detail. Or each step
/// of the camera would be a change, and the probes would forget what they know.
#[allow(clippy::cast_possible_truncation)] // centimeters of a world
fn things_of(ctx: &PrepareContext<'_>) -> Vec<Thing> {
	let meshes = ctx.world.get_resource::<ExtractedMeshes>();
	let still = meshes.map_or(&[][..], |meshes| &meshes.0);
	let still = still.iter().filter(|mesh| ctx.cache.posed(mesh.entity).is_none());
	let thing = |mesh: &ExtractedMesh| {
		let gpu = ctx.cache.mesh(mesh.mesh)?;
		let mut hasher = DefaultHasher::new();
		let mut solid = false;
		for submesh in &gpu.submeshes {
			let material = ctx.cache.material(mesh.material_of(submesh));
			if let Some(material) = material.filter(|found| found.blend != BlendMode::Blend && !found.is_glass()) {
				material.bind_group.hash(&mut hasher);
				solid = true;
			}
		}
		if !solid {
			return None;
		}
		// Where it stands, to a centimeter.
		let steps = (mesh.position * 100.0).round().to_array().map(|at| at as i64);
		let turned = mesh.linear.to_cols_array().map(|at| (at * 1000.0).round() as i64);
		(mesh.entity, mesh.mesh, steps, turned).hash(&mut hasher);
		let (middle, half) = transformed_box(Mat4::from_mat3(mesh.linear), gpu.bounds);
		Some(Thing {
			middle: mesh.position + middle.as_dvec3(),
			half: half.as_dvec3(),
			hash: hasher.finish(),
		})
	};
	still.filter_map(thing).collect()
}

/// A number for the things that touch the box from `low` to `high`, in the
/// world, whatever their order.
fn things_in(things: &[Thing], low: DVec3, high: DVec3) -> u64 {
	let touches =
		|thing: &&Thing| (thing.middle + thing.half).cmpge(low).all() && (thing.middle - thing.half).cmple(high).all();
	let inside = things.iter().filter(touches);
	inside.map(|thing| thing.hash).fold(0, u64::wrapping_add)
}

impl RenderPass for LightProbes {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.light_probes", "Light Probes", PassCategory::Lighting)
			// All of them, not the ones in sight: the light comes from behind, too.
			.input(InputDesc::read("meshes", SlotKind::data(data::MESHES)))
			.input(InputDesc::read("light_shadows", SlotKind::Depth).optional())
			.input(InputDesc::read("environment_light", SlotKind::data(data::ENVIRONMENT_LIGHT)).optional())
			.output(OutputDesc::data("light_field", data::LIGHT_FIELD))
			.param(
				ParamDesc::float("voxel_size", 0.125)
					.range(0.03, 2.0)
					.tooltip("The side of a voxel near the camera in meters. A probe stands every 8 of them, and light goes through a wall thinner than one"),
			)
			.param(
				ParamDesc::int("probes_per_frame", 512)
					.range(128.0, 6144.0)
					.tooltip("How many of the 6144 probes are filled in a frame: more follows a change faster"),
			)
			.param(
				ParamDesc::int("rays", 128)
					.range(32.0, f64::from(MAX_RAYS))
					.tooltip("The rays of a probe: more is calmer"),
			)
			.param(
				ParamDesc::int("memory", 16)
					.range(1.0, 256.0)
					.tooltip("How many times a probe was filled goes into its light: more is calmer, and slower to change"),
			)
			.param(
				ParamDesc::float("max_brightness", 16.0)
					.range(0.5, 1000.0)
					.tooltip("The brightest light a ray brings back: a small bright thing would make the light flicker"),
			)
	}

	#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped first
	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let int = |name, default: i64, low, high| params.int(name).unwrap_or(default).clamp(low, high) as u32;
		self.voxel = params.float("voxel_size").unwrap_or(0.125).clamp(0.03, 2.0);
		self.probes_a_frame = int("probes_per_frame", 512, 128, i64::from(LAYER * LAYERS));
		self.rays = int("rays", 128, 32, i64::from(MAX_RAYS));
		self.memory = int("memory", 16, 1, 256);
		self.max_brightness = params.float("max_brightness").unwrap_or(16.0).clamp(0.5, 1000.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		for name in [shaders::VOXELIZE, shaders::VOXEL_GAPS, shaders::PROBE_FILL] {
			if ctx.cache.named_shader(name).is_none() {
				return Err(ZenithError::Other(format!("no shader {name}")));
			}
		}
		self.layouts = Some(Layouts {
			field: ctx.cache.layout(&field_entries()),
			fill: ctx.cache.layout(&fill_entries()),
			look: ctx.cache.layout(&look_entries()),
			gaps: ctx.cache.layout(&gap_entries()),
		});
		// A new texture reads as zeros: a black sky, and lamps without shadows
		// (there are no squares to look at).
		let usage = wgpu::TextureUsages::TEXTURE_BINDING;
		self.defaults = Some(Defaults {
			picture: texture_of(ctx.device, "Zenith No Sky", (1, 1), PROBE_FORMAT, usage),
			depth: texture_of(
				ctx.device,
				"Zenith No Shadows",
				(1, 1),
				wgpu::TextureFormat::Depth32Float,
				usage | wgpu::TextureUsages::RENDER_ATTACHMENT,
			),
			tiles: ctx.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("Zenith No Shadow Tiles"),
				size: size_of::<ShadowTile>() as u64,
				usage: wgpu::BufferUsages::STORAGE,
				mapped_at_creation: false,
			}),
		});
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.work = self.prepare_work(ctx);
		if self.work.is_some() {
			PassAction::Run
		} else {
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		if let (Some(work), Some(pipelines)) = (&self.work, self.pipelines) {
			if let Some(items) = &work.drawn {
				Self::draw(ctx, work, pipelines, items);
			}
			fill(ctx, work, pipelines, self.rays);
		}
		Ok(())
	}
}

impl LightProbes {
	/// The pipelines, asked for again each frame: a shader may have changed.
	fn pipelines(&self, ctx: &mut PrepareContext<'_>) -> Option<Pipelines> {
		let layouts = self.layouts.as_ref()?;
		let material = ctx.cache.material_layout();
		let voxelize = ctx.cache.named_shader(shaders::VOXELIZE)?;
		let voxelize = ctx.cache.pipeline(&PipelineKey {
			layouts: vec![layouts.look, material],
			vertex_buffers: vec![GpuMesh::LAYOUT, InstanceData::LAYOUT],
			targets: vec![Some(wgpu::ColorTargetState {
				format: LOOK_FORMAT,
				blend: None,
				write_mask: wgpu::ColorWrites::empty(),
			})],
			primitive: wgpu::PrimitiveState {
				cull_mode: None,
				..wgpu::PrimitiveState::default()
			},
			..PipelineKey::new(voxelize, LOOK_FORMAT)
		});
		let mut compute = |shader, entry, layouts: &[LayoutId]| {
			let shader = ctx.cache.named_shader(shader)?;
			Some(ctx.cache.compute_pipeline(&ComputeKey {
				shader,
				entry,
				layouts: layouts.to_vec(),
			}))
		};
		let gaps = [layouts.gaps];
		let fill = [layouts.field, layouts.fill];
		Some(Pipelines {
			voxelize,
			gaps: [
				compute(shaders::VOXEL_GAPS, "along_x", &gaps)?,
				compute(shaders::VOXEL_GAPS, "along_y", &gaps)?,
				compute(shaders::VOXEL_GAPS, "along_z", &gaps)?,
			],
			place: compute(shaders::PROBE_FILL, "place", &fill)?,
			send: compute(shaders::PROBE_FILL, "send", &fill)?,
			keep: compute(shaders::PROBE_FILL, "keep", &fill)?,
			keep_sight: compute(shaders::PROBE_FILL, "keep_sight", &fill)?,
		})
	}

	/// The things of the box at `corner` that are drawn into its voxels.
	fn items_in(ctx: &PrepareContext<'_>, meshes: &MeshesData, corner: Vec3, size: Vec3) -> Vec<Item> {
		let frustum = box_frustum(corner, size);
		let mut items = Vec::new();
		// What moves in itself is left out: the probes are filled over many
		// frames, so its light would trail behind it.
		// Of two levels of detail the old one is gone already.
		let stays = |batch: &&MeshBatch| batch.posed.is_none() && batch.fade != Fade::Going;
		for batch in meshes.list.batches.iter().filter(stays) {
			if ctx.cache.mesh(batch.mesh).is_none() || ctx.cache.material(batch.material).is_none() {
				continue;
			}
			for instances in lit_ranges(&frustum, None, &meshes.spheres, &batch.instances) {
				items.push(Item {
					mesh: batch.mesh,
					submeshes: batch.submeshes.clone(),
					material: batch.material,
					instances,
				});
			}
		}
		items
	}

	#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)] // small numbers
	#[allow(clippy::too_many_lines)] // the groups are long to write down
	fn prepare_work(&mut self, ctx: &mut PrepareContext<'_>) -> Option<Work> {
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let meshes = ctx.data::<MeshesData>("meshes").cloned()?;
		let lights = ctx.data::<LightsData>("lights").cloned()?;
		self.pipelines = Some(self.pipelines(ctx)?);
		let layouts = self.layouts.as_ref()?;
		let defaults = self.defaults.as_ref()?;
		let [field_layout, fill_layout, look_layout, gap_layout] =
			[layouts.field, layouts.fill, layouts.look, layouts.gaps].map(|id| ctx.cache.get_layout(id).cloned());

		let mut uniform = FieldUniform {
			limits: [self.max_brightness, 0.0, 0.0, 0.0],
			ambient: lights.uniform.ambient,
			..FieldUniform::default()
		};
		// The sky, as `scene.rs` has it.
		let mut sky = None;
		let mut sky_strength = [0.0; 2];
		if let Some(light) = ctx.data::<EnvironmentLightData>("environment_light") {
			sky = Some(light.specular.clone());
			sky_strength = [light.diffuse, light.levels as f32];
			if !light.flat_ambient {
				uniform.ambient = [0.0; 4];
			}
		} else if let Some(environment) = ctx.data::<EnvironmentData>("environment")
			&& let Some(picture) = &environment.texture
		{
			sky = Some(picture.clone());
			sky_strength = [environment.intensity, environment.mip_levels as f32];
		}
		uniform.counts = [BOXES as f32, sky_strength[0], sky_strength[1], 1.0];
		let lit_by = ctx
			.world
			.get_resource::<ExtractedLights>()
			.map_or(0, |lights| hash_of_lights(lights, &uniform));

		// Each box around the camera, and the first of them that is not as it
		// should be is drawn this frame.
		let device = ctx.device;
		let (store, mut boxes) = {
			let state = ctx.view_state::<ViewField>();
			let store = state
				.store
				.get_or_insert_with(|| {
					state.hurry = LAYERS * NEW_ROUNDS;
					std::sync::Arc::new(Store::new(device))
				})
				.clone();
			(store, state.boxes)
		};
		let corner_of = |first: [i32; 3], voxel: f32| {
			let spacing = f64::from(voxel) * f64::from(STEP);
			DVec3::from_array(first.map(f64::from))
				.mul_add(DVec3::splat(spacing), -camera.position)
				.as_vec3()
		};
		let things = things_of(ctx);
		let mut drawn = None;
		let mut changed = false;
		for (index, filled) in boxes.iter_mut().enumerate() {
			let voxel = voxel_of(self.voxel, index);
			let spacing = f64::from(voxel) * f64::from(STEP);
			let first = first_probe(middle_of(&camera, spacing), spacing, filled.map(|filled| filled.first));
			let size = Vec3::from_array(PROBES.map(f32::from)) * STEP * voxel;
			let corner = corner_of(first, voxel);
			if drawn.is_none() {
				let low = DVec3::from_array(first.map(f64::from)) * spacing;
				let wanted = Filled {
					first,
					things: things_in(&things, low, low + size.as_dvec3()),
				};
				if *filled != Some(wanted) {
					// A box that went on holds other things, but nothing
					// happened.
					changed |= filled.is_some_and(|filled| filled.first == first);
					*filled = Some(wanted);
					drawn = Some((index, corner, voxel, Self::items_in(ctx, &meshes, corner, size)));
				}
			}
		}
		for (index, (to, filled)) in uniform.boxes.iter_mut().zip(&boxes).enumerate() {
			let voxel = voxel_of(self.voxel, index);
			if let Some(filled) = filled {
				*to = BoxUniform {
					corner: corner_of(filled.first, voxel).extend(voxel).to_array(),
					first: [filled.first[0], filled.first[1], filled.first[2], 1],
				};
			}
		}

		// Which probes.
		let state = ctx.view_state::<ViewField>();
		state.boxes = boxes;
		let change = if state.lit_by == lit_by {
			changed.then_some(Change::Things)
		} else {
			Some(Change::Lights)
		};
		state.lit_by = lit_by;
		state.react(change);
		let relit = state.is_of_before();
		let wanted = self.probes_a_frame.div_ceil(LAYER) * if state.hurry > 0 { 4 } else { 1 };
		let first_layer = state.layer;
		let layers = wanted.min(most_layers(self.rays)).clamp(1, LAYERS - first_layer);
		state.layer = (first_layer + layers) % LAYERS;
		let memory = state.memory(self.memory);
		let forgets = memory < self.memory;
		uniform.limits[1] = f32::from(u8::from(state.hurry > 0));
		uniform.limits[2] = f32::from(u8::from(relit));
		state.hurry = state.hurry.saturating_sub(layers);
		state.frame = state.frame.wrapping_add(1);
		let turn = turn_of(state.frame);
		uniform.work = [first_layer * LAYER, layers * LAYER, memory, self.rays];
		uniform.turn = turn.to_cols_array_2d().map(|[x, y, z]| [x, y, z, 0.0]);
		ctx.queue.write_buffer(&store.field, 0, bytemuck::bytes_of(&uniform));

		let mut lamps = LampsUniform::default();
		let (atlas, tiles) = match (
			ctx.texture("light_shadows").cloned(),
			ctx.note::<LightShadowInfo>("light_shadows").cloned(),
		) {
			(Some(atlas), Some(info)) => {
				// One look is enough: what it lights is a voxel.
				lamps.shadows = [info.params[0], 0.0, 1.0, info.params[3]];
				lamps.size = [info.light_size, 0.0, 0.0, 0.0];
				(atlas, info.tiles)
			}
			_ => (defaults.depth.clone(), defaults.tiles.clone()),
		};
		ctx.queue.write_buffer(&store.lamps, 0, bytemuck::bytes_of(&lamps));
		if let Some((index, corner, voxel, _)) = &drawn {
			let origin = camera.uniform.origin;
			for axis in 0..3_u8 {
				let look = LookUniform {
					corner: corner.extend(*voxel).to_array(),
					axis: [f32::from(axis), 0.0, 0.0, 0.0],
					origin,
				};
				ctx.queue.write_buffer(
					&store.looks,
					u64::from(axis) * u64::from(store.look_stride),
					bytemuck::bytes_of(&look),
				);
			}
			ctx.queue
				.write_buffer(&store.gap_work, 0, bytemuck::bytes_of(&[*index as u32, 0, 0, 0]));
		}

		let sampler = ctx.cache.sampler(&SamplerKey {
			address_mode: wgpu::AddressMode::Repeat,
			..SamplerKey::LINEAR_CLAMP
		});
		let shadow_sampler = ctx.cache.sampler(&SamplerKey {
			mipmap_filter: wgpu::MipmapFilterMode::Nearest,
			compare: Some(crate::depth::COMPARE),
			..SamplerKey::LINEAR_CLAMP
		});
		let view = wgpu::BindingResource::TextureView;
		let sky = sky.as_ref().unwrap_or(&defaults.picture);
		let field_group = ctx.bind_group(
			field_layout.as_ref()?,
			&entries([
				store.field.as_entire_binding(),
				store.voxels.as_entire_binding(),
				store.probes.as_entire_binding(),
				view(&store.light),
				view(&store.sight),
				wgpu::BindingResource::Sampler(&sampler),
				view(sky),
			]),
		);
		// For the pictures of the reflection probes.
		if let Some(probes) = ctx.world.get_resource::<ReflectionProbes>() {
			probes.share(SharedField {
				uniform,
				camera: camera.position,
				layout: layouts.field,
				voxels: store.voxels.clone(),
				probes: store.probes.clone(),
				light: store.light.clone(),
				sight: store.sight.clone(),
				sky: sky.clone(),
			});
		}
		let fill_group = ctx.bind_group(
			fill_layout.as_ref()?,
			&entries([
				lights.buffer.as_entire_binding(),
				lights.lights.as_entire_binding(),
				store.lamps.as_entire_binding(),
				view(&atlas),
				wgpu::BindingResource::Sampler(&shadow_sampler),
				tiles.as_entire_binding(),
				store.placed.as_entire_binding(),
				store.rays.as_entire_binding(),
				view(&store.light_result),
				view(&store.sight_result),
			]),
		);
		let look_group = ctx.bind_group(
			look_layout.as_ref()?,
			&entries([
				wgpu::BindingResource::Buffer(wgpu::BufferBinding {
					buffer: &store.looks,
					offset: 0,
					size: wgpu::BufferSize::new(size_of::<LookUniform>() as u64),
				}),
				store.grid.as_entire_binding(),
			]),
		);
		let gap_group = ctx.bind_group(
			gap_layout.as_ref()?,
			&entries([
				store.gap_work.as_entire_binding(),
				store.grid.as_entire_binding(),
				store.gaps.as_entire_binding(),
				store.voxels.as_entire_binding(),
			]),
		);
		ctx.set_data(
			"light_field",
			LightFieldData {
				layout: layouts.field,
				group: field_group.clone(),
				changed: forgets,
				relit,
			},
		);
		Some(Work {
			store,
			field_group,
			fill_group,
			look_group,
			gap_group,
			drawn: drawn.map(|(_, _, _, items)| items),
			first_layer,
			layers,
		})
	}

	/// Draws `items` into the voxels of a box.
	fn draw(ctx: &mut ExecContext<'_>, work: &Work, pipelines: Pipelines, items: &[Item]) {
		let cache = ctx.cache;
		let store = &work.store;
		let instances = ctx
			.data::<MeshesData>("meshes")
			.and_then(|meshes| meshes.instances.as_ref());
		ctx.encoder.clear_buffer(&store.grid, 0, None);
		if let (Some(pipeline), Some(instances)) = (cache.get_pipeline(pipelines.voxelize), instances) {
			let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some("voxelize"),
				color_attachments: &[Some(wgpu::RenderPassColorAttachment {
					view: &store.look,
					resolve_target: None,
					depth_slice: None,
					ops: wgpu::Operations {
						load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
						store: wgpu::StoreOp::Discard,
					},
				})],
				depth_stencil_attachment: None,
				occlusion_query_set: None,
				timestamp_writes: None,
				multiview_mask: None,
			});
			pass.set_pipeline(pipeline);
			pass.set_vertex_buffer(1, instances.slice(..));
			for axis in 0..3 {
				pass.set_bind_group(0, &work.look_group, &[axis * store.look_stride]);
				for item in items {
					let (Some(mesh), Some(material)) = (cache.mesh(item.mesh), cache.material(item.material)) else {
						continue;
					};
					pass.set_bind_group(1, &material.bind_group, &[]);
					cache.bind_mesh(&mut pass, mesh, None);
					for submesh in mesh.drawn(&item.submeshes) {
						pass.draw_indexed(submesh.indices.clone(), submesh.base_vertex, item.instances.clone());
					}
				}
			}
		}
		let mut pass = ctx.begin_compute_pass("voxel gaps");
		pass.set_bind_group(0, &work.gap_group, &[]);
		for pipeline in pipelines.gaps {
			if let Some(pipeline) = cache.get_compute_pipeline(pipeline) {
				pass.set_pipeline(pipeline);
				pass.dispatch_workgroups(16, 16, 16);
			}
		}
	}
}

/// Records `steps`, each with its workgroups.
fn run(ctx: &mut ExecContext<'_>, work: &Work, label: &str, steps: &[(ComputePipelineId, [u32; 3])]) {
	let cache = ctx.cache;
	let mut pass = ctx.begin_compute_pass(label);
	pass.set_bind_group(0, &work.field_group, &[]);
	pass.set_bind_group(1, &work.fill_group, &[]);
	for (pipeline, [x, y, z]) in steps {
		if let Some(pipeline) = cache.get_compute_pipeline(*pipeline) {
			pass.set_pipeline(pipeline);
			pass.dispatch_workgroups(*x, *y, *z);
		}
	}
}

/// Fills the probes of this frame.
fn fill(ctx: &mut ExecContext<'_>, work: &Work, pipelines: Pipelines, rays: u32) {
	let store = &work.store;
	let probes = work.layers * LAYER;
	run(
		ctx,
		work,
		"probes place",
		&[(pipelines.place, [probes.div_ceil(64), 1, 1])],
	);
	let at = u64::from(work.first_layer * LAYER) * PROBE_BYTES;
	let bytes = u64::from(probes) * PROBE_BYTES;
	ctx.encoder
		.copy_buffer_to_buffer(&store.placed, at, &store.probes, at, bytes);
	run(
		ctx,
		work,
		"probes fill",
		&[
			(pipelines.send, [rays.div_ceil(64), probes, 1]),
			(pipelines.keep, [1, 1, probes]),
			(pipelines.keep_sight, [2, 2, probes]),
		],
	);
	for layer in work.first_layer..work.first_layer + work.layers {
		for (from, to, side) in [
			(&store.light_result, &store.light, LIGHT_SIDE),
			(&store.sight_result, &store.sight, SIGHT_SIDE),
		] {
			let origin = wgpu::Origin3d {
				x: layer % 16 * 16 * side,
				y: layer / 16 * 8 * side,
				z: 0,
			};
			let [from, to] = [from, to].map(|view| wgpu::TexelCopyTextureInfo {
				origin,
				..view.texture().as_image_copy()
			});
			ctx.encoder.copy_texture_to_texture(
				from,
				to,
				wgpu::Extent3d {
					width: 16 * side,
					height: 8 * side,
					depth_or_array_layers: 1,
				},
			);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_box_stays_until_the_camera_is_well_past_a_step() {
		let first = first_probe(DVec3::new(0.2, 1.7, -3.1), 1.0, None);
		assert_eq!(first, [-8, -2, -11]);
		let near = DVec3::new(0.6, 1.4, -3.6);
		assert_eq!(
			first_probe(near, 1.0, Some(first)),
			first,
			"it does not jump at the half"
		);
		let far = DVec3::new(0.8, 1.7, -3.1);
		assert_eq!(first_probe(far, 1.0, Some(first)), [-7, -2, -11]);
	}

	#[test]
	fn a_box_finds_what_touches_it() {
		let frustum = box_frustum(Vec3::new(-8.0, -4.0, -8.0), Vec3::new(16.0, 8.0, 16.0));
		let touches = |x, y, z| frustum.intersects_box(Vec3::new(x, y, z), Vec3::splat(0.5));
		assert!(touches(0.0, 0.0, 0.0));
		assert!(touches(8.4, 0.0, -8.4), "half in");
		assert!(!touches(8.6, 0.0, 0.0) && !touches(0.0, -4.6, 0.0) && !touches(0.0, 0.0, 8.6));
	}

	#[test]
	fn a_frame_never_sends_more_rays_than_there_is_room_for() {
		for rays in [32, 64, 65, 128, 500, MAX_RAYS] {
			let layers = most_layers(rays);
			assert!((1..=LAYERS).contains(&layers));
			assert!(layers * LAYER * rays <= LAYER * LAYERS * 64, "{rays} rays");
		}
	}

	#[test]
	fn the_probes_hurry_when_a_change_comes_and_when_it_is_over() {
		let mut field = ViewField::default();
		for _ in 0..100 {
			field.react(None);
		}
		field.hurry = 0;
		field.react(Some(Change::Lights));
		assert_eq!(field.hurry, LAYERS * CHANGED_ROUNDS, "it comes");
		field.hurry = 0;
		for _ in 0..100 {
			field.react(Some(Change::Lights));
		}
		assert_eq!(field.hurry, 0, "it goes on");
		for _ in 0..8 {
			field.react(None);
		}
		assert_eq!(field.hurry, LAYERS * CHANGED_ROUNDS, "it is over");
		field.hurry = 0;
		for _ in 0..100 {
			field.react(None);
		}
		field.react(Some(Change::Lights));
		field.hurry = 0;
		for _ in 0..100 {
			field.react(None);
		}
		assert_eq!(field.hurry, 0, "one change is one hurry");
	}

	#[test]
	fn a_change_is_forgotten_once() {
		let mut field = ViewField::default();
		let rounds: Vec<u32> = (0..=NEW_ROUNDS)
			.rev()
			.map(|left| {
				field.hurry = left * LAYERS;
				field.memory(16)
			})
			.collect();
		assert_eq!(rounds, [1, 1, 1, 1, 1, 2, 16, 16, 16]);
	}

	#[test]
	fn the_turns_of_the_rays_do_not_stretch_them() {
		for frame in 0..100 {
			let turn = turn_of(frame);
			assert!((turn.determinant() - 1.0).abs() < 1e-4);
		}
	}
}
