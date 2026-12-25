//! `zenith.resolve`: the scene with one sample per pixel.
//!
//! The picture and the depth come from the multisampled ones the passes before
//! it drew into. The passes after it (tone mapping, the depth pyramid) read
//! these.
//!
//! The normal, the velocity and the entity id of the G-buffer (see
//! `zenith.depth_prepass`) are resolved too, if the graph links them: link the
//! output of the pre-pass to the input of the same name here, and the
//! `resolved_` output to what reads it. A pixel takes the value of its first
//! sample, nothing is averaged: a mean of two ids is the id of nothing, and a
//! mean of two packed normals is a normal that belongs to no surface.
//!
//! With the MSAA setting off there is nothing to resolve and the textures are
//! copied.

use zenith_error::{ZResult, ZenithError};

use super::{
	depth_prepass::{ENTITY_FORMAT, NORMAL_FORMAT, VELOCITY_FORMAT},
	last_frame::LastFrameData,
	occlusion::{HizBuilder, HizData},
};
use crate::{
	cache::{LayoutId, PipelineId, PipelineKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext,
		RenderPass, SlotKind, TextureDesc, pass::data,
	},
	shaders,
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// A piece of the G-buffer: the input, the output, its format, and whether it
/// is read as numbers (`Uint`) or as floats.
struct GPart {
	input: &'static str,
	output: &'static str,
	format: wgpu::TextureFormat,
	uint: bool,
}

const G_PARTS: [GPart; 3] = [
	GPart {
		input: "normal",
		output: "resolved_normal",
		format: NORMAL_FORMAT,
		uint: false,
	},
	GPart {
		input: "velocity",
		output: "resolved_velocity",
		format: VELOCITY_FORMAT,
		uint: false,
	},
	GPart {
		input: "entity_id",
		output: "resolved_entity_id",
		format: ENTITY_FORMAT,
		uint: true,
	},
];

/// What is made this frame to resolve one piece of the G-buffer: nothing for
/// a texture that is not multisampled (it is copied).
struct GWork {
	part: usize,
	resolve: Option<(PipelineId, wgpu::BindGroup)>,
}

#[derive(Default)]
pub struct Resolve {
	layout: Option<LayoutId>,
	float_layout: Option<LayoutId>,
	uint_layout: Option<LayoutId>,
	pipeline: Option<PipelineId>,
	group: Option<wgpu::BindGroup>,
	/// The samples of the textures read, this frame.
	samples: u32,
	/// Builds the pyramid of the depth for the occlusion test of the next
	/// frame.
	hiz: HizBuilder,
	pyramid: Option<HizData>,
	g_buffer: Vec<GWork>,
}

/// The layout of a multisampled texture of the G-buffer; the shader has the
/// float one at binding 0 and the uint one at binding 1.
const fn g_entry(uint: bool) -> wgpu::BindGroupLayoutEntry {
	wgpu::BindGroupLayoutEntry {
		binding: if uint { 1 } else { 0 },
		visibility: wgpu::ShaderStages::FRAGMENT,
		ty: wgpu::BindingType::Texture {
			sample_type: if uint {
				wgpu::TextureSampleType::Uint
			} else {
				wgpu::TextureSampleType::Float { filterable: false }
			},
			view_dimension: wgpu::TextureViewDimension::D2,
			multisampled: true,
		},
		count: None,
	}
}

impl RenderPass for Resolve {
	fn describe() -> PassDesc {
		let mut desc = PassDesc::new("zenith.resolve", "Resolve", PassCategory::Post)
			.input(InputDesc::read("color", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth).optional())
			.input(InputDesc::read("hiz", SlotKind::data(data::HIZ)).optional())
			// Where the picture is kept for the next frame.
			.input(InputDesc::read("last_frame", SlotKind::data(data::LAST_FRAME)).optional())
			.output(OutputDesc::create("resolved_color", SlotKind::Color, TextureDesc::HDR))
			.output(OutputDesc::create(
				"resolved_depth",
				SlotKind::Depth,
				TextureDesc::DEPTH,
			));
		for part in &G_PARTS {
			desc = desc
				.input(InputDesc::read(part.input, SlotKind::Color).optional())
				.output(OutputDesc::create(
					part.output,
					SlotKind::Color,
					TextureDesc::view(part.format).with_lazy(),
				));
		}
		desc
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.layout = Some(ctx.cache.layout(&[wgpu::BindGroupLayoutEntry {
			binding: 0,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Depth,
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled: true,
			},
			count: None,
		}]));
		self.float_layout = Some(ctx.cache.layout(&[g_entry(false)]));
		self.uint_layout = Some(ctx.cache.layout(&[g_entry(true)]));
		self.hiz.init(ctx)?;
		for name in [shaders::DEPTH_RESOLVE, shaders::GBUFFER_RESOLVE] {
			if ctx.cache.named_shader(name).is_none() {
				return Err(ZenithError::Other(format!("no shader {name}")));
			}
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.group = None;
		self.pipeline = None;
		self.g_buffer.clear();
		self.samples = ctx.texture_samples("color").unwrap_or(1);
		self.pyramid = ctx.data::<HizData>("hiz").cloned();
		if let (Some(pyramid), Some(depth)) = (self.pyramid.clone(), ctx.texture("resolved_depth").cloned()) {
			self.hiz.prepare(ctx, &pyramid, &depth);
		}
		self.prepare_g_buffer(ctx);
		if self.samples <= 1 || ctx.texture("resolved_depth").is_none() {
			return PassAction::Run;
		}
		let (Some(layout_id), Some(shader), Some(depth)) = (
			self.layout,
			ctx.cache.named_shader(shaders::DEPTH_RESOLVE),
			ctx.texture("depth").cloned(),
		) else {
			return PassAction::Run;
		};
		let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
			return PassAction::Run;
		};
		self.group = Some(ctx.bind_group(
			&layout,
			&[wgpu::BindGroupEntry {
				binding: 0,
				resource: wgpu::BindingResource::TextureView(&depth),
			}],
		));
		let key = PipelineKey {
			layouts: vec![layout_id],
			targets: Vec::new(),
			depth_stencil: Some(wgpu::DepthStencilState {
				format: DEPTH_FORMAT,
				depth_write_enabled: Some(true),
				depth_compare: Some(wgpu::CompareFunction::Always),
				stencil: wgpu::StencilState::default(),
				bias: wgpu::DepthBiasState::default(),
			}),
			..PipelineKey::new(shader, DEPTH_FORMAT)
		};
		self.pipeline = Some(ctx.cache.pipeline(&key));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let not_bound = || ZenithError::Other("resolve: a texture is not bound".into());
		let color = ctx.texture("color").ok_or_else(not_bound)?.clone();
		let resolved = ctx.texture("resolved_color").ok_or_else(not_bound)?.clone();
		if self.samples > 1 {
			drop(ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some("resolve color"),
				color_attachments: &[Some(wgpu::RenderPassColorAttachment {
					view: &color,
					resolve_target: Some(&resolved),
					depth_slice: None,
					ops: wgpu::Operations {
						load: wgpu::LoadOp::Load,
						store: wgpu::StoreOp::Discard,
					},
				})],
				depth_stencil_attachment: None,
				occlusion_query_set: None,
				timestamp_writes: None,
				multiview_mask: None,
			}));
		} else {
			ctx.encoder.copy_texture_to_texture(
				color.texture().as_image_copy(),
				resolved.texture().as_image_copy(),
				color.texture().size(),
			);
		}
		if let Some(kept) = ctx.data::<LastFrameData>("last_frame") {
			kept.keep(ctx.encoder, &resolved);
		}
		self.exec_g_buffer(ctx)?;
		let Some(resolved_depth) = ctx.texture("resolved_depth").cloned() else {
			return Ok(());
		};
		if self.samples > 1 {
			let cache = ctx.cache;
			let mut pass = ctx
				.begin_render_pass("resolve depth", &[], Some("resolved_depth"))
				.ok_or_else(not_bound)?;
			if let (Some(pipeline), Some(group)) = (self.pipeline.and_then(|id| cache.get_pipeline(id)), &self.group) {
				pass.set_pipeline(pipeline);
				pass.set_bind_group(0, group, &[]);
				pass.draw(0..3, 0..1);
			}
		} else if let Some(depth) = ctx.texture("depth").cloned() {
			ctx.encoder.copy_texture_to_texture(
				depth.texture().as_image_copy(),
				resolved_depth.texture().as_image_copy(),
				depth.texture().size(),
			);
		}
		if let Some(pyramid) = &self.pyramid {
			self.hiz.exec(ctx, pyramid);
		}
		Ok(())
	}
}

