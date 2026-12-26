//! `zenith.debug_view`: a buffer of the graph, or a count, in place of the
//! picture; and `zenith.debug_tap`, which copies a texture of the graph for it.
//!
//! The view goes over `color` after the tone mapping, and what it shows is
//! chosen by its `mode`. A texture that is drawn into again later cannot be
//! read at the end of the graph: the tap reads it where it is made. Neither is
//! in a graph of the engine. [`DebugViews`](crate::debug_view::DebugViews) puts
//! them, with their links, into a copy of the graph of a view while it is
//! asked for, so a graph pays nothing for what is not looked at; by hand they
//! go into a graph like every other node.

use zenith_error::{ZResult, ZenithError};

use super::{
	debug_mesh::{Look, MeshPicture},
	fullscreen::{In, StepDesc, Steps, Target},
	inputs::{CameraData, LightsData},
	shadow::ShadowInfo,
};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc, pass::data,
	},
	prepare::cluster::{depth_range, grid_fits, slice_scale},
	shaders,
};

/// What the tap makes of any texture: floats that hold a depth, and the
/// numbers of 16 bits, exactly.
const TAP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;

/// What a view shows. The numbers are those of `debug_view.wesl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
	Texture = 1,
	Depth,
	Normal,
	Roughness,
	Velocity,
	EntityId,
	BouncedLight,
	Lights,
	Cascades,
	Overdraw,
	/// A picture of `debug_mesh.wesl`.
	MipLevel,
	Wireframe,
}

/// The names of the modes in a graph, and the range of the ramp of each if the
/// node names none.
const MODES: [(&str, Mode, [f32; 2]); 12] = [
	("texture", Mode::Texture, [0.0, 1.0]),
	("depth", Mode::Depth, [0.1, 50.0]),
	("normal", Mode::Normal, [0.0, 1.0]),
	("roughness", Mode::Roughness, [0.0, 1.0]),
	("velocity", Mode::Velocity, [0.0, 32.0]),
	("entity_id", Mode::EntityId, [0.0, 1.0]),
	("bounced_light", Mode::BouncedLight, [0.0, 1.0]),
	("lights", Mode::Lights, [0.0, 64.0]),
	("cascades", Mode::Cascades, [0.0, 1.0]),
	("overdraw", Mode::Overdraw, [0.0, 8.0]),
	("mip_level", Mode::MipLevel, [0.0, 1.0]),
	("wireframe", Mode::Wireframe, [0.0, 1.0]),
];

const PALETTES: [&str; 3] = ["heat", "viridis", "gray"];
const SCALES: [&str; 2] = ["linear", "log"];
const CHANNELS: [&str; 5] = ["rgb", "r", "g", "b", "a"];
const DEFAULT_WIRE: f32 = 1.0;

/// The number of the picture of the meshes in `debug_view.wesl`.
const PICTURE: f32 = 11.0;

/// The input of a texture, the way its format is read, the entry for it, and
/// whether it has one channel.
fn source(view: &wgpu::TextureView, format: wgpu::TextureFormat, samples: u32) -> (In<'_>, &'static str, bool) {
	let many = samples > 1;
	let one = format.components() == 1;
	match format.sample_type(None, None) {
		Some(wgpu::TextureSampleType::Depth) if many => (In::DepthMs(view), "fs_depth_ms", true),
		Some(wgpu::TextureSampleType::Depth) => (In::Depth(view), "fs_depth", true),
		Some(wgpu::TextureSampleType::Uint) if many => (In::UintMs(view), "fs_uint_ms", one),
		Some(wgpu::TextureSampleType::Uint) => (In::Uint(view), "fs_uint", one),
		_ if many => (In::ColorMs(view), "fs_float_ms", one),
		_ => (In::Unfiltered(view), "fs_float", one),
	}
}

/// The texture of the first of `slots` that has one.
fn first_of(ctx: &PrepareContext<'_>, slots: [&str; 2]) -> Option<(wgpu::TextureView, wgpu::TextureFormat, u32)> {
	slots.into_iter().find_map(|slot| {
		Some((
			ctx.texture(slot)?.clone(),
			ctx.texture_format(slot)?,
			ctx.texture_samples(slot)?,
		))
	})
}

/// A buffer for the shader where the graph has no grid of lights.
#[derive(Default)]
struct NoGrid(Option<wgpu::Buffer>);

