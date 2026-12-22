// zenith-shader: Zenith/cmaa2 1
// Conservative morphological anti-aliasing, in the way of CMAA2 (Filip
// Strugar, Intel):
//   edges:  where the color jumps to the pixel on the right and the one below.
//           An edge beside a much stronger one is not an edge.
//   find:   every corner that is the step of a slanted line (the shape of a
//           Z) is followed to both sides. The long ones go into a list.
//   shapes: a strip of pixels for every shape in the list, each pixel mixed
//           with the one across the edge. Where shapes cross, they add up, and
//           the last step takes their mean.
//   apply:  the mean of the shapes, or for a corner in no shape a light blur,
//           or the pixel as it was.
// What is in none of the shapes is not touched: that is the conservative part,
// which keeps text and textures sharp.
//
// The original writes the pixels of a shape from the compute shader into linked
// lists; here a strip is drawn with adding blending, which comes to the same.
//
// The brightness is compressed first (x / (1 + x)), so HDR light does not
// break the steps, and the mixing is done on the compressed color.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler (not used), then
//   edges: 2 the picture. find: 3 the edges, 5 the arguments of the draw, 6 the
//   list. shapes: 2 the picture, 7 the list. apply: 2 the picture, 3 the
//   edges, 4 the shapes.
//   p[0]: x the threshold of an edge, y the longest line to one side, z how much
//         a strong edge hides the ones beside it, w how much a corner in no
//         shape is blurred.

struct Params {
	p: array<vec4<f32>, 16>,
}

// The arguments of `draw_indirect`; the instances are the shapes.
struct DrawArguments {
	vertices: u32,
	shapes: atomic<u32>,
	first_vertex: u32,
	first_instance: u32,
}

