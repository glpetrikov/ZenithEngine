// zenith-shader: Zenith/depth_resolve 2
// One depth per pixel from a multisampled depth texture: the nearest of the
// samples (the largest, as the depth is reversed). `fs_same` copies every sample
// into a texture that has as many.

@group(0) @binding(0) var depth: texture_depth_multisampled_2d;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

struct Out {
	@builtin(frag_depth) depth: f32,
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> Out {
	let pixel = vec2<i32>(position.xy);
	let samples = i32(textureNumSamples(depth));
	var nearest = 0.0;
	for (var i = 0; i < samples; i++) {
		nearest = max(nearest, textureLoad(depth, pixel, i));
	}
	return Out(nearest);
}

@fragment
fn fs_same(@builtin(position) position: vec4<f32>, @builtin(sample_index) index: u32) -> Out {
	return Out(textureLoad(depth, vec2<i32>(position.xy), i32(index)));
}
