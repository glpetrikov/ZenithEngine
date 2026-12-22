// zenith-shader: Zenith/brdf 1
// How a surface gives light back: the functions `standard.wesl` is made of, and
// a shader of a project may use.
//
// The highlight is the microfacet model with the distribution of GGX, the
// height-correlated masking of Smith and the Fresnel of Schlick; the matte part
// is Lambert, less what the highlight took. The light that bounces more than
// once between the facets is added back, so rough metal does not get dark.

const PI: f32 = 3.14159265;

// The roughness lights are mirrored with is at least this: a smoother surface
// would have a highlight smaller than a pixel, brighter than the picture holds.
const SMOOTHEST: f32 = 0.089;
const BRIGHTEST: f32 = 2048.0;

// A surface, ready for the lights.
struct Facets {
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

// The light a surface gives back of light from the side `to_light`, with the
// cosine of the angle in it.
fn reflected(s: Facets, to_light: vec3<f32>) -> vec3<f32> {
	let n_dot_l = min(dot(s.normal, to_light), 1.0);
	if (n_dot_l <= 0.0) {
		return vec3<f32>(0.0);
	}
	let h = normalize(to_light + s.view);
	let f = fresnel(s.f0, s.f90, clamp(dot(to_light, h), 0.0, 1.0));
	let mirrored = ggx(clamp(dot(s.normal, h), 0.0, 1.0), s.a) * smith(s.n_dot_v, n_dot_l, s.a);
	let highlight = min(f * s.again * mirrored, vec3<f32>(BRIGHTEST));
	return (s.diffuse * (vec3<f32>(1.0) - f) / PI + highlight) * n_dot_l;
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
