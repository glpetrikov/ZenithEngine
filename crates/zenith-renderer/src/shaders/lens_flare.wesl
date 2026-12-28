// zenith-shader: Zenith/lens_flare 1
// The light of the sun that goes to and fro between the lenses of a camera: polygons
// in the shape of the aperture, thin rings, pieces of a rainbow, and the glow around the
// sun. Each is a square over the picture, placed on the line from the sun through the
// middle; `lens_flare.rs` has the list.

import package::Zenith::common::{Camera, Lights};

struct Look {
	// The size of the picture in pixels; z: which light the sun is, w: how much of the
	// picture is looked at to tell whether the sun is hidden, as a share of the height.
	view: vec4<f32>,
	// x: the blades of the aperture, y: their turn, z: how large all is, w: how bright.
	lens: vec4<f32>,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> lights: Lights;
@group(0) @binding(2) var<uniform> look: Look;
@group(0) @binding(3) var depth: texture_depth_2d;
// x: the multiplier the picture has been exposed with already.
@group(0) @binding(4) var<storage, read> exposure: vec4<f32>;

const PI: f32 = 3.14159265;
const POLYGON: u32 = 0u;
const RING: u32 = 1u;
const RAINBOW: u32 = 2u;
// The rest: GLOW.

const LOOKS: u32 = 64u;

struct Element {
	// x: how far along the line, 0 the sun, 1 the middle, 2 the other side; y: to the side
	// of it and z: the radius, as shares of the height; w: the kind.
	@location(0) place: vec4<f32>,
	// w: how far the colors are apart, as a share of the radius.
	@location(1) color: vec4<f32>,
	// x: how much of a polygon its rim is, y: how soft the edge is, z: the turn.
	@location(2) shape: vec4<f32>,
}

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	// 1 at the radius of the element; x goes along the line, from the sun.
	@location(0) at: vec2<f32>,
	// The same, with x to the right of the picture and y up.
	@location(1) upright: vec2<f32>,
	@location(2) @interpolate(flat) light: vec3<f32>,
	@location(3) @interpolate(flat) shape: vec4<f32>,
	@location(4) @interpolate(flat) kind: u32,
}

// How much of the sun is seen, 0 to 1: the share of a small disc around it with nothing
// before the sky. What is beyond the edge of the picture is not known, and counts as
// hidden, so the light goes out softly there as well.
fn seen(sun: vec2<f32>) -> f32 {
	let size = textureDimensions(depth);
	let radius = look.view.w * vec2<f32>(look.view.y / look.view.x, 1.0);
	var free = 0.0;
	for (var i = 0u; i < LOOKS; i++) {
		let far = sqrt((f32(i) + 0.5) / f32(LOOKS));
		let turn = f32(i) * 2.39996323;
		let at = sun + far * radius * vec2<f32>(cos(turn), sin(turn));
		if (all(at >= vec2<f32>(0.0)) && all(at < vec2<f32>(1.0))) {
			free += select(0.0, 1.0, textureLoad(depth, vec2<u32>(at * vec2<f32>(size)), 0) <= 0.0);
		}
	}
	return free / f32(LOOKS);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32, element: Element) -> VertexOutput {
	var out: VertexOutput;
	// Behind the far plane: not drawn.
	out.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
	let light = lights.directional[u32(look.view.z)];
	let sun = camera.view_proj * vec4<f32>(-light.direction.xyz, 0.0);
	if (sun.w <= 1.0e-4) {
		return out;
	}
	let ndc = sun.xy / sun.w - camera.jitter.xy;
	let free = seen(ndc * vec2<f32>(0.5, -0.5) + 0.5);
	if (free <= 0.0) {
		return out;
	}
	// In shares of the height, y up, from the middle of the picture.
	let aspect = look.view.x / look.view.y;
	let place = ndc * 0.5 * vec2<f32>(aspect, 1.0);
	let way = length(place);
	let along = select(vec2<f32>(1.0, 0.0), -place / max(way, 1.0e-5), way > 1.0e-4);
	let aside = vec2<f32>(-along.y, along.x);
	let kind = u32(element.place.w);
	let radius = element.place.z * look.lens.z;
	// Room for a soft edge and for the colors beside it.
	let corner = (vec2<f32>(f32(index & 1u), f32(index >> 1u)) * 2.0 - 1.0) * 1.25;
	let middle = place * (1.0 - element.place.x) + aside * element.place.y * look.lens.z;
	let at = middle + (along * corner.x + aside * corner.y) * radius;
	out.clip = vec4<f32>(at * 2.0 / vec2<f32>(aspect, 1.0), 0.5, 1.0);
	out.at = corner;
	out.upright = along * corner.x + aside * corner.y;
	out.shape = vec4<f32>(element.shape.xyz, element.color.w);
	out.kind = kind;
	// With the sun in the middle there is no line for the side to be a side of.
	let has_side = select(1.0, smoothstep(0.02, 0.15, way), kind == RING || kind == RAINBOW);
	// 1: as bright as white paper in this sun.
	out.light = element.color.rgb * light.color.rgb / PI * free * has_side * look.lens.w;
	return out;
}

