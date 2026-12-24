// zenith-shader: Zenith/bokeh 2
// Bokeh: the picture is blurred by the size of the circle of confusion of a
// lens, which comes from the distance of each pixel, the focus and the lens
// (focal length, f-stop). Each pixel gathers from a disc (or a polygon, for the
// blades of the aperture); bright samples weigh more, so out-of-focus lights
// turn into discs. The sharp things in front do not bleed onto what is behind
// them.
//
// The samples of a big disc are far apart, and a light of one pixel would fall
// between them and come out as a spray of dots. So the picture is made smaller
// first (`down_first`, then `down` twice), and a sample reads the size that
// covers the gap to the next one. Only what is out of focus goes into the
// smaller pictures (its share is in the alpha), so sharp things do not leak.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 the picture, 3 the
// depth, 4 the camera, 5 to 7 the picture at a half, a quarter and an eighth
// (`down` reads the one before it at 5).
//   p[0]: x the focus distance (m), y the focal length (mm), z the f-stop, w the
//         width of the sensor (mm).
//   p[1]: x the biggest radius in pixels, y the samples, z the blades (0: a
//         circle), w the rotation of the blades (radians).
//   p[2]: x how much the brightness of a sample counts (0: not at all).

import package::Zenith::common::Camera;

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var<uniform> camera: Camera;
@group(0) @binding(5) var half: texture_2d<f32>;
@group(0) @binding(6) var quarter: texture_2d<f32>;
@group(0) @binding(7) var eighth: texture_2d<f32>;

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

const PI: f32 = 3.14159265;
const GOLDEN_ANGLE: f32 = 2.39996323;

fn distance_of(d: f32) -> f32 {
	if (d <= 0.0) {
		return 1.0e6;
	}
	return camera.viewport.z / d;
}

// The radius in pixels of the circle of confusion of a point at `z` meters.
fn confusion_radius(z: f32, width_px: f32) -> f32 {
	let focus = params.p[0].x * 1000.0;
	let focal = params.p[0].y;
	let aperture = focal / params.p[0].z;
	let zmm = z * 1000.0;
	// The thin lens: the diameter of the blur disc on the sensor, in mm.
	let diameter = aperture * focal * abs(zmm - focus) / (zmm * max(focus - focal, 1.0));
	return min(0.5 * diameter / params.p[0].w * width_px, params.p[1].x);
}

fn at(p: vec2<i32>) -> vec3<f32> {
	let size = vec2<i32>(textureDimensions(source));
	return textureLoad(source, clamp(p, vec2<i32>(0), size - vec2<i32>(1)), 0).rgb;
}

fn depth_at(p: vec2<i32>) -> f32 {
	let size = vec2<i32>(textureDimensions(source));
	return distance_of(textureLoad(depth, clamp(p, vec2<i32>(0), size - vec2<i32>(1)), 0));
}

@fragment
fn down_first(in: VertexOutput) -> @location(0) vec4<f32> {
	let first = vec2<i32>(in.clip.xy) * 2;
	let width_px = f32(textureDimensions(source).x);
	var sum = vec4<f32>(0.0);
	for (var i = 0; i < 4; i++) {
		let q = first + vec2<i32>(i & 1, i >> 1u);
		let share = clamp(confusion_radius(depth_at(q), width_px) - 0.5, 0.0, 1.0);
		sum += vec4<f32>(at(q) * share, share);
	}
	return sum * 0.25;
}

@fragment
fn down(in: VertexOutput) -> @location(0) vec4<f32> {
	let first = vec2<i32>(in.clip.xy) * 2;
	let last = vec2<i32>(textureDimensions(half)) - vec2<i32>(1);
	var sum = vec4<f32>(0.0);
	for (var i = 0; i < 4; i++) {
		sum += textureLoad(half, min(first + vec2<i32>(i & 1, i >> 1u), last), 0);
	}
	return sum * 0.25;
}

