// zenith-shader: Zenith/mirror_probes 1
// What a reflection probe has for a surface that mirrors: the picture of the room it
// stands in, read where the ray meets the walls of its box. For
// `zenith.reflections`, and for what light goes through (`standard.wesl`), which is
// not in the depth that node works on.

const PI: f32 = 3.14159265;

struct Probe {
	// Where the picture was taken from, relative to the camera; w: how strong it is.
	place: vec4<f32>,
	// The axes of the box.
	axis_x: vec4<f32>,
	axis_y: vec4<f32>,
	axis_z: vec4<f32>,
	// The middle of the box along its axes, seen from the place; w: the blend distance.
	middle: vec4<f32>,
	// Half the sides; w: the layer of the picture.
	half_size: vec4<f32>,
}

// The sky and the pictures of the probes: around, and down.
fn place_in_picture(pictures: texture_2d_array<f32>, direction: vec3<f32>, level: f32) -> vec2<f32> {
	let edge = 0.5 / f32(textureDimensions(pictures, u32(ceil(level))).y);
	return vec2<f32>(
		fract(atan2(direction.z, direction.x) / (2.0 * PI) + 0.5),
		clamp(acos(clamp(direction.y, -1.0, 1.0)) / PI, edge, 1.0 - edge),
	);
}

// What one probe has for a surface at `world` that mirrors to `way`; `left` is what the
// probes before did not know. The light is times the share this one knows, the alpha.
fn from_probe(
	probe: Probe,
	pictures: texture_2d_array<f32>,
	picture_sampler: sampler,
	world: vec3<f32>,
	normal: vec3<f32>,
	way: vec3<f32>,
	level: f32,
	left: f32,
) -> vec4<f32> {
	let box = mat3x3<f32>(probe.axis_x.xyz, probe.axis_y.xyz, probe.axis_z.xyz);
	let half_size = probe.half_size.xyz;
	let blend = max(probe.middle.w, 1e-3);
	let at = (world - probe.place.xyz) * box - probe.middle.xyz;
	// The outside of a wall is not of the room, the inside is.
	let from_wall = at + normal * box * blend;
	let gap = length(max(abs(from_wall) - half_size, vec3<f32>(0.0)));
	let share = clamp(1.0 - gap / blend, 0.0, 1.0) * left;
	if (share <= 0.0) {
		return vec4<f32>(0.0);
	}
	// Where the ray meets the wall, seen from where the picture was taken.
	let to = way * box;
	let safe = select(to, vec3<f32>(1e-5), abs(to) < vec3<f32>(1e-5));
	let from_here = clamp(at, -half_size, half_size);
	let ends = (sign(safe) * half_size - from_here) / safe;
	let seen = from_here + to * min(ends.x, min(ends.y, ends.z)) + probe.middle.xyz;
	let direction = normalize(box * seen);
	let light = textureSampleLevel(
		pictures, picture_sampler, place_in_picture(pictures, direction, level), i32(probe.half_size.w), level,
	).rgb;
	return vec4<f32>(light * (probe.place.w * share), share);
}
