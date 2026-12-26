// zenith-shader: Zenith/compress 1
// One mip level of a texture as blocks of 4 x 4 pixels that the GPU reads
// without unpacking them: BC7 for colors and numbers, BC5 for normal maps (red
// and green only) and BC6H for light. 16 bytes a block, one invocation a block.
//
// Each block keeps two colors and, for every pixel, how far it is from the one
// to the other. The two are found along the line that the colors of the block
// lie around (the main axis of their covariance), and then moved to where the
// steps the pixels took leave the least error.

struct Job {
	// The first row of blocks, and how many blocks there are.
	first: u32,
	blocks_x: u32,
	blocks_y: u32,
	// How many blocks a row of the output has room for.
	stride: u32,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<vec4<u32>>;
@group(0) @binding(2) var<uniform> job: Job;

const ALL: u32 = 0xffffu;

// The pixels of the block, in the units of the format.
var<private> texels: array<vec4<f32>, 16>;

fn read_block(block: vec2<u32>) {
	let last = textureDimensions(source) - 1u;
	let corner = vec2<u32>(block.x, block.y + job.first) * 4u;
	for (var i = 0u; i < 16u; i++) {
		// The small levels do not fill a block: their edge goes on.
		texels[i] = textureLoad(source, min(corner + vec2<u32>(i & 3u, i >> 2u), last), 0);
	}
}

// --- The bits of a block -------------------------------------------------------

var<private> bits: vec4<u32>;
var<private> used: u32;

fn put(value: u32, count: u32) {
	let word = used >> 5u;
	let shift = used & 31u;
	bits[word] |= value << shift;
	if (shift + count > 32u) {
		bits[word + 1u] |= value >> (32u - shift);
	}
	used += count;
}

// The same with the highest bit first.
fn put_reversed(value: u32, count: u32) {
	for (var i = count; i > 0u; i--) {
		put((value >> (i - 1u)) & 1u, 1u);
	}
}

// --- Two colors for some pixels --------------------------------------------------

struct Ends {
	a: vec4<f32>,
	b: vec4<f32>,
}

fn has(pixels: u32, i: u32) -> bool {
	return ((pixels >> i) & 1u) != 0u;
}

// The ends of the line that the colors of `pixels` lie around.
fn line_of(pixels: u32, top: f32) -> Ends {
	var mean = vec4<f32>(0.0);
	for (var i = 0u; i < 16u; i++) {
		if (has(pixels, i)) {
			mean += texels[i];
		}
	}
	mean /= f32(countOneBits(pixels));
	var spread = mat4x4<f32>();
	for (var i = 0u; i < 16u; i++) {
		if (has(pixels, i)) {
			let d = (texels[i] - mean) / top;
			spread[0] += d * d.x;
			spread[1] += d * d.y;
			spread[2] += d * d.z;
			spread[3] += d * d.w;
		}
	}
	// The channel that changes the most is where the search for the axis begins.
	var axis = spread[0];
	var most = spread[0].x;
	if (spread[1].y > most) {
		axis = spread[1];
		most = spread[1].y;
	}
	if (spread[2].z > most) {
		axis = spread[2];
		most = spread[2].z;
	}
	if (spread[3].w > most) {
		axis = spread[3];
		most = spread[3].w;
	}
	if (most < 1e-12) {
		return Ends(mean, mean);
	}
	axis = normalize(axis);
	for (var step = 0u; step < 6u; step++) {
		axis = normalize(spread * axis);
	}
	var least = 1e30;
	var greatest = -1e30;
	for (var i = 0u; i < 16u; i++) {
		if (has(pixels, i)) {
			let t = dot(texels[i] - mean, axis);
			least = min(least, t);
			greatest = max(greatest, t);
		}
	}
	return Ends(
		clamp(mean + axis * least, vec4<f32>(0.0), vec4<f32>(top)),
		clamp(mean + axis * greatest, vec4<f32>(0.0), vec4<f32>(top)),
	);
}

// The part of the way from the first end to the second that each pixel took.
var<private> parts: array<f32, 16>;

// The ends that leave the least error if every pixel goes the part it went.
fn moved(ends: Ends, pixels: u32, top: f32) -> Ends {
	var aa = 0.0;
	var ab = 0.0;
	var bb = 0.0;
	var ax = vec4<f32>(0.0);
	var bx = vec4<f32>(0.0);
	for (var i = 0u; i < 16u; i++) {
		if (has(pixels, i)) {
			let b = parts[i];
			let a = 1.0 - b;
			aa += a * a;
			ab += a * b;
			bb += b * b;
			ax += texels[i] * a;
			bx += texels[i] * b;
		}
	}
	let det = aa * bb - ab * ab;
	if (det < 1e-4) {
		return ends;
	}
	return Ends(
		clamp((ax * bb - bx * ab) / det, vec4<f32>(0.0), vec4<f32>(top)),
		clamp((bx * aa - ax * ab) / det, vec4<f32>(0.0), vec4<f32>(top)),
	);
}

// The part of the way of step `step` of `last`, in 64ths, as the formats have it.
fn weight(step: f32, last: f32) -> f32 {
	return floor(step * 64.0 / last + 0.5);
}

// The color a GPU makes of two ends (whole numbers) at `w` 64ths.
fn between(a: vec4<f32>, b: vec4<f32>, w: f32) -> vec4<f32> {
	return floor((a * (64.0 - w) + b * w + 32.0) / 64.0);
}

// The step of `last` nearest to `color`.
fn nearest_step(color: vec4<f32>, a: vec4<f32>, b: vec4<f32>, last: f32) -> f32 {
	let way = b - a;
	let long = dot(way, way);
	if (long <= 0.0) {
		return 0.0;
	}
	return floor(clamp(dot(color - a, way) / long, 0.0, 1.0) * last + 0.5);
}

// --- BC7 -------------------------------------------------------------------------

// A block that is being tried and the best so far.
struct Coded {
	error: f32,
	// The numbers of the ends as they are written: two or four of them.
	ends: array<vec4<u32>, 4>,
	// The lowest bit of the ends.
	low: vec4<u32>,
	steps: array<u32, 16>,
}

// One line for the whole block: 7 bits a channel and a lowest bit for each end, 16
// steps, alpha as well (mode 6).
fn one_line(ends: Ends, opaque_block: bool) -> Coded {
	var coded: Coded;
	var made: array<vec4<f32>, 2>;
	for (var end = 0u; end < 2u; end++) {
		let color = select(ends.b, ends.a, end == 0u);
		var best = 1e30;
		// What is opaque stays so to the last bit: that takes an odd number.
		for (var low = select(0u, 1u, opaque_block); low < 2u; low++) {
			let number = clamp(floor((color - f32(low)) * 0.5 + 0.5), vec4<f32>(0.0), vec4<f32>(127.0));
			let value = number * 2.0 + f32(low);
			let off = value - color;
			let error = dot(off, off);
			if (error < best) {
				best = error;
				coded.ends[end] = vec4<u32>(number);
				coded.low[end] = low;
				made[end] = value;
			}
		}
	}
	for (var i = 0u; i < 16u; i++) {
		let step = nearest_step(texels[i], made[0], made[1], 15.0);
		let off = between(made[0], made[1], weight(step, 15.0)) - texels[i];
		coded.error += dot(off, off);
		coded.steps[i] = u32(step);
		parts[i] = step / 15.0;
	}
	return coded;
}

fn write_one_line(coded: Coded) {
	// The highest bit of the first step is not written: it has to be 0.
	let turn = coded.steps[0] > 7u;
	let a = select(0u, 1u, turn);
	let b = 1u - a;
	put(0x40u, 7u);
	for (var channel = 0u; channel < 4u; channel++) {
		put(coded.ends[a][channel], 7u);
		put(coded.ends[b][channel], 7u);
	}
	put(coded.low[a], 1u);
	put(coded.low[b], 1u);
	for (var i = 0u; i < 16u; i++) {
		put(select(coded.steps[i], 15u - coded.steps[i], turn), select(4u, 3u, i == 0u));
	}
}

// How a block is cut in two: the pixels of the second part, one bit each. The first
// 32 of the 64 the format has.
const CUTS = array<u32, 32>(
	0xccccu, 0x8888u, 0xeeeeu, 0xecc8u, 0xc880u, 0xfeecu, 0xfec8u, 0xec80u,
	0xc800u, 0xffecu, 0xfe80u, 0xe800u, 0xffe8u, 0xff00u, 0xfff0u, 0xf000u,
	0xf710u, 0x008eu, 0x7100u, 0x08ceu, 0x008cu, 0x7310u, 0x3100u, 0x8cceu,
	0x088cu, 0x3110u, 0x6666u, 0x366cu, 0x17e8u, 0x0ff0u, 0x718eu, 0x399cu,
);

// The pixel of the second part whose step is written without its highest bit.
const ANCHORS = array<u32, 32>(
	15u, 15u, 15u, 15u, 15u, 15u, 15u, 15u, 15u, 15u, 15u, 15u, 15u, 15u, 15u, 15u,
	15u, 2u, 8u, 2u, 2u, 8u, 8u, 15u, 2u, 8u, 2u, 2u, 8u, 8u, 2u, 2u,
);

// What of the colors of some pixels is not on one line, from the sums of the colors
// and of their products.
fn off_line(count: f32, sum: vec3<f32>, squares: vec3<f32>, mixed: vec3<f32>) -> f32 {
	let xx = squares - sum * sum / count;
	let xy = mixed - sum * sum.yzx / count;
	// Columns of the covariance: xy is (r g, g b, b r).
	let spread = mat3x3<f32>(
		vec3<f32>(xx.x, xy.x, xy.z),
		vec3<f32>(xy.x, xx.y, xy.y),
		vec3<f32>(xy.z, xy.y, xx.z),
	);
	var axis = spread[0];
	if (xx.y > xx.x) {
		axis = spread[1];
	}
	if (xx.z > max(xx.x, xx.y)) {
		axis = spread[2];
	}
	if (dot(axis, axis) < 1e-6) {
		return 0.0;
	}
	axis = normalize(axis);
	axis = normalize(spread * axis + axis * 1e-6);
	axis = normalize(spread * axis + axis * 1e-6);
	axis = normalize(spread * axis + axis * 1e-6);
	return max(xx.x + xx.y + xx.z - dot(axis, spread * axis), 0.0);
}

// The cut that leaves the least off two lines.
fn best_cut() -> u32 {
	var sum = vec3<f32>(0.0);
	var squares = vec3<f32>(0.0);
	var mixed = vec3<f32>(0.0);
	for (var i = 0u; i < 16u; i++) {
		let c = texels[i].rgb - texels[0].rgb;
		sum += c;
		squares += c * c;
		mixed += c * c.yzx;
	}
	var cuts = CUTS;
	var best = 0u;
	var least = 1e30;
	for (var cut = 0u; cut < 32u; cut++) {
		var sum_1 = vec3<f32>(0.0);
		var squares_1 = vec3<f32>(0.0);
		var mixed_1 = vec3<f32>(0.0);
		for (var i = 0u; i < 16u; i++) {
			if (has(cuts[cut], i)) {
				let c = texels[i].rgb - texels[0].rgb;
				sum_1 += c;
				squares_1 += c * c;
				mixed_1 += c * c.yzx;
			}
		}
		let count = f32(countOneBits(cuts[cut]));
		let left = off_line(count, sum_1, squares_1, mixed_1)
			+ off_line(16.0 - count, sum - sum_1, squares - squares_1, mixed - mixed_1);
		if (left < least) {
			least = left;
			best = cut;
		}
	}
	return best;
}

// Two lines, each for its part of the block: 6 bits a channel and a lowest bit for
// each line, 8 steps, no alpha (mode 1). Fills in the half `part` of `coded`.
fn half_line(coded: ptr<function, Coded>, part: u32, pixels: u32, ends: Ends) {
	var best = 1e30;
	var made: array<vec4<f32>, 2>;
	for (var low = 0u; low < 2u; low++) {
		// 7 bits, spread over 8: the highest is written again at the end.
		let a = clamp(floor((ends.a * (127.0 / 255.0) - f32(low)) * 0.5 + 0.5), vec4<f32>(0.0), vec4<f32>(63.0));
		let b = clamp(floor((ends.b * (127.0 / 255.0) - f32(low)) * 0.5 + 0.5), vec4<f32>(0.0), vec4<f32>(63.0));
		let seven_a = a * 2.0 + f32(low);
		let seven_b = b * 2.0 + f32(low);
		let value_a = seven_a * 2.0 + floor(seven_a / 64.0);
		let value_b = seven_b * 2.0 + floor(seven_b / 64.0);
		let off_a = (value_a - ends.a).rgb;
		let off_b = (value_b - ends.b).rgb;
		let error = dot(off_a, off_a) + dot(off_b, off_b);
		if (error < best) {
			best = error;
			(*coded).ends[part * 2u] = vec4<u32>(a);
			(*coded).ends[part * 2u + 1u] = vec4<u32>(b);
			(*coded).low[part] = low;
			made[0] = vec4<f32>(value_a.rgb, 255.0);
			made[1] = vec4<f32>(value_b.rgb, 255.0);
		}
	}
	for (var i = 0u; i < 16u; i++) {
		if (has(pixels, i)) {
			let step = nearest_step(texels[i], made[0], made[1], 7.0);
			let off = between(made[0], made[1], weight(step, 7.0)) - texels[i];
			(*coded).error += dot(off, off);
			(*coded).steps[i] = u32(step);
			parts[i] = step / 7.0;
		}
	}
}

fn write_two_lines(coded: Coded, cut: u32) {
	var cuts = CUTS;
	var anchors = ANCHORS;
	let pixels = cuts[cut];
	let anchor = anchors[cut];
	let turn = vec2<bool>(coded.steps[0] > 3u, coded.steps[anchor] > 3u);
	put(2u, 2u);
	put(cut, 6u);
	for (var channel = 0u; channel < 3u; channel++) {
		for (var part = 0u; part < 2u; part++) {
			let first = select(0u, 1u, turn[part]);
			put(coded.ends[part * 2u + first][channel], 6u);
			put(coded.ends[part * 2u + 1u - first][channel], 6u);
		}
	}
	put(coded.low[0], 1u);
	put(coded.low[1], 1u);
	for (var i = 0u; i < 16u; i++) {
		let part = select(0u, 1u, has(pixels, i));
		put(select(coded.steps[i], 7u - coded.steps[i], turn[part]), select(3u, 2u, i == 0u || i == anchor));
	}
}

@compute @workgroup_size(8, 8)
fn bc7(@builtin(global_invocation_id) id: vec3<u32>) {
	if (id.x >= job.blocks_x || id.y >= job.blocks_y) {
		return;
	}
	read_block(id.xy);
	var opaque_block = true;
	for (var i = 0u; i < 16u; i++) {
		texels[i] = floor(texels[i] * 255.0 + 0.5);
		opaque_block = opaque_block && texels[i].a == 255.0;
	}

	var ends = line_of(ALL, 255.0);
	var best = one_line(ends, opaque_block);
	for (var again = 0u; again < 2u; again++) {
		ends = moved(ends, ALL, 255.0);
		let coded = one_line(ends, opaque_block);
		if (coded.error < best.error) {
			best = coded;
		}
	}
	// Two lines are tried where one is off by more than a step or so a pixel.
	if (opaque_block && best.error > 16.0) {
		let cut = best_cut();
		var cuts = CUTS;
		let second = cuts[cut];
		let first = ALL & ~second;
		var ends_0 = line_of(first, 255.0);
		var ends_1 = line_of(second, 255.0);
		var least = best.error;
		var two: Coded;
		for (var again = 0u; again < 3u; again++) {
			var coded: Coded;
			half_line(&coded, 0u, first, ends_0);
			half_line(&coded, 1u, second, ends_1);
			if (coded.error < least) {
				least = coded.error;
				two = coded;
			}
			ends_0 = moved(ends_0, first, 255.0);
			ends_1 = moved(ends_1, second, 255.0);
		}
		if (least < best.error) {
			write_two_lines(two, cut);
			output[id.y * job.stride + id.x] = bits;
			return;
		}
	}
	write_one_line(best);
	output[id.y * job.stride + id.x] = bits;
}

// --- BC5 -------------------------------------------------------------------------

// One channel: two ends of 8 bits, 8 steps.
fn one_channel(channel: u32) -> vec2<u32> {
	var high = 0.0;
	var low = 255.0;
	for (var i = 0u; i < 16u; i++) {
		high = max(high, texels[i][channel]);
		low = min(low, texels[i][channel]);
	}
	var best = 1e30;
	var coded = vec2<u32>(0u);
	for (var again = 0u; again < 3u; again++) {
		// The first is the larger one, or the steps mean something else.
		let a = clamp(floor(high + 0.5), 0.0, 255.0);
		let b = clamp(floor(low + 0.5), 0.0, 255.0);
		if (a <= b) {
			if (best > 1e29) {
				coded = vec2<u32>(u32(a) | (u32(b) << 8u), 0u);
			}
			break;
		}
		var error = 0.0;
		var written = vec2<u32>(u32(a) | (u32(b) << 8u), 0u);
		var aa = 0.0;
		var ab = 0.0;
		var bb = 0.0;
		var ax = 0.0;
		var bx = 0.0;
		for (var i = 0u; i < 16u; i++) {
			let value = texels[i][channel];
			let step = floor(clamp((a - value) / (a - b), 0.0, 1.0) * 7.0 + 0.5);
			let t = step / 7.0;
			let off = mix(a, b, t) - value;
			error += off * off;
			aa += (1.0 - t) * (1.0 - t);
			ab += (1.0 - t) * t;
			bb += t * t;
			ax += value * (1.0 - t);
			bx += value * t;
			// 0 is the first end, 1 the second, and the ones between go on from 2.
			var number = u32(step) + 1u;
			if (step == 0.0) {
				number = 0u;
			} else if (step == 7.0) {
				number = 1u;
			}
			let at = 16u + i * 3u;
			if (at < 32u) {
				written.x |= number << at;
				if (at > 29u) {
					written.y |= number >> (32u - at);
				}
			} else {
				written.y |= number << (at - 32u);
			}
		}
		if (error < best) {
			best = error;
			coded = written;
		}
		let det = aa * bb - ab * ab;
		if (det < 1e-4) {
			break;
		}
		high = (ax * bb - bx * ab) / det;
		low = (bx * aa - ax * ab) / det;
	}
	return coded;
}

@compute @workgroup_size(8, 8)
fn bc5(@builtin(global_invocation_id) id: vec3<u32>) {
	if (id.x >= job.blocks_x || id.y >= job.blocks_y) {
		return;
	}
	read_block(id.xy);
	for (var i = 0u; i < 16u; i++) {
		texels[i] = texels[i] * 255.0;
	}
	output[id.y * job.stride + id.x] = vec4<u32>(one_channel(0u), one_channel(1u));
}

// --- BC6H ------------------------------------------------------------------------

// The brightest a 16-bit float is, as its bits.
const BRIGHTEST: u32 = 0x7bffu;
const TOP: f32 = 65535.0;

// The bits of a 16-bit float count up with the light, roughly as its logarithm: the
// format works in them, stretched over 16 bits.
fn light_number(light: f32) -> f32 {
	let half_bits = pack2x16float(vec2<f32>(clamp(light, 0.0, 65504.0), 0.0)) & 0xffffu;
	return min(f32(min(half_bits, BRIGHTEST)) * (64.0 / 31.0), TOP);
}

// The end `color` in `count` bits a channel, and what a GPU makes of them.
fn few_bits(color: vec3<f32>, count: u32) -> vec3<f32> {
	return clamp(floor(color / f32(1u << (16u - count))), vec3<f32>(0.0), vec3<f32>(f32((1u << count) - 1u)));
}

fn all_bits(number: vec3<f32>, count: u32) -> vec3<f32> {
	if (count == 16u) {
		return number;
	}
	let size = f32(1u << (16u - count));
	let inside = number * size + size * 0.5;
	let last = f32((1u << count) - 1u);
	return select(select(inside, vec3<f32>(TOP), number == vec3<f32>(last)), vec3<f32>(0.0), number == vec3<f32>(0.0));
}

@compute @workgroup_size(8, 8)
fn bc6h(@builtin(global_invocation_id) id: vec3<u32>) {
	if (id.x >= job.blocks_x || id.y >= job.blocks_y) {
		return;
	}
	read_block(id.xy);
	for (var i = 0u; i < 16u; i++) {
		let light = texels[i].rgb;
		texels[i] = vec4<f32>(light_number(light.r), light_number(light.g), light_number(light.b), 0.0);
	}
	var ends = line_of(ALL, TOP);
	for (var again = 0u; again < 2u; again++) {
		for (var i = 0u; i < 16u; i++) {
			parts[i] = nearest_step(texels[i], ends.a, ends.b, 15.0) / 15.0;
		}
		ends = moved(ends, ALL, TOP);
	}
	// The highest bit of the first step is not written: it has to be 0.
	if (nearest_step(texels[0], ends.a, ends.b, 15.0) > 7.0) {
		ends = Ends(ends.b, ends.a);
	}

	// The second end is written as what it differs from the first by. The nearer they
	// are, the more bits are left for the first: smooth skies stay smooth.
	var count = 10u;
	var differ = 10u;
	for (var try_count = 0u; try_count < 3u; try_count++) {
		let bits_a = select(select(11u, 12u, try_count == 1u), 16u, try_count == 0u);
		let bits_d = 20u - bits_a;
		let apart = abs(few_bits(ends.b.rgb, bits_a) - few_bits(ends.a.rgb, bits_a));
		if (all(apart < vec3<f32>(f32(1u << (bits_d - 1u))))) {
			count = bits_a;
			differ = bits_d;
			break;
		}
	}
	let number_a = few_bits(ends.a.rgb, count);
	let number_b = few_bits(ends.b.rgb, count);
	let made_a = vec4<f32>(all_bits(number_a, count), 0.0);
	let made_b = vec4<f32>(all_bits(number_b, count), 0.0);

	let a = vec3<u32>(number_a);
	var second = vec3<u32>(number_b);
	var mode = 0x03u;
	if (count != 10u) {
		second = bitcast<vec3<u32>>(vec3<i32>(number_b) - vec3<i32>(number_a)) & vec3<u32>((1u << differ) - 1u);
		mode = select(select(0x07u, 0x0bu, count == 12u), 0x0fu, count == 16u);
	}
	put(mode, 5u);
	for (var channel = 0u; channel < 3u; channel++) {
		put(a[channel] & 0x3ffu, 10u);
	}
	for (var channel = 0u; channel < 3u; channel++) {
		put(second[channel], differ);
		if (count > 10u) {
			put_reversed(a[channel] >> 10u, count - 10u);
		}
	}
	for (var i = 0u; i < 16u; i++) {
		let step = u32(nearest_step(texels[i], made_a, made_b, 15.0));
		if (i == 0u) {
			put(min(step, 7u), 3u);
		} else {
			put(step, 4u);
		}
	}
	output[id.y * job.stride + id.x] = bits;
}
