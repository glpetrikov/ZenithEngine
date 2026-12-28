// zenith-shader: Zenith/lens_flare 3
// The light of the sun that goes to and fro between the lenses of a camera, and what it
// lights on the front one: soft shapes on the line from the sun through the middle of the
// picture, a glow, a streak, and dirt. Each is a rectangle over the picture; the list is
// the parameter `elements` of the node, see `lens_flare.rs`.

import package::Zenith::common::{Camera, Lights};

struct Look {
	// The size of the picture in pixels; z: which light the sun is, w: how much of the
	// picture is looked at to tell whether the sun is hidden, as a share of the height.
	view: vec4<f32>,
	// x: how large all is, y: how bright, z: how much the clouds dim it, 0 to 1.
	lens: vec4<f32>,
	// 1 if there is a probe: x: of the sky alone, y: of the picture with fog and glass.
	probes: vec4<f32>,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> lights: Lights;
@group(0) @binding(2) var<uniform> look: Look;
@group(0) @binding(3) var depth: texture_depth_2d;
// x: the multiplier the picture has been exposed with already.
@group(0) @binding(4) var<storage, read> exposure: vec4<f32>;
// How bright the sun is in the sky and after all before it (`zenith.sun_probe`).
@group(0) @binding(5) var sun_in_sky: texture_2d<f32>;
@group(0) @binding(6) var sun_seen: texture_2d<f32>;
// The picture of an element, or the dirt; white for the others.
@group(1) @binding(0) var picture: texture_2d<f32>;
@group(1) @binding(1) var picture_sampler: sampler;

const PI: f32 = 3.14159265;
const POLYGON: u32 = 0u;
const CIRCLE: u32 = 1u;
const SPOT: u32 = 2u;
const RING: u32 = 3u;
const STREAK: u32 = 4u;
const PICTURE: u32 = 5u;
// The rest: the dirt.

const LOOKS: u32 = 64u;
// The room a rectangle has around its element, for a soft edge.
const ROOM: f32 = 1.15;

struct Element {
	// x: how far along the line, 0 the sun, 1 the middle, 2 the other side; y: to the side
	// of it, zw: half of the width and of the height, as shares of the height.
	@location(0) place: vec4<f32>,
	// w: the kind.
	@location(1) color: vec4<f32>,
	// x: how soft it is, y: the sides, z: how much darker the middle is, w: how thick a
	// ring is, as a share of its radius.
	@location(2) shape: vec4<f32>,
	// The cosine and the sine of its turn.
	@location(3) turn: vec2<f32>,
}

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	// 1 at the edge of the element, y up.
	@location(0) at: vec2<f32>,
	// Where to look in its picture.
	@location(1) uv: vec2<f32>,
	// How far along the line from the sun, -1 to 1 in the element.
	@location(2) along: f32,
	@location(3) @interpolate(flat) light: vec3<f32>,
	@location(4) @interpolate(flat) shape: vec4<f32>,
	@location(5) @interpolate(flat) kind: u32,
}

fn luminance(color: vec3<f32>) -> f32 {
	return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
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

// How much of the sun comes through what is not in the depth, 0 to 1 for each color.
fn through() -> vec3<f32> {
	let after = textureLoad(sun_seen, vec2<u32>(0u), 0).rgb;
	// Without a probe of the sky alone the other one has to tell the clouds.
	let before = select(after, textureLoad(sun_in_sky, vec2<u32>(0u), 0).rgb, look.probes.x > 0.5);
	if (look.probes.x + look.probes.y < 0.5) {
		return vec3<f32>(1.0);
	}
	// The disc of the sun is thousands of times as bright as white paper in its light, one
	// drawn by `zenith.atmosphere` a hundred times; a cloud is as bright as a few papers,
	// 6 with the sun right behind it.
	let papers = luminance(before);
	let sun = smoothstep(log2(6.0), log2(32.0), log2(max(papers, 1.0e-3)));
	var free = vec3<f32>(mix(1.0, sun, look.lens.z));
	if (look.probes.x > 0.5 && look.probes.y > 0.5) {
		// Fog, smoke and glass: how much darker the disc has become. The fog has a light of
		// its own, a few papers, which is not that of the sun.
		let own = before * min(4.0 / max(papers, 1.0e-3), 0.5);
		let left = clamp((after - own) / max(before - own, vec3<f32>(1.0e-4)), vec3<f32>(0.0), vec3<f32>(1.0));
		free *= left;
	}
	return free;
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
	// 1: as bright as white paper in this sun.
	out.light = element.color.rgb * light.color.rgb / PI * free * through() * look.lens.y;
	if (max(out.light.r, max(out.light.g, out.light.b)) <= 0.0) {
		return out;
	}
	// In shares of the height, y up, from the middle of the picture.
	let aspect = look.view.x / look.view.y;
	let sun_place = ndc * 0.5 * vec2<f32>(aspect, 1.0);
	let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u)) * 2.0 - 1.0;
	let kind = u32(element.color.w);
	out.kind = kind;
	if (kind > PICTURE) {
		// The dirt is all over the picture, and fills it whatever its shape is.
		let at = corner * 0.5 * vec2<f32>(aspect, 1.0);
		let size = vec2<f32>(textureDimensions(picture));
		let scale = max(aspect * size.y / size.x, 1.0);
		out.clip = vec4<f32>(corner, 0.5, 1.0);
		out.at = (at - sun_place) / element.place.w;
		out.uv = at * vec2<f32>(size.y / size.x, -1.0) / scale + 0.5;
		return out;
	}
	let way = length(sun_place);
	let line = select(vec2<f32>(1.0, 0.0), -sun_place / max(way, 1.0e-5), way > 1.0e-4);
	let half_size = element.place.zw * look.lens.x;
	let local = corner * ROOM * half_size;
	let turned = vec2<f32>(
		local.x * element.turn.x - local.y * element.turn.y,
		local.x * element.turn.y + local.y * element.turn.x,
	);
	let middle = sun_place * (1.0 - element.place.x)
		+ vec2<f32>(-line.y, line.x) * element.place.y * look.lens.x;
	out.clip = vec4<f32>((middle + turned) * 2.0 / vec2<f32>(aspect, 1.0), 0.5, 1.0);
	out.at = corner * ROOM;
	out.uv = out.at * vec2<f32>(0.5, -0.5) + 0.5;
	out.along = dot(turned, line) / max(half_size.x, 1.0e-5);
	// Never sharper than two pixels.
	let sharpest = 2.0 / max(half_size.y * look.view.y, 1.0);
	out.shape = vec4<f32>(clamp(element.shape.x, min(sharpest, 1.0), 1.0), element.shape.yzw);
	return out;
}

