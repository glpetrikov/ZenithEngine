// zenith-shader: Zenith/depth_of_field 2
// The depth of field: what is not at the distance the camera is focused on is
// blurred by the circle of confusion of its lens, in front of the focus (the
// near field) and behind it (the far field).
//
// The steps, at half the size of the picture unless said otherwise:
//   focus:      the distance in focus (one texel): given, or that of the middle
//               of the picture, followed over time.
//   setup:      the color, and the radius of the blur in the alpha: below 0 is
//               near, above 0 far.
//   near_tiles: the widest near blur in squares of 8 x 8.
//   near_reach: the same with the squares around, as far as a blur reaches.
//   far_field:  a gather over the far field only, so nothing sharp bleeds into
//               the background. Under the near field, a guess of what is behind.
//   near_field: a gather with the share of the pixel that is covered, so the
//               blur goes over the edge of a thing and over what is behind.
//   fill_far, fill_near: the gaps between the samples of the two are closed.
//   composite:  the far field, then the near field, over the full picture.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 the picture, 3 the
// depth, 4 the camera, 5 the distance in focus, 6 and 7 what the step reads, 8
// the points of the aperture.
//   p[0]: x the distance in focus in meters (0: the middle of the picture),
//         y how much of the way to a new distance is gone in this frame.
//   p[1]: x 0 for a lens, 1 for plain distances. A lens: y the focal length
//         (mm), z the f-stop, w the width of the sensor (mm). Plain: y how far
//         from the focus the blur begins, z where it is full (m).
//   p[2]: x the widest blur (a radius in pixels of the full picture), y the
//         samples.
// The points of the aperture (a circle, or a polygon with a corner for each
// blade) are the same for every pixel, so they come ready: x and y, and in z how
// far out the point is, 1 at the rim. After them the points that close the gaps
// between two samples, for a gap of 1.

import package::Zenith::common::Camera;

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var<uniform> camera: Camera;
@group(0) @binding(5) var focused: texture_2d<f32>;
@group(0) @binding(6) var input_a: texture_2d<f32>;
@group(0) @binding(7) var input_b: texture_2d<f32>;
@group(0) @binding(8) var<uniform> aperture: array<vec4<f32>, 208>;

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
// The points of a blur `aperture` has room for, and those after them.
const MOST_SAMPLES: i32 = 192;
const FILL: i32 = 16;
// The side of a square of `near_tiles`.
const TILE: i32 = 8;

// The distance of a pixel along the view, in meters.
fn distance_at(p: vec2<i32>) -> f32 {
	let last = vec2<i32>(textureDimensions(depth)) - vec2<i32>(1);
	let d = textureLoad(depth, clamp(p, vec2<i32>(0), last), 0);
	return min(camera.viewport.z / max(d, 1.0e-9), 1.0e6);
}

@fragment
fn focus(in: VertexOutput) -> @location(0) vec4<f32> {
	if (params.p[0].x > 0.0) {
		return vec4<f32>(params.p[0].x);
	}
	// The nearest of a few pixels, so a thin thing in the middle is caught.
	let middle = vec2<i32>(textureDimensions(depth)) / 2;
	var now = 1.0e6;
	for (var y = -2; y <= 2; y++) {
		for (var x = -2; x <= 2; x++) {
			now = min(now, distance_at(middle + vec2<i32>(x, y)));
		}
	}
	now = clamp(now, 0.05, 1.0e4);
	let share = params.p[0].y;
	if (share >= 1.0) {
		return vec4<f32>(now);
	}
	// As the eye judges distances: by their ratio.
	let before = max(textureLoad(focused, vec2<i32>(0), 0).x, 0.05);
	return vec4<f32>(exp2(mix(log2(before), log2(now), share)));
}