// 1 at the edge of the polygon of the aperture.
fn polygon(at: vec2<f32>) -> f32 {
	let part = 2.0 * PI / look.lens.x;
	let angle = atan2(at.y, at.x) - look.lens.y;
	let from_side = angle - part * (floor(angle / part) + 0.5);
	return length(at) * cos(from_side) / cos(part * 0.5);
}

// The colors from red (0) to violet (1), and black beyond.
fn spectrum(at: f32) -> vec3<f32> {
	let x = vec3<f32>(at) - vec3<f32>(0.2, 0.5, 0.78);
	let color = exp(-x * x * vec3<f32>(28.0, 34.0, 34.0));
	// Violet has some red again.
	return color + vec3<f32>(0.25, 0.0, 0.0) * exp(-(at - 0.95) * (at - 0.95) * 60.0);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let far = length(in.at);
	var share = vec3<f32>(0.0);
	if (in.kind == POLYGON) {
		// Each color is bent another way, so it has a size of its own.
		let sizes = vec3<f32>(1.0 + in.shape.w, 1.0, 1.0 - in.shape.w);
		let edge = vec3<f32>(polygon(in.upright)) / sizes;
		let inside = 1.0 - smoothstep(vec3<f32>(1.0 - in.shape.y), vec3<f32>(1.0), edge);
		let rim = clamp(edge, vec3<f32>(0.0), vec3<f32>(1.0));
		share = inside * mix(vec3<f32>(1.0), rim * rim * rim * rim, in.shape.x);
	} else if (in.kind == RING) {
		let from_line = (vec3<f32>(far) - vec3<f32>(1.0 + in.shape.w, 1.0, 1.0 - in.shape.w)) / in.shape.y;
		// In pieces: long ones and short ones, as the rim of a lens cuts it.
		let turn = atan2(in.at.y, in.at.x) + in.shape.z;
		let pieces = smoothstep(-0.35, 0.45, sin(turn * 2.0) + 0.6 * sin(turn * 5.0 + 1.3));
		share = exp(-from_line * from_line) * pieces;
	} else if (in.kind == RAINBOW) {
		let turn = atan2(in.at.y, in.at.x) - in.shape.z;
		let from_middle = abs(turn - 2.0 * PI * round(turn / (2.0 * PI))) / in.shape.x;
		let ends = 1.0 - smoothstep(0.3, 1.0, from_middle);
		share = spectrum((1.0 - far) / in.shape.y) * ends;
	} else {
		// Bright at the sun and gone at the edge, with no edge to be seen.
		let rest = max(1.0 - far, 0.0);
		share = vec3<f32>(rest * rest * (0.25 + 0.75 / (1.0 + 60.0 * far * far)));
	}
	return vec4<f32>(in.light * share * exposure.x, 0.0);
}
