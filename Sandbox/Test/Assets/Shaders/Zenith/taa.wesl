// zenith-shader: Zenith/taa 2
// Temporal anti-aliasing: the picture of this frame (jittered by a fraction of
// a pixel) is blended with the picture of the last frame, moved along the
// motion vectors. What the history shows that this frame does not (a thing that
// moved away, a light that changed) is cut off by clipping it into the box of
// colors around the pixel. What it shares with the upscaler is in `temporal.wesl`.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 this frame, 3 the
// history, 4 the motion vectors, 5 the depth, 6 the camera, 7 how the see-through things
// moved (one pixel: there is none), 8 the scale of `compress`.
//   p[0]: x the share of the history kept, y the sharpness, z 1 if there is a
//         history and 0 if not.

import package::Zenith::common::Camera;
import package::Zenith::temporal::{compress, expand, clip_to_box, sky_motion, with_layer, larger};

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
@group(0) @binding(7) var layers: texture_2d<f32>;
@group(0) @binding(8) var brightness: texture_2d<f32>;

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

fn scale() -> f32 {
	return textureLoad(brightness, vec2<i32>(0), 0).r;
}

fn load_color(p: vec2<i32>, size: vec2<i32>, gray: f32) -> vec3<f32> {
	return compress(textureLoad(current, clamp(p, vec2<i32>(0), size - vec2<i32>(1)), 0).rgb, gray);
}

fn history_at(uv: vec2<f32>, gray: f32) -> vec3<f32> {
	return compress(textureSampleLevel(history, linear_sampler, uv, 0.0).rgb, gray);
}

// The history at `uv` with a Catmull-Rom filter (five taps): a plain bilinear
// sample blurs the picture a little more every frame.
fn history_bicubic(uv: vec2<f32>, size: vec2<f32>, gray: f32) -> vec3<f32> {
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
	var sum = history_at(vec2<f32>(uv12.x, uv0.y), gray) * (w12.x * w0.y);
	sum += history_at(vec2<f32>(uv0.x, uv12.y), gray) * (w0.x * w12.y);
	sum += history_at(uv12, gray) * (w12.x * w12.y);
	sum += history_at(vec2<f32>(uv3.x, uv12.y), gray) * (w3.x * w12.y);
	sum += history_at(vec2<f32>(uv12.x, uv3.y), gray) * (w12.x * w3.y);
	let total = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
	return max(sum / total, vec3<f32>(0.0));
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let gray = scale();
	let size_i = vec2<i32>(textureDimensions(current));
	let size = vec2<f32>(size_i);
	let p = vec2<i32>(in.clip.xy);
	let uv = (vec2<f32>(p) + 0.5) / size;

	let center = load_color(p, size_i, gray);
	var sum = vec3<f32>(0.0);
	var sum_squares = vec3<f32>(0.0);
	var low = vec3<f32>(1.0e9);
	var high = vec3<f32>(-1.0e9);
	var nearest = -1.0;
	var nearest_at = p;
	var layer = vec4<f32>(0.0);
	let has_layers = textureDimensions(layers).x > 1u;
	for (var y = -1; y <= 1; y++) {
		for (var x = -1; x <= 1; x++) {
			let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size_i - vec2<i32>(1));
			let c = load_color(q, size_i, gray);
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
			if (has_layers) {
				layer = larger(layer, textureLoad(layers, q, 0));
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
		motion = sky_motion(camera, uv);
	}
	let moved = with_layer(motion, layer, size);
	motion = moved.by;
	let before = uv - motion;
	let inside = all(before >= vec2<f32>(0.0)) && all(before <= vec2<f32>(1.0));
	var keep = params.p[0].x;
	if (params.p[0].z < 0.5 || !inside) {
		keep = 0.0;
	}
	// A fast thing leaves less of its history.
	keep *= 1.0 - moved.forget;
	keep *= 1.0 - 0.5 * clamp(length(motion * size) / 8.0, 0.0, 1.0);

	let sharpened = max(center + (center - mean) * params.p[0].y, vec3<f32>(0.0));
	var result = sharpened;
	if (keep > 0.0) {
		let old = clip_to_box(box_low, box_high, history_bicubic(before, size, gray));
		result = mix(sharpened, old, keep);
	}
	return vec4<f32>(expand(result, gray), 1.0);
}
