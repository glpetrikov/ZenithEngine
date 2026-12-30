// zenith-shader: Zenith/brdf 3
// How a surface gives light back: the functions `standard.wesl` is made of, and
// a shader of a project may use.
//
// The highlight is the microfacet model with the distribution of GGX, the
// height-correlated masking of Smith and the Fresnel of Schlick; the matte part
// is Lambert, less what the highlight took. The light that bounces more than
// once between the facets is added back, so rough metal does not get dark.
//
// Three parts are there for the materials that have them: `anisotropy` (the
// highlight is longer one way), `cloth` (fibers that stand up and shine at the
// edges, by Estevez and Kulla) and `coat` (a clear varnish over it all). What a
// part gives back does not reach what is under it.

const PI: f32 = 3.14159265;

// The roughness lights are mirrored with is at least this: a smoother surface
// would have a highlight smaller than a pixel, brighter than the picture holds.
const SMOOTHEST: f32 = 0.089;
const BRIGHTEST: f32 = 2048.0;

// What a varnish mirrors at a right angle.
@if(coat) const COAT: f32 = 0.04;

// A surface, ready for the lights.
struct Facets {
	// The angle the lamp takes up to its edge, 0 for a point (`for_ball`).
	ball: f32,
	normal: vec3<f32>,
	// To the camera.
	view: vec3<f32>,
	n_dot_v: f32,
	// The color of the matte part.
	diffuse: vec3<f32>,
	// What is mirrored at a right angle, and at a grazing one.
	f0: vec3<f32>,
	f90: f32,
	// The square of the roughness, for the lights.
	a: f32,
	// What the light that bounces again adds: a factor for the mirrored part.
	again: vec3<f32>,
	// The way the highlight is long, the way across it, and `a` for the two.
	@if(anisotropy) along: vec3<f32>,
	@if(anisotropy) across: vec3<f32>,
	@if(anisotropy) stretch: vec2<f32>,
	// The color of the fibers, the square of their roughness, how much of white
	// light white ones give back, and what they leave for the surface.
	@if(cloth) fiber: vec3<f32>,
	@if(cloth) fiber_a: f32,
	@if(cloth) fiber_share: f32,
	@if(cloth) under_cloth: f32,
	// The varnish: its normal, how strong it is, the square of its roughness for the
	// lights, how much it mirrors of the light from all sides, and what it leaves.
	@if(coat) coat_normal: vec3<f32>,
	@if(coat) coat_n_dot_v: f32,
	@if(coat) coat: f32,
	@if(coat) coat_a: f32,
	@if(coat) coat_share: f32,
	@if(coat) under_coat: f32,
}

fn pow5(x: f32) -> f32 {
	let x2 = x * x;
	return x2 * x2 * x;
}

fn fresnel(f0: vec3<f32>, f90: f32, cosine: f32) -> vec3<f32> {
	return f0 + (vec3<f32>(f90) - f0) * pow5(1.0 - cosine);
}

// The share of the facets that look along the half vector.
fn ggx(n_dot_h: f32, a: f32) -> f32 {
	let along = n_dot_h * a;
	let k = a / max(1.0 - n_dot_h * n_dot_h + along * along, 1e-7);
	return k * k / PI;
}

// The share of the facets that are lit and seen, over 4 (n.l) (n.v).
fn smith(n_dot_v: f32, n_dot_l: f32, a: f32) -> f32 {
	return 0.5 / max(mix(2.0 * n_dot_l * n_dot_v, n_dot_l + n_dot_v, a), 1e-5);
}

// How much of the light from all sides a surface mirrors, summed over the lobe
// of GGX: x times `f0`, plus y times `f90` (the fit of Karis to the usual lookup
// table).
fn environment_brdf(roughness: f32, n_dot_v: f32) -> vec2<f32> {
	let r = roughness * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
	let a = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
	return max(vec2<f32>(-1.04, 1.04) * a + r.zw, vec2<f32>(0.0));
}

// A normal that changes within a pixel (a bumpy surface far away, a sharp
// edge) is a rougher surface seen from there: without this its highlights
// sparkle. (Only those of the lights: the reflection of the sky is soft enough,
// and would be lost at the outline of a round thing.)
fn widened(roughness: f32, normal: vec3<f32>) -> f32 {
	let dx = dpdx(normal);
	let dy = dpdy(normal);
	let more = min(0.5 * (dot(dx, dx) + dot(dy, dy)), 0.18);
	let a = roughness * roughness;
	return sqrt(sqrt(clamp(a * a + more, 0.0, 1.0)));
}