impl Resolve {
	/// Gets what resolves each linked piece of the G-buffer ready.
	fn prepare_g_buffer(&mut self, ctx: &mut PrepareContext<'_>) {
		for (index, part) in G_PARTS.iter().enumerate() {
			let (Some(source), Some(_)) = (ctx.texture(part.input).cloned(), ctx.texture(part.output)) else {
				continue;
			};
			if ctx.texture_samples(part.input).unwrap_or(1) <= 1 {
				self.g_buffer.push(GWork {
					part: index,
					resolve: None,
				});
				continue;
			}
			let layout_id = if part.uint { self.uint_layout } else { self.float_layout };
			let (Some(layout_id), Some(shader)) = (layout_id, ctx.cache.named_shader(shaders::GBUFFER_RESOLVE)) else {
				continue;
			};
			let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
				continue;
			};
			let group = ctx.bind_group(
				&layout,
				&[wgpu::BindGroupEntry {
					binding: u32::from(part.uint),
					resource: wgpu::BindingResource::TextureView(&source),
				}],
			);
			let key = PipelineKey {
				layouts: vec![layout_id],
				fragment_entry: Some(if part.uint { "fs_uint" } else { "fs_float" }),
				..PipelineKey::new(shader, part.format)
			};
			let pipeline = ctx.cache.pipeline(&key);
			self.g_buffer.push(GWork {
				part: index,
				resolve: Some((pipeline, group)),
			});
		}
	}

	/// Resolves (or copies) each linked piece of the G-buffer.
	fn exec_g_buffer(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		for work in &self.g_buffer {
			let part = &G_PARTS[work.part];
			let Some((pipeline, group)) = &work.resolve else {
				// Not multisampled: a copy.
				if let (Some(source), Some(target)) = (ctx.texture(part.input), ctx.texture(part.output)) {
					ctx.encoder.copy_texture_to_texture(
						source.texture().as_image_copy(),
						target.texture().as_image_copy(),
						source.texture().size(),
					);
				}
				continue;
			};
			let cache = ctx.cache;
			let mut pass = ctx
				.begin_render_pass("resolve g-buffer", &[(part.output, wgpu::Color::TRANSPARENT)], None)
				.ok_or_else(|| ZenithError::Other("resolve: a G-buffer texture is not bound".into()))?;
			if let Some(pipeline) = cache.get_pipeline(*pipeline) {
				pass.set_pipeline(pipeline);
				pass.set_bind_group(0, group, &[]);
				pass.draw(0..3, 0..1);
			}
		}
		Ok(())
	}
}
