// zenith-shader: Zenith/area_light 1
// The light of a rectangle, a disc and a tube on a surface.
//
// The light of a polygon on a cosine has an exact answer. The matte part of a surface
// is a cosine, and its highlight is close to one that is stretched by a matrix, which
// is in a table for each roughness and each angle it is seen at ("Real-Time
// Polygonal-Light Shading with Linearly Transformed Cosines", Heitz, Dupuy, Hill
// and Neubelt, 2016). `examples/fit_ltc.rs` makes the table.

import package::Zenith::common::{GpuLight, KIND_RECTANGLE, KIND_TUBE};

// The table (`ltc.bin`): a square of entries with three `u32` each.
@group(0) @binding(17) var<storage, read> lobes: array<u32>;
const SIDE: u32 = 64u;
// A disc is drawn as a polygon with as many corners, as large as it.
const CORNERS: u32 = 16u;
const DISC: f32 = 1.013;
const TAU: f32 = 6.2831853;

// How a surface with one roughness gives light back to the eye.
struct Lobe {
	// From the axes of the surface to those of a cosine.
	straight: mat3x3<f32>,
	// How much of white light it gives back: x times what is mirrored at a right angle,
	// plus y times what is left to the grazing one.
	size: vec2<f32>,
}

// An entry of the table: the matrix, then the size.
struct Entry {
	matrix: vec4<f32>,
	size: vec2<f32>,
}

fn entry_at(at: vec2<u32>) -> Entry {
	let place = (min(at.y, SIDE - 1u) * SIDE + min(at.x, SIDE - 1u)) * 3u;
	var out: Entry;
	out.matrix = vec4<f32>(unpack2x16float(lobes[place]), unpack2x16float(lobes[place + 1u]));
	out.size = unpack2x16float(lobes[place + 2u]);
	return out;
}

// The lobe of a surface of `roughness` that is seen at an angle with this cosine.
fn lobe_of(roughness: f32, n_dot_v: f32) -> Lobe {
	let at = vec2<f32>(clamp(roughness, 0.0, 1.0), sqrt(clamp(1.0 - n_dot_v, 0.0, 1.0))) * f32(SIDE - 1u);
	let low = vec2<u32>(at);
	let t = fract(at);
	let a = entry_at(low);
	let b = entry_at(low + vec2<u32>(1u, 0u));
	let c = entry_at(low + vec2<u32>(0u, 1u));
	let d = entry_at(low + vec2<u32>(1u, 1u));
	let m = mix(mix(a.matrix, b.matrix, t.x), mix(c.matrix, d.matrix, t.x), t.y);
	var out: Lobe;
	out.straight = mat3x3<f32>(m.x, 0.0, m.y, 0.0, 1.0, 0.0, m.z, 0.0, m.w);
	out.size = mix(mix(a.size, b.size, t.x), mix(c.size, d.size, t.x), t.y);
	return out;
}

// The axes of a surface as the table has them: x lies on the side of the eye.
fn axes_of(normal: vec3<f32>, view: vec3<f32>) -> mat3x3<f32> {
	var x = view - normal * dot(normal, view);
	let length_of_x = length(x);
	// Seen from right above any way will do.
	let other = cross(normal, select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(normal.x) > 0.7));
	x = select(normalize(other), x / max(length_of_x, 1e-6), length_of_x > 1e-3);
	return transpose(mat3x3<f32>(x, cross(normal, x), normal));
}

// What the edge from `a` to `b` adds, for two directions (a fit to the exact arc).
fn edge(a: vec3<f32>, b: vec3<f32>) -> f32 {
	let x = dot(a, b);
	let y = abs(x);
	let p = 0.8543985 + (0.4965155 + 0.0145206 * y) * y;
	let q = 3.4175940 + (4.1616724 + y) * y;
	let v = p / q;
	return (a.x * b.y - a.y * b.x) * select(0.5 * inverseSqrt(max(1.0 - x * x, 1e-7)) - v, v, x > 0.0);
}

// A light as it lies before a surface: its middle and half its sides.
struct Shape {
	middle: vec3<f32>,
	along: vec3<f32>,
	up: vec3<f32>,
	round: bool,
}

fn corner(shape: Shape, i: u32) -> vec3<f32> {
	if (shape.round) {
		let angle = f32(i) * (TAU / f32(CORNERS));
		return shape.middle + shape.along * (cos(angle) * DISC) + shape.up * (sin(angle) * DISC);
	}
	let x = select(-1.0, 1.0, i == 1u || i == 2u);
	let y = select(-1.0, 1.0, i >= 2u);
	return shape.middle + shape.along * x + shape.up * y;
}

// The share of the light of a cosine that a shape covers, 0 to 1. `to_cosine` goes from
// the world to the space of the cosine.
fn covered(shape: Shape, to_cosine: mat3x3<f32>) -> f32 {
	var there = shape;
	there.middle = to_cosine * shape.middle;
	there.along = to_cosine * shape.along;
	there.up = to_cosine * shape.up;
	let count = select(4u, CORNERS, shape.round);
	var sum = 0.0;
	// Where the outline goes under the horizon and where it comes back: what is under
	// it does not count.
	var leaves = vec3<f32>(0.0);
	var returns = vec3<f32>(0.0);
	var last = corner(there, 0u);
	for (var i = 1u; i <= count; i++) {
		let next = corner(there, i % count);
		if (last.z > 0.0 || next.z > 0.0) {
			var from_here = last;
			var to_here = next;
			if (last.z <= 0.0) {
				from_here = mix(last, next, last.z / (last.z - next.z));
				returns = from_here;
			} else if (next.z <= 0.0) {
				to_here = mix(last, next, last.z / (last.z - next.z));
				leaves = to_here;
			}
			sum += edge(normalize(from_here), normalize(to_here));
		}
		last = next;
	}
	if (any(leaves != returns)) {
		sum += edge(normalize(leaves), normalize(returns));
	}
	// Seen from its back the corners go the other way around.
	return clamp(abs(sum), 0.0, 1.0);
}

// The shape of `light` as seen from `world`.
fn shape_of(light: GpuLight, world: vec3<f32>) -> Shape {
	var out: Shape;
	out.middle = light.position.xyz - world;
	out.along = light.axis.xyz;
	out.round = light.color.w > KIND_RECTANGLE + 0.5 && light.color.w < KIND_TUBE - 0.5;
	var across = cross(light.direction.xyz, light.axis.xyz);
	if (light.color.w > KIND_TUBE - 0.5) {
		// A tube is a rectangle that turns to who looks at it.
		across = cross(out.middle, light.axis.xyz);
	}
	out.up = across / max(length(across), 1e-6) * light.axis.w;
	return out;
}