// place: x and y in 14 bits each, then 1 bit: along x (not y), 1 bit: the other
// way round, 2 bits: the quality. ends: the length to the left and to the right.
struct Shape {
	place: u32,
	ends: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var edge_map: texture_2d<f32>;
@group(0) @binding(4) var mixed: texture_2d<f32>;
@group(0) @binding(5) var<storage, read_write> draw: DrawArguments;
@group(0) @binding(6) var<storage, read_write> found: array<Shape>;
@group(0) @binding(7) var<storage, read> shapes: array<Shape>;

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

const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

fn compress(c: vec3<f32>) -> vec3<f32> {
	return c / (1.0 + dot(min(c, vec3<f32>(65000.0)), LUMA));
}

fn expand(c: vec3<f32>) -> vec3<f32> {
	return c / max(1.0 - dot(c, LUMA), 0.001);
}

fn color_at(p: vec2<i32>) -> vec3<f32> {
	let last = vec2<i32>(textureDimensions(source)) - vec2<i32>(1);
	return compress(textureLoad(source, clamp(p, vec2<i32>(0), last), 0).rgb);
}

// Edges ---------------------------------------------------------------------

// The color as the eye sees its steps.
fn seen(p: vec2<i32>) -> vec3<f32> {
	return sqrt(max(color_at(p), vec3<f32>(0.0)));
}

fn jump(a: vec3<f32>, b: vec3<f32>) -> f32 {
	return dot(abs(a - b), vec3<f32>(0.299, 0.587, 0.114));
}

// x: an edge between this pixel and the one on its right; y: the one below.
@fragment
fn edges(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let here = seen(p);
	let right = seen(p + vec2<i32>(1, 0));
	let below = seen(p + vec2<i32>(0, 1));
	let step_right = jump(here, right);
	let step_below = jump(here, below);
	if (max(step_right, step_below) <= params.p[0].x) {
		return vec4<f32>(0.0);
	}
	let across = seen(p + vec2<i32>(1, 1));
	let above = seen(p + vec2<i32>(0, -1));
	let left = seen(p + vec2<i32>(-1, 0));
	// The edges that touch the ends of the one in question.
	let beside_right = max(
		max(jump(above, here), step_below),
		max(jump(seen(p + vec2<i32>(1, -1)), right), jump(right, across)),
	);
	let beside_below = max(
		max(jump(left, here), step_right),
		max(jump(seen(p + vec2<i32>(-1, 1)), below), jump(below, across)),
	);
	let e = vec2<f32>(step_right, step_below) - params.p[0].z * vec2<f32>(beside_right, beside_below);
	return vec4<f32>(step(vec2<f32>(params.p[0].x), e), 0.0, 0.0);
}

// The edges around a pixel: right, below, left, above.
fn edges_of(p: vec2<i32>) -> vec4<f32> {
	let size = vec2<i32>(textureDimensions(edge_map));
	if (any(p < vec2<i32>(0)) || any(p >= size)) {
		return vec4<f32>(0.0);
	}
	let own = textureLoad(edge_map, p, 0).xy;
	var left = 0.0;
	var above = 0.0;
	if (p.x > 0) {
		left = textureLoad(edge_map, p - vec2<i32>(1, 0), 0).x;
	}
	if (p.y > 0) {
		above = textureLoad(edge_map, p - vec2<i32>(0, 1), 0).y;
	}
	return vec4<f32>(own, left, above);
}

// Shapes --------------------------------------------------------------------

// A line along y is one along x in a picture turned by a quarter, where "right"
// is up: the four edges of a pixel in the turned picture.
fn turned(e: vec4<f32>, along_x: bool) -> vec4<f32> {
	return select(e.wxyz, e, along_x);
}

fn step_of(along_x: bool) -> vec2<i32> {
	return select(vec2<i32>(0, -1), vec2<i32>(1, 0), along_x);
}

// How much the edges at `p` look like the step of a line: x for a line that has
// its edge above the pixels on the left and below the ones on the right, y for
// the other way round.
fn step_scores(p: vec2<i32>, along_x: bool) -> vec2<f32> {
	let d = step_of(along_x);
	let e = turned(edges_of(p), along_x);
	if (e.x == 0.0 || e.y + e.w == 0.0) {
		return vec2<f32>(0.0);
	}
	let before = turned(edges_of(p - d), along_x);
	let next = turned(edges_of(p + d), along_x);
	let after = turned(edges_of(p + 2 * d), along_x);
	let normal = e.w * next.y
		* (2.0 + before.w + after.y - (e.y + next.w) - 0.7 * (after.w + before.y + e.z + next.x));
	let inverted = e.y * next.w
		* (2.0 + before.y + after.w - (e.w + next.y) - 0.7 * (after.y + before.w + e.z + next.x));
	return vec2<f32>(normal, inverted);
}

@compute @workgroup_size(8, 8)
fn find(@builtin(global_invocation_id) id: vec3<u32>) {
	let p = vec2<i32>(id.xy);
	if (any(id.xy >= textureDimensions(edge_map))) {
		return;
	}
	let flat = step_scores(p, true);
	let steep = step_scores(p, false);
	let along_x = max(flat.x, flat.y) >= max(steep.x, steep.y);
	let scores = select(steep, flat, along_x);
	let best = max(scores.x, scores.y);
	if (best <= 0.0) {
		return;
	}
	let inverted = scores.y > scores.x;
	let d = step_of(along_x);
	let longest = i32(params.p[0].y);
	var left = 1;
	var right = 1;
	var go_left = true;
	var go_right = true;
	// Both sides at once, and not much farther on one side than on the other:
	// a line has steps of about the same length.
	for (var i = 0; i < longest; i++) {
		if (go_left) {
			let e = turned(edges_of(p - d * left), along_x);
			go_left = select(e.w, e.y, inverted) > 0.5;
			left += select(0, 1, go_left);
		}
		if (go_right) {
			let e = turned(edges_of(p + d * (right + 1)), along_x);
			go_right = select(e.y, e.w, inverted) > 0.5;
			right += select(0, 1, go_right);
		}
		if (!go_left && !go_right) {
			break;
		}
		if (f32(max(left, right)) >= 1.25 * f32(min(left, right)) + 2.0) {
			break;
		}
	}
	let doubt = i32(floor(clamp(4.0 - best, 0.0, 3.0)));
	left -= doubt;
	right -= doubt;
	if (left + right < 5) {
		return;
	}
	let index = atomicAdd(&draw.shapes, 1u);
	if (index >= arrayLength(&found)) {
		return;
	}
	let kind = select(0u, 1u, along_x) | select(0u, 2u, inverted) | (u32(doubt) << 2u);
	found[index].place = u32(p.x) | (u32(p.y) << 14u) | (kind << 28u);
	found[index].ends = u32(max(left, 0)) | (u32(max(right, 0)) << 16u);
}

struct ShapeOutput {
	@builtin(position) clip: vec4<f32>,
	// The pixel with the step.
	@location(0) @interpolate(flat) place: vec2<i32>,
	@location(1) @interpolate(flat) along: vec2<i32>,
	// Where the first half of the strip takes its color from.
	@location(2) @interpolate(flat) across: vec2<i32>,
	// The part taken at a pixel i steps from the place: x + y * i, and z how
	// much of it.
	@location(3) @interpolate(flat) line: vec3<f32>,
}

@vertex
fn vs_shape(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> ShapeOutput {
	var out: ShapeOutput;
	// More shapes than the list holds: nothing to draw.
	if (instance >= arrayLength(&shapes)) {
		out.clip = vec4<f32>(0.0, 0.0, 0.0, 1.0);
		return out;
	}
	let shape = shapes[instance];
	let place = vec2<i32>(i32(shape.place & 0x3fffu), i32((shape.place >> 14u) & 0x3fffu));
	let kind = shape.place >> 28u;
	let along_x = (kind & 1u) != 0u;
	let left = i32(shape.ends & 0xffffu);
	let right = i32(shape.ends >> 16u);
	let along = step_of(along_x);
	out.place = place;
	out.along = along;
	out.across = select(vec2<i32>(-1, 0), vec2<i32>(0, -1), along_x) * select(1, -1, (kind & 2u) != 0u);
	// The slanted line goes from the middle of the run on the left to the
	// middle of the one on the right.
	let first = 1 - (left + 1) / 2;
	let last = (right + 1) / 2;
	// The middle of a run of odd length is inside of a pixel.
	let odd_left = 0.22 * f32(left & 1);
	let odd_right = 0.22 * f32(right & 1);
	let slope = 1.0 / (f32(last - first) + 1.0 - odd_left - odd_right);
	let trust = clamp(f32(left + right - i32(kind >> 2u)) * 0.15, 0.0, 1.0);
	out.line = vec3<f32>((0.5 - odd_left - f32(first)) * slope, slope, trust);
	let from_pixel = place + along * first;
	let to_pixel = place + along * last;
	let low = vec2<f32>(min(from_pixel, to_pixel));
	let high = vec2<f32>(max(from_pixel, to_pixel) + vec2<i32>(1));
	var corners = array<vec2<f32>, 6>(
		vec2<f32>(0.0, 0.0),
		vec2<f32>(1.0, 0.0),
		vec2<f32>(0.0, 1.0),
		vec2<f32>(0.0, 1.0),
		vec2<f32>(1.0, 0.0),
		vec2<f32>(1.0, 1.0),
	);
	let pixel = mix(low, high, corners[vertex]);
	let uv = pixel / vec2<f32>(textureDimensions(source));
	out.clip = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
	return out;
}

@fragment
fn fs_shape(in: ShapeOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let offset = p - in.place;
	let i = offset.x * in.along.x + offset.y * in.along.y;
	let height = in.line.x + in.line.y * f32(i);
	var part = height;
	var other = in.across;
	if (i > 0) {
		part = 1.0 - height;
		other = -in.across;
	}
	part = clamp(part * in.line.z, 0.0, 1.0);
	return vec4<f32>(mix(color_at(p), color_at(p + other), part), 1.0);
}

// The end -------------------------------------------------------------------

@fragment
fn apply(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let here = textureLoad(source, p, 0);
	let sum = textureLoad(mixed, p, 0);
	if (sum.a > 0.5) {
		return vec4<f32>(expand(sum.rgb / sum.a), here.a);
	}
	let e = edges_of(p);
	let count = e.x + e.y + e.z + e.w;
	// One edge is a straight line, two on opposite sides a thin one: both stay.
	if (count < 2.0 || (count == 2.0 && (e.x * e.z > 0.0 || e.y * e.w > 0.0))) {
		return here;
	}
	let right = edges_of(p + vec2<i32>(1, 0));
	let below = edges_of(p + vec2<i32>(0, 1));
	let left = edges_of(p + vec2<i32>(-1, 0));
	let above = edges_of(p + vec2<i32>(0, -1));
	// Many edges around are a texture or text: less of the blur.
	let around = dot(left.yzw, vec3<f32>(1.0)) + dot(right.xyw, vec3<f32>(1.0))
		+ dot(above.xzw, vec3<f32>(1.0)) + dot(below.xyz, vec3<f32>(1.0));
	let part = e * params.p[0].w * clamp(1.3 - around / 10.0, 0.0, 1.0);
	let color = color_at(p) * (1.0 - dot(part, vec4<f32>(1.0)))
		+ color_at(p + vec2<i32>(1, 0)) * part.x
		+ color_at(p + vec2<i32>(0, 1)) * part.y
		+ color_at(p + vec2<i32>(-1, 0)) * part.z
		+ color_at(p + vec2<i32>(0, -1)) * part.w;
	return vec4<f32>(expand(color), here.a);
}
