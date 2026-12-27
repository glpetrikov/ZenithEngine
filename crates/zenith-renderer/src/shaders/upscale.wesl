// zenith-shader: Zenith/upscale 1
// Temporal upscaling: the scene is drawn with fewer pixels than the view has, at another
// place inside them each frame, and the frames are put together at the full size.
//
// `gather` finds for each pixel of the view what this frame says about it (the samples
// near it, the nearest count most) and mixes it into what the frames before said, moved
// along the motion vectors. It keeps in the alpha how much is known of the pixel: one
// that has just come into sight takes what it gets, one that is known for long changes
// slowly. What the frames before show and this one cannot (a thing that went away) is cut
// off by the range of the colors around. But a wire that is thinner than a pixel of the
// scene is not in every frame, and is no trail: nothing is cut off where each sample of
// this frame is what the frames before have at its place. `sharpen` brings back what the mean has blurred.
// `depth_at_full_size` gives the depth to what is drawn after.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, then the inputs.
//   p[0]: x the most frames that count, y the sharpness, z 1 if there is a picture
//         from before and 0 if not.
//   p[1]: xy the jitter in pixels of the scene, zw the size of the view.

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
// How the see-through things moved (`with_layer`); one pixel: there is none.
@group(0) @binding(7) var layers: texture_2d<f32>;
// The scale of `compress`.
@group(0) @binding(8) var brightness: texture_2d<f32>;

fn scale() -> f32 {
	return textureLoad(brightness, vec2<i32>(0), 0).r;
}

