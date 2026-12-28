//! `zenith.shadow`: the shadow map of the view, from the first directional
//! light that casts shadows.
//!
//! The map holds up to four cascades ([`cascades`](crate::prepare::cascades)),
//! each in a square of its own. What the passes that read the map need goes to
//! them as a note on the texture ([`ShadowInfo`]).

use glam::Mat4;
use zenith_error::ZResult;

use super::{
	inputs::{CameraData, LightsData},
	shadow_tiles::{CasterView, Casters, ShadowTile},
};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SizeRule, SlotKind, TextureDesc,
		pass::{FormatRule, data},
	},
	prepare::cascades::{self, Eye, Layout, MAX_CASCADES},
	stats::RenderStats,
};

/// The ways to filter the edge of a shadow, by the number the shader knows
/// them by.
pub const FILTERS: [&str; 3] = ["hard", "soft", "contact_hardening"];

/// The number of a filter of [`FILTERS`].
pub fn filter_number(name: Option<&str>) -> f32 {
	match name {
		Some("hard") => 0.0,
		Some("contact_hardening") => 2.0,
		_ => 1.0,
	}
}

/// What the passes that read the shadow map need to read it: `SunShadow` of
/// `common.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ShadowInfo {
	/// The params are the depth of the view where the cascade ends, the size of
	/// a texel, half the side and the length of the depth, in world units.
	pub cascades: [ShadowTile; MAX_CASCADES],
	/// The number of cascades (0: no shadow), how far a surface is moved along
	/// its normal in world units and in texels, the share of a cascade that
	/// goes over into the next.
	pub params: [f32; 4],
	/// The filter, the samples, the radius of a soft edge in world units and
	/// the tangent of the angle of the sun.
	pub filter: [f32; 4],
}

pub struct Shadow {
	size: u32,
	layout: Layout,
	bias: f32,
	normal_bias: f32,
	filter: f32,
	samples: f32,
	softness: f32,
	sun_angle: f32,
	casters: Casters,
}

impl Default for Shadow {
	fn default() -> Self {
		Self {
			size: 2048,
			layout: Layout {
				count: MAX_CASCADES,
				distance: 40.0,
				split: 0.75,
				blend: 0.1,
				texels: 1024,
				margin: 0.0,
				caster_distance: 100.0,
			},
			bias: 0.03,
			normal_bias: 1.5,
			filter: 1.0,
			samples: 16.0,
			softness: 0.03,
			sun_angle: 1.0,
			casters: Casters::default(),
		}
	}
}

