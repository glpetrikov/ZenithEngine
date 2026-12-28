//! `zenith.lens_flare`: what the sun does in the lenses of a camera.
//!
//! The flare is put together from a list, the parameter `elements`: polygons
//! and circles, soft spots, rings, a streak, pictures of your own. Each has its
//! place on the line from the sun through the middle of the picture, its size,
//! color, brightness and softness. [`standard`] is the list of a node that
//! gives none. On top comes the dirt on the front lens (`lens_dirt.rs`, or a
//! picture of your own), which shows only where the light of the sun falls on
//! it.
//!
//! `zenith.bloom` has ghosts as well, copies of what is bright in the picture.
//! These here are made of the sun alone, so they have a clean shape and do not
//! come from a lamp or a white wall. They are as bright as the sun is: a
//! brightness of 1 is white paper in its light.
//!
//! They fade when something is before the sun: the vertex shader looks at the
//! depth in a small disc around it. The same disc makes them fade when the sun
//! leaves the picture, as what is beyond the edge is not known. Clouds, fog,
//! smoke and glass are not in the depth; for them the inputs `sun_in_sky` and
//! `sun_seen` take what `zenith.sun_probe` has found in the picture.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3};
use serde_json::{Value, json};
use wgpu::util::DeviceExt;
use zenith_error::{ZResult, ZenithError};
use zenith_filesystem::ZPath;

use super::{
	auto_exposure::{ExposureData, buffer_of_one},
	fullscreen::Scratch,
	inputs::{CameraData, LightsData},
	lens_dirt,
};
use crate::{
	assets::AssetRegistry,
	cache::{LayoutId, PipelineId, PipelineKey, SamplerKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, pass::data,
	},
	prepare::{CameraUniform, LightsUniform},
	shaders,
};

/// The types of an element, in the order of the numbers in the shader.
const TYPES: [&str; 6] = ["polygon", "circle", "spot", "ring", "streak", "picture"];
const STREAK: usize = 4;
const PICTURE: usize = 5;
const DIRT: usize = 6;

/// The largest `fade`.
pub(super) const WIDEST: f32 = 0.2;

/// The flare of a node that has no list of its own.
pub fn standard() -> Value {
	json!([
		// The sun: a wide haze, a glow, a dense core, and a streak hardly seen.
		{ "type": "spot", "size": 1.3, "softness": 0.75, "color": [1.0, 0.62, 0.32, 1.0], "brightness": 1.5 },
		{ "type": "spot", "size": 0.5, "softness": 0.6, "color": [1.0, 0.7, 0.36, 1.0], "brightness": 8.0 },
		{ "type": "circle", "size": 0.08, "softness": 1.0, "color": [1.0, 0.92, 0.75, 1.0], "brightness": 30.0 },
		{ "type": "streak", "size": 1.2, "width": 0.012, "color": [1.0, 0.64, 0.34, 1.0], "brightness": 0.8 },
		// The ghosts: large faint ones, and small bright ones over them.
		{ "type": "polygon", "place": 0.42, "size": 0.036, "softness": 0.4, "hollow": 0.35, "color": [1.0, 0.66, 0.2, 1.0], "brightness": 0.5 },
		{ "type": "circle", "place": 0.44, "size": 0.013, "softness": 0.8, "color": [1.0, 0.78, 0.36, 1.0], "brightness": 0.4 },
		{ "type": "spot", "place": 0.6, "aside": 0.012, "size": 0.15, "softness": 1.0, "color": [1.0, 0.55, 0.22, 1.0], "brightness": 0.24 },
		{ "type": "polygon", "place": 0.84, "size": 0.056, "softness": 0.45, "hollow": 0.3, "color": [1.0, 0.58, 0.16, 1.0], "brightness": 0.42 },
		{ "type": "polygon", "place": 0.97, "size": 0.105, "softness": 0.6, "hollow": 0.2, "rotation": 14.0, "color": [1.0, 0.42, 0.14, 1.0], "brightness": 0.26 },
		{ "type": "polygon", "place": 1.13, "size": 0.05, "softness": 0.35, "hollow": 0.35, "color": [1.0, 0.64, 0.2, 1.0], "brightness": 0.52 },
		{ "type": "polygon", "place": 1.27, "size": 0.044, "softness": 0.55, "rotation": 8.0, "color": [1.0, 0.56, 0.2, 1.0], "brightness": 0.17 },
		{ "type": "polygon", "place": 1.41, "size": 0.052, "softness": 0.4, "hollow": 0.4, "color": [1.0, 0.6, 0.18, 1.0], "brightness": 0.32 },
		{ "type": "circle", "place": 1.46, "size": 0.016, "softness": 0.8, "color": [1.0, 0.76, 0.4, 1.0], "brightness": 0.3 },
		{ "type": "circle", "place": 1.66, "size": 0.13, "softness": 0.7, "hollow": 0.35, "color": [1.0, 0.56, 0.28, 1.0], "brightness": 0.18 },
	])
}

