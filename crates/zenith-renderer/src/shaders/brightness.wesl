// zenith-shader: Zenith/brightness 1
// One pixel: what makes the middle of a picture gray. For the passes that mix the frames
// before the exposure is known (`temporal.wesl`); it need not be exact, and it may change from
// frame to frame, as nothing that is kept is scaled by it.
//
// Group 0: 1 a linear clamping sampler, 2 the picture.

@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
	var sum = 0.0;
	var count = 0.0;
	for (var y = 0; y < 16; y++) {
		for (var x = 0; x < 16; x++) {
			let uv = (vec2<f32>(f32(x), f32(y)) + 0.5) / 16.0;
			let c = textureSampleLevel(source, linear_sampler, uv, 0.0).rgb;
			let light = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
			// Black is not light to adapt to (`zenith.auto_exposure` does the same): a
			// lamp in a black room is not a thousand times too bright.
			if (light > 2.4e-7) {
				sum += log2(min(light, 1.0e4));
				count += 1.0;
			}
		}
	}
	return vec4<f32>(clamp(0.18 / exp2(sum / max(count, 1.0)), 1.0e-4, 1.0e4), 0.0, 0.0, 1.0);
}