fn no_grid(ctx: &mut PrepareContext<'_>) -> wgpu::Buffer {
	let device = ctx.device;
	ctx.view_state::<NoGrid>()
		.0
		.get_or_insert_with(|| {
			device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("Zenith No Lights"),
				size: 16,
				usage: wgpu::BufferUsages::STORAGE,
				mapped_at_creation: false,
			})
		})
		.clone()
}

/// `zenith.debug_tap`: a copy of a texture of the graph as it is at this place,
/// the size of the view.
#[derive(Default)]
pub struct DebugTap(Steps);

impl RenderPass for DebugTap {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.debug_tap", "Debug Tap", PassCategory::Debug)
			.input(InputDesc::read("texture", SlotKind::Color).optional())
			.input(InputDesc::read("depth", SlotKind::Depth).optional())
			.output(OutputDesc::create(
				"copy",
				SlotKind::Color,
				TextureDesc::view(TAP_FORMAT),
			))
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.0.clear();
		let Some((view, format, samples)) = first_of(ctx, ["texture", "depth"]) else {
			return PassAction::Skip;
		};
		let (input, entry, one) = source(&view, format, samples);
		let grid = no_grid(ctx);
		let made = self.0.add(
			ctx,
			&StepDesc {
				shader: shaders::DEBUG_VIEW,
				entry,
				format: TAP_FORMAT,
				inputs: &[input, In::Storage(&grid)],
				params: &[[0.0; 4], [0.0, 1.0, 1.0, f32::from(u8::from(one))]],
				additive: false,
			},
			Target::Slot("copy"),
		);
		if made { PassAction::Run } else { PassAction::Skip }
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.0.run(ctx, "debug tap")
	}
}

/// `zenith.debug_view`: see the [module](self).
pub struct DebugView {
	mode: Mode,
	palette: u8,
	log: bool,
	channel: u8,
	range: [f32; 2],
	opacity: f32,
	wire: f32,
	steps: Steps,
	meshes: MeshPicture,
}

impl Default for DebugView {
	fn default() -> Self {
		Self {
			mode: Mode::Texture,
			palette: 0,
			log: false,
			channel: 0,
			range: [0.0, 1.0],
			opacity: 1.0,
			wire: DEFAULT_WIRE,
			steps: Steps::default(),
			meshes: MeshPicture::default(),
		}
	}
}

/// The place of `name` in `names`; the first if it is not there.
fn place(names: &[&str], name: Option<&str>) -> u8 {
	let found = names.iter().position(|of| Some(*of) == name);
	found.and_then(|at| u8::try_from(at).ok()).unwrap_or(0)
}

impl DebugView {
	/// The numbers of the shader (`Params` of `debug_view.wesl`).
	#[allow(clippy::cast_precision_loss)] // sizes and counts are far below 2^24
	fn numbers(&self, ctx: &PrepareContext<'_>, mode: f32, one: bool) -> Option<[[f32; 4]; 13]> {
		let camera = ctx.data::<CameraData>("camera")?.uniform;
		let (near, far) = (camera.viewport[2], camera.viewport[3]);
		let shadow = ctx.note::<ShadowInfo>("shadow_map");
		// A grid with no room for the lights was not filled.
		let lights = ctx
			.data::<LightsData>("lights")
			.map(|lights| lights.count)
			.filter(|&count| {
				ctx.buffer("light_grid")
					.is_some_and(|grid| grid_fits(grid.size(), count))
			});
		let (width, height) = ctx.view.size();
		let flag = |on: bool| f32::from(u8::from(on));
		let mut numbers = [[0.0; 4]; 13];
		numbers[0] = [mode, f32::from(self.palette), flag(self.log), f32::from(self.channel)];
		numbers[1] = [self.range[0], self.range[1], self.opacity, flag(one)];
		numbers[2..6].copy_from_slice(&camera.inv_view_proj);
		numbers[6..10].copy_from_slice(&camera.view);
		if let Some(shadow) = shadow {
			numbers[10] = shadow.cascades.map(|cascade| cascade.params[0]);
		}
		numbers[11] = [
			shadow.map_or(0.0, |shadow| shadow.params[0]),
			lights.unwrap_or(0) as f32,
			depth_range(near, far).0,
			slice_scale(near, far),
		];
		numbers[12] = [width as f32, height as f32, 0.0, 0.0];
		Some(numbers)
	}
}

