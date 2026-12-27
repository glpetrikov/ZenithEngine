//! What the screen-space passes share: a pass is a list of [`Steps`], each one
//! a triangle over a texture with its own pipeline, bind group and numbers.
//!
//! Group 0 of every such shader is the same shape: binding 0 is the numbers
//! ([`PARAMS`] `vec4`s), binding 1 a linear clamping sampler, and from binding
//! 2 on the inputs in the order they are given.

use zenith_error::ZResult;

use crate::{
	cache::{PipelineId, PipelineKey, SamplerKey},
	graph::{ExecContext, PrepareContext},
};

/// The `vec4`s of numbers a step has.
pub const PARAMS: usize = 16;
const PARAMS_BYTES: u64 = (PARAMS * 16) as u64;

/// What a step reads.
#[derive(Clone, Copy)]
pub enum In<'a> {
	/// A color texture that can be filtered.
	Color(&'a wgpu::TextureView),
	/// The same with layers.
	ColorArray(&'a wgpu::TextureView),
	/// A texture of floats that is only read with `textureLoad`: a color
	/// texture that cannot be filtered, or a depth texture as
	/// `texture_2d<f32>`.
	Unfiltered(&'a wgpu::TextureView),
	/// A depth texture (read with `textureLoad`).
	Depth(&'a wgpu::TextureView),
	/// A multisampled depth texture.
	DepthMs(&'a wgpu::TextureView),
	/// A multisampled color texture.
	ColorMs(&'a wgpu::TextureView),
	/// A texture of whole numbers.
	Uint(&'a wgpu::TextureView),
	/// The same multisampled.
	UintMs(&'a wgpu::TextureView),
	/// A 3D color texture that can be filtered.
	Volume(&'a wgpu::TextureView),
	/// A storage buffer that is only read.
	Storage(&'a wgpu::Buffer),
	/// A uniform buffer.
	Uniform(&'a wgpu::Buffer),
}

/// Where a step draws.
pub enum Target {
	/// A color output of the node.
	Slot(&'static str),
	/// The same, but the step goes over what is in it: the color of the shader
	/// is multiplied by its alpha already.
	Over(&'static str),
	/// The depth output of the node: the shader gives a `frag_depth` and no
	/// color.
	Depth(&'static str),
	/// A texture of the pass itself; `true`: it is cleared first.
	View(wgpu::TextureView, bool),
}

struct Step {
	pipeline: PipelineId,
	group: wgpu::BindGroup,
	target: Target,
}

/// The parameter buffers of the steps of a view.
#[derive(Default)]
struct StepBuffers(Vec<wgpu::Buffer>);

/// How a step is made.
pub struct StepDesc<'a> {
	/// The name of the shader, its vertex entry is `vs_main`.
	pub shader: &'static str,
	pub entry: &'static str,
	/// The format of the target.
	pub format: wgpu::TextureFormat,
	pub inputs: &'a [In<'a>],
	/// At most [`PARAMS`].
	pub params: &'a [[f32; 4]],
	/// Add to what is in the target.
	pub additive: bool,
}

/// The steps of one frame of one view.
#[derive(Default)]
pub struct Steps(Vec<Step>);

impl Steps {
	pub fn clear(&mut self) {
		self.0.clear();
	}

	/// How many there are.
	pub const fn len(&self) -> usize {
		self.0.len()
	}

	pub const fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	/// Adds a step. `false`: its shader is not there.
	pub fn add(&mut self, ctx: &mut PrepareContext<'_>, desc: &StepDesc<'_>, target: Target) -> bool {
		let Some(shader) = ctx.cache.named_shader(desc.shader) else {
			return false;
		};
		let buffer_type = |ty| wgpu::BindingType::Buffer {
			ty,
			has_dynamic_offset: false,
			min_binding_size: None,
		};
		let texture = |sample_type, multisampled| wgpu::BindingType::Texture {
			sample_type,
			view_dimension: wgpu::TextureViewDimension::D2,
			multisampled,
		};
		let entry = |binding: usize, ty| wgpu::BindGroupLayoutEntry {
			binding: u32::try_from(binding).unwrap_or(u32::MAX),
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty,
			count: None,
		};
		let mut layout = vec![
			entry(0, buffer_type(wgpu::BufferBindingType::Uniform)),
			entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
		];
		for (i, input) in desc.inputs.iter().enumerate() {
			let ty = match input {
				In::Color(_) => texture(wgpu::TextureSampleType::Float { filterable: true }, false),
				In::ColorArray(_) => wgpu::BindingType::Texture {
					sample_type: wgpu::TextureSampleType::Float { filterable: true },
					view_dimension: wgpu::TextureViewDimension::D2Array,
					multisampled: false,
				},
				In::Unfiltered(_) => texture(wgpu::TextureSampleType::Float { filterable: false }, false),
				In::Depth(_) => texture(wgpu::TextureSampleType::Depth, false),
				In::DepthMs(_) => texture(wgpu::TextureSampleType::Depth, true),
				In::ColorMs(_) => texture(wgpu::TextureSampleType::Float { filterable: false }, true),
				In::Uint(_) => texture(wgpu::TextureSampleType::Uint, false),
				In::UintMs(_) => texture(wgpu::TextureSampleType::Uint, true),
				In::Volume(_) => wgpu::BindingType::Texture {
					sample_type: wgpu::TextureSampleType::Float { filterable: true },
					view_dimension: wgpu::TextureViewDimension::D3,
					multisampled: false,
				},
				In::Storage(_) => buffer_type(wgpu::BufferBindingType::Storage { read_only: true }),
				In::Uniform(_) => buffer_type(wgpu::BufferBindingType::Uniform),
			};
			layout.push(entry(i + 2, ty));
		}
		let layout_id = ctx.cache.layout(&layout);
		let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
			return false;
		};

		let index = self.0.len();
		let device = ctx.device;
		let queue = ctx.queue;
		let buffers = &mut ctx.view_state::<StepBuffers>().0;
		while buffers.len() <= index {
			buffers.push(device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("Zenith Post Parameters"),
				size: PARAMS_BYTES,
				usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			}));
		}
		let buffer = buffers[index].clone();
		let mut numbers = [[0.0_f32; 4]; PARAMS];
		for (to, from) in numbers.iter_mut().zip(desc.params) {
			*to = *from;
		}
		queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&numbers));

		let sampler = ctx.cache.sampler(&SamplerKey::LINEAR_CLAMP);
		let mut entries = vec![
			wgpu::BindGroupEntry {
				binding: 0,
				resource: buffer.as_entire_binding(),
			},
			wgpu::BindGroupEntry {
				binding: 1,
				resource: wgpu::BindingResource::Sampler(&sampler),
			},
		];
		for (i, input) in desc.inputs.iter().enumerate() {
			entries.push(wgpu::BindGroupEntry {
				binding: u32::try_from(i + 2).unwrap_or(u32::MAX),
				resource: match input {
					In::Color(view)
					| In::ColorArray(view)
					| In::Unfiltered(view)
					| In::Depth(view)
					| In::DepthMs(view)
					| In::ColorMs(view)
					| In::Uint(view)
					| In::UintMs(view)
					| In::Volume(view) => wgpu::BindingResource::TextureView(view),
					In::Storage(buffer) | In::Uniform(buffer) => buffer.as_entire_binding(),
				},
			});
		}
		let group = ctx.bind_group(&layout, &entries);
		let mut key = PipelineKey {
			layouts: vec![layout_id],
			fragment_entry: Some(desc.entry),
			..PipelineKey::new(shader, desc.format)
		};
		if desc.additive
			&& let Some(Some(state)) = key.targets.first_mut()
		{
			let add = wgpu::BlendComponent {
				src_factor: wgpu::BlendFactor::One,
				dst_factor: wgpu::BlendFactor::One,
				operation: wgpu::BlendOperation::Add,
			};
			state.blend = Some(wgpu::BlendState { color: add, alpha: add });
		}
		if matches!(target, Target::Over(_))
			&& let Some(Some(state)) = key.targets.first_mut()
		{
			state.blend = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
		}
		if matches!(target, Target::Depth(_)) {
			key.targets.clear();
			key.depth_stencil = Some(wgpu::DepthStencilState {
				format: desc.format,
				depth_write_enabled: Some(true),
				depth_compare: Some(wgpu::CompareFunction::Always),
				stencil: wgpu::StencilState::default(),
				bias: wgpu::DepthBiasState::default(),
			});
		}
		let pipeline = ctx.cache.pipeline(&key);
		self.0.push(Step {
			pipeline,
			group,
			target,
		});
		true
	}

	/// Records the steps.
	///
	/// # Errors
	/// Returns `Err` if a slot drawn into is not bound.
	pub fn run(&self, ctx: &mut ExecContext<'_>, label: &str) -> ZResult<()> {
		self.run_range(ctx, label, 0..self.0.len())
	}

	/// Records some of the steps, for a pass that does something else between
	/// them.
	///
	/// # Errors
	/// Returns `Err` if a slot drawn into is not bound.
	pub fn run_range(&self, ctx: &mut ExecContext<'_>, label: &str, range: std::ops::Range<usize>) -> ZResult<()> {
		let cache = ctx.cache;
		for step in self.0.get(range).unwrap_or_default() {
			let mut pass = match &step.target {
				Target::Slot(slot) | Target::Over(slot) => ctx
					.begin_render_pass(label, &[(slot, wgpu::Color::BLACK)], None)
					.ok_or_else(|| zenith_error::ZenithError::Other(format!("{label}: the target is not bound")))?,
				Target::Depth(slot) => ctx
					.begin_render_pass(label, &[], Some(slot))
					.ok_or_else(|| zenith_error::ZenithError::Other(format!("{label}: the depth is not bound")))?,
				Target::View(view, clear) => ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
					label: Some(label),
					color_attachments: &[Some(wgpu::RenderPassColorAttachment {
						view,
						resolve_target: None,
						depth_slice: None,
						ops: wgpu::Operations {
							load: if *clear {
								wgpu::LoadOp::Clear(wgpu::Color::BLACK)
							} else {
								wgpu::LoadOp::Load
							},
							store: wgpu::StoreOp::Store,
						},
					})],
					depth_stencil_attachment: None,
					occlusion_query_set: None,
					timestamp_writes: None,
					multiview_mask: None,
				}),
			};
			let Some(pipeline) = cache.get_pipeline(step.pipeline) else {
				continue;
			};
			pass.set_pipeline(pipeline);
			pass.set_bind_group(0, &step.group, &[]);
			pass.draw(0..3, 0..1);
		}
		Ok(())
	}
}

/// A texture a pass keeps for a view, made again when its size or format
/// changes.
#[derive(Default)]
pub struct Scratch(Option<(wgpu::TextureFormat, (u32, u32), wgpu::TextureView)>);

impl Scratch {
	pub fn view(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, size: (u32, u32)) -> wgpu::TextureView {
		let size = (size.0.max(1), size.1.max(1));
		match &self.0 {
			Some((f, s, view)) if *f == format && *s == size => view.clone(),
			_ => {
				let texture = device.create_texture(&wgpu::TextureDescriptor {
					label: Some("Zenith Post"),
					size: wgpu::Extent3d {
						width: size.0,
						height: size.1,
						depth_or_array_layers: 1,
					},
					mip_level_count: 1,
					sample_count: 1,
					dimension: wgpu::TextureDimension::D2,
					format,
					usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
					view_formats: &[],
				});
				let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
				self.0 = Some((format, size, view.clone()));
				view
			}
		}
	}

	/// Whether the texture is there already (its content is from before).
	pub fn is_kept(&self, size: (u32, u32)) -> bool {
		self.0
			.as_ref()
			.is_some_and(|(_, s, _)| *s == (size.0.max(1), size.1.max(1)))
	}
}
