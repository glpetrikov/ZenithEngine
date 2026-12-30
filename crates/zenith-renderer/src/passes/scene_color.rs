//! `zenith.scene_color`: the picture so far, for the things light goes through.
//!
//! A glass bends and blurs what is behind it, so it has to read the picture it
//! is drawn into. This node keeps a copy of it, with a chain of sizes, each a
//! blur of the one before: a rough glass looks at a small one. It works only
//! while a material with a `transmission` is in sight; without the node such a
//! material mixes with what is behind it, as one that blends does.
//!
//! What blends is drawn after the copy, by `zenith.transparent`: it makes the
//! copy once more ([`Copying`]) before a glass that such a thing is behind of.

use std::sync::Arc;

use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::{In, StepDesc, Steps, Target},
	inputs::MeshesData,
};
use crate::{
	cache::{LayoutId, PipelineId, PipelineKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext,
		RenderPass, SlotKind, pass::data,
	},
	shaders,
};

/// The smallest size is about this many pixels high.
const SMALLEST: u32 = 4;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The data `scene_color`.
#[derive(Clone, Debug)]
pub struct SceneColorData {
	/// All the sizes.
	pub texture: wgpu::TextureView,
	pub levels: u32,
	/// Makes the copy, once more too.
	pub(super) copying: Arc<Copying>,
}

/// How the picture is copied.
pub(super) struct Copying {
	/// The largest size of the copy.
	first: wgpu::TextureView,
	/// What makes the smaller ones.
	steps: Steps,
}

impl std::fmt::Debug for Copying {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Copying")
			.field("steps", &self.steps.len())
			.finish_non_exhaustive()
	}
}

impl Copying {
	/// Records the copy of the slot `color`.
	pub(super) fn run(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let Some(color) = ctx.texture("color").cloned() else {
			return Err(ZenithError::Other("scene color: the color is not bound".into()));
		};
		if color.texture().sample_count() > 1 {
			drop(ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some("scene color"),
				color_attachments: &[Some(wgpu::RenderPassColorAttachment {
					view: &color,
					resolve_target: Some(&self.first),
					depth_slice: None,
					ops: wgpu::Operations {
						load: wgpu::LoadOp::Load,
						store: wgpu::StoreOp::Store,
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
				self.first.texture().as_image_copy(),
				color.texture().size(),
			);
		}
		self.steps.run(ctx, "scene color")
	}
}

/// The copy a view keeps.
#[derive(Default)]
struct Copy(Option<Chain>);

struct Chain {
	format: wgpu::TextureFormat,
	size: (u32, u32),
	whole: wgpu::TextureView,
	levels: Vec<wgpu::TextureView>,
}

impl Chain {
	fn new(device: &wgpu::Device, format: wgpu::TextureFormat, size: (u32, u32)) -> Self {
		let count = (size.0.min(size.1) / SMALLEST).max(1).ilog2() + 1;
		let texture = device.create_texture(&wgpu::TextureDescriptor {
			label: Some("Zenith Scene Color"),
			size: wgpu::Extent3d {
				width: size.0,
				height: size.1,
				depth_or_array_layers: 1,
			},
			mip_level_count: count,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format,
			usage: wgpu::TextureUsages::RENDER_ATTACHMENT
				| wgpu::TextureUsages::TEXTURE_BINDING
				| wgpu::TextureUsages::COPY_DST,
			view_formats: &[],
		});
		let levels = (0..count).map(|level| {
			texture.create_view(&wgpu::TextureViewDescriptor {
				base_mip_level: level,
				mip_level_count: Some(1),
				..wgpu::TextureViewDescriptor::default()
			})
		});
		Self {
			format,
			size,
			levels: levels.collect(),
			// Read as an array of one: the decals share the place in the
			// shader.
			whole: texture.create_view(&wgpu::TextureViewDescriptor {
				dimension: Some(wgpu::TextureViewDimension::D2Array),
				..wgpu::TextureViewDescriptor::default()
			}),
		}
	}
}

#[derive(Default)]
pub struct SceneColor {
	/// What there is to do this frame.
	copying: Option<Arc<Copying>>,
}

impl RenderPass for SceneColor {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.scene_color", "Scene Color", PassCategory::Geometry)
			// The meshes that will read it: there is nothing to do without a glass.
			.input(InputDesc::read("meshes", SlotKind::data(data::MESHES)))
			.input(InputDesc::read("color", SlotKind::Color))
			.output(OutputDesc::data("scene_color", data::SCENE_COLOR))
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::BLOOM).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::BLOOM)));
		}
		Ok(())
	}

	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.copying = None;
		let needed = ctx.data::<MeshesData>("meshes").is_some_and(|meshes| {
			meshes.list.batches.iter().any(|batch| {
				ctx.cache
					.material(batch.material)
					.is_some_and(crate::cache::GpuMaterial::is_glass)
			})
		});
		let (true, Some(size), Some(format), Some(color)) = (
			needed,
			ctx.texture_size("color"),
			ctx.texture_format("color"),
			ctx.texture("color"),
		) else {
			return PassAction::Skip;
		};
		// The target of the view itself (a graph with no HDR picture) cannot be
		// copied.
		let usage = color.texture().usage();
		if ctx.texture_samples("color") == Some(1) && !usage.contains(wgpu::TextureUsages::COPY_SRC) {
			return PassAction::Skip;
		}
		let device = ctx.device;
		let kept = &mut ctx.view_state::<Copy>().0;
		let chain = match kept {
			Some(chain) if chain.format == format && chain.size == size => chain,
			_ => kept.insert(Chain::new(device, format, size)),
		};
		let (whole, levels) = (chain.whole.clone(), chain.levels.clone());
		let mut steps = Steps::default();
		for (level, pair) in levels.windows(2).enumerate() {
			let texel = |side: u32| 1.0 / (side >> level).max(1) as f32;
			let step = StepDesc {
				shader: shaders::BLOOM,
				entry: "down",
				format,
				inputs: &[In::Color(&pair[0])],
				params: &[[0.0; 4], [texel(size.0), texel(size.1), 0.0, 0.0]],
				additive: false,
			};
			if !steps.add(ctx, &step, Target::View(pair[1].clone(), false)) {
				return PassAction::Skip;
			}
		}
		let Some(first) = levels.first().cloned() else {
			return PassAction::Skip;
		};
		let copying = Arc::new(Copying { first, steps });
		self.copying = Some(Arc::clone(&copying));
		let count = u32::try_from(levels.len()).unwrap_or(1);
		ctx.set_data(
			"scene_color",
			SceneColorData {
				texture: whole,
				levels: count,
				copying,
			},
		);
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.copying.as_ref().map_or(Ok(()), |copying| copying.run(ctx))
	}
}