// `reflectance` is what a surface that is no metal mirrors at a right angle,
// `for_lights` its roughness for them (see `widened`).
fn facets(
	normal: vec3<f32>,
	view: vec3<f32>,
	albedo: vec3<f32>,
	metallic: f32,
	roughness: f32,
	reflectance: f32,
	for_lights: f32,
) -> Facets {
	var out: Facets;
	out.normal = normal;
	out.view = view;
	out.n_dot_v = clamp(dot(normal, view), 1e-4, 1.0);
	out.diffuse = albedo * (1.0 - metallic);
	out.f0 = mix(vec3<f32>(reflectance), albedo, metallic);
	// What mirrors nearly nothing does not at the edges either.
	out.f90 = clamp(50.0 * max(out.f0.r, max(out.f0.g, out.f0.b)), 0.0, 1.0);
	let rough = max(for_lights, SMOOTHEST);
	out.a = rough * rough;
	let once = environment_brdf(roughness, out.n_dot_v);
	out.again = vec3<f32>(1.0) + out.f0 * (1.0 / max(once.x + once.y, 0.1) - 1.0);
	return out;
}

// `s` with a highlight that is long along `along`, a direction in the surface.
// 0: it is round, 1: as long as can be.
@if(anisotropy)
fn stretched(s: Facets, along: vec3<f32>, strength: f32) -> Facets {
	var out = s;
	out.along = along;
	out.across = cross(s.normal, along);
	out.stretch = vec2<f32>(mix(s.a, 1.0, strength * strength), s.a);
	return out;
}

// `ggx` times `smith` for a stretched highlight.
@if(anisotropy)
fn stretched_highlight(s: Facets, to_light: vec3<f32>, h: vec3<f32>, n_dot_l: f32) -> f32 {
	let a = s.stretch;
	let on_h = vec3<f32>(dot(s.along, h) / a.x, dot(s.across, h) / a.y, dot(s.normal, h));
	let k = max(dot(on_h, on_h), 1e-7);
	let share = 1.0 / (PI * a.x * a.y * k * k);
	let seen = n_dot_l * length(vec3<f32>(a.x * dot(s.along, s.view), a.y * dot(s.across, s.view), s.n_dot_v));
	let lit = s.n_dot_v * length(vec3<f32>(a.x * dot(s.along, to_light), a.y * dot(s.across, to_light), n_dot_l));
	return share * 0.5 / max(seen + lit, 1e-5);
}

// The normal a stretched highlight mirrors the sky with: it is bent to the
// camera, so that a round look at the sky lands in the middle of the long one.
@if(anisotropy)
fn bent_normal(s: Facets, strength: f32, roughness: f32) -> vec3<f32> {
	let bent = cross(cross(s.across, s.view), s.across);
	let stays = 1.0 - strength * (1.0 - roughness);
	let mixed = mix(bent / max(length(bent), 1e-5), s.normal, stays * stays * stays * stays);
	return normalize(mixed);
}

// `s` with fibers of this color standing on it.
@if(cloth)
fn with_cloth(s: Facets, color: vec3<f32>, roughness: f32) -> Facets {
	var out = s;
	out.fiber = color;
	out.fiber_a = roughness * roughness;
	// The lobe below, summed over all sides: a fit to the sum, less than 0.05 off
	// for a roughness from 0.3 (the least a material has) to 1.
	let r = vec3<f32>(1.0, roughness, roughness * roughness);
	let fall = dot(r, vec3<f32>(0.609, -1.537, 0.236)) - dot(r, vec3<f32>(6.179, -10.062, 5.633)) * s.n_dot_v;
	out.fiber_share = clamp(exp(fall) + dot(r, vec3<f32>(0.031, -0.327, 0.37)), 0.0, 1.0);
	out.under_cloth = 1.0 - out.fiber_share * max(color.r, max(color.g, color.b));
	return out;
}

// `s` under a varnish of `strength`: it mirrors like glass, whatever is under it.
// `for_lights` is its roughness for them.
@if(coat)
fn with_coat(s: Facets, normal: vec3<f32>, strength: f32, roughness: f32, for_lights: f32) -> Facets {
	var out = s;
	out.coat_normal = normal;
	out.coat_n_dot_v = clamp(dot(normal, s.view), 1e-4, 1.0);
	out.coat = strength;
	let rough = max(for_lights, SMOOTHEST);
	out.coat_a = rough * rough;
	let share = environment_brdf(roughness, out.coat_n_dot_v);
	out.coat_share = strength * min(COAT * share.x + share.y, 1.0);
	out.under_coat = 1.0 - out.coat_share;
	return out;
}

// `s` for a lamp that is a ball of `radius` meters, `distance` away. A smooth surface shows
// the ball as large as it is, with an edge, and as bright, less what it does not mirror:
// with all the light of the lamp in a point it would be hundreds of times brighter.
fn for_ball(s: Facets, radius: f32, distance: f32) -> Facets {
	var out = s;
	out.ball = min(radius / max(distance, 1e-4), 1.0);
	return out;
}

