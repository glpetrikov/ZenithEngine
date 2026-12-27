// zenith-shader: Zenith/motion_blur 2
// Motion blur from the velocity of the G-buffer: each pixel is smeared along its
// own motion for a share of the frame (the shutter). Samples are weighted by
// whether they are in front of or behind the pixel and by how far their own
// motion reaches (after McGuire et al., "A Reconstruction Filter for Plausible
// Motion Blur"), so a thing in motion smears over what is behind it and a still
// thing in front keeps its edge. The sky moves with the turn of the camera.
//
// Three steps: `tile` (the longest motion in each square of pixels), `spread`
// (the longest of a square and the eight around it) and `fs_main` (the smear).
// A still pixel next to a fast thing finds the motion of that thing in the
// squares, so the thing smears outside of its own outline.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 the picture, 3 the
// velocity (the same texture TAA reads), 4 the depth, 5 the camera, 6 the
// squares of the step before.
//   p[0]: x the shutter (the share of the frame the shutter is open), y the
//         longest blur in pixels, z the samples, w the side of a square.
//
// Every motion here is half of the smear: it goes that far to both sides.

import package::Zenith::common::Camera;

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var velocity: texture_2d<f32>;
@group(0) @binding(4) var depth: texture_depth_2d;
@group(0) @binding(5) var<uniform> camera: Camera;
@group(0) @binding(6) var squares: texture_2d<f32>;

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

fn sky_motion(uv: vec2<f32>) -> vec2<f32> {
	let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
	let near_point = camera.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
	let far_point = camera.inv_view_proj * vec4<f32>(ndc, 0.001, 1.0);
	let direction = normalize(far_point.xyz / far_point.w - near_point.xyz / near_point.w);
	let before = camera.prev_view_proj * vec4<f32>(direction, 0.0);
	if (before.w <= 0.0) {
		return vec2<f32>(0.0);
	}
	let moved = ndc - before.xy / before.w;
	return vec2<f32>(moved.x * 0.5, -moved.y * 0.5);
}

fn distance_of(d: f32) -> f32 {
	if (d <= 0.0) {
		return 1.0e6;
	}
	return camera.viewport.z / d;
}

// Half of the smear of a pixel, in pixels, cut to the longest blur.
fn motion_at(p: vec2<i32>, size: vec2<f32>) -> vec2<f32> {
	let q = clamp(p, vec2<i32>(0), vec2<i32>(size) - vec2<i32>(1));
	// It may have fewer pixels than the picture, which was scaled up.
	let moved = vec2<f32>(textureDimensions(velocity));
	var v = textureLoad(velocity, vec2<i32>((vec2<f32>(q) + 0.5) / size * moved), 0).xy;
	if (textureLoad(depth, q, 0) <= 0.0) {
		v = sky_motion((vec2<f32>(q) + 0.5) / size);
	}
	var px = v * size * params.p[0].x * 0.5;
	let len = length(px);
	let longest = params.p[0].y * 0.5;
	if (len > longest) {
		px *= longest / len;
	}
	return px;
}

@fragment
fn tile(in: VertexOutput) -> @location(0) vec4<f32> {
	let size = vec2<f32>(textureDimensions(source));
	let side = i32(params.p[0].w);
	let first = vec2<i32>(in.clip.xy) * side;
	var longest = vec2<f32>(0.0);
	for (var y = 0; y < side; y++) {
		for (var x = 0; x < side; x++) {
			let v = motion_at(first + vec2<i32>(x, y), size);
			if (dot(v, v) > dot(longest, longest)) {
				longest = v;
			}
		}
	}
	return vec4<f32>(longest, 0.0, 0.0);
}

fn square_at(at: vec2<i32>) -> vec2<f32> {
	let size = vec2<i32>(textureDimensions(squares));
	return textureLoad(squares, clamp(at, vec2<i32>(0), size - vec2<i32>(1)), 0).xy;
}

@fragment
fn spread(in: VertexOutput) -> @location(0) vec4<f32> {
	let at = vec2<i32>(in.clip.xy);
	var longest = vec2<f32>(0.0);
	for (var y = -1; y <= 1; y++) {
		for (var x = -1; x <= 1; x++) {
			let v = square_at(at + vec2<i32>(x, y));
			if (dot(v, v) > dot(longest, longest)) {
				longest = v;
			}
		}
	}
	return vec4<f32>(longest, 0.0, 0.0);
}

fn soft_front(za: f32, zb: f32) -> f32 {
	// 1 where a is in front of b (or at the same distance), fading out as it
	// gets behind.
	return clamp(1.0 - (za - zb) / max(0.1 * min(za, zb), 0.05), 0.0, 1.0);
}

fn cone(dist: f32, len: f32) -> f32 {
	return clamp(1.0 - dist / max(len, 1.0e-3), 0.0, 1.0);
}

fn cylinder(dist: f32, len: f32) -> f32 {
	return 1.0 - smoothstep(0.95 * len, 1.05 * len, dist);
}

fn noise(p: vec2<i32>) -> f32 {
	let f = vec2<f32>(p);
	return fract(52.9829189 * fract(dot(f, vec2<f32>(0.06711056, 0.00583715))));
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let size = vec2<f32>(textureDimensions(source));
	let p = vec2<i32>(in.clip.xy);
	let center = textureLoad(source, p, 0);
	let along = square_at(p / i32(params.p[0].w));
	if (length(along) < 0.25) {
		return center;
	}
	let len_c = length(motion_at(p, size));
	let z_c = distance_of(textureLoad(depth, p, 0));
	let count = i32(params.p[0].z);
	let jitter = noise(p) - 0.5;
	var weight = 1.0 / max(len_c, 0.5);
	var sum = center.rgb * weight;
	for (var i = 0; i < count; i++) {
		let t = (f32(i) + jitter + 0.5) / f32(count) * 2.0 - 1.0;
		let q = p + vec2<i32>(round(along * t));
		let qc = clamp(q, vec2<i32>(0), vec2<i32>(size) - vec2<i32>(1));
		let dist = length(vec2<f32>(qc - p));
		let z_s = distance_of(textureLoad(depth, qc, 0));
		let len_s = length(motion_at(qc, size));
		let front = soft_front(z_s, z_c);
		let behind = soft_front(z_c, z_s);
		let w = front * cone(dist, len_s) + behind * cone(dist, len_c)
			+ cylinder(dist, len_s) * cylinder(dist, len_c) * 2.0;
		sum += textureLoad(source, qc, 0).rgb * w;
		weight += w;
	}
	return vec4<f32>(sum / weight, center.a);
}
