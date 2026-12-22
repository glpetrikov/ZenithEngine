// zenith-shader: Zenith/ao 2
// Ambient occlusion by ground-truth horizon search (GTAO, after Jimenez et al.
// and the XeGTAO implementation): for a few directions around the pixel the
// highest horizon on each side is found in the depth, and the visible part of
// the hemisphere around the normal comes out of it.
//
// The steps: `first_depth` and `first_normal` (one sample a pixel, for a
// multisampled G-buffer only), `gtao` (the occlusion, one value a pixel), `blur`
// (a 4x4 box that takes the pattern of the noise out and does not cross depth
// edges) and `apply` (darkens the picture).
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 and 3 color textures
// (what each step reads is written at the entry), 4 the depth, 5 the camera.
//   p[0]: x the radius in world units, y the share of the radius the falloff
//         takes, z the intensity, w the power.
//   p[1]: x the slices, y the steps on each side of a slice.

import package::Zenith::common::Camera;

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var src_a: texture_2d<f32>;
@group(0) @binding(3) var src_b: texture_2d<f32>;
@group(0) @binding(4) var depth: texture_2d<f32>;
@group(0) @binding(5) var<uniform> camera: Camera;
// What the first steps read, instead of the above.
@group(0) @binding(2) var depth_samples: texture_depth_multisampled_2d;
@group(0) @binding(2) var normal_samples: texture_multisampled_2d<f32>;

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

@fragment
fn first_depth(in: VertexOutput) -> @location(0) vec4<f32> {
	return vec4<f32>(textureLoad(depth_samples, vec2<i32>(in.clip.xy), 0), 0.0, 0.0, 1.0);
}

@fragment
fn first_normal(in: VertexOutput) -> @location(0) vec4<f32> {
	return textureLoad(normal_samples, vec2<i32>(in.clip.xy), 0);
}

const PI: f32 = 3.14159265;
const HALF_PI: f32 = 1.57079633;

fn clamp_pixel(p: vec2<i32>) -> vec2<i32> {
	let size = vec2<i32>(textureDimensions(depth));
	return clamp(p, vec2<i32>(0), size - vec2<i32>(1));
}

// The distance in front of the camera of a depth (reversed, infinite far).
fn distance_of(d: f32) -> f32 {
	return camera.viewport.z / max(d, 1.0e-9);
}

// The position in view space (the camera looks down -z) of a pixel.
fn view_position(p: vec2<i32>, d: f32) -> vec3<f32> {
	let size = vec2<f32>(textureDimensions(depth));
	let uv = (vec2<f32>(p) + 0.5) / size;
	let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
	let z = distance_of(d);
	return vec3<f32>(ndc.x * z / camera.proj[0][0], ndc.y * z / camera.proj[1][1], -z);
}