/// The depth a view keeps for its glass.
#[derive(Default)]
struct Kept(Option<(u32, (u32, u32), wgpu::TextureView)>);

/// A copy of the depth of the scene that the glass writes into.
///
/// Of a bottle the near side has to stay, whatever the order of its triangles,
/// and the passes after it should see the depth without the glass, as with all
/// that blends.
#[derive(Default)]
pub struct GlassDepth {
	view: Option<wgpu::TextureView>,
	/// What fills a multisampled one, which cannot be copied.
	fill: Option<(PipelineId, wgpu::BindGroup)>,
	layout: Option<LayoutId>,
}

impl GlassDepth {
	pub fn init(&mut self, ctx: &mut InitContext<'_>) {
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
	}

	pub fn clear(&mut self) {
		self.view = None;
		self.fill = None;
	}

	/// The copy, if there is one this frame.
	pub const fn view(&self) -> Option<&wgpu::TextureView> {
		self.view.as_ref()
	}

	/// Gets a copy of the slot `depth` ready. `false`: there is none.
	pub fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> bool {
		let (Some(size), Some(samples), Some(depth)) = (
			ctx.texture_size("depth"),
			ctx.texture_samples("depth"),
			ctx.texture("depth").cloned(),
		) else {
			return false;
		};
		if samples > 1 {
			let shader = ctx.cache.named_shader(shaders::DEPTH_RESOLVE);
			let (Some(shader), Some(layout_id)) = (shader, self.layout) else {
				return false;
			};
			let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
				return false;
			};
			let group = ctx.bind_group(
				&layout,
				&[wgpu::BindGroupEntry {
					binding: 0,
					resource: wgpu::BindingResource::TextureView(&depth),
				}],
			);
			let key = PipelineKey {
				layouts: vec![layout_id],
				fragment_entry: Some("fs_same"),
				targets: Vec::new(),
				depth_stencil: Some(wgpu::DepthStencilState {
					format: DEPTH_FORMAT,
					depth_write_enabled: Some(true),
					depth_compare: Some(wgpu::CompareFunction::Always),
					stencil: wgpu::StencilState::default(),
					bias: wgpu::DepthBiasState::default(),
				}),
				multisample: wgpu::MultisampleState {
					count: samples,
					..wgpu::MultisampleState::default()
				},
				..PipelineKey::new(shader, DEPTH_FORMAT)
			};
			self.fill = Some((ctx.cache.pipeline(&key), group));
		}
		let device = ctx.device;
		let kept = &mut ctx.view_state::<Kept>().0;
		let view = match kept {
			Some((count, of, view)) if *count == samples && *of == size => view.clone(),
			_ => {
				let texture = device.create_texture(&wgpu::TextureDescriptor {
					label: Some("Zenith Glass Depth"),
					size: wgpu::Extent3d {
						width: size.0,
						height: size.1,
						depth_or_array_layers: 1,
					},
					mip_level_count: 1,
					sample_count: samples,
					dimension: wgpu::TextureDimension::D2,
					format: DEPTH_FORMAT,
					usage: if samples > 1 {
						wgpu::TextureUsages::RENDER_ATTACHMENT
					} else {
						wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST
					},
					view_formats: &[],
				});
				let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
				*kept = Some((samples, size, view.clone()));
				view
			}
		};
		self.view = Some(view);
		true
	}

	/// It as an attachment that is loaded or cleared.
	pub const fn attachment(
		view: &wgpu::TextureView,
		load: wgpu::LoadOp<f32>,
	) -> wgpu::RenderPassDepthStencilAttachment<'_> {
		wgpu::RenderPassDepthStencilAttachment {
			view,
			depth_ops: Some(wgpu::Operations {
				load,
				store: wgpu::StoreOp::Store,
			}),
			stencil_ops: None,
		}
	}

	/// Records the copy.
	pub fn exec(&self, ctx: &mut ExecContext<'_>) {
		let (Some(view), Some(depth)) = (&self.view, ctx.texture("depth")) else {
			return;
		};
		let Some((pipeline, group)) = &self.fill else {
			ctx.encoder.copy_texture_to_texture(
				depth.texture().as_image_copy(),
				view.texture().as_image_copy(),
				depth.texture().size(),
			);
			return;
		};
		let pipeline = ctx.cache.get_pipeline(*pipeline);
		let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("glass depth"),
			color_attachments: &[],
			depth_stencil_attachment: Some(Self::attachment(view, wgpu::LoadOp::Clear(crate::depth::CLEAR))),
			occlusion_query_set: None,
			timestamp_writes: None,
			multiview_mask: None,
		});
		if let Some(pipeline) = pipeline {
			pass.set_pipeline(pipeline);
			pass.set_bind_group(0, group, &[]);
			pass.draw(0..3, 0..1);
		}
	}
}