/// What an element is made of.
fn fields() -> Vec<ParamDesc> {
	vec![
		ParamDesc::enumeration("type", &TYPES, "polygon").tooltip("What it is"),
		ParamDesc::float("place", 0.0)
			.range(-4.0, 6.0)
			.tooltip("Where on the line it is: 0 at the sun, 1 in the middle of the picture, 2 across from the sun"),
		ParamDesc::float("aside", 0.0)
			.range(-2.0, 2.0)
			.tooltip("How far beside the line, as a share of the height of the picture"),
		ParamDesc::float("size", 0.05)
			.range(0.0, 8.0)
			.tooltip("Its radius (of a streak half of its length), as a share of the height of the picture"),
		ParamDesc::color("color", [1.0; 4]).tooltip("Its color, times that of the light; the last number is not used"),
		ParamDesc::float("brightness", 0.3)
			.range(0.0, 1000.0)
			.tooltip("1 is as bright as white paper in the light of the sun"),
		ParamDesc::float("softness", 0.4)
			.range(0.0, 1.0)
			.tooltip("How much of it is a soft edge; of a spot: 1 is a hill, less is a peak with a wide foot"),
		ParamDesc::int("sides", 7)
			.range(3.0, 16.0)
			.tooltip("The sides of a polygon: the blades of the aperture"),
		ParamDesc::float("rotation", 0.0)
			.range(-360.0, 360.0)
			.tooltip("Its turn, in degrees"),
		ParamDesc::float("hollow", 0.0)
			.range(0.0, 1.0)
			.tooltip("How much darker the middle of a polygon or a circle is than its edge"),
		ParamDesc::float("width", 0.05)
			.range(0.001, 1.0)
			.tooltip("How thick a ring or a streak is, as a share of its size"),
		ParamDesc::string("picture", "").tooltip("The image asset of a picture; its bright parts give light"),
	]
}

/// An element as the shader takes it, see `Element` in `lens_flare.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct ElementGpu {
	place: [f32; 4],
	color: [f32; 4],
	shape: [f32; 4],
	turn: [f32; 2],
}

impl ElementGpu {
	const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
		array_stride: size_of::<Self>() as wgpu::BufferAddress,
		step_mode: wgpu::VertexStepMode::Instance,
		attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x2],
	};
}

#[derive(Clone, Debug, PartialEq)]
struct Element {
	gpu: ElementGpu,
	/// The path of the picture; empty for all but a picture.
	picture: String,
}

