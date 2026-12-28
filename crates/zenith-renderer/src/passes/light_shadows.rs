//! `zenith.light_shadows`: the shadow maps of the point and spot lights, all in
//! one texture.
//!
//! A spot light has a square of the atlas, a point light and an area light six
//! (the sides of a cube around it). The lights that ask for a shadow and reach
//! into the view get squares, the nearest to the camera first, until the atlas
//! is full; the others shine through things. The squares go to the passes that
//! read the atlas in a buffer, as a note on the texture ([`LightShadowInfo`]).

use glam::{Mat4, Vec3, camera::rh};
use zenith_error::ZResult;

use super::{
	inputs::{CameraData, LightsData},
	shadow::{FILTERS, filter_number, float_of},
	shadow_tiles::{CasterView, Casters, ShadowTile, TileBuffers, grown},
};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SizeRule, SlotKind, TextureDesc,
		pass::{FormatRule, data},
	},
	prepare::{GpuLight, culling::Frustum},
};

/// The squares a light has room for in the buffer: the sides of a cube. A spot
/// light uses the first.
pub const SIDES: usize = 6;

/// The most lights that are looked at for a place in the atlas.
const MAX_SHADOWED: usize = 256;

/// The tangent of half the angle a side of a point light sees: a bit more than
/// 45 degrees, so a filter at the edge finds what is over it.
const SIDE_HALF: f32 = 1.05;

/// What the passes that read the atlas need to read it.
#[derive(Clone, Debug)]
pub struct LightShadowInfo {
	/// [`SIDES`] squares ([`ShadowTile`]) for each light that asks for a shadow
	/// (`params.y` of the light); one with no size: the light has no shadow.
	pub tiles: wgpu::Buffer,
	/// The number of lights in `tiles`, the filter, the samples, how far a
	/// surface is moved along its normal in texels.
	pub params: [f32; 4],
	/// The radius of the lights, for the contact hardening.
	pub light_size: f32,
}

/// Hands out squares of an atlas, in steps of `cell` texels.
struct Atlas {
	cell: u32,
	/// Cells on a side.
	width: u32,
	taken: Vec<bool>,
}

impl Atlas {
	fn new(size: u32, cell: u32) -> Self {
		let cell = cell.clamp(1, size);
		let width = size / cell;
		Self {
			cell,
			width,
			taken: vec![false; (width * width) as usize],
		}
	}

	/// The corner of a free square of `side` texels.
	fn take(&mut self, side: u32) -> Option<[u32; 2]> {
		let cells = side.div_ceil(self.cell);
		if cells > self.width {
			return None;
		}
		let width = self.width;
		let square =
			|x: u32, y: u32| (y..y + cells).flat_map(move |y| (x..x + cells).map(move |x| (y * width + x) as usize));
		let (x, y) = (0..=self.width - cells)
			.step_by(cells as usize)
			.flat_map(|y| (0..=self.width - cells).step_by(cells as usize).map(move |x| (x, y)))
			.find(|&(x, y)| square(x, y).all(|at| !self.taken[at]))?;
		for at in square(x, y) {
			self.taken[at] = true;
		}
		Some([x * self.cell, y * self.cell])
	}
}

/// The ways the sides of a point light look, and which way is up in them. The
/// shader picks the side in the same order.
const LOOKS: [(Vec3, Vec3); SIDES] = [
	(Vec3::X, Vec3::Y),
	(Vec3::NEG_X, Vec3::Y),
	(Vec3::Y, Vec3::Z),
	(Vec3::NEG_Y, Vec3::Z),
	(Vec3::Z, Vec3::Y),
	(Vec3::NEG_Z, Vec3::Y),
];

/// What the squares of `light` look at: the matrices, and the tangent of half
/// the angle.
fn looks(light: &GpuLight, near: f32) -> (Vec<Mat4>, f32) {
	let position = Vec3::from_slice(&light.position[..3]);
	let look = |direction: Vec3, up: Vec3, half: f32| {
		rh::proj::directx::perspective_infinite_reverse(2.0 * half.atan(), 1.0, near)
			* rh::view::look_to_mat4(position, direction, up)
	};
	if light.is_spot() {
		let direction = Vec3::from_slice(&light.direction[..3])
			.try_normalize()
			.unwrap_or(Vec3::NEG_Y);
		let up = if direction.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
		// A little wider than the cone, for the filter.
		let cos = light.direction[3].clamp(0.02, 1.0);
		let half = (cos.mul_add(-cos, 1.0).sqrt() / cos).mul_add(1.05, 0.01);
		return (vec![look(direction, up, half)], half);
	}
	(
		LOOKS
			.iter()
			.map(|&(direction, up)| look(direction, up, SIDE_HALF))
			.collect(),
		SIDE_HALF,
	)
}