// The radius of the blur of what is `z` meters away, in pixels of the full
// picture: below 0 in front of the focus, above 0 behind it.
fn blur_radius(z: f32) -> f32 {
	let in_focus = textureLoad(focused, vec2<i32>(0), 0).x;
	let widest = params.p[2].x;
	let lens = params.p[1];
	if (lens.x > 0.5) {
		let off = clamp((abs(z - in_focus) - lens.y) / max(lens.z - lens.y, 1.0e-4), 0.0, 1.0);
		return sign(z - in_focus) * off * widest;
	}
	// The thin lens, in millimeters: the disc of a point on the sensor.
	let focal = lens.y;
	let f = max(in_focus * 1000.0, focal * 1.01);
	let zmm = max(z * 1000.0, 1.0);
	let disc = focal / lens.z * focal * (zmm - f) / (zmm * (f - focal));
	let pixels = 0.5 * disc / lens.w * f32(textureDimensions(depth).x);
	return clamp(pixels, -widest, widest);
}

@fragment
fn setup(in: VertexOutput) -> @location(0) vec4<f32> {
	let first = vec2<i32>(in.clip.xy) * 2;
	let last = vec2<i32>(textureDimensions(source)) - vec2<i32>(1);
	var radii = vec4<f32>(0.0);
	for (var i = 0; i < 4; i++) {
		radii[i] = 0.5 * blur_radius(distance_at(first + vec2<i32>(i & 1, i >> 1u)));
	}
	// Four pixels of different things: the nearest one wins if it is blurred,
	// and only the pixels like it give their color.
	let low = min(min(radii.x, radii.y), min(radii.z, radii.w));
	let high = max(max(radii.x, radii.y), max(radii.z, radii.w));
	var sum = vec3<f32>(0.0);
	var weight = 0.0;
	var reach = 0.0;
	var light = 0.0;
	for (var i = 0; i < 4; i++) {
		let c = min(textureLoad(source, min(first + vec2<i32>(i & 1, i >> 1u), last), 0).rgb, vec3<f32>(65000.0));
		var w = clamp(1.0 - abs(radii[i] - low), 0.0, 1.0);
		if (low >= -0.25 && high > 0.25) {
			// Behind the focus all of them count, but for what is much sharper
			// than the farthest. A lamp of a pixel in front of the sky would be
			// gone if only the sky did.
			w = clamp(2.0 * radii[i] / high, 0.0, 1.0);
		}
		sum += c * w;
		weight += w;
		// The blur is that of the pixel the light comes from.
		let l = (dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)) + 1.0e-4) * w;
		reach += radii[i] * l;
		light += l;
	}
	return vec4<f32>(sum / weight, select(reach / light, low, low < -0.25));
}

fn load_a(p: vec2<i32>) -> vec4<f32> {
	let last = vec2<i32>(textureDimensions(input_a)) - vec2<i32>(1);
	return textureLoad(input_a, clamp(p, vec2<i32>(0), last), 0);
}

@fragment
fn near_tiles(in: VertexOutput) -> @location(0) vec4<f32> {
	let first = vec2<i32>(in.clip.xy) * TILE;
	var widest = 0.0;
	for (var y = 0; y < TILE; y++) {
		for (var x = 0; x < TILE; x++) {
			widest = max(widest, -load_a(first + vec2<i32>(x, y)).a);
		}
	}
	return vec4<f32>(widest);
}

@fragment
fn near_reach(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let reach = i32(ceil(0.5 * params.p[2].x / f32(TILE)));
	var widest = 0.0;
	for (var y = -reach; y <= reach; y++) {
		for (var x = -reach; x <= reach; x++) {
			let blur = load_a(p + vec2<i32>(x, y)).x;
			// Only the blur that comes as far as this square.
			let away = f32(max(max(abs(x), abs(y)) - 1, 0) * TILE);
			if (blur > away) {
				widest = max(widest, blur);
			}
		}
	}
	return vec4<f32>(widest);
}

// The widest near blur that reaches a pixel.
fn reach_at(p: vec2<f32>) -> f32 {
	let last = vec2<i32>(textureDimensions(input_b)) - vec2<i32>(1);
	return textureLoad(input_b, min(vec2<i32>(p) / TILE, last), 0).x;
}