fn history_at(uv: vec2<f32>, gray: f32) -> vec3<f32> {
	return compress(textureSampleLevel(history, linear_sampler, uv, 0.0).rgb, gray);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// The history with a Catmull-Rom filter (five taps): a plain bilinear sample blurs the
// picture a little more every frame. The alpha is how much is known.
fn before_at(uv: vec2<f32>, size: vec2<f32>, gray: f32) -> vec4<f32> {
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
	let middle = textureSampleLevel(history, linear_sampler, uv12, 0.0);
	var sum = history_at(vec2<f32>(uv12.x, uv0.y), gray) * (w12.x * w0.y);
	sum += history_at(vec2<f32>(uv0.x, uv12.y), gray) * (w0.x * w12.y);
	sum += compress(middle.rgb, gray) * (w12.x * w12.y);
	sum += history_at(vec2<f32>(uv3.x, uv12.y), gray) * (w3.x * w12.y);
	sum += history_at(vec2<f32>(uv12.x, uv3.y), gray) * (w12.x * w3.y);
	let total = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
	return vec4<f32>(max(sum / total, vec3<f32>(0.0)), middle.a);
}

// Where the samples are that are compared with the history.
const CROSS = array<vec2<i32>, 5>(
	vec2<i32>(0, -1), vec2<i32>(-1, 0), vec2<i32>(0, 0), vec2<i32>(1, 0), vec2<i32>(0, 1),
);

@fragment
fn gather(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
	let gray = scale();
	let size = params.p[1].zw;
	let scene_i = vec2<i32>(textureDimensions(current));
	let scene = vec2<f32>(scene_i);
	let uv = at.xy / size;
	// Where the pixel lies in the picture of the scene, which the jitter has moved.
	let place = uv * scene + params.p[1].xy;
	let middle = vec2<i32>(floor(place));
	// Pixels of the view in one of the scene.
	let ratio = max(size.x / scene.x, 1.0);

	var sum = vec3<f32>(0.0);
	var weights = 0.0;
	var plain = vec3<f32>(0.0);
	var squares = vec3<f32>(0.0);
	var low = vec3<f32>(1.0e9);
	var high = vec3<f32>(-1.0e9);
	var nearest = -1.0;
	var nearest_at = middle;
	var closest = 1.0e9;
	var layer = vec4<f32>(0.0);
	// The one in the middle and its four neighbors.
	var samples: array<vec3<f32>, 5>;
	let has_layers = textureDimensions(layers).x > 1u;
	for (var y = -1; y <= 1; y++) {
		for (var x = -1; x <= 1; x++) {
			let q = clamp(middle + vec2<i32>(x, y), vec2<i32>(0), scene_i - 1);
			let c = compress(textureLoad(current, q, 0).rgb, gray);
			if (x == 0 || y == 0) {
				samples[y * 2 + x + 2] = c;
				if (has_layers) {
					layer = larger(layer, textureLoad(layers, q, 0));
				}
			}
			let offset = vec2<f32>(middle + vec2<i32>(x, y)) + 0.5 - place;
			let away = dot(offset, offset);
			let weight = exp(-2.29 * away * mix(1.0, ratio, 0.5));
			sum += c * weight;
			weights += weight;
			closest = min(closest, away);
			plain += c;
			squares += c * c;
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
	let now = sum / max(weights, 1.0e-5);
	// How much this frame knows of the pixel: all, if a sample lies in its middle.
	let known = max(exp(-2.29 * closest * ratio * ratio), 0.02);

	// The motion of the closest thing around: the edge of what moves keeps its own.
	var motion = textureLoad(velocity, nearest_at, 0).xy;
	if (nearest <= 0.0) {
		motion = sky_motion(camera, uv);
	}
	let moved = with_layer(motion, layer, size);
	let from_uv = uv - moved.by;
	let inside = all(from_uv >= vec2<f32>(0.0)) && all(from_uv <= vec2<f32>(1.0));
	if (params.p[0].z < 0.5 || !inside) {
		return vec4<f32>(expand(now, gray), known);
	}

	let speed = length(moved.by * size);
	let mean = plain / 9.0;
	let spread = sqrt(max(squares / 9.0 - mean * mean, vec3<f32>(0.0)));
	// What stands still may differ more: that is detail, and no trail.
	let wide = mix(2.0, 1.0, clamp(speed, 0.0, 1.0));
	let old = before_at(from_uv, size, gray);
	var cut = clip_to_box(max(mean - wide * spread, low), min(mean + wide * spread, high), old.rgb);
	// How far each sample is from what was known of its place, as a part of all the
	// difference there is around.
	var apart = vec3<f32>(0.0);
	var least = min(low, old.rgb);
	var most = max(high, old.rgb);
	for (var i = 0; i < 5; i++) {
		let q = vec2<f32>(middle + CROSS[i]) + 0.5;
		let known_there = history_at((q - params.p[1].xy) / scene - moved.by, gray);
		apart = max(apart, abs(samples[i] - known_there));
		least = min(least, known_there);
		most = max(most, known_there);
	}
	let share = apart / (most - least + 0.05 * mean + vec3<f32>(1.0e-4));
	let holds = 1.0 - smoothstep(0.7, 0.95, max(share.x, max(share.y, share.z)));
	cut = mix(cut, old.rgb, holds * (1.0 - moved.forget));
	// How much was cut off: that much is not known anymore.
	let lost = clamp(length(old.rgb - cut) / (length(cut) + 0.02), 0.0, 1.0);
	var trust = min(old.a, params.p[0].x);
	trust *= 1.0 - 0.5 * clamp(speed / 16.0, 0.0, 1.0);
	trust *= 1.0 - 0.5 * lost;
	trust *= 1.0 - moved.forget;
	let all_known = trust + known;
	return vec4<f32>(expand(mix(cut, now, known / all_known), gray), all_known);
}

// The inputs of `sharpen`.
@group(0) @binding(2) var gathered: texture_2d<f32>;
@group(0) @binding(3) var sharp_brightness: texture_2d<f32>;

fn sharp_scale() -> f32 {
	return textureLoad(sharp_brightness, vec2<i32>(0), 0).r;
}

fn gathered_at(p: vec2<i32>, gray: f32) -> vec3<f32> {
	let last = vec2<i32>(textureDimensions(gathered)) - 1;
	return compress(textureLoad(gathered, clamp(p, vec2<i32>(0), last), 0).rgb, gray);
}

// Contrast to the four neighbors, held inside their range: no halos, no noise that grows.
@fragment
fn sharpen(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
	let p = vec2<i32>(at.xy);
	let gray = sharp_scale();
	let c = gathered_at(p, gray);
	let n = gathered_at(p + vec2<i32>(0, -1), gray);
	let s = gathered_at(p + vec2<i32>(0, 1), gray);
	let e = gathered_at(p + vec2<i32>(1, 0), gray);
	let w = gathered_at(p + vec2<i32>(-1, 0), gray);
	let low = min(c, min(min(n, s), min(e, w)));
	let high = max(c, max(max(n, s), max(e, w)));
	let sharp = c + (c - (n + s + e + w) * 0.25) * params.p[0].y;
	return vec4<f32>(expand(clamp(sharp, low, high), gray), 1.0);
}

// The input of `depth_at_full_size`.
@group(0) @binding(2) var scene_depth: texture_depth_2d;

@fragment
fn depth_at_full_size(@builtin(position) at: vec4<f32>) -> @builtin(frag_depth) f32 {
	let scene_i = vec2<i32>(textureDimensions(scene_depth));
	let place = at.xy / params.p[1].zw * vec2<f32>(scene_i) + params.p[1].xy;
	return textureLoad(scene_depth, clamp(vec2<i32>(floor(place)), vec2<i32>(0), scene_i - 1), 0);
}