pub struct LightShadows {
	size: u32,
	spot_size: u32,
	point_size: u32,
	near: f32,
	bias: f32,
	normal_bias: f32,
	filter: f32,
	samples: f32,
	softness: f32,
	light_size: f32,
	casters: Casters,
}

impl Default for LightShadows {
	fn default() -> Self {
		Self {
			size: 4096,
			spot_size: 1024,
			point_size: 512,
			near: 0.05,
			bias: 0.01,
			normal_bias: 1.5,
			filter: 1.0,
			samples: 8.0,
			softness: 0.02,
			light_size: 0.05,
			casters: Casters::default(),
		}
	}
}

impl RenderPass for LightShadows {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.light_shadows", "Light Shadows", PassCategory::Lighting)
			.input(InputDesc::read("meshes", SlotKind::data(data::MESHES)))
			// The transparent meshes: glass casts the shadow its material asks for.
			.input(InputDesc::read("glass", SlotKind::data(data::MESHES)).optional())
			.output(OutputDesc::create(
				"light_shadows",
				SlotKind::Depth,
				TextureDesc {
					format: FormatRule::Depth,
					size: SizeRule::FromParam("size".into()),
					history: false,
					msaa: false,
					lazy: true,
				},
			))
			.param(
				ParamDesc::int("size", 4096)
					.range(256.0, 8192.0)
					.power_of_two()
					.tooltip("The side of the atlas in texels: how many lights have a shadow at once"),
			)
			.param(
				ParamDesc::int("spot_size", 1024)
					.range(64.0, 4096.0)
					.power_of_two()
					.tooltip("The side of the map of a spot light in texels"),
			)
			.param(
				ParamDesc::int("point_size", 512)
					.range(64.0, 2048.0)
					.power_of_two()
					.tooltip("The side of each of the six maps of a point light in texels"),
			)
			.param(
				ParamDesc::enumeration("filter", &FILTERS, "soft")
					.tooltip("hard: one look. soft: an even blur. contact_hardening: sharp at the foot, soft far away"),
			)
			.param(
				ParamDesc::int("samples", 8)
					.range(1.0, 64.0)
					.tooltip("Looks at the atlas for a pixel and a light"),
			)
			.param(
				ParamDesc::float("softness", 0.02)
					.range(0.0, 2.0)
					.tooltip("The radius of the blur in world units; for contact_hardening, the widest it gets"),
			)
			.param(
				ParamDesc::float("light_size", 0.05).range(0.0, 2.0).tooltip(
					"The radius of the lamps in meters, for contact_hardening: a larger one has softer shadows",
				),
			)
			.param(
				ParamDesc::float("near", 0.05)
					.range(0.001, 10.0)
					.tooltip("What is nearer to the light than this casts no shadow (the body of a lamp)"),
			)
			.param(
				ParamDesc::float("bias", 0.01)
					.range(0.0, 1.0)
					.tooltip("How far a surface is moved along its normal before it is looked up"),
			)
			.param(
				ParamDesc::float("normal_bias", 1.5)
					.range(0.0, 10.0)
					.tooltip("The same in texels, where the surface is steep to the light"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let texels = |name, or: u32, most: u32| {
			params
				.int(name)
				.and_then(|size| u32::try_from(size).ok())
				.unwrap_or(or)
				.clamp(64, most)
		};
		let float = |name, or: f32| params.float(name).unwrap_or(or);
		self.size = texels("size", 4096, 8192).max(256);
		self.spot_size = texels("spot_size", 1024, 4096).min(self.size);
		self.point_size = texels("point_size", 512, 2048).min(self.size);
		self.near = float("near", 0.05).max(0.001);
		self.bias = float("bias", 0.01).max(0.0);
		self.normal_bias = float("normal_bias", 1.5).max(0.0);
		self.filter = filter_number(params.str("filter"));
		self.samples = float_of(params.int("samples"), 8.0).clamp(1.0, 64.0);
		self.softness = float("softness", 0.02).max(0.0);
		self.light_size = float("light_size", 0.05).max(0.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.casters.init(ctx)
	}

	#[allow(clippy::cast_precision_loss)] // texels
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let (Some(camera), Some(lights)) = (
			ctx.data::<CameraData>("camera").cloned(),
			ctx.data::<LightsData>("lights").cloned(),
		) else {
			return PassAction::Skip;
		};
		let seen = Frustum::from_view_proj(Mat4::from_cols_array_2d(&camera.uniform.view_proj));
		let mut atlas = Atlas::new(self.size, self.spot_size.min(self.point_size));
		let count = lights.shadowed.len().min(MAX_SHADOWED);
		let mut tiles = vec![ShadowTile::default(); count * SIDES];
		let mut views = Vec::new();
		for (light, tiles) in lights.shadowed.iter().zip(tiles.chunks_mut(SIDES)) {
			let position = Vec3::from_slice(&light.position[..3]);
			let range = light.position[3];
			if !seen.intersects_box(position, Vec3::splat(range)) {
				continue;
			}
			let (looks, half) = looks(light, self.near);
			let side = if looks.len() == 1 {
				self.spot_size
			} else {
				self.point_size
			};
			// All the sides or none: half a cube would be a light with a hole.
			let places: Vec<[u32; 2]> = looks.iter().map_while(|_| atlas.take(side)).collect();
			if places.len() < looks.len() {
				break;
			}
			let share = side as f32 / self.size as f32;
			for ((tile, view_proj), at) in tiles.iter_mut().zip(looks).zip(places) {
				*tile = ShadowTile {
					view_proj: view_proj.to_cols_array_2d(),
					rect: [
						at[0] as f32 / self.size as f32,
						at[1] as f32 / self.size as f32,
						share,
						share,
					],
					params: [
						self.near,
						2.0 * half / side as f32,
						self.bias,
						// A large light is as soft as it has to be.
						self.softness.max(light.params[3]),
					],
				};
				views.push(CasterView {
					view_proj,
					at,
					side,
					directional: false,
					reach: Some((position, range)),
				});
			}
		}
		if views.is_empty() || self.casters.prepare(ctx, &views).is_none() {
			return PassAction::Skip;
		}
		let bytes: &[u8] = bytemuck::cast_slice(&tiles);
		let device = ctx.device;
		let buffer = grown(
			&mut ctx.view_state::<TileBuffers>().tiles,
			device,
			"Zenith Light Shadows",
			bytes.len() as u64,
			wgpu::BufferUsages::STORAGE,
		);
		ctx.queue.write_buffer(&buffer, 0, bytes);
		ctx.set_note(
			"light_shadows",
			LightShadowInfo {
				tiles: buffer,
				params: [count as f32, self.filter, self.samples, self.normal_bias],
				light_size: self.light_size,
			},
		);
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.casters.exec(ctx, "light shadows", "light_shadows")
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	#[allow(clippy::expect_used)] // a test fails by panicking
	fn the_atlas_hands_out_squares_that_do_not_overlap_until_it_is_full() {
		let mut atlas = Atlas::new(1024, 256);
		let mut squares: Vec<([u32; 2], u32)> = Vec::new();
		for side in [512, 256, 256, 512, 256, 512] {
			let at = atlas.take(side).expect("there is room");
			for &([x, y], other) in &squares {
				let apart = at[0] >= x + other || x >= at[0] + side || at[1] >= y + other || y >= at[1] + side;
				assert!(apart, "{at:?} of {side} over {x}, {y} of {other}");
			}
			assert!(at[0] + side <= 1024 && at[1] + side <= 1024);
			squares.push((at, side));
		}
		assert_eq!(atlas.take(512), None, "three large ones and a part of the fourth");
		assert!(atlas.take(256).is_some(), "there is still room for a small one");
		assert_eq!(atlas.take(256), None);
		assert_eq!(Atlas::new(256, 64).take(512), None, "larger than the atlas");
	}

	#[test]
	fn the_sides_of_a_point_light_see_everything_around_it() {
		let light = GpuLight {
			position: [1.0, 2.0, 3.0, 10.0],
			..GpuLight::default()
		};
		let (looks, _) = looks(&light, 0.05);
		for direction in [
			Vec3::new(1.0, 0.99, 0.2),
			Vec3::new(-1.0, 0.9, -0.99),
			Vec3::new(0.1, 1.0, 0.0),
			Vec3::new(0.3, -1.0, 0.99),
			Vec3::new(0.0, 0.0, 1.0),
			Vec3::new(0.99, 0.99, -1.0),
		] {
			// The side the shader picks: by the longest axis.
			let a = direction.abs();
			let side = if a.x >= a.y && a.x >= a.z {
				usize::from(direction.x < 0.0)
			} else if a.y >= a.z {
				2 + usize::from(direction.y < 0.0)
			} else {
				4 + usize::from(direction.z < 0.0)
			};
			let at = looks[side].project_point3(Vec3::new(1.0, 2.0, 3.0) + direction * 4.0);
			assert!(
				at.x.abs() < 1.0 && at.y.abs() < 1.0 && (0.0..1.0).contains(&at.z),
				"{direction} is at {at}"
			);
		}
	}
}