// The picture around `pixel` at `level` (0 the full size, 3 an eighth), with
// the share of it that is out of focus in the alpha.
fn sample_level(pixel: vec2<f32>, level: i32) -> vec4<f32> {
	if (level <= 0) {
		return vec4<f32>(at(vec2<i32>(pixel)), 1.0);
	}
	let uv = pixel / vec2<f32>(textureDimensions(source));
	var c = vec4<f32>(0.0);
	if (level == 1) {
		c = textureSampleLevel(half, linear_sampler, uv, 0.0);
	} else if (level == 2) {
		c = textureSampleLevel(quarter, linear_sampler, uv, 0.0);
	} else {
		c = textureSampleLevel(eighth, linear_sampler, uv, 0.0);
	}
	return vec4<f32>(c.rgb / max(c.a, 1.0e-4), c.a);
}

// The rim of the aperture in the direction `a`: a circle, or a polygon with a
// corner for each blade. The directions are spread so that every part of the
// polygon gets the same share of the samples: spread evenly by their angle, the
// corners would get a quarter less than the sides, and fade.
fn rim(a: f32) -> vec2<f32> {
	let blades = params.p[1].z;
	if (blades < 3.0) {
		return vec2<f32>(cos(a), sin(a));
	}
	let half_side = PI / blades;
	let turns = (a + params.p[1].w) / (2.0 * half_side);
	// The middle of the side, and how far along the side from there.
	let middle = (floor(turns) + 0.5) * 2.0 * half_side - params.p[1].w;
	let along = (2.0 * fract(turns) - 1.0) * sin(half_side);
	let out = vec2<f32>(cos(middle), sin(middle));
	return out * cos(half_side) + vec2<f32>(-out.y, out.x) * along;
}

// A point of the aperture (a spiral).
fn aperture(i: f32, count: f32) -> vec2<f32> {
	return rim(i * GOLDEN_ANGLE) * sqrt((i + 0.5) / count);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let width_px = f32(textureDimensions(source).x);
	let center = textureLoad(source, p, 0);
	let z_c = depth_at(p);
	let radius_c = confusion_radius(z_c, width_px);
	let count = params.p[1].y;
	// Things in focus keep their pixels; so does a blur smaller than a pixel.
	if (radius_c < 0.5) {
		return center;
	}
	let reach = radius_c;
	var sum = vec3<f32>(0.0);
	var weight = 0.0;
	// The search is the blur of this pixel itself. (A near thing that is blurred
	// does not bleed over a sharp one behind: that is for the depth of field of
	// stage 15.)
	let search = max(radius_c, 1.5);
	// The gap between two samples, in pixels, and the size that covers it.
	let gap = search * sqrt(PI / count);
	let level = clamp(i32(round(log2(max(gap, 1.0)))), 0, 3);
	for (var i = 0; i < i32(count); i++) {
		let offset = aperture(f32(i), count) * search;
		let q = p + vec2<i32>(round(offset));
		let dist = length(offset);
		let z_s = depth_at(q);
		let radius_s = confusion_radius(z_s, width_px);
		let read = sample_level(in.clip.xy + offset, level);
		let color = read.rgb;
		let l = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
		let bright = 1.0 + params.p[2].x * l;
		// The sample reaches this pixel if its own blur does; a sample that is
		// behind this pixel and sharper than it does not count.
		var w = clamp(radius_s - dist + 1.0, 0.0, 1.0) * read.a;
		if (z_s > z_c + 0.1 * z_c) {
			w = w * clamp(reach - dist + 1.0, 0.0, 1.0);
		}
		// Spread over the area of the blur disc, so a bigger disc is not brighter.
		w = w / max(radius_s * radius_s, 1.0);
		sum += color * (w * bright);
		weight += w * bright;
	}
	// The pixel itself, as one more sample.
	let own = 1.0 / max(radius_c * radius_c, 1.0);
	sum += center.rgb * own * (1.0 + params.p[2].x * dot(center.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)));
	weight += own * (1.0 + params.p[2].x * dot(center.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)));
	return vec4<f32>(sum / max(weight, 1.0e-6), center.a);
}
