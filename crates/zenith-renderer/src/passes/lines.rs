//! The line renderer, and `zenith.lines`, which draws those of
//! [`DebugDraw`].
//!
//! A pass that draws lines keeps a [`LineRenderer`] and fills a [`LineSet`] in
//! `prepare`: the passes of the editor do ([`super::editor`]), and
//! `zenith.lines` for everybody else. The lines are one buffer and at most two
//! draws: those that things hide, then those on top.
//!
//! They come after the temporal anti-aliasing and the depth of field, which
//! would blur them: a line smooths its own edges, and does not have the jitter
//! of the camera.

use bytemuck::{Pod, Zeroable};
use glam::DVec3;
use wgpu::util::DeviceExt;
use zenith_error::{ZResult, ZenithError};

use super::inputs::CameraData;
use crate::{
	cache::{LayoutId, PipelineId, PipelineKey},
	debug_draw::DebugDraw,
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext,
		RenderPass, SlotKind,
	},
	prepare::PreparedViews,
	shaders,
	targets::DisplayScale,
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// A line, relative to the camera. The vertex shader makes a strip of it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct LineInstance {
	pub from: [f32; 3],
	pub to: [f32; 3],
	pub color: [f32; 4],
	/// In pixels of the target.
	pub width: f32,
	/// 1: a surface in the plane of the line hides it (the grid under a floor),
	/// 0: it does not.
	pub sunk: f32,
}

impl LineInstance {
	const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
		array_stride: size_of::<Self>() as wgpu::BufferAddress,
		step_mode: wgpu::VertexStepMode::Instance,
		attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32, 4 => Float32],
	};
}

/// The lines a pass draws in a frame of a view.
#[derive(Debug, Default)]
pub(crate) struct LineSet {
	/// Where the camera is.
	pub camera: DVec3,
	/// Those that are hidden by what is in front of them.
	pub hidden: Vec<LineInstance>,
	/// Those that are not.
	pub on_top: Vec<LineInstance>,
}

impl LineSet {
	/// Adds a line, `width` pixels wide on a screen at 100 percent.
	pub fn push(&mut self, from: DVec3, to: DVec3, color: [f32; 4], width: f32, on_top: bool) {
		let line = LineInstance {
			from: (from - self.camera).as_vec3().to_array(),
			to: (to - self.camera).as_vec3().to_array(),
			color,
			width,
			sunk: 0.0,
		};
		if on_top {
			self.on_top.push(line);
		} else {
			self.hidden.push(line);
		}
	}
}

/// Draws lines over the slot `color` with the slot `depth` (see
/// [`description`]).
#[derive(Default)]
pub(crate) struct LineRenderer {
	layout: Option<LayoutId>,
	camera_group: Option<wgpu::BindGroup>,
	buffer: Option<wgpu::Buffer>,
	/// The pipeline and the lines of the buffer of each draw.
	draws: Vec<(PipelineId, std::ops::Range<u32>)>,
}

