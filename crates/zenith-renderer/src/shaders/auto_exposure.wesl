// zenith-shader: Zenith/auto_exposure 2
// Automatic exposure: a histogram of the brightness of the picture, its mean
// without the darkest and the brightest parts, and an exposure that moves to it
// over time, like an eye.

struct Params {
	// x: log2 of the darkest luminance counted, y: the width of the range in
	// log2, z and w: the size of the picture.
	range: vec4<f32>,
	// x: the compensation in EV, y and z: the least and the most the picture is
	// multiplied by, in EV, w: the seconds since the last frame.
	exposure: vec4<f32>,
	// x: the speed up and y: down (the eye adapts), z and w: the shares of the
	// darkest and the brightest pixels left out.
	speed: vec4<f32>,
}

const BINS: u32 = 256u;

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> histogram: array<atomic<u32>, 256>;
// x: the exposure, y: the adapted log2 luminance, z: 1 once it was measured.
@group(0) @binding(3) var<storage, read_write> state: vec4<f32>;

@compute @workgroup_size(8, 8)
fn build(@builtin(global_invocation_id) id: vec3<u32>) {
	let size = vec2<u32>(u32(params.range.z), u32(params.range.w));
	// Every second pixel each way: enough for a mean.
	let at = id.xy * 2u;
	if (any(at >= size)) {
		return;
	}
	let color = textureLoad(picture, vec2<i32>(at), 0).rgb;
	let luminance = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
	var bin = 0u;
	if (luminance > 2.5e-7) {
		let t = clamp((log2(luminance) - params.range.x) / params.range.y, 0.0, 1.0);
		bin = 1u + u32(t * f32(BINS - 2u));
	}
	atomicAdd(&histogram[bin], 1u);
}

@compute @workgroup_size(1)
fn adapt() {
	var counts: array<u32, 256>;
	var total = 0u;
	for (var i = 0u; i < BINS; i++) {
		counts[i] = atomicExchange(&histogram[i], 0u);
		// Bin 0 is black: it is not light to adapt to.
		if (i > 0u) {
			total += counts[i];
		}
	}
	if (total == 0u) {
		return;
	}
	let from_count = f32(total) * params.speed.z;
	let to_count = f32(total) * (1.0 - params.speed.w);
	var passed = 0.0;
	var sum = 0.0;
	var weight = 0.0;
	for (var i = 1u; i < BINS; i++) {
		let count = f32(counts[i]);
		let used = max(min(passed + count, to_count) - max(passed, from_count), 0.0);
		passed += count;
		let log_luminance = params.range.x + (f32(i - 1u) + 0.5) / f32(BINS - 2u) * params.range.y;
		sum += used * log_luminance;
		weight += used;
	}
	if (weight <= 0.0) {
		return;
	}
	let measured = sum / weight;
	var adapted = measured;
	if (state.z > 0.5) {
		let speed = select(params.speed.y, params.speed.x, measured > state.y);
		adapted = state.y + (measured - state.y) * (1.0 - exp(-params.exposure.w * speed));
	}
	// 0.18, middle gray, over the mean luminance.
	let ev = clamp(log2(0.18) - adapted, params.exposure.y, params.exposure.z) + params.exposure.x;
	state = vec4<f32>(exp2(ev), adapted, 1.0, 0.0);
}