fn decode_normal(packed: vec2<f32>) -> vec3<f32> {
	let e = packed * 2.0 - 1.0;
	var n = vec3<f32>(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
	if (n.z < 0.0) {
		n = vec3<f32>((1.0 - abs(n.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)), n.z);
	}
	return normalize(n);
}

fn fast_acos(x: f32) -> f32 {
	return acos(clamp(x, -1.0, 1.0));
}

// A 4 x 4 pattern: no two neighbors have the same value, and the blur takes it
// out again.
fn pattern(p: vec2<i32>) -> f32 {
	let i = (p.x & 3) + (p.y & 3) * 4;
	var bayer = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
	return (bayer[i] + 0.5) / 16.0;
}

@fragment
fn gtao(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let d = textureLoad(depth, p, 0).r;
	if (d <= 0.0) {
		return vec4<f32>(1.0);
	}
	let size = vec2<f32>(textureDimensions(depth));
	let pos = view_position(p, d);
	let view_v = normalize(-pos);
	var normal = decode_normal(textureLoad(src_a, p, 0).xy);
	if (dot(normal, view_v) < 0.0) {
		normal = -normal;
	}
	let radius = params.p[0].x;
	let radius_px = min(radius * camera.proj[0][0] * 0.5 * size.x / distance_of(d), 160.0);
	if (radius_px < 1.5) {
		return vec4<f32>(1.0);
	}
	let falloff_range = max(params.p[0].y * radius, 1.0e-4);
	let falloff_mul = -1.0 / falloff_range;
	let falloff_add = (radius - falloff_range) / falloff_range + 1.0;
	let slices = i32(params.p[1].x);
	let steps = i32(params.p[1].y);
	let noise = pattern(p);
	let noise_step = pattern(p + vec2<i32>(2, 1));
	var visibility = 0.0;
	for (var s = 0; s < slices; s++) {
		let phi = (f32(s) + noise) / f32(slices) * PI;
		let dir = vec2<f32>(cos(phi), sin(phi));
		// The direction in view space: y is up there, and down in the picture.
		let direction = vec3<f32>(dir.x, -dir.y, 0.0);
		let ortho = direction - dot(direction, view_v) * view_v;
		let axis = normalize(cross(ortho, view_v));
		let projected_normal = normal - axis * dot(normal, axis);
		let projected_length = length(projected_normal);
		let sign_n = sign(dot(ortho, projected_normal));
		let cos_n = clamp(dot(projected_normal, view_v) / max(projected_length, 1.0e-5), 0.0, 1.0);
		let n = sign_n * fast_acos(cos_n);
		let low0 = cos(n + HALF_PI);
		let low1 = cos(n - HALF_PI);
		var horizon0 = low0;
		var horizon1 = low1;
		for (var st = 0; st < steps; st++) {
			var t = (f32(st) + noise_step) / f32(steps);
			t = t * t;
			let offset = max(t * radius_px, f32(st) + 1.0);
			let step_px = vec2<i32>(round(dir * offset));
			let p0 = clamp_pixel(p + step_px);
			let p1 = clamp_pixel(p - step_px);
			let d0 = textureLoad(depth, p0, 0).r;
			let d1 = textureLoad(depth, p1, 0).r;
			if (d0 > 0.0) {
				let delta = view_position(p0, d0) - pos;
				let dist = max(length(delta), 1.0e-5);
				let weight = clamp(dist * falloff_mul + falloff_add, 0.0, 1.0);
				horizon0 = max(horizon0, mix(low0, dot(delta / dist, view_v), weight));
			}
			if (d1 > 0.0) {
				let delta = view_position(p1, d1) - pos;
				let dist = max(length(delta), 1.0e-5);
				let weight = clamp(dist * falloff_mul + falloff_add, 0.0, 1.0);
				horizon1 = max(horizon1, mix(low1, dot(delta / dist, view_v), weight));
			}
		}
		var h0 = -fast_acos(horizon1);
		var h1 = fast_acos(horizon0);
		h0 = n + clamp(h0 - n, -HALF_PI, HALF_PI);
		h1 = n + clamp(h1 - n, -HALF_PI, HALF_PI);
		let iarc0 = (cos_n + 2.0 * h0 * sin(n) - cos(2.0 * h0 - n)) * 0.25;
		let iarc1 = (cos_n + 2.0 * h1 * sin(n) - cos(2.0 * h1 - n)) * 0.25;
		visibility += projected_length * (iarc0 + iarc1);
	}
	visibility = clamp(visibility / f32(slices), 0.0, 1.0);
	return vec4<f32>(visibility, 0.0, 0.0, 1.0);
}

@fragment
fn blur(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let d = textureLoad(depth, p, 0).r;
	if (d <= 0.0) {
		return vec4<f32>(1.0);
	}
	let z = distance_of(d);
	var sum = 0.0;
	var weight = 0.0;
	for (var y = -2; y < 2; y++) {
		for (var x = -2; x < 2; x++) {
			let q = clamp_pixel(p + vec2<i32>(x, y));
			let dq = textureLoad(depth, q, 0).r;
			if (dq <= 0.0) {
				continue;
			}
			let w = exp(-abs(distance_of(dq) - z) / (0.03 * z + 1.0e-4));
			sum += textureLoad(src_a, q, 0).r * w;
			weight += w;
		}
	}
	return vec4<f32>(sum / max(weight, 1.0e-5), 0.0, 0.0, 1.0);
}

@fragment
fn apply(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let color = textureLoad(src_a, p, 0);
	let occlusion = pow(textureLoad(src_b, p, 0).r, params.p[0].w);
	return vec4<f32>(color.rgb * mix(1.0, occlusion, params.p[0].z), color.a);
}
