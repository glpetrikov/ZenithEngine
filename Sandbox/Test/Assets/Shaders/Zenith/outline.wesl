// zenith-shader: Zenith/outline 1
// The frame around the selected entities: a pixel gets the color when it is
// not a selected entity itself, and a selected one is within `radius` texels
// of it in the picture of the entity ids. So the frame is outside the object
// and does not cover it.
//
// `entity` is the id of each pixel: the number of the entity plus 1 in two
// halves of 16 bits, 0 for nothing. `selected` holds the ids to frame, sorted.

struct Params {
	color: vec4<f32>,
	// x, y, width, height of the part of the target the view draws, in pixels.
	viewport: vec4<f32>,
	// x, y: the size of the picture of ids in texels; z: the radius in texels.
	texture: vec4<f32>,
	// x: how many ids are selected.
	counts: vec4<u32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var entity: texture_2d<u32>;
@group(0) @binding(2) var<storage, read> selected: array<u32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn is_selected(id: u32) -> bool {
	var low = 0u;
	var high = params.counts.x;
	while (low < high) {
		let middle = (low + high) / 2u;
		let value = selected[middle];
		if (value == id) {
			return true;
		}
		if (value < id) {
			low = middle + 1u;
		} else {
			high = middle;
		}
	}
	return false;
}

// The id at a texel; 0 outside the picture.
fn id_at(at: vec2<i32>) -> u32 {
	let size = vec2<i32>(textureDimensions(entity));
	if (any(at < vec2<i32>(0)) || any(at >= size)) {
		return 0u;
	}
	let texel = textureLoad(entity, at, 0);
	return texel.x | (texel.y << 16u);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let local = position.xy - params.viewport.xy;
	let center = vec2<i32>(floor(local * params.texture.xy / params.viewport.zw));
	if (is_selected(id_at(center))) {
		discard;
	}
	let radius = params.texture.z;
	let reach = i32(ceil(radius));
	for (var y = -reach; y <= reach; y++) {
		for (var x = -reach; x <= reach; x++) {
			if (f32(x * x + y * y) <= radius * radius && is_selected(id_at(center + vec2<i32>(x, y)))) {
				return params.color;
			}
		}
	}
	discard;
}