impl Element {
	/// `None`: it gives no light, or there is no picture.
	#[allow(clippy::cast_precision_loss)] // small numbers
	fn new(params: &ParamMap) -> Option<Self> {
		let float = |name: &str| params.float(name).unwrap_or(0.0);
		let kind = TYPES.iter().position(|name| Some(*name) == params.str("type"))?;
		let (size, brightness) = (float("size"), float("brightness"));
		let picture = if kind == PICTURE { params.str("picture")? } else { "" };
		if size <= 0.0 || brightness <= 0.0 || (kind == PICTURE && picture.is_empty()) {
			return None;
		}
		let [r, g, b, _] = params.vec4("color")?.map(|v| v.max(0.0) * brightness);
		let width = float("width");
		let height = if kind == STREAK { size * width } else { size };
		let (sin, cos) = float("rotation").to_radians().sin_cos();
		Some(Self {
			gpu: ElementGpu {
				place: [float("place"), float("aside"), size, height],
				color: [r, g, b, kind as f32],
				shape: [
					float("softness"),
					params.int("sides").unwrap_or(7) as f32,
					float("hollow"),
					// A ring as thick as its radius is a disc.
					width.min(0.5),
				],
				turn: [cos, sin],
			},
			picture: picture.to_owned(),
		})
	}
}

/// The light that makes the flare.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sun {
	/// Which of the directional lights it is.
	index: usize,
	direction: Vec3,
	color: Vec3,
}

impl Sun {
	/// The one that casts the shadow, or the first.
	pub fn of(lights: &LightsUniform) -> Option<Self> {
		let suns = lights.directional.get(..lights.counts[0] as usize)?;
		let index = suns.iter().position(|light| light.color[3] > 0.5).unwrap_or(0);
		let light = suns.get(index)?;
		Some(Self {
			index,
			direction: Vec3::from_slice(&light.direction[..3]),
			color: Vec3::from_slice(&light.color[..3]),
		})
	}

	/// How bright white paper is in its light.
	pub fn paper(&self) -> f32 {
		self.color.dot(Vec3::new(0.2126, 0.7152, 0.0722)) / std::f32::consts::PI
	}

	/// Where it is in the picture, -1 to 1, y up; `None`: not even a disc of
	/// `radius` (a share of the height) around it is in the picture.
	pub fn place(&self, camera: &CameraUniform, aspect: f32, radius: f32) -> Option<Vec2> {
		place_of(
			&Mat4::from_cols_array_2d(&camera.view_proj),
			-self.direction,
			aspect,
			radius,
		)
	}
}

fn place_of(view_proj: &Mat4, to_sun: Vec3, aspect: f32, radius: f32) -> Option<Vec2> {
	let [x, y, _, w] = (*view_proj * to_sun.extend(0.0)).to_array();
	if w <= 1.0e-4 {
		return None;
	}
	let place = Vec2::new(x, y) / w;
	// The picture is two high; a hair more for the jitter.
	let edge = Vec2::new(2.0f32.mul_add(radius / aspect, 1.01), 2.0f32.mul_add(radius, 1.01));
	place.abs().cmplt(edge).all().then_some(place)
}

/// `Look` of the shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct LookUniform {
	view: [f32; 4],
	lens: [f32; 4],
	probes: [f32; 4],
}

/// What is drawn this frame.
struct Draw {
	pipeline: PipelineId,
	group: wgpu::BindGroup,
	elements: wgpu::Buffer,
	/// Those next to each other that read the same picture.
	parts: Vec<(Range<u32>, wgpu::BindGroup)>,
}

pub struct LensFlare {
	elements: Vec<Element>,
	intensity: f32,
	size: f32,
	fade: f32,
	clouds: f32,
	dirt: f32,
	dirt_size: f32,
	/// The path of a picture; empty: the one that is drawn here.
	dirt_picture: String,
	/// The layouts of the two groups.
	layouts: Option<[LayoutId; 2]>,
	/// An exposure of 1, for a picture that is not exposed yet.
	one: Option<wgpu::Buffer>,
	/// For the inputs that are not linked.
	nothing: Option<wgpu::TextureView>,
	/// For the elements that have no picture.
	white: Option<wgpu::TextureView>,
	drawn_dirt: Option<wgpu::TextureView>,
	draw: Option<Draw>,
}

impl Default for LensFlare {
	fn default() -> Self {
		Self {
			elements: Vec::new(),
			intensity: 1.0,
			size: 1.0,
			fade: 0.02,
			clouds: 1.0,
			dirt: 2.0,
			dirt_size: 1.2,
			dirt_picture: String::new(),
			layouts: None,
			one: None,
			nothing: None,
			white: None,
			drawn_dirt: None,
			draw: None,
		}
	}
}