@fragment
fn far_field(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let own = load_a(p);
	let count = params.p[2].y;
	var sum = vec3<f32>(0.0);
	var weight = 0.0;
	if (own.a < -0.25) {
		// Something near is here. What is behind it is guessed from what can
		// be seen around it.
		let search = -own.a * 1.5 + 2.0;
		for (var i = 0; i < i32(count); i++) {
			let at = aperture[i];
			let s = load_a(p + vec2<i32>(round(at.xy * search)));
			let w = step(-0.25, s.a) / (1.0 + at.z * at.z * 8.0);
			sum += s.rgb * w;
			weight += w;
		}
		if (weight <= 0.0) {
			return vec4<f32>(0.0);
		}
		return vec4<f32>(sum / weight, 1.0);
	}
	if (own.a < 0.25) {
		return vec4<f32>(0.0);
	}
	let radius = max(own.a, 1.0);
	for (var i = 0; i < i32(count); i++) {
		let at = aperture[i];
		let s = load_a(p + vec2<i32>(round(at.xy * radius)));
		// A sample comes here if its own disc does. What is sharper or near
		// does not.
		let w = clamp(s.a - at.z * radius + 1.0, 0.0, 1.0) * step(0.25, s.a);
		sum += s.rgb * w;
		weight += w;
	}
	if (weight <= 0.0) {
		return vec4<f32>(own.rgb, 1.0);
	}
	return vec4<f32>(sum / weight, 1.0);
}

@fragment
fn near_field(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let reach = reach_at(in.clip.xy);
	if (reach < 0.25) {
		return vec4<f32>(0.0);
	}
	let count = params.p[2].y;
	let radius = max(reach, 1.0);
	var sum = vec3<f32>(0.0);
	var covered = 0.0;
	for (var i = 0; i < i32(count); i++) {
		let at = aperture[i];
		let s = load_a(p + vec2<i32>(round(at.xy * radius)));
		let own = -s.a;
		// The light of a sample is spread evenly over its disc.
		let disc = max(own, 1.0);
		let w = clamp(disc - at.z * radius + 1.0, 0.0, 1.0) * smoothstep(0.25, 0.75, own) / (disc * disc);
		sum += s.rgb * w;
		covered += w;
	}
	if (covered <= 0.0) {
		return vec4<f32>(0.0);
	}
	// A sample stands for its share of the area searched.
	let alpha = clamp(covered * radius * radius / count * 1.05, 0.0, 1.0);
	return vec4<f32>(sum / covered * alpha, alpha);
}

// The mean over the gap between two samples of a blur of `radius`.
fn filled(uv: vec2<f32>, radius: f32) -> vec4<f32> {
	let gap = radius * sqrt(PI / params.p[2].y);
	let texel = 1.0 / vec2<f32>(textureDimensions(input_a));
	var sum = textureSampleLevel(input_a, linear_sampler, uv, 0.0);
	for (var i = 1; i < FILL; i++) {
		let at = aperture[MOST_SAMPLES + i].xy * gap;
		sum += textureSampleLevel(input_a, linear_sampler, uv + at * texel, 0.0);
	}
	return sum / f32(FILL);
}

@fragment
fn fill_far(in: VertexOutput) -> @location(0) vec4<f32> {
	let own = textureLoad(input_a, vec2<i32>(in.clip.xy), 0);
	if (own.a <= 0.0) {
		return own;
	}
	let sum = filled(in.uv, abs(textureLoad(input_b, vec2<i32>(in.clip.xy), 0).a));
	return vec4<f32>(sum.rgb / max(sum.a, 1.0e-4), 1.0);
}

@fragment
fn fill_near(in: VertexOutput) -> @location(0) vec4<f32> {
	return filled(in.uv, reach_at(in.clip.xy));
}

// Goes over the picture by its alpha.
@fragment
fn composite(in: VertexOutput) -> @location(0) vec4<f32> {
	let radius = blur_radius(distance_at(vec2<i32>(in.clip.xy)));
	// The half size is rounded up: its texels are two pixels wide.
	let uv = in.clip.xy / (2.0 * vec2<f32>(textureDimensions(input_a)));
	let behind = textureSampleLevel(input_a, linear_sampler, uv, 0.0);
	let front = textureSampleLevel(input_b, linear_sampler, uv, 0.0);
	var share = 0.0;
	if (behind.a > 0.01) {
		share = smoothstep(0.5, 2.0, abs(radius));
	}
	let color = behind.rgb / max(behind.a, 0.01) * share * (1.0 - front.a) + front.rgb;
	return vec4<f32>(color, 1.0 - (1.0 - share) * (1.0 - front.a));
}
