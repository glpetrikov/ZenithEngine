//! `zenith.lens_flare`: what the sun does between the lenses of a camera.
//!
//! Polygons in the shape of the aperture, red rings, pieces of a rainbow and a
//! glow, along the line from the sun through the middle of the picture.
//!
//! `zenith.bloom` has ghosts as well, copies of what is bright in the picture.
//! These here are made of the sun alone, so they have a clean shape and do not
//! come from a lamp or a white wall. They are as bright as the sun is: 1 in the
//! list below is white paper in its light.
//!
//! They fade when something is before the sun: the vertex shader looks at the
//! depth in a small disc around it. The same disc makes them fade when the sun
//! leaves the picture, as what is beyond the edge is not known.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;
use zenith_error::{ZResult, ZenithError};

use super::{
	auto_exposure::{ExposureData, buffer_of_one},
	inputs::{CameraData, LightsData},
};
use crate::{
	cache::{LayoutId, PipelineId, PipelineKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, pass::data,
	},
	prepare::{CameraUniform, LightsUniform},
	shaders,
};

const POLYGON: f32 = 0.0;
const RING: f32 = 1.0;
const RAINBOW: f32 = 2.0;
const GLOW: f32 = 3.0;

/// A shape of the flare, see `Element` in `lens_flare.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Element {
	place: [f32; 4],
	color: [f32; 4],
	shape: [f32; 3],
}

impl Element {
	const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
		array_stride: size_of::<Self>() as wgpu::BufferAddress,
		step_mode: wgpu::VertexStepMode::Instance,
		attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x3],
	};
}

const fn polygon(along: f32, radius: f32, color: [f32; 3], rim: f32, soft: f32) -> Element {
	let [r, g, b] = color;
	Element {
		place: [along, 0.0, radius, POLYGON],
		color: [r, g, b, 0.03],
		shape: [rim, soft, 0.0],
	}
}

const fn ring(along: f32, radius: f32, color: [f32; 3], width: f32, turn: f32) -> Element {
	let [r, g, b] = color;
	Element {
		place: [along, 0.0, radius, RING],
		color: [r, g, b, 0.004],
		shape: [0.0, width, turn],
	}
}

/// `ends`: half of how long it is, as an angle; `turn`: which part of the
/// circle, from the way away from the sun.
const fn rainbow(along: f32, aside: f32, radius: f32, bright: f32, ends: f32, width: f32, turn: f32) -> Element {
	Element {
		place: [along, aside, radius, RAINBOW],
		color: [bright, bright, bright, 0.0],
		shape: [ends, width, turn],
	}
}

/// The flare, from the sun on.
const ELEMENTS: [Element; 16] = [
	Element {
		place: [0.0, 0.0, 0.6, GLOW],
		color: [1.5, 0.75, 0.22, 0.0],
		shape: [0.0; 3],
	},
	polygon(0.38, 0.022, [0.8, 0.3, 0.03], 0.3, 0.12),
	polygon(0.56, 0.05, [0.5, 0.29, 0.03], 0.45, 0.08),
	polygon(0.7, 0.03, [0.7, 0.23, 0.02], 0.4, 0.1),
	polygon(0.88, 0.014, [1.0, 0.6, 0.08], 0.2, 0.2),
	polygon(1.16, 0.036, [0.6, 0.36, 0.03], 0.4, 0.1),
	polygon(1.3, 0.07, [0.42, 0.17, 0.015], 0.55, 0.06),
	polygon(1.46, 0.024, [0.55, 0.42, 0.06], 0.3, 0.12),
	polygon(1.64, 0.105, [0.36, 0.12, 0.012], 0.6, 0.05),
	polygon(2.05, 0.27, [0.32, 0.022, 0.01], 0.5, 0.04),
	ring(1.12, 0.52, [0.42, 0.026, 0.014], 0.014, 0.4),
	ring(1.75, 0.19, [0.38, 0.03, 0.015], 0.03, 2.1),
	rainbow(0.45, 0.0, 0.2, 0.4, 0.45, 0.13, 0.5),
	rainbow(1.2, 0.0, 0.3, 0.36, 0.3, 0.1, -0.6),
	rainbow(1.85, 0.0, 0.36, 0.4, 0.35, 0.1, 0.25),
	rainbow(2.0, 0.0, 0.16, 0.34, 0.5, 0.16, 2.6),
];

/// `Look` of the shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct LookUniform {
	view: [f32; 4],
	lens: [f32; 4],
}

/// What is drawn this frame.
struct Draw {
	pipeline: PipelineId,
	group: wgpu::BindGroup,
	elements: wgpu::Buffer,
	count: u32,
}

pub struct LensFlare {
	intensity: f32,
	ghosts: f32,
	rings: f32,
	rainbows: f32,
	glow: f32,
	blades: u32,
	rotation: f32,
	size: f32,
	fade: f32,
	layout: Option<LayoutId>,
	/// An exposure of 1, for a picture that is not exposed yet.
	one: Option<wgpu::Buffer>,
	draw: Option<Draw>,
}