/// A gray picture that is not an asset: `levels` are its sizes, a byte a pixel.
fn gray(ctx: &PrepareContext<'_>, (width, height): (u32, u32), levels: &[Vec<u8>]) -> wgpu::TextureView {
	let texture = ctx.device.create_texture_with_data(
		ctx.queue,
		&wgpu::TextureDescriptor {
			label: Some("Zenith Lens Dirt"),
			size: wgpu::Extent3d {
				width,
				height,
				depth_or_array_layers: 1,
			},
			mip_level_count: u32::try_from(levels.len()).unwrap_or(1),
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: wgpu::TextureFormat::R8Unorm,
			usage: wgpu::TextureUsages::TEXTURE_BINDING,
			view_formats: &[],
		},
		wgpu::util::TextureDataOrder::LayerMajor,
		&levels.concat(),
	);
	texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// The picture at `path`, once it is loaded.
fn asset(ctx: &mut PrepareContext<'_>, path: &str) -> Option<wgpu::TextureView> {
	let path = ZPath::new(path).ok()?;
	let id = ctx.world.get_resource::<AssetRegistry>()?.id_of(&path)?;
	ctx.cache.request_texture(id);
	Some(ctx.cache.texture(id)?.view.clone())
}

impl RenderPass for LensFlare {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.lens_flare", "Lens Flare", PassCategory::Post)
			.input(InputDesc::write("hdr", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			// For a picture that is exposed already (after `zenith.local_exposure`): what
			// it was exposed with.
			.input(InputDesc::read("exposure", SlotKind::data(data::EXPOSURE)).optional())
			// `zenith.sun_probe` of the sky with nothing before it, for the clouds, and
			// of the picture with all that is drawn over the sky.
			.input(InputDesc::read("sun_in_sky", SlotKind::Color).optional())
			.input(InputDesc::read("sun_seen", SlotKind::Color).optional())
			.output(OutputDesc::pass_through("hdr", SlotKind::Color, "hdr"))
			.param(
				ParamDesc::float("intensity", 1.0)
					.range(0.0, 8.0)
					.tooltip("How bright all of it is; 0 is off"),
			)
			.param(
				ParamDesc::float("size", 1.0)
					.range(0.1, 4.0)
					.tooltip("How large the elements are"),
			)
			.param(
				ParamDesc::float("fade", 0.02)
					.range(0.001, f64::from(WIDEST))
					.tooltip("How softly it goes out behind an edge: the size of the sun, as a share of the height"),
			)
			.param(
				ParamDesc::float("clouds", 1.0)
					.range(0.0, 1.0)
					.tooltip("How much the clouds before the sun dim it; needs a `zenith.sun_probe`"),
			)
			.param(ParamDesc::float("dirt", 2.0).range(0.0, 16.0).tooltip(
				"How bright the dirt on the lens is where the light of the sun falls on it; 0 is a clean lens",
			))
			.param(
				ParamDesc::float("dirt_size", 1.2)
					.range(0.05, 8.0)
					.tooltip("How far from the sun the dirt is lit, as a share of the height of the picture"),
			)
			.param(ParamDesc::string("dirt_picture", "").tooltip(
				"An image asset with dirt of your own, of which the red is read; empty is the one of the engine",
			))
			.param(
				ParamDesc::list("elements", fields(), &standard())
					.tooltip("What the flare is made of, from the back to the front"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name: &str, default: f32| params.float(name).unwrap_or(default);
		self.intensity = float("intensity", 1.0).max(0.0);
		self.size = float("size", 1.0).clamp(0.01, 8.0);
		self.fade = float("fade", 0.02).clamp(0.001, WIDEST);
		self.clouds = float("clouds", 1.0).clamp(0.0, 1.0);
		self.dirt = float("dirt", 2.0).max(0.0);
		self.dirt_size = float("dirt_size", 1.2).max(0.01);
		params
			.str("dirt_picture")
			.unwrap_or("")
			.clone_into(&mut self.dirt_picture);
		let elements = params.list("elements").unwrap_or_default();
		self.elements = elements.iter().filter_map(Element::new).collect();
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let buffer = |binding, ty, size: usize| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
			ty: wgpu::BindingType::Buffer {
				ty,
				has_dynamic_offset: false,
				min_binding_size: wgpu::BufferSize::new(size as u64),
			},
			count: None,
		};
		let texture = |binding, visibility, sample_type| wgpu::BindGroupLayoutEntry {
			binding,
			visibility,
			ty: wgpu::BindingType::Texture {
				sample_type,
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled: false,
			},
			count: None,
		};
		let uniform = wgpu::BufferBindingType::Uniform;
		let vertex = wgpu::ShaderStages::VERTEX;
		let numbers = wgpu::TextureSampleType::Float { filterable: false };
		let shared = ctx.cache.layout(&[
			buffer(0, uniform, size_of::<CameraUniform>()),
			buffer(1, uniform, size_of::<LightsUniform>()),
			buffer(2, uniform, size_of::<LookUniform>()),
			texture(3, vertex, wgpu::TextureSampleType::Depth),
			wgpu::BindGroupLayoutEntry {
				visibility: wgpu::ShaderStages::FRAGMENT,
				..buffer(4, wgpu::BufferBindingType::Storage { read_only: true }, 16)
			},
			texture(5, vertex, numbers),
			texture(6, vertex, numbers),
		]);
		let picture = ctx.cache.layout(&[
			texture(
				0,
				wgpu::ShaderStages::VERTEX_FRAGMENT,
				wgpu::TextureSampleType::Float { filterable: true },
			),
			wgpu::BindGroupLayoutEntry {
				binding: 1,
				visibility: wgpu::ShaderStages::FRAGMENT,
				ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
				count: None,
			},
		]);
		self.layouts = Some([shared, picture]);
		if ctx.cache.named_shader(shaders::LENS_FLARE).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::LENS_FLARE)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.draw = self.make_draw(ctx);
		if self.draw.is_some() {
			PassAction::Run
		} else {
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let cache = ctx.cache;
		let Some(draw) = &self.draw else {
			return Ok(());
		};
		let mut pass = ctx
			.begin_render_pass("lens flare", &[("hdr", wgpu::Color::BLACK)], None)
			.ok_or_else(|| ZenithError::Other("lens flare: the target is not bound".into()))?;
		if let Some(pipeline) = cache.get_pipeline(draw.pipeline) {
			pass.set_pipeline(pipeline);
			pass.set_bind_group(0, &draw.group, &[]);
			pass.set_vertex_buffer(0, draw.elements.slice(..));
			for (range, picture) in &draw.parts {
				pass.set_bind_group(1, picture, &[]);
				pass.draw(0..4, range.clone());
			}
		}
		Ok(())
	}
}

impl LensFlare {
	/// The elements to draw, each with its picture. One whose picture is not
	/// loaded is left out.
	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	fn pictures(&mut self, ctx: &mut PrepareContext<'_>) -> Vec<(ElementGpu, wgpu::TextureView)> {
		let white = self
			.white
			.get_or_insert_with(|| gray(ctx, (1, 1), &[vec![255]]))
			.clone();
		let mut all = Vec::with_capacity(self.elements.len() + 1);
		for element in &self.elements {
			let mut gpu = element.gpu;
			let picture = if element.picture.is_empty() {
				white.clone()
			} else {
				let Some(view) = asset(ctx, &element.picture) else {
					continue;
				};
				// As wide as the picture is.
				let size = view.texture().size();
				gpu.place[2] *= size.width as f32 / size.height as f32;
				view
			};
			all.push((gpu, picture));
		}
		if self.dirt > 0.0 {
			let picture = if self.dirt_picture.is_empty() {
				let size = (lens_dirt::WIDTH, lens_dirt::HEIGHT);
				let made = self
					.drawn_dirt
					.get_or_insert_with(|| gray(ctx, size, lens_dirt::levels()));
				Some(made.clone())
			} else {
				asset(ctx, &self.dirt_picture)
			};
			let gpu = ElementGpu {
				place: [0.0, 0.0, self.dirt_size, self.dirt_size],
				color: [self.dirt, self.dirt, self.dirt, DIRT as f32],
				shape: [0.0; 4],
				turn: [1.0, 0.0],
			};
			all.extend(picture.map(|picture| (gpu, picture)));
		}
		all
	}

	/// `None`: there is nothing to draw, the sun is not in the picture.
	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	fn make_draw(&mut self, ctx: &mut PrepareContext<'_>) -> Option<Draw> {
		if self.intensity <= 0.0 {
			return None;
		}
		// Before the sun is looked for, so it does not take its time when the
		// sun comes into the picture.
		let elements = self.pictures(ctx);
		if elements.is_empty() {
			return None;
		}
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let lights = ctx.data::<LightsData>("lights").cloned()?;
		let sun = Sun::of(&lights.uniform)?;
		let (width, height) = ctx.texture_size("hdr")?;
		let (width, height) = (width as f32, height as f32);
		sun.place(&camera.uniform, width / height, self.fade)?;
		let depth = ctx.texture("depth").cloned()?;
		let measured = ctx.data::<ExposureData>("exposure").map(|exposure| exposure.0.clone());
		let device = ctx.device;
		let exposure = measured.unwrap_or_else(|| self.one.get_or_insert_with(|| buffer_of_one(device)).clone());
		let probes = [ctx.texture("sun_in_sky").cloned(), ctx.texture("sun_seen").cloned()];
		let is_linked = |i: usize| f32::from(u8::from(probes[i].is_some()));
		let look = LookUniform {
			view: [width, height, sun.index as f32, self.fade],
			lens: [self.size, self.intensity, self.clouds, 0.0],
			probes: [is_linked(0), is_linked(1), 0.0, 0.0],
		};
		let nothing = self
			.nothing
			.get_or_insert_with(|| Scratch::default().view(device, wgpu::TextureFormat::Rgba16Float, (1, 1)));
		let [in_sky, seen] = probes.map(|probe| probe.unwrap_or_else(|| nothing.clone()));
		// New ones every frame: the views of a frame are submitted together.
		let look = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Lens Flare Look"),
			contents: bytemuck::bytes_of(&look),
			usage: wgpu::BufferUsages::UNIFORM,
		});
		let layouts = self.layouts?;
		let [shared, of_picture] = layouts.map(|id| ctx.cache.get_layout(id).cloned());
		let (shared, of_picture) = (shared?, of_picture?);
		let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
		let group = ctx.bind_group(
			&shared,
			&[
				entry(0, camera.buffer.as_entire_binding()),
				entry(1, lights.buffer.as_entire_binding()),
				entry(2, look.as_entire_binding()),
				entry(3, wgpu::BindingResource::TextureView(&depth)),
				entry(4, exposure.as_entire_binding()),
				entry(5, wgpu::BindingResource::TextureView(&in_sky)),
				entry(6, wgpu::BindingResource::TextureView(&seen)),
			],
		);
		let sampler = ctx.cache.sampler(&SamplerKey::LINEAR_CLAMP);
		let mut parts = Vec::new();
		let mut start = 0;
		for same in elements.chunk_by(|a, b| a.1 == b.1) {
			let end = start + u32::try_from(same.len()).unwrap_or(0);
			let group = ctx.bind_group(
				&of_picture,
				&[
					entry(0, wgpu::BindingResource::TextureView(&same[0].1)),
					entry(1, wgpu::BindingResource::Sampler(&sampler)),
				],
			);
			parts.push((start..end, group));
			start = end;
		}
		let elements: Vec<_> = elements.into_iter().map(|(gpu, _)| gpu).collect();
		let elements = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Lens Flare"),
			contents: bytemuck::cast_slice(&elements),
			usage: wgpu::BufferUsages::VERTEX,
		});
		Some(Draw {
			pipeline: pipeline(ctx, layouts)?,
			group,
			elements,
			parts,
		})
	}
}

