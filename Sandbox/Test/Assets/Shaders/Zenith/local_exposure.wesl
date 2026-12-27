// zenith-shader: Zenith/local_exposure 1
// Another exposure for each part of the picture, so the sun behind a window and the
// corner by a lamp can both be seen.
//
// `fill` (compute) cuts the picture into tiles and sorts the light of each into bins by
// its strength; `blur` mixes them with their neighbors. That gives how bright the
// surroundings of a pixel are without what is much brighter or darker than it, so an
// edge between light and dark gets no halo. `apply` brings only that surroundings nearer
// to middle gray, and leaves the detail in them. The picture is exposed after it.

// How the strength goes into the bins: log2 from MIN_LOG on.
const MIN_LOG: f32 = -22.0;
const LOG_RANGE: f32 = 38.0;
const BINS: u32 = 32u;
// The looks at a tile on a side.
const LOOKS: u32 = 16u;
// The bins of a tile count in whole numbers.
const UNIT: f32 = 1024.0;
const MIDDLE_GRAY: f32 = 0.18;

fn strength_of(color: vec3<f32>) -> f32 {
	let l = dot(max(color, vec3<f32>(0.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
	return clamp(log2(max(l, 1.0e-7)), MIN_LOG, MIN_LOG + LOG_RANGE);
}

@group(0) @binding(0) var picture: texture_2d<f32>;
// x: the sum of the strengths, y: how many there are, z: the mean of the whole tile.
@group(0) @binding(1) var before: texture_3d<f32>;
@group(0) @binding(2) var result: texture_storage_3d<rgba16float, write>;

var<workgroup> counts: array<atomic<u32>, BINS>;
var<workgroup> whole: atomic<u32>;

// A workgroup is a tile.
@compute @workgroup_size(16, 16)
fn fill(
	@builtin(workgroup_id) tile: vec3<u32>,
	@builtin(local_invocation_id) look: vec3<u32>,
	@builtin(local_invocation_index) index: u32,
) {
	let size = vec2<f32>(textureDimensions(picture));
	let tiles = vec2<f32>(textureDimensions(result).xy);
	let at = (vec2<f32>(tile.xy) + (vec2<f32>(look.xy) + 0.5) / f32(LOOKS)) / tiles * size;
	let color = textureLoad(picture, min(vec2<u32>(at), textureDimensions(picture) - 1u), 0).rgb;
	let share = (strength_of(color) - MIN_LOG) / LOG_RANGE;
	atomicAdd(&whole, u32(share * UNIT));
	let bin = clamp(share * f32(BINS) - 0.5, 0.0, f32(BINS) - 1.0);
	let upper = u32(fract(bin) * UNIT);
	atomicAdd(&counts[u32(bin)], u32(UNIT) - upper);
	atomicAdd(&counts[min(u32(bin) + 1u, BINS - 1u)], upper);
	workgroupBarrier();
	if (index < BINS) {
		let all = f32(LOOKS * LOOKS) * UNIT;
		let count = f32(atomicLoad(&counts[index])) / all;
		let middle = (f32(index) + 0.5) / f32(BINS) * LOG_RANGE + MIN_LOG;
		let mean = f32(atomicLoad(&whole)) / all * LOG_RANGE + MIN_LOG;
		textureStore(result, vec3<u32>(tile.xy, index), vec4<f32>(middle * count, count, mean, 0.0));
	}
}

@compute @workgroup_size(4, 4, 4)
fn blur(@builtin(global_invocation_id) id: vec3<u32>) {
	let size = vec3<i32>(textureDimensions(before));
	let at = vec3<i32>(id);
	if (any(at >= size)) {
		return;
	}
	var sum = vec4<f32>(0.0);
	for (var z = -1; z <= 1; z++) {
		for (var y = -1; y <= 1; y++) {
			for (var x = -1; x <= 1; x++) {
				let step = vec3<i32>(x, y, z);
				let weight = f32((2 - abs(x)) * (2 - abs(y)) * (2 - abs(z))) / 64.0;
				sum += textureLoad(before, clamp(at + step, vec3<i32>(0), size - 1), 0) * weight;
			}
		}
	}
	textureStore(result, id, sum);
}

struct Params {
	// x: the contrast that is left of what is brighter than middle gray, y: of what is
	// darker, z: the strength of the detail, w: how much the plain mean of the tiles counts.
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var bins: texture_3d<f32>;
// x: the multiplier of the automatic exposure.
@group(0) @binding(4) var<storage, read> exposure: vec4<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn apply(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
	let texel = textureLoad(source, vec2<i32>(at.xy), 0);
	let uv = at.xy / vec2<f32>(textureDimensions(source));
	let p = params.p[0];
	let own = strength_of(texel.rgb);
	let bin = textureSampleLevel(bins, linear_sampler, vec3<f32>(uv, (own - MIN_LOG) / LOG_RANGE), 0.0);
	let mean = textureSampleLevel(bins, linear_sampler, vec3<f32>(uv, 0.5), 0.0).z;
	let near = select(own, bin.x / max(bin.y, 1.0e-6), bin.y > 1.0e-4);
	let around = mix(near, mean, p.w);
	let middle = log2(MIDDLE_GRAY / max(exposure.x, 1.0e-7));
	let contrast = select(p.y, p.x, around > middle);
	let wanted = middle + (around - middle) * contrast + (own - around) * p.z;
	let gain = exp2(clamp(wanted - own, -12.0, 12.0)) * exposure.x;
	return vec4<f32>(min(texel.rgb * gain, vec3<f32>(65000.0)), texel.a);
}
