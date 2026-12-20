// zenith-shader: Zenith/occlusion_cull 1
// Leaves out the instances that are hidden behind others, and packs the rest
// next to each other for the indirect draws.
//
// An instance is hidden if its sphere is farther than the farthest thing in
// the part of the picture it covers, taken from the depth of the last frame
// (`hiz`, a pyramid: each level is the farthest of 2x2 texels of the level
// below it; see `hiz_build.wesl`). A sphere is tested at the place it had on
// the screen the frame before, so a moved camera is accounted for, a moved
// model is one frame late.
//
// Entry `cull`: one thread per instance. Entry `finish`: one thread per draw
// command, which takes the count of its batch.

struct Instance {
	v: array<vec4<f32>, 11>,
}

struct Level {
	offset: u32,
	width: u32,
	height: u32,
	pad: u32,
}

struct Params {
	// The matrix of the last frame (relative to where the camera was then).
	prev_view_proj: mat4x4<f32>,
	// xyz: where the camera is now, relative to where it was; w: near.
	delta: vec4<f32>,
	// x, y: the scale of the projection in x and y; w: 1 to keep the order of
	// the instances (hidden ones become nothing); z: 1 if the projection is
	// perspective and there is a pyramid of the last frame.
	scale: vec4<f32>,
	// x: the first instance, y: how many, z: the number of batches, w: the
	// number of levels.
	counts: vec4<u32>,
	// The levels of the pyramid, the biggest first.
	levels: array<Level, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> instances: array<Instance>;
@group(0) @binding(2) var<storage, read> spheres: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> batch_starts: array<u32>;
@group(0) @binding(4) var<storage, read_write> packed: array<Instance>;
@group(0) @binding(5) var<storage, read_write> counters: array<atomic<u32>>;
@group(0) @binding(6) var<storage, read> hiz: array<f32>;
// Six numbers a command: the five of an indexed indirect draw, then its batch.
@group(0) @binding(7) var<storage, read_write> commands: array<u32>;

// The last batch that starts at or before `index`.
fn batch_of(index: u32) -> u32 {
	var low = 0u;
	var high = params.counts.z;
	while (high - low > 1u) {
		let middle = (low + high) / 2u;
		if (batch_starts[middle] <= index) {
			low = middle;
		} else {
			high = middle;
		}
	}
	return low;
}

fn level_texel(level: u32, x: i32, y: i32) -> f32 {
	let info = params.levels[level];
	let cx = u32(clamp(x, 0, i32(info.width) - 1));
	let cy = u32(clamp(y, 0, i32(info.height) - 1));
	return hiz[info.offset + cy * info.width + cx];
}

// Is the sphere behind everything the last frame drew where it is?
fn hidden(sphere: vec4<f32>) -> bool {
	if (params.scale.z < 0.5 || sphere.w < 0.0) {
		return false;
	}
	let near = params.delta.w;
	let radius = sphere.w;
	let center = sphere.xyz + params.delta.xyz;
	let clip = params.prev_view_proj * vec4<f32>(center, 1.0);
	// The distance along the view; the nearest the sphere gets is less by its
	// radius. Close to the camera, or behind it: not tested.
	let nearest = clip.w - radius;
	if (nearest <= near * 2.0) {
		return false;
	}
	let ndc = clip.xy / clip.w;
	let extent = vec2<f32>(radius * params.scale.x, radius * params.scale.y) / nearest;
	// The rectangle on the screen in 0..1, y down.
	let low = clamp(vec2<f32>(ndc.x - extent.x, -(ndc.y + extent.y)) * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
	let high = clamp(vec2<f32>(ndc.x + extent.x, -(ndc.y - extent.y)) * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
	if (high.x <= low.x || high.y <= low.y) {
		// Off the screen the frame before: nothing is known about it.
		return false;
	}
	let first = params.levels[0];
	let span = max((high.x - low.x) * f32(first.width), (high.y - low.y) * f32(first.height));
	let top = i32(params.counts.w) - 1;
	// A level whose texels are about half the rectangle: it touches at most 3
	// by 3 of them, which are all read.
	let level = u32(clamp(i32(ceil(log2(max(span, 1.0)))) - 1, 0, top));
	let info = params.levels[level];
	let lo = vec2<i32>(floor(low * vec2<f32>(f32(info.width), f32(info.height))));
	let hi = vec2<i32>(floor(high * vec2<f32>(f32(info.width), f32(info.height))));
	// The farthest depth (the smallest, as the depth is reversed) of the
	// texels the rectangle touches.
	var farthest = 1.0;
	for (var y = lo.y; y <= min(hi.y, lo.y + 3); y++) {
		for (var x = lo.x; x <= min(hi.x, lo.x + 3); x++) {
			farthest = min(farthest, level_texel(level, x, y));
		}
	}
	// The depth of the nearest point of the sphere, with a margin.
	let depth = near / nearest;
	return depth * 1.05 < farthest;
}

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id: vec3<u32>) {
	if (id.x >= params.counts.y) {
		return;
	}
	let index = params.counts.x + id.x;
	let batch = batch_of(index);
	if (params.scale.w > 0.5) {
		// The order matters (models that blend): every instance stays at its
		// place, a hidden one as nothing, which draws no pixel.
		var kept = Instance();
		if (!hidden(spheres[index])) {
			// Counted for the stats only: the draw already counts them all.
			atomicAdd(&counters[batch], 1u);
			kept = instances[index];
		}
		packed[index] = kept;
		return;
	}
	if (hidden(spheres[index])) {
		return;
	}
	let slot = atomicAdd(&counters[batch], 1u);
	packed[batch_starts[batch] + slot] = instances[index];
}

@compute @workgroup_size(64)
fn finish(@builtin(global_invocation_id) id: vec3<u32>) {
	let command = id.x;
	if (command * 6u >= arrayLength(&commands)) {
		return;
	}
	let batch = commands[command * 6u + 5u];
	if (batch == 0xffffffffu || params.scale.w > 0.5) {
		return;
	}
	commands[command * 6u + 1u] = atomicLoad(&counters[batch]);
}