impl Default for LensFlare {
	fn default() -> Self {
		Self {
			intensity: 1.0,
			ghosts: 1.0,
			rings: 1.0,
			rainbows: 1.0,
			glow: 1.0,
			blades: 7,
			rotation: 0.0,
			size: 1.0,
			fade: 0.02,
			layout: None,
			one: None,
			draw: None,
		}
	}
}

impl LensFlare {
	/// The shapes there are to draw, as bright as the parameters say.
	fn elements(&self) -> Vec<Element> {
		let strengths = [self.ghosts, self.rings, self.rainbows, self.glow];
		ELEMENTS
			.into_iter()
			.filter_map(|mut element| {
				let kinds = [POLYGON, RING, RAINBOW, GLOW];
				let at = kinds.iter().position(|kind| (element.place[3] - kind).abs() < 0.5)?;
				let strength = strengths[at];
				for color in &mut element.color[..3] {
					*color *= strength;
				}
				(strength > 0.0).then_some(element)
			})
			.collect()
	}
}

/// Whether some of the disc around the sun is in the picture; `radius` is a
/// share of the height.
fn is_in_sight(view_proj: &Mat4, to_sun: Vec3, aspect: f32, radius: f32) -> bool {
	let [x, y, _, w] = (*view_proj * to_sun.extend(0.0)).to_array();
	// Ndc is two heights high; a hair more for the jitter.
	let edge = 2.0f32.mul_add(radius, 1.01);
	w > 1.0e-4 && (y / w).abs() < edge && (x / w).abs() < 2.0f32.mul_add(radius / aspect, 1.01)
}

impl RenderPass for LensFlare {
	fn describe() -> PassDesc {
		let share =
			|name: &'static str, tooltip: &'static str| ParamDesc::float(name, 1.0).range(0.0, 8.0).tooltip(tooltip);
		PassDesc::new("zenith.lens_flare", "Lens Flare", PassCategory::Post)
			.input(InputDesc::write("hdr", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			// For a picture that is exposed already (after `zenith.local_exposure`): what
			// it was exposed with.
			.input(InputDesc::read("exposure", SlotKind::data(data::EXPOSURE)).optional())
			.output(OutputDesc::pass_through("hdr", SlotKind::Color, "hdr"))
			.param(share("intensity", "How bright all of it is; 0 is off"))
			.param(share("ghosts", "How bright the polygons are"))
			.param(share("rings", "How bright the two red rings are"))
			.param(share("rainbows", "How bright the pieces of a rainbow are"))
			.param(share("glow", "How bright the glow around the sun is"))
			.param(
				ParamDesc::int("blades", 7)
					.range(3.0, 16.0)
					.tooltip("The blades of the aperture: the polygons have as many sides"),
			)
			.param(
				ParamDesc::float("rotation", 0.0)
					.range(-180.0, 180.0)
					.tooltip("Turns the polygons, in degrees"),
			)
			.param(
				ParamDesc::float("size", 1.0)
					.range(0.1, 4.0)
					.tooltip("How large the shapes are"),
			)
			.param(
				ParamDesc::float("fade", 0.02)
					.range(0.001, 0.2)
					.tooltip("How softly it goes out behind an edge: the size of the sun, as a share of the height"),
			)
	}

	#[allow(clippy::cast_possible_truncation)] // set by hand, small
	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let share = |name: &str| params.float(name).unwrap_or(1.0).max(0.0);
		self.intensity = share("intensity");
		self.ghosts = share("ghosts");
		self.rings = share("rings");
		self.rainbows = share("rainbows");
		self.glow = share("glow");
		self.blades = u32::try_from(params.int("blades").unwrap_or(7))
			.unwrap_or(3)
			.clamp(3, 16);
		self.rotation = params.float("rotation").unwrap_or(0.0);
		self.size = params.float("size").unwrap_or(1.0).clamp(0.01, 8.0);
		self.fade = params.float("fade").unwrap_or(0.02).clamp(0.001, 0.2);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let buffer = |binding, visibility, ty, size: usize| wgpu::BindGroupLayoutEntry {
			binding,
			visibility,
			ty: wgpu::BindingType::Buffer {
				ty,
				has_dynamic_offset: false,
				min_binding_size: wgpu::BufferSize::new(size as u64),
			},
			count: None,
		};
		let (vertex, uniform) = (wgpu::ShaderStages::VERTEX, wgpu::BufferBindingType::Uniform);
		self.layout = Some(ctx.cache.layout(&[
			buffer(0, vertex, uniform, size_of::<CameraUniform>()),
			buffer(1, vertex, uniform, size_of::<LightsUniform>()),
			buffer(
				2,
				wgpu::ShaderStages::VERTEX_FRAGMENT,
				uniform,
				size_of::<LookUniform>(),
			),
			wgpu::BindGroupLayoutEntry {
				binding: 3,
				visibility: vertex,
				ty: wgpu::BindingType::Texture {
					sample_type: wgpu::TextureSampleType::Depth,
					view_dimension: wgpu::TextureViewDimension::D2,
					multisampled: false,
				},
				count: None,
			},
			buffer(
				4,
				wgpu::ShaderStages::FRAGMENT,
				wgpu::BufferBindingType::Storage { read_only: true },
				16,
			),
		]));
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
			pass.draw(0..4, 0..draw.count);
		}
		Ok(())
	}
}

