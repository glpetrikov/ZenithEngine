// zenith-shader: Zenith/taa 1
// Temporal anti-aliasing: the picture of this frame (jittered by a fraction of
// a pixel) is blended with the picture of the last frame, moved along the
// motion vectors. What the history shows that this frame does not (a thing that
// moved away, a light that changed) is cut off by clipping it into the box of
// colors around the pixel. The colors are compressed (x / (1 + x)) first, so
// the brightest pixels cannot make a trail.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 this frame, 3 the
// history, 4 the motion vectors, 5 the depth, 6 the camera.
//   p[0]: x the share of the history kept, y the sharpness, z 1 if there is a
//         history and 0 if not.

import package::Zenith::common::Camera;

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var current: texture_2d<f32>;
@group(0) @binding(3) var history: texture_2d<f32>;
@group(0) @binding(4) var velocity: texture_2d<f32>;
@group(0) @binding(5) var depth: texture_depth_2d;
@group(0) @binding(6) var<uniform> camera: Camera;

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

fn compress(c: vec3<f32>) -> vec3<f32> {
	let l = dot(min(c, vec3<f32>(65000.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
	return c / (1.0 + l);
}

fn expand(c: vec3<f32>) -> vec3<f32> {
	let l = min(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.9999);
	return c / (1.0 - l);
}

fn load_color(p: vec2<i32>, size: vec2<i32>) -> vec3<f32> {
	return compress(textureLoad(current, clamp(p, vec2<i32>(0), size - vec2<i32>(1)), 0).rgb);
}

fn history_at(uv: vec2<f32>) -> vec3<f32> {
	return compress(textureSampleLevel(history, linear_sampler, uv, 0.0).rgb);
}

// The history at `uv` with a Catmull-Rom filter (five taps): a plain bilinear
// sample blurs the picture a little more every frame.
fn history_bicubic(uv: vec2<f32>, size: vec2<f32>) -> vec3<f32> {
	let pos = uv * size;
	let center = floor(pos - 0.5) + 0.5;
	let f = pos - center;
	let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
	let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
	let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
	let w3 = f * f * (-0.5 + 0.5 * f);
	let w12 = w1 + w2;
	let uv0 = (center - 1.0) / size;
	let uv3 = (center + 2.0) / size;
	let uv12 = (center + w2 / w12) / size;
	var sum = history_at(vec2<f32>(uv12.x, uv0.y)) * (w12.x * w0.y);
	sum += history_at(vec2<f32>(uv0.x, uv12.y)) * (w0.x * w12.y);
	sum += history_at(uv12) * (w12.x * w12.y);
	sum += history_at(vec2<f32>(uv3.x, uv12.y)) * (w3.x * w12.y);
	sum += history_at(vec2<f32>(uv12.x, uv3.y)) * (w12.x * w3.y);
	let total = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
	return max(sum / total, vec3<f32>(0.0));
}

// Pulls `color` toward the middle of the box until it is inside.
fn clip_to_box(low: vec3<f32>, high: vec3<f32>, color: vec3<f32>) -> vec3<f32> {
	let middle = 0.5 * (high + low);
	let extent = 0.5 * (high - low) + vec3<f32>(1.0e-5);
	let offset = color - middle;
	let units = abs(offset / extent);
	let m = max(units.x, max(units.y, units.z));
	if (m > 1.0) {
		return middle + offset / m;
	}
	return color;
}

// The motion of a pixel where nothing was drawn (the sky): only the camera
// moved, and the sky is at infinity, so only its turn counts.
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

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let size_i = vec2<i32>(textureDimensions(current));
	let size = vec2<f32>(size_i);
	let p = vec2<i32>(in.clip.xy);
	let uv = (vec2<f32>(p) + 0.5) / size;

	let center = load_color(p, size_i);
	var sum = vec3<f32>(0.0);
	var sum_squares = vec3<f32>(0.0);
	var low = vec3<f32>(1.0e9);
	var high = vec3<f32>(-1.0e9);
	var nearest = -1.0;
	var nearest_at = p;
	for (var y = -1; y <= 1; y++) {
		for (var x = -1; x <= 1; x++) {
			let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size_i - vec2<i32>(1));
			let c = load_color(q, size_i);
			sum += c;
			sum_squares += c * c;
			low = min(low, c);
			high = max(high, c);
			// Reversed depth: the largest is the closest.
			let d = textureLoad(depth, q, 0);
			if (d > nearest) {
				nearest = d;
				nearest_at = q;
			}
		}
	}
	let mean = sum / 9.0;
	let sigma = sqrt(max(sum_squares / 9.0 - mean * mean, vec3<f32>(0.0)));
	let box_low = max(mean - 1.25 * sigma, low);
	let box_high = min(mean + 1.25 * sigma, high);

	// The motion of the closest of the nine pixels: the edge of a thing that moves
	// keeps its own motion.
	var motion = textureLoad(velocity, nearest_at, 0).xy;
	if (nearest <= 0.0) {
		motion = sky_motion(uv);
	}
	let before = uv - motion;
	let inside = all(before >= vec2<f32>(0.0)) && all(before <= vec2<f32>(1.0));
	var keep = params.p[0].x;
	if (params.p[0].z < 0.5 || !inside) {
		keep = 0.0;
	}
	// A fast thing leaves less of its history.
	keep *= 1.0 - 0.5 * clamp(length(motion * size) / 8.0, 0.0, 1.0);

	let sharpened = max(center + (center - mean) * params.p[0].y, vec3<f32>(0.0));
	var result = sharpened;
	if (keep > 0.0) {
		let old = clip_to_box(box_low, box_high, history_bicubic(before, size));
		result = mix(sharpened, old, keep);
	}
	return vec4<f32>(expand(result), 1.0);
}
