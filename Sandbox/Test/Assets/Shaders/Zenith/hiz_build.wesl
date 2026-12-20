// zenith-shader: Zenith/hiz_build 1
// One level of the pyramid of the depth (see `occlusion_cull.wesl`): each
// texel is the farthest of the 2x2 texels below it, the smallest depth, as the
// depth is reversed. The first level reads the depth texture, the others the
// level before.

struct Level {
	src_offset: u32,
	src_width: u32,
	src_height: u32,
	dst_offset: u32,
	dst_width: u32,
	dst_height: u32,
	// 1: read the depth texture.
	from_depth: u32,
	pad: u32,
}

@group(0) @binding(0) var<uniform> level: Level;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var<storage, read_write> pyramid: array<f32>;

fn source(x: u32, y: u32) -> f32 {
	let cx = min(x, level.src_width - 1u);
	let cy = min(y, level.src_height - 1u);
	if (level.from_depth == 1u) {
		return textureLoad(depth, vec2<i32>(i32(cx), i32(cy)), 0);
	}
	return pyramid[level.src_offset + cy * level.src_width + cx];
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
	if (id.x >= level.dst_width || id.y >= level.dst_height) {
		return;
	}
	let x = id.x * 2u;
	let y = id.y * 2u;
	var farthest = source(x, y);
	farthest = min(farthest, source(x + 1u, y));
	farthest = min(farthest, source(x, y + 1u));
	farthest = min(farthest, source(x + 1u, y + 1u));
	pyramid[level.dst_offset + id.y * level.dst_width + id.x] = farthest;
}