// The place of the ball that a surface with this normal mirrors to the eye, or the nearest
// to it.
fn mirrored_place(s: Facets, normal: vec3<f32>, to_light: vec3<f32>) -> vec3<f32> {
	let way = reflect(-s.view, normal);
	let off = way * dot(to_light, way) - to_light;
	return normalize(to_light + off * min(s.ball / max(length(off), 1e-5), 1.0));
}

// The share of a highlight that is left at each place, as it is as large as the ball.
// Facets that lean by half the angle mirror its edge.
fn thinned(s: Facets, a: f32) -> f32 {
	return a / (a + 0.5 * s.ball);
}

// Does any part of the surface see the side `to_light`?
fn is_lit(s: Facets, to_light: vec3<f32>) -> bool {
	@if(coat) {
		return max(dot(s.normal, to_light), dot(s.coat_normal, to_light)) > 0.0;
	}
	@if(!coat) {
		return dot(s.normal, to_light) > 0.0;
	}
}

// The light a surface gives back of light from the side `to_light`, with the
// cosine of the angle in it.
fn reflected(s: Facets, to_light: vec3<f32>) -> vec3<f32> {
	let place = mirrored_place(s, s.normal, to_light);
	let h = normalize(place + s.view);
	let l_dot_h = clamp(dot(place, h), 0.0, 1.0);
	var light = vec3<f32>(0.0);
	let n_dot_l = min(dot(s.normal, to_light), 1.0);
	if (n_dot_l > 0.0) {
		let f = fresnel(s.f0, s.f90, l_dot_h);
		@if(anisotropy) {
			let mirrored = stretched_highlight(s, place, h, n_dot_l) * thinned(s, s.stretch.x) * thinned(s, s.stretch.y);
		}
		@if(!anisotropy) {
			let mirrored = ggx(clamp(dot(s.normal, h), 0.0, 1.0), s.a) * smith(s.n_dot_v, n_dot_l, s.a)
				* thinned(s, s.a) * thinned(s, s.a);
		}
		let highlight = min(f * s.again * mirrored, vec3<f32>(BRIGHTEST));
		light = (s.diffuse * (vec3<f32>(1.0) - f) / PI + highlight) * n_dot_l;
		@if(cloth) {
			// The fibers look to all sides, but not up.
			let up = clamp(dot(s.normal, h), 0.0, 1.0);
			let sine = max(1.0 - up * up, 1e-4);
			let fibers = (2.0 + 1.0 / s.fiber_a) * pow(sine, 0.5 / s.fiber_a) / (2.0 * PI);
			let open = 0.25 / max(n_dot_l + s.n_dot_v - n_dot_l * s.n_dot_v, 1e-4);
			light = light * s.under_cloth + s.fiber * (fibers * open * n_dot_l);
		}
	}
	@if(coat) {
		light *= s.under_coat;
		let coat_n_dot_l = min(dot(s.coat_normal, to_light), 1.0);
		if (coat_n_dot_l > 0.0) {
			let coat_place = mirrored_place(s, s.coat_normal, to_light);
			let coat_h = normalize(coat_place + s.view);
			let varnish = s.coat * (COAT + (1.0 - COAT) * pow5(1.0 - clamp(dot(coat_place, coat_h), 0.0, 1.0)))
				* ggx(clamp(dot(s.coat_normal, coat_h), 0.0, 1.0), s.coat_a) * smith(s.coat_n_dot_v, coat_n_dot_l, s.coat_a)
				* thinned(s, s.coat_a) * thinned(s, s.coat_a);
			light += vec3<f32>(min(varnish, BRIGHTEST) * coat_n_dot_l);
		}
	}
	return light;
}

// How much of the reflection of a point gets out, if `occlusion` of all the
// light does (after Lagarde): little at a grazing angle, and what a mirror sees
// is hidden or not.
fn mirror_occlusion(n_dot_v: f32, occlusion: f32, roughness: f32) -> f32 {
	return clamp(pow(n_dot_v + occlusion, exp2(-16.0 * roughness - 1.0)) - 1.0 + occlusion, 0.0, 1.0);
}

// Where the reflection of a rough surface comes from: nearer to the normal than
// that of a mirror.
fn main_direction(normal: vec3<f32>, view: vec3<f32>, roughness: f32) -> vec3<f32> {
	let mirror = reflect(-view, normal);
	let smooth_part = 1.0 - roughness * roughness;
	return normalize(mix(normal, mirror, smooth_part * (sqrt(smooth_part) + roughness * roughness)));
}