impl RenderPass for DebugView {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.debug_view", "Debug View", PassCategory::Debug)
			.input(InputDesc::write("color", SlotKind::Color))
			.input(InputDesc::read("texture", SlotKind::Color).optional())
			.input(InputDesc::read("depth", SlotKind::Depth).optional())
			.input(InputDesc::read("light_grid", SlotKind::Buffer).optional())
			.input(InputDesc::read("shadow_map", SlotKind::Depth).optional())
			.input(InputDesc::read("meshes", SlotKind::data(data::MESHES)).optional())
			.input(InputDesc::read("transparent", SlotKind::data(data::MESHES)).optional())
			.output(OutputDesc::pass_through("color", SlotKind::Color, "color"))
			.param(
				ParamDesc::enumeration("mode", &MODES.map(|(name, ..)| name), "texture").tooltip(
					"What is shown. The meshes are for overdraw, mip_level and wireframe, the depth for depth, \
					 lights and cascades, the texture for the others",
				),
			)
			.param(ParamDesc::enumeration("palette", &PALETTES, "heat").tooltip("The colors of a number"))
			.param(ParamDesc::enumeration("scale", &SCALES, "linear").tooltip("How the colors go from low to high"))
			.param(ParamDesc::float("low", 0.0).tooltip("The number the colors begin at"))
			.param(ParamDesc::float("high", 0.0).tooltip(
				"The number they end at: meters for the depth, pixels a frame for the velocity, a count for the lights \
				 and the overdraw. Not more than low: the range of the mode",
			))
			.param(ParamDesc::enumeration("channel", &CHANNELS, "rgb").tooltip("The channel of the texture to show"))
			.param(
				ParamDesc::float("opacity", 1.0)
					.range(0.0, 1.0)
					.tooltip("How much of the picture under it is covered"),
			)
			.param(
				ParamDesc::float("wire", DEFAULT_WIRE)
					.range(0.5, 8.0)
					.tooltip("The width of the edges of the wireframe in pixels"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let name = params.str("mode");
		let (_, mode, range) = MODES.into_iter().find(|(of, ..)| Some(*of) == name).unwrap_or(MODES[0]);
		self.mode = mode;
		let asked = [params.float("low").unwrap_or(0.0), params.float("high").unwrap_or(0.0)];
		self.range = if asked[1] > asked[0] { asked } else { range };
		self.palette = place(&PALETTES, params.str("palette"));
		self.log = params.str("scale") == Some("log");
		self.channel = place(&CHANNELS, params.str("channel"));
		self.opacity = params.float("opacity").unwrap_or(1.0).clamp(0.0, 1.0);
		self.wire = params.float("wire").unwrap_or(DEFAULT_WIRE).clamp(0.5, 8.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::DEBUG_VIEW).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::DEBUG_VIEW)));
		}
		self.meshes.init(ctx)
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		self.meshes.clear();
		let look = match self.mode {
			Mode::Overdraw => Some(Look::Overdraw),
			Mode::MipLevel => Some(Look::Mips),
			Mode::Wireframe => Some(Look::Wire),
			_ => None,
		};
		let (texture, mode) = if let Some(look) = look {
			let picture = self.meshes.prepare(ctx, look, self.wire);
			let mode = if look == Look::Overdraw {
				f32::from(Mode::Overdraw as u8)
			} else {
				PICTURE
			};
			(
				picture.map(|picture| (picture, wgpu::TextureFormat::Rgba16Float, 1)),
				mode,
			)
		} else {
			let slots = match self.mode {
				Mode::Depth | Mode::Lights | Mode::Cascades => ["depth", "texture"],
				_ => ["texture", "depth"],
			};
			(first_of(ctx, slots), f32::from(self.mode as u8))
		};
		let Some((view, format, samples)) = texture else {
			return PassAction::Skip;
		};
		let (input, entry, one) = source(&view, format, samples);
		let (Some(numbers), Some(target)) = (self.numbers(ctx, mode, one), ctx.texture_format("color")) else {
			return PassAction::Skip;
		};
		let grid = ctx.buffer("light_grid").cloned();
		let grid = grid.unwrap_or_else(|| no_grid(ctx));
		let made = self.steps.add(
			ctx,
			&StepDesc {
				shader: shaders::DEBUG_VIEW,
				entry,
				format: target,
				inputs: &[input, In::Storage(&grid)],
				params: &numbers,
				additive: false,
			},
			Target::Over("color"),
		);
		if made { PassAction::Run } else { PassAction::Skip }
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.meshes.exec(ctx);
		self.steps.run(ctx, "debug view")
	}
}