impl LineRenderer {
	pub fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.layout = Some(ctx.cache.layout(&[wgpu::BindGroupLayoutEntry {
			binding: 0,
			visibility: wgpu::ShaderStages::VERTEX,
			ty: wgpu::BindingType::Buffer {
				ty: wgpu::BufferBindingType::Uniform,
				has_dynamic_offset: false,
				min_binding_size: wgpu::BufferSize::new(size_of::<crate::prepare::CameraUniform>() as u64),
			},
			count: None,
		}]));
		if ctx.cache.named_shader(shaders::LINES).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::LINES)));
		}
		Ok(())
	}

	/// Gets ready to draw the lines `fill` puts in. `Skip`: there are none.
	pub fn prepare(
		&mut self,
		ctx: &mut PrepareContext<'_>,
		fill: impl FnOnce(&PrepareContext<'_>, &mut LineSet),
	) -> PassAction {
		self.camera_group = None;
		self.buffer = None;
		self.draws.clear();
		let position = ctx
			.world
			.get_resource::<PreparedViews>()
			.and_then(|views| views.get(ctx.view.key))
			.map(|view| view.position);
		let (Some(camera), Some(layout_id), Some(shader), Some(format), Some(position)) = (
			ctx.data::<CameraData>("camera").cloned(),
			self.layout,
			ctx.cache.named_shader(shaders::LINES),
			ctx.texture_format("color"),
			position,
		) else {
			return PassAction::Skip;
		};
		let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
			return PassAction::Skip;
		};
		let mut set = LineSet {
			camera: position,
			..LineSet::default()
		};
		fill(ctx, &mut set);
		let first_on_top = count(set.hidden.len());
		let mut lines = set.hidden;
		lines.append(&mut set.on_top);
		if lines.is_empty() {
			return PassAction::Skip;
		}
		let display = ctx
			.world
			.get_resource::<DisplayScale>()
			.map_or(1.0, |scale| scale.0.clamp(0.25, 8.0));
		for line in &mut lines {
			line.width *= display;
		}
		// A new buffer every frame: the views of a frame are recorded one
		// after the other and submitted together, so one that is written
		// again would show the last view's lines in all of them.
		self.buffer = Some(ctx.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Lines"),
			contents: bytemuck::cast_slice(&lines),
			usage: wgpu::BufferUsages::VERTEX,
		}));
		self.camera_group = Some(ctx.bind_group(
			&layout,
			&[wgpu::BindGroupEntry {
				binding: 0,
				resource: camera.buffer.as_entire_binding(),
			}],
		));
		let samples = ctx.texture_samples("color").unwrap_or(1);
		for (range, compare) in [
			(0..first_on_top, crate::depth::COMPARE),
			(first_on_top..count(lines.len()), wgpu::CompareFunction::Always),
		] {
			if range.is_empty() {
				continue;
			}
			let key = PipelineKey {
				layouts: vec![layout_id],
				vertex_buffers: vec![LineInstance::LAYOUT],
				targets: vec![Some(wgpu::ColorTargetState {
					format,
					blend: Some(wgpu::BlendState::ALPHA_BLENDING),
					write_mask: wgpu::ColorWrites::ALL,
				})],
				depth_stencil: Some(wgpu::DepthStencilState {
					format: DEPTH_FORMAT,
					depth_write_enabled: Some(false),
					depth_compare: Some(compare),
					stencil: wgpu::StencilState::default(),
					bias: wgpu::DepthBiasState::default(),
				}),
				primitive: wgpu::PrimitiveState {
					topology: wgpu::PrimitiveTopology::TriangleStrip,
					..wgpu::PrimitiveState::default()
				},
				multisample: wgpu::MultisampleState {
					count: samples,
					..wgpu::MultisampleState::default()
				},
				..PipelineKey::new(shader, format)
			};
			self.draws.push((ctx.cache.pipeline(&key), range));
		}
		PassAction::Run
	}

	pub fn exec(&self, ctx: &mut ExecContext<'_>, label: &str) -> ZResult<()> {
		let cache = ctx.cache;
		let mut pass = ctx
			.begin_render_pass(label, &[("color", wgpu::Color::BLACK)], Some("depth"))
			.ok_or_else(|| ZenithError::Other(format!("{label}: the color or the depth is not bound")))?;
		let (Some(group), Some(buffer)) = (&self.camera_group, &self.buffer) else {
			return Ok(());
		};
		pass.set_bind_group(0, group, &[]);
		pass.set_vertex_buffer(0, buffer.slice(..));
		for (pipeline, lines) in &self.draws {
			if let Some(pipeline) = cache.get_pipeline(*pipeline) {
				pass.set_pipeline(pipeline);
				pass.draw(0..4, lines.clone());
			}
		}
		Ok(())
	}
}

fn count(lines: usize) -> u32 {
	u32::try_from(lines).unwrap_or(u32::MAX)
}

/// A pass that draws lines over `color`.
pub(crate) fn description(name: &'static str, display: &'static str) -> PassDesc {
	PassDesc::new(name, display, PassCategory::Debug)
		.input(InputDesc::write("color", SlotKind::Color))
		.input(InputDesc::write("depth", SlotKind::Depth))
		.output(OutputDesc::pass_through("color", SlotKind::Color, "color"))
		.output(OutputDesc::pass_through("depth", SlotKind::Depth, "depth"))
}

/// `zenith.lines`: the lines of [`DebugDraw`].
#[derive(Default)]
pub struct Lines(LineRenderer);

impl RenderPass for Lines {
	fn describe() -> PassDesc {
		description("zenith.lines", "Lines")
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.0.init(ctx)
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		if ctx.world.get_resource::<DebugDraw>().is_none_or(DebugDraw::is_empty) {
			return PassAction::Skip;
		}
		self.0.prepare(ctx, |ctx, set| {
			for line in ctx.world.get_resource::<DebugDraw>().map_or(&[][..], DebugDraw::lines) {
				let stroke = line.stroke;
				set.push(line.from, line.to, stroke.color, stroke.width, stroke.on_top);
			}
		})
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.0.exec(ctx, "lines")
	}
}