// 1 at the edge of a polygon; its corners are rounded, as those of the blades of an
// aperture are.
fn polygon(at: vec2<f32>, sides: f32) -> f32 {
	let part = 2.0 * PI / sides;
	let angle = atan2(at.y, at.x);
	let from_side = angle - part * (floor(angle / part) + 0.5);
	let sharp = length(at) * cos(from_side) / cos(part * 0.5);
	return mix(sharp, length(at), 0.22);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let texel = textureSample(picture, picture_sampler, in.uv);
	let far = length(in.at);
	let soft = in.shape.x;
	var share = vec3<f32>(0.0);
	if (in.kind == POLYGON || in.kind == CIRCLE) {
		var edge = far;
		if (in.kind == POLYGON) {
			edge = polygon(in.at, in.shape.y);
		}
		// Red is bent less than blue, so its shape is a bit larger.
		let edges = vec3<f32>(edge) / vec3<f32>(1.025, 1.0, 0.975);
		let inside = 1.0 - smoothstep(vec3<f32>(1.0 - soft), vec3<f32>(1.0), edges);
		let hollow = mix(1.0, clamp(edge * edge, 0.0, 1.0), in.shape.z);
		// Not flat: one side is brighter, as the light comes slanting through the lenses.
		share = inside * hollow * (1.0 + 0.4 * clamp(in.along, -1.0, 1.0));
	} else if (in.kind == SPOT) {
		// Bright in the middle and gone at the edge, with no edge to be seen: a hill, or
		// with less softness a peak with a wide foot.
		let rest = max(1.0 - far, 0.0);
		let hard = 1.0 - soft;
		share = vec3<f32>(rest * rest / (1.0 + 400.0 * hard * hard * far * far));
	} else if (in.kind == RING) {
		// The line has its radius in the middle, and ends at 1.
		let thick = in.shape.w;
		let edges = vec3<f32>(far) / vec3<f32>(1.01, 1.0, 0.99);
		let from_line = abs(edges - vec3<f32>(1.0 - thick)) / thick;
		share = 1.0 - smoothstep(vec3<f32>(1.0 - soft), vec3<f32>(1.0), from_line);
	} else if (in.kind == STREAK) {
		// Thin, and thinner to its ends.
		let rest = max(1.0 - abs(in.at.x), 0.0);
		let aside = in.at.y / max(0.25 + 0.75 * rest, 1.0e-3);
		let line = exp(-5.0 * aside * aside) * (1.0 - smoothstep(0.8, 1.1, abs(in.at.y)));
		share = vec3<f32>(line * rest * rest * (0.35 + 0.65 / (1.0 + 60.0 * in.at.x * in.at.x)));
	} else if (in.kind == PICTURE) {
		let edge = max(abs(in.at.x), abs(in.at.y));
		share = texel.rgb * texel.a * (1.0 - smoothstep(1.0 - soft, 1.0, edge));
	} else {
		// The dirt shows where the glow falls on it, and nowhere else.
		let rest = max(1.0 - far, 0.0);
		share = vec3<f32>(texel.r * rest * rest * (0.3 + 0.7 / (1.0 + 8.0 * far * far)));
	}
	return vec4<f32>(in.light * share * exposure.x, 0.0);
}
