// zenith-shader: Zenith/smaa 1
// Morphological anti-aliasing in the way of SMAA, in three steps:
//   edges:   where the brightness jumps (with local contrast adaptation),
//   weights: for each edge, the length of its run and how the run ends, from
//            which the area under the slanted line that replaces the step comes
//            out (calculated, not looked up: there are no lookup textures),
//   blend:   every pixel takes a share of the neighbor across its edge.
// The brightness is compressed first (x / (1 + x)), so HDR light does not
// break the steps, and the blend is done on the compressed color.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, then the inputs of the
// step: `edges` reads the picture; `weights` reads the edges; `blend` reads the
// picture and the weights.
//   p[0]: x the threshold of an edge, y the longest run searched (<= 32).

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var input_a: texture_2d<f32>;
@group(0) @binding(3) var input_b: texture_2d<f32>;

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

fn seen(c: vec3<f32>) -> f32 {
	let l = dot(min(c, vec3<f32>(65000.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
	return l / (1.0 + l);
}

fn clamped(p: vec2<i32>, size: vec2<i32>) -> vec2<i32> {
	return clamp(p, vec2<i32>(0), size - vec2<i32>(1));
}

fn luma_of(p: vec2<i32>) -> f32 {
	let size = vec2<i32>(textureDimensions(input_a));
	return seen(textureLoad(input_a, clamped(p, size), 0).rgb);
}

// x: an edge between this pixel and the one on its left; y: with the one above.
@fragment
fn edges(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let l = luma_of(p);
	let left = luma_of(p + vec2<i32>(-1, 0));
	let top = luma_of(p + vec2<i32>(0, -1));
	let delta = vec2<f32>(abs(l - left), abs(l - top));
	var e = step(vec2<f32>(params.p[0].x), delta);
	if (e.x + e.y == 0.0) {
		return vec4<f32>(0.0);
	}
	let right = luma_of(p + vec2<i32>(1, 0));
	let bottom = luma_of(p + vec2<i32>(0, 1));
	let left_left = luma_of(p + vec2<i32>(-2, 0));
	let top_top = luma_of(p + vec2<i32>(0, -2));
	var max_delta = max(delta.x, delta.y);
	max_delta = max(max_delta, max(abs(l - right), abs(l - bottom)));
	max_delta = max(max_delta, max(abs(left - left_left), abs(top - top_top)));
	// An edge that is much weaker than one next to it is not one.
	e *= step(vec2<f32>(max_delta), 2.0 * delta);
	return vec4<f32>(e, 0.0, 0.0);
}

fn edge_at(p: vec2<i32>) -> vec2<f32> {
	let size = vec2<i32>(textureDimensions(input_a));
	if (any(p < vec2<i32>(0)) || any(p >= size)) {
		return vec2<f32>(0.0);
	}
	return textureLoad(input_a, p, 0).rg;
}

fn channel(e: vec2<f32>, which: i32) -> f32 {
	return select(e.x, e.y, which == 1);
}

// The area of the line y(t), from a at t = 0 to b at t = 1, that is above the
// axis (`above`) or below it.
fn area(a: f32, b: f32, above: bool) -> f32 {
	let s = select(-1.0, 1.0, above);
	let u = a * s;
	let v = b * s;
	if (u <= 0.0 && v <= 0.0) {
		return 0.0;
	}
	if (u >= 0.0 && v >= 0.0) {
		return 0.5 * (u + v);
	}
	if (u > 0.0) {
		let t = u / (u - v);
		return 0.5 * u * t;
	}
	let t = u / (u - v);
	return 0.5 * v * (1.0 - t);
}

// The height of the slanted line at `x` along a run of length `len` that is
// crossed at its two ends by `e1` and `e2` (-1, 0 or 1, the side).
fn line_height(x: f32, len: f32, e1: f32, e2: f32) -> f32 {
	let h1 = 0.5 * e1;
	let h2 = 0.5 * e2;
	if (e1 != 0.0 && e1 == e2) {
		// A U: two halves that both come down to nothing in the middle.
		let half = 0.5 * len;
		if (x < half) {
			return h1 * (1.0 - x / half);
		}
		return h2 * ((x - half) / half);
	}
	return mix(h1, h2, x / len);
}

// The weights of the edge at the top (`own` = 1) or the left (`own` = 0) of
// `p`: x is how much of this pixel goes to the pixel across the edge, y how
// much of that pixel comes here.
fn run_weights(p: vec2<i32>, along: vec2<i32>, across: vec2<i32>, own: i32) -> vec2<f32> {
	if (channel(edge_at(p), own) < 0.5) {
		return vec2<f32>(0.0);
	}
	let other = 1 - own;
	let max_steps = i32(params.p[0].y);
	var d1 = 0;
	var open1 = true;
	for (var i = 1; i <= max_steps; i++) {
		if (channel(edge_at(p - along * i), own) < 0.5) {
			open1 = false;
			break;
		}
		d1 = i;
	}
	var d2 = 0;
	var open2 = true;
	for (var i = 1; i <= max_steps; i++) {
		if (channel(edge_at(p + along * i), own) < 0.5) {
			open2 = false;
			break;
		}
		d2 = i;
	}
	let start = p - along * d1;
	let end = p + along * d2;
	var e1 = 0.0;
	var e2 = 0.0;
	if (!open1) {
		let up = channel(edge_at(start - across), other) > 0.5;
		let down = channel(edge_at(start), other) > 0.5;
		e1 = select(0.0, 1.0, up && !down) - select(0.0, 1.0, down && !up);
	}
	if (!open2) {
		let up = channel(edge_at(end + along - across), other) > 0.5;
		let down = channel(edge_at(end + along), other) > 0.5;
		e2 = select(0.0, 1.0, up && !down) - select(0.0, 1.0, down && !up);
	}
	if (e1 == 0.0 && e2 == 0.0) {
		return vec2<f32>(0.0);
	}
	let len = f32(d1 + d2 + 1);
	let c = f32(d1) + 0.5;
	let a = line_height(c - 0.5, len, e1, e2);
	let b = line_height(c + 0.5, len, e1, e2);
	return vec2<f32>(area(a, b, false), area(a, b, true));
}

@fragment
fn weights(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let top = run_weights(p, vec2<i32>(1, 0), vec2<i32>(0, 1), 1);
	let left = run_weights(p, vec2<i32>(0, 1), vec2<i32>(1, 0), 0);
	return vec4<f32>(top.x, top.y, left.x, left.y);
}

fn compress(c: vec3<f32>) -> vec3<f32> {
	let l = dot(min(c, vec3<f32>(65000.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
	return c / (1.0 + l);
}

fn expand(c: vec3<f32>) -> vec3<f32> {
	let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
	return c / max(1.0 - l, 0.001);
}

fn weights_at(p: vec2<i32>) -> vec4<f32> {
	let size = vec2<i32>(textureDimensions(input_b));
	if (any(p < vec2<i32>(0)) || any(p >= size)) {
		return vec4<f32>(0.0);
	}
	return textureLoad(input_b, p, 0);
}

fn color_at(p: vec2<i32>) -> vec3<f32> {
	let size = vec2<i32>(textureDimensions(input_a));
	return compress(textureLoad(input_a, clamped(p, size), 0).rgb);
}

@fragment
fn blend(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let mine = weights_at(p);
	let w_up = mine.x;
	let w_left = mine.z;
	// The pixel below owns the edge under this pixel; the one to the right owns
	// the edge on this pixel's right.
	let w_down = weights_at(p + vec2<i32>(0, 1)).y;
	let w_right = weights_at(p + vec2<i32>(1, 0)).w;
	let here = textureLoad(input_a, p, 0);
	var total = w_up + w_left + w_down + w_right;
	if (total < 1.0e-4) {
		return here;
	}
	var scale = 1.0;
	if (total > 1.0) {
		scale = 1.0 / total;
		total = 1.0;
	}
	var color = color_at(p) * (1.0 - total);
	color += color_at(p + vec2<i32>(0, -1)) * w_up * scale;
	color += color_at(p + vec2<i32>(-1, 0)) * w_left * scale;
	color += color_at(p + vec2<i32>(0, 1)) * w_down * scale;
	color += color_at(p + vec2<i32>(1, 0)) * w_right * scale;
	return vec4<f32>(expand(color), here.a);
}