/// What adds the elements to the picture.
fn pipeline(ctx: &mut PrepareContext<'_>, layouts: [LayoutId; 2]) -> Option<PipelineId> {
	let format = ctx.texture_format("hdr")?;
	let shader = ctx.cache.named_shader(shaders::LENS_FLARE)?;
	let add = wgpu::BlendComponent {
		src_factor: wgpu::BlendFactor::One,
		dst_factor: wgpu::BlendFactor::One,
		operation: wgpu::BlendOperation::Add,
	};
	Some(ctx.cache.pipeline(&PipelineKey {
		layouts: layouts.to_vec(),
		vertex_buffers: vec![ElementGpu::LAYOUT],
		targets: vec![Some(wgpu::ColorTargetState {
			format,
			blend: Some(wgpu::BlendState { color: add, alpha: add }),
			write_mask: wgpu::ColorWrites::ALL,
		})],
		primitive: wgpu::PrimitiveState {
			topology: wgpu::PrimitiveTopology::TriangleStrip,
			..wgpu::PrimitiveState::default()
		},
		..PipelineKey::new(shader, format)
	}))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn flare(params: &Value) -> (LensFlare, Vec<String>) {
		let params = params.as_object().cloned().unwrap_or_default();
		let (params, warnings) = ParamMap::resolve(&LensFlare::describe(), &params);
		let mut flare = LensFlare::default();
		assert!(flare.set_params(&params).is_ok());
		(flare, warnings)
	}

	#[test]
	fn the_flare_is_made_of_the_list() {
		let (all, warnings) = flare(&json!({}));
		assert_eq!(warnings, Vec::<String>::new());
		assert_eq!(all.elements.len(), standard().as_array().map_or(0, Vec::len));
		let (own, warnings) = flare(&json!({ "elements": [
			{ "type": "ring", "place": 1.5, "size": 0.3, "color": [0.5, 1, 0, 1], "brightness": 2 },
			{ "type": "streak", "size": 1, "width": 0.1 },
			{ "type": "circle", "brightness": 0 },
			{ "type": "picture" },
			{ "type": "picture", "picture": "res://Flare.png" },
		] }));
		assert_eq!(warnings, Vec::<String>::new());
		assert_eq!(
			own.elements.len(),
			3,
			"dark ones and one without a picture are left out"
		);
		let (ring, streak, picture) = (&own.elements[0], &own.elements[1], &own.elements[2]);
		assert_eq!(ring.gpu.place, [1.5, 0.0, 0.3, 0.3]);
		assert_eq!(ring.gpu.color, [1.0, 2.0, 0.0, 3.0]);
		assert_eq!(streak.gpu.place, [0.0, 0.0, 1.0, 0.1]);
		assert_eq!(picture.picture, "res://Flare.png");
	}

	#[test]
	fn the_sun_is_in_sight_only_before_the_camera_and_in_the_picture() {
		let proj = crate::components::Projection::Perspective {
			fov_y: 1.0,
			near: 0.1,
			far: 1000.0,
		};
		let proj = proj.reversed_matrix((200, 100));
		let sees = |x: f32, y: f32, z: f32| place_of(&proj, Vec3::new(x, y, z).normalize(), 2.0, 0.02).is_some();
		assert!(sees(0.0, 0.0, -1.0));
		assert!(!sees(0.0, 0.0, 1.0), "behind the camera");
		let edge = 0.5f32.tan();
		assert!(sees(0.0, edge * 1.02, -1.0), "half of its disc");
		assert!(!sees(0.0, edge * 1.1, -1.0));
		assert!(sees(edge * 1.9, 0.0, -1.0), "the picture is twice as wide");
		assert!(!sees(edge * 2.1, 0.0, -1.0));
	}
}