impl RenderPass for Shadow {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.shadow", "Shadow", PassCategory::Lighting)
			.input(InputDesc::read("meshes", SlotKind::data(data::MESHES)))
			// The transparent meshes: glass casts the shadow its material asks for.
			.input(InputDesc::read("glass", SlotKind::data(data::MESHES)).optional())
			.output(OutputDesc::create(
				"shadow_map",
				SlotKind::Depth,
				TextureDesc {
					format: FormatRule::Depth,
					size: SizeRule::FromParam("size".into()),
					history: false,
					msaa: false,
					lazy: false,
				},
			))
			.param(
				ParamDesc::int("size", 2048)
					.range(256.0, 8192.0)
					.power_of_two()
					.tooltip("The side of the map in texels; with more than one cascade each has half of it"),
			)
			.param(
				ParamDesc::float("distance", 40.0)
					.range(1.0, 2000.0)
					.tooltip("How far from the camera there are shadows"),
			)
			.param(
				ParamDesc::int("cascades", 4)
					.range(1.0, 4.0)
					.tooltip("How many parts the distance is cut into: more is sharper near the camera"),
			)
			.param(
				ParamDesc::float("split", 0.75)
					.range(0.0, 1.0)
					.tooltip("0: parts of the same depth. 1: the near ones much shorter, and sharper"),
			)
			.param(
				ParamDesc::float("blend", 0.1)
					.range(0.0, 0.5)
					.tooltip("The share of a cascade in which it goes over into the next one"),
			)
			.param(
				ParamDesc::float("caster_distance", 100.0)
					.range(0.0, 5000.0)
					.tooltip("How far toward the light the depth of a caster is still exact"),
			)
			.param(
				ParamDesc::enumeration("filter", &FILTERS, "soft")
					.tooltip("hard: one look. soft: an even blur. contact_hardening: sharp at the foot, soft far away"),
			)
			.param(
				ParamDesc::int("samples", 16)
					.range(1.0, 64.0)
					.tooltip("Looks at the map for a pixel"),
			)
			.param(
				ParamDesc::float("softness", 0.03)
					.range(0.0, 10.0)
					.tooltip("The radius of the blur in world units; for contact_hardening, the widest it gets"),
			)
			.param(
				ParamDesc::float("sun_angle", 1.0)
					.range(0.0, 20.0)
					.tooltip("The size of the sun in the sky in degrees, for contact_hardening (the real one is 0.5)"),
			)
			.param(
				ParamDesc::float("bias", 0.03)
					.range(0.0, 1.0)
					.tooltip("How far a surface is moved along its normal before it is looked up"),
			)
			.param(
				ParamDesc::float("normal_bias", 1.5)
					.range(0.0, 10.0)
					.tooltip("The same in texels of the cascade, where the surface is steep to the light"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name, or: f32| params.float(name).unwrap_or(or);
		self.size = params
			.int("size")
			.and_then(|size| u32::try_from(size).ok())
			.unwrap_or(2048)
			.clamp(256, 8192);
		let count = params
			.int("cascades")
			.and_then(|count| usize::try_from(count).ok())
			.unwrap_or(MAX_CASCADES)
			.clamp(1, MAX_CASCADES);
		self.softness = float("softness", 0.03).max(0.0);
		self.layout = Layout {
			count,
			distance: float("distance", 40.0).max(1.0),
			split: float("split", 0.75).clamp(0.0, 1.0),
			blend: float("blend", 0.1).clamp(0.0, 0.5),
			texels: if count == 1 { self.size } else { self.size / 2 },
			margin: self.softness,
			caster_distance: float("caster_distance", 100.0).max(0.0),
		};
		self.filter = filter_number(params.str("filter"));
		self.samples = float_of(params.int("samples"), 16.0).clamp(1.0, 64.0);
		self.sun_angle = float("sun_angle", 1.0).clamp(0.0, 20.0);
		self.bias = float("bias", 0.03).max(0.0);
		self.normal_bias = float("normal_bias", 1.5).max(0.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.casters.init(ctx)
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let (Some(camera), Some(lights)) = (
			ctx.data::<CameraData>("camera").cloned(),
			ctx.data::<LightsData>("lights"),
		) else {
			return PassAction::Skip;
		};
		// No light that casts shadows: no map, and the passes that read it
		// light without shadows.
		let Some(direction) = lights.uniform.shadow_direction() else {
			return PassAction::Skip;
		};
		let eye = Eye::new(
			camera.position,
			Mat4::from_cols_array_2d(&camera.uniform.view),
			Mat4::from_cols_array_2d(&camera.uniform.proj),
			camera.uniform.viewport[2],
		);
		let side = self.layout.texels;
		let share = if self.layout.count == 1 { 1.0 } else { 0.5 };
		let mut info = ShadowInfo {
			params: [self.layout.count as f32, self.bias, self.normal_bias, self.layout.blend],
			filter: [
				self.filter,
				self.samples,
				self.softness,
				self.sun_angle.to_radians().tan(),
			],
			..ShadowInfo::default()
		};
		let mut views = Vec::with_capacity(MAX_CASCADES);
		for (i, cascade) in (0..).zip(cascades::fit(&eye, direction, &self.layout)) {
			let (column, row) = (i % 2, i / 2);
			info.cascades[i as usize] = ShadowTile {
				view_proj: cascade.view_proj.to_cols_array_2d(),
				rect: [column as f32 * share, row as f32 * share, share, share],
				params: [cascade.far, cascade.texel, cascade.half, cascade.range],
			};
			views.push(CasterView {
				view_proj: cascade.view_proj,
				at: [column * side, row * side],
				side,
				directional: true,
				reach: None,
			});
		}
		let Some(casters) = self.casters.prepare(ctx, &views) else {
			return PassAction::Skip;
		};
		if let Some(stats) = ctx.world.get_resource::<RenderStats>() {
			stats.update(ctx.view.key, |counts| counts.shadow_casters = casters);
		}
		ctx.set_note("shadow_map", info);
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.casters.exec(ctx, "shadow", "shadow_map")
	}
}

/// A small whole parameter as the shaders take it.
#[allow(clippy::cast_precision_loss)] // it is small
pub fn float_of(value: Option<i64>, or: f32) -> f32 {
	value.map_or(or, |value| value as f32)
}
