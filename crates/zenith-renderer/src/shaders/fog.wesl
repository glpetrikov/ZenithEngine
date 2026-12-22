// zenith-shader: Zenith/fog 2
// Exponential height fog: the fog is thickest at `base_height` and thins out
// upward. The thickness along a ray has a closed form, so there is no marching.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 the picture, 3 the
// depth, 4 the camera, 5 the sky (an equirectangular picture).
//   p[0]: the color of the fog (linear rgb), w the highest share of the picture
//         the fog can cover.
//   p[1]: x the density at the base height, y how fast it thins out upward
//         (per meter), z the height where it is thickest (world y), w the
//         height of the camera (world y).
//   p[2]: x the distance where the fog begins, y how much the sky is fogged
//         (0 to 1), z the distance the sky is taken at.
//   p[3]: x how much of the color of the fog is that of the sky (0 to 1), y the
//         strength of the sky, z the mip level it is read at.

import package::Zenith::common::Camera;

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var<uniform> camera: Camera;
@group(0) @binding(5) var sky: texture_2d<f32>;

const PI: f32 = 3.14159265;

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	var out: VertexOutput;
	out.clip = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
	out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
	return out;
}

// The fog on the way of length `dist` in the direction `dir_y` (the world y of
// the unit direction), from a camera at the world height `camera_y`: the
// integral of density * exp(-falloff * (y - base)) along the ray.
fn optical_depth(dist: f32, dir_y: f32, camera_y: f32) -> f32 {
	let density = params.p[1].x;
	let falloff = params.p[1].y;
	let base = params.p[1].z;
	let start = max(params.p[2].x, 0.0);
	let length_in_fog = max(dist - start, 0.0);
	let at_camera = density * exp(-falloff * (camera_y - base));
	let x = falloff * length_in_fog * dir_y;
	// (1 - exp(-x)) / x, which is 1 where x is 0.
	var shape = 1.0;
	if (abs(x) > 1.0e-4) {
		shape = (1.0 - exp(-x)) / x;
	}
	return at_camera * length_in_fog * shape;
}

// The color of the sky in a direction. What looks down gets the sky at the
// horizon: the fog over the ground is lit by the sky, not by the ground.
fn sky_color(dir: vec3<f32>) -> vec3<f32> {
	let level = params.p[3].z;
	let size = vec2<f32>(textureDimensions(sky, i32(level)));
	// Not nearer to the horizon than the middle of the last row above it, so
	// the filter does not mix in the ground.
	let v = min(acos(clamp(dir.y, -1.0, 1.0)) / PI, 0.5 - 0.5 / size.y);
	// The picture goes round: the columns are mixed by hand, as the sampler
	// stops at the edge.
	let x = (atan2(dir.z, dir.x) / (2.0 * PI) + 0.5) * size.x - 0.5;
	let left = floor(x);
	let u = (vec2<f32>(left, left + 1.0) + 0.5) / size.x;
	let a = textureSampleLevel(sky, linear_sampler, vec2<f32>(fract(u.x), v), level).rgb;
	let b = textureSampleLevel(sky, linear_sampler, vec2<f32>(fract(u.y), v), level).rgb;
	return mix(a, b, x - left) * params.p[3].y;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let size = vec2<f32>(textureDimensions(source));
	let color = textureLoad(source, p, 0);
	let d = textureLoad(depth, p, 0);
	let uv = (vec2<f32>(p) + 0.5) / size;
	let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
	let camera_y = params.p[1].w;
	var tau = 0.0;
	var dir = vec3<f32>(0.0);
	if (d > 0.0) {
		let world = camera.inv_view_proj * vec4<f32>(ndc, d, 1.0);
		let relative = world.xyz / world.w;
		let dist = length(relative);
		dir = relative / max(dist, 1.0e-5);
		tau = optical_depth(dist, dir.y, camera_y);
	} else {
		let near_point = camera.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
		dir = normalize(near_point.xyz / near_point.w);
		tau = optical_depth(params.p[2].z, dir.y, camera_y) * params.p[2].y;
	}
	let amount = (1.0 - exp(-tau)) * params.p[0].w;
	var fog = params.p[0].rgb;
	if (params.p[3].x > 0.0 && amount > 0.0) {
		fog = mix(fog, sky_color(dir), params.p[3].x);
	}
	return vec4<f32>(mix(color.rgb, fog, amount), color.a);
}