impl LensFlare {
	/// `None`: there is nothing to draw, the sun is not in the picture.
	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	fn make_draw(&mut self, ctx: &mut PrepareContext<'_>) -> Option<Draw> {
		let elements = self.elements();
		if self.intensity <= 0.0 || elements.is_empty() {
			return None;
		}
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let lights = ctx.data::<LightsData>("lights").cloned()?;
		let suns = &lights.uniform.directional[..lights.uniform.counts[0] as usize];
		// The one that casts the shadow, or the first.
		let sun = suns.iter().position(|light| light.color[3] > 0.5).unwrap_or(0);
		let to_sun = -Vec3::from_slice(&suns.get(sun)?.direction[..3]);
		let (width, height) = ctx.texture_size("hdr")?;
		let (width, height) = (width as f32, height as f32);
		let view_proj = Mat4::from_cols_array_2d(&camera.uniform.view_proj);
		if !is_in_sight(&view_proj, to_sun, width / height, self.fade) {
			return None;
		}
		let format = ctx.texture_format("hdr")?;
		let depth = ctx.texture("depth").cloned()?;
		let measured = ctx.data::<ExposureData>("exposure").map(|exposure| exposure.0.clone());
		let device = ctx.device;
		let exposure = measured.unwrap_or_else(|| self.one.get_or_insert_with(|| buffer_of_one(device)).clone());
		let look = LookUniform {
			view: [width, height, sun as f32, self.fade],
			lens: [
				self.blades as f32,
				self.rotation.to_radians(),
				self.size,
				self.intensity,
			],
		};
		// New ones every frame: the views of a frame are submitted together.
		let look = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Lens Flare Look"),
			contents: bytemuck::bytes_of(&look),
			usage: wgpu::BufferUsages::UNIFORM,
		});
		let count = u32::try_from(elements.len()).unwrap_or(0);
		let elements = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Lens Flare"),
			contents: bytemuck::cast_slice(&elements),
			usage: wgpu::BufferUsages::VERTEX,
		});
		let layout_id = self.layout?;
		let layout = ctx.cache.get_layout(layout_id).cloned()?;
		let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
		let group = ctx.bind_group(
			&layout,
			&[
				entry(0, camera.buffer.as_entire_binding()),
				entry(1, lights.buffer.as_entire_binding()),
				entry(2, look.as_entire_binding()),
				entry(3, wgpu::BindingResource::TextureView(&depth)),
				entry(4, exposure.as_entire_binding()),
			],
		);
		let shader = ctx.cache.named_shader(shaders::LENS_FLARE)?;
		let add = wgpu::BlendComponent {
			src_factor: wgpu::BlendFactor::One,
			dst_factor: wgpu::BlendFactor::One,
			operation: wgpu::BlendOperation::Add,
		};
		let pipeline = ctx.cache.pipeline(&PipelineKey {
			layouts: vec![layout_id],
			vertex_buffers: vec![Element::LAYOUT],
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
		});
		Some(Draw {
			pipeline,
			group,
			elements,
			count,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_strength_of_zero_leaves_its_shapes_out() {
		let count = |flare: &LensFlare| flare.elements().len();
		let all = LensFlare::default();
		assert_eq!(count(&all), ELEMENTS.len());
		let no_rings = LensFlare {
			rings: 0.0,
			..LensFlare::default()
		};
		assert_eq!(count(&no_rings), ELEMENTS.len() - 2);
		let nothing = LensFlare {
			ghosts: 0.0,
			rings: 0.0,
			rainbows: 0.0,
			glow: 0.0,
			..LensFlare::default()
		};
		assert_eq!(count(&nothing), 0);
	}

	#[test]
	fn the_sun_is_in_sight_only_before_the_camera_and_in_the_picture() {
		let proj = crate::components::Projection::Perspective {
			fov_y: 1.0,
			near: 0.1,
			far: 1000.0,
		};
		let proj = proj.reversed_matrix((200, 100));
		let sees = |x: f32, y: f32, z: f32| is_in_sight(&proj, Vec3::new(x, y, z).normalize(), 2.0, 0.02);
		assert!(sees(0.0, 0.0, -1.0));
		assert!(!sees(0.0, 0.0, 1.0), "behind the camera");
		let edge = 0.5f32.tan();
		assert!(sees(0.0, edge * 1.02, -1.0), "half of its disc");
		assert!(!sees(0.0, edge * 1.1, -1.0));
		assert!(sees(edge * 1.9, 0.0, -1.0), "the picture is twice as wide");
		assert!(!sees(edge * 2.1, 0.0, -1.0));
	}
}
