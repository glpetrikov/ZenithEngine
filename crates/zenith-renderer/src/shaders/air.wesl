// zenith-shader: Zenith/air 1
// The air around the planet: what the tables of `zenith.atmosphere` are made from, and
// how they are read (after S. Hillaire, "A Scalable and Production Ready Sky and
// Atmosphere Rendering Technique", 2020).
//
// Lengths are in kilometers. A height is counted from the ground and not from the middle
// of the planet: a number of 32 bits has no room for a meter beside 6360 kilometers.

// The twin of `AirUniform`.
struct Air {
	// x: the radius of the planet, y: how high the air goes, z: the height of the eye.
	planet: vec4<f32>,
	// rgb: what a kilometer of clean air at the ground scatters, w: the height at which it
	// is thinner by e.
	rayleigh: vec4<f32>,
	// Dust and mist. x: what a kilometer scatters, y: what it takes away in all, z: as w
	// above, w: how much the light goes on forward.
	mie: vec4<f32>,
	// rgb: what a kilometer of ozone swallows where it is thickest.
	ozone: vec4<f32>,
	// rgb: the color of the ground, w: the cosine of half the disc of the sun.
	ground: vec4<f32>,
	// xyz: the way to the sun, w: how much brighter the disc is than the light of the sun.
	sun: vec4<f32>,
	// rgb: the light of the sun above the air.
	light: vec4<f32>,
}

const PI: f32 = 3.14159265;

// How dense the air is at a height.
struct Medium {
	rayleigh: vec3<f32>,
	mie: f32,
	extinction: vec3<f32>,
}

fn medium_at(air: Air, h: f32) -> Medium {
	var out: Medium;
	let height = max(h, 0.0);
	let dust = exp(-height / air.mie.z);
	out.rayleigh = air.rayleigh.rgb * exp(-height / air.rayleigh.w);
	out.mie = air.mie.x * dust;
	let ozone = max(1.0 - abs(height - 25.0) / 15.0, 0.0);
	out.extinction = max(out.rayleigh + air.mie.y * dust + air.ozone.rgb * ozone, vec3<f32>(1e-9));
	return out;
}

// The square of the distance to the middle of the planet, less that of its radius.
fn over_ground(air: Air, h: f32) -> f32 {
	return h * (2.0 * air.planet.x + h);
}

// The height after `t` along a way that starts at the height `h` and goes up by the
// cosine `mu`.
fn height_after(air: Air, h: f32, mu: f32, t: f32) -> f32 {
	let past = over_ground(air, h) + t * (2.0 * (air.planet.x + h) * mu + t);
	return past / (sqrt(air.planet.x * air.planet.x + past) + air.planet.x);
}

// How far the ground is, below 0: the way does not meet it.
fn to_ground(air: Air, h: f32, mu: f32) -> f32 {
	let b = (air.planet.x + h) * mu;
	let c = over_ground(air, h);
	let square = b * b - c;
	if (mu >= 0.0 || square < 0.0) {
		return -1.0;
	}
	return c / (sqrt(square) - b);
}

// How far the end of the air is.
fn to_space(air: Air, h: f32, mu: f32) -> f32 {
	let b = (air.planet.x + h) * mu;
	let c = max((air.planet.y - h) * (2.0 * air.planet.x + air.planet.y + h), 0.0);
	let root = sqrt(b * b + c);
	if (b > 0.0) {
		return c / (b + root);
	}
	return root - b;
}

// A share of 0..1 as a place between the middles of the first and the last texel.
fn texel_place(share: vec2<f32>, size: vec2<f32>) -> vec2<f32> {
	return (clamp(share, vec2<f32>(0.0), vec2<f32>(1.0)) * (size - 1.0) + 0.5) / size;
}

fn texel_share(uv: vec2<f32>, size: vec2<f32>) -> vec2<f32> {
	return clamp((uv * size - 0.5) / (size - 1.0), vec2<f32>(0.0), vec2<f32>(1.0));
}

// Where the light that is left on the way out of the air stands in its table.
fn way_out_place(air: Air, h: f32, mu: f32) -> vec2<f32> {
	let whole = sqrt(over_ground(air, air.planet.y));
	let rho = sqrt(max(over_ground(air, h), 0.0));
	let least = air.planet.y - h;
	let most = rho + whole;
	return vec2<f32>((to_space(air, h, mu) - least) / (most - least), rho / whole);
}

// The height and the cosine of a place of that table.
fn way_out_of(air: Air, share: vec2<f32>) -> vec2<f32> {
	let whole = sqrt(over_ground(air, air.planet.y));
	let rho = whole * share.y;
	let h = rho * rho / (sqrt(air.planet.x * air.planet.x + rho * rho) + air.planet.x);
	let least = air.planet.y - h;
	let d = least + share.x * (rho + whole - least);
	if (d <= 0.0) {
		return vec2<f32>(h, 1.0);
	}
	return vec2<f32>(h, clamp((whole * whole - rho * rho - d * d) / (2.0 * (air.planet.x + h) * d), -1.0, 1.0));
}

// The share of the light of the sun that gets to a height, if the sun stands at the
// cosine `mu` over the horizon there: the air takes a part, and the planet the rest.
fn sun_share(air: Air, way_out: texture_2d<f32>, table: sampler, h: f32, mu: f32) -> vec3<f32> {
	let place = texel_place(way_out_place(air, h, mu), vec2<f32>(textureDimensions(way_out)));
	let horizon = -sqrt(max(over_ground(air, h), 0.0)) / (air.planet.x + h);
	// The disc of the sun goes down bit by bit.
	let risen = smoothstep(-0.0047, 0.0047, mu - horizon);
	return textureSampleLevel(way_out, table, place, 0.0).rgb * risen;
}

// The light that comes from all sides after it was scattered more than once, for a sun
// of 1.
fn all_sides(air: Air, scattered: texture_2d<f32>, table: sampler, h: f32, mu: f32) -> vec3<f32> {
	let share = vec2<f32>(mu * 0.5 + 0.5, h / air.planet.y);
	let place = texel_place(share, vec2<f32>(textureDimensions(scattered)));
	return textureSampleLevel(scattered, table, place, 0.0).rgb;
}

fn rayleigh_phase(cosine: f32) -> f32 {
	return 3.0 / (16.0 * PI) * (1.0 + cosine * cosine);
}

// Cornette and Shanks.
fn mie_phase(cosine: f32, g: f32) -> f32 {
	let k = 3.0 / (8.0 * PI) * (1.0 - g * g) / (2.0 + g * g);
	let below = max(1.0 + g * g - 2.0 * g * cosine, 1e-4);
	return k * (1.0 + cosine * cosine) / (below * sqrt(below));
}

// The light a stretch of the air sends along a way, and what it leaves of the light
// behind it.
struct Stretch {
	light: vec3<f32>,
	left: vec3<f32>,
}

// Walks along `direction` (y goes up) from the height `h` for `reach`, in `steps`.
fn walk(
	air: Air,
	way_out: texture_2d<f32>,
	scattered: texture_2d<f32>,
	table: sampler,
	h: f32,
	direction: vec3<f32>,
	reach: f32,
	steps: f32,
) -> Stretch {
	var out: Stretch;
	out.left = vec3<f32>(1.0);
	let cosine = dot(direction, air.sun.xyz);
	let rayleigh = rayleigh_phase(cosine);
	let mie = mie_phase(cosine, air.mie.w);
	let radius = air.planet.x + h;
	var start = 0.0;
	for (var i = 0.0; i < steps; i += 1.0) {
		// Short steps first: the air near the eye counts most.
		let share = (i + 1.0) / steps;
		let end = reach * share * share;
		let t = mix(start, end, 0.45);
		let there = height_after(air, h, direction.y, t);
		let mu = clamp((radius * air.sun.y + t * cosine) / (air.planet.x + there), -1.0, 1.0);
		let medium = medium_at(air, there);
		let past = exp(-medium.extinction * (end - start));
		let sun = sun_share(air, way_out, table, there, mu);
		let light = sun * (medium.rayleigh * rayleigh + medium.mie * mie)
			+ all_sides(air, scattered, table, there, mu) * (medium.rayleigh + medium.mie);
		out.light += out.left * light * (1.0 - past) / medium.extinction;
		out.left *= past;
		start = end;
	}
	return out;
}

// The table of the sky as the eye sees it: around, from the sun to the other side; and
// from the zenith down, with most of the rows at the horizon.
fn horizon_angle(air: Air) -> f32 {
	let h = air.planet.z;
	return PI - acos(clamp(sqrt(over_ground(air, h)) / (air.planet.x + h), 0.0, 1.0));
}

// A direction in a space where y goes up and the sun is over x.
fn sky_direction_of(air: Air, share: vec2<f32>) -> vec3<f32> {
	let horizon = horizon_angle(air);
	var down = 0.0;
	if (share.y < 0.5) {
		let c = 1.0 - 2.0 * share.y;
		down = horizon * (1.0 - c * c);
	} else {
		let c = 2.0 * share.y - 1.0;
		down = horizon + (PI - horizon) * c * c;
	}
	let around = 1.0 - 2.0 * share.x * share.x;
	let flat_part = sin(down);
	return vec3<f32>(around * flat_part, cos(down), sqrt(max(1.0 - around * around, 0.0)) * flat_part);
}

fn sky_place(air: Air, size: vec2<f32>, direction: vec3<f32>) -> vec2<f32> {
	let horizon = horizon_angle(air);
	let down = acos(clamp(direction.y, -1.0, 1.0));
	var v = 0.0;
	// Half of the rows are over the horizon, and the two halves do not mix.
	if (down < horizon) {
		v = min(0.5 * (1.0 - sqrt(max(1.0 - down / horizon, 0.0))), (0.5 * size.y - 1.0) / (size.y - 1.0));
	} else {
		v = max(0.5 + 0.5 * sqrt((down - horizon) / (PI - horizon)), 0.5 * size.y / (size.y - 1.0));
	}
	let a = direction.xz / max(length(direction.xz), 1e-5);
	let b = air.sun.xz / max(length(air.sun.xz), 1e-5);
	let u = sqrt(clamp(0.5 - 0.5 * dot(a, b), 0.0, 1.0));
	return texel_place(vec2<f32>(u, v), size);
}

// The sky in a direction of the world, without the disc of the sun.
fn sky_color(air: Air, sky: texture_2d<f32>, table: sampler, direction: vec3<f32>) -> vec3<f32> {
	let place = sky_place(air, vec2<f32>(textureDimensions(sky)), direction);
	return textureSampleLevel(sky, table, place, 0.0).rgb;
}

// The disc of the sun, darker at its edge.
fn sun_disc(air: Air, way_out: texture_2d<f32>, table: sampler, direction: vec3<f32>) -> vec3<f32> {
	let edge = 1.0 - air.ground.w;
	// Of small angles the cosine is not to be trusted.
	let away = direction - air.sun.xyz;
	let out = dot(away, away) * 0.5 / max(edge, 1e-9);
	if (out >= 1.0 || to_ground(air, air.planet.z, direction.y) >= 0.0) {
		return vec3<f32>(0.0);
	}
	let dimmed = 0.4 + 0.6 * sqrt(1.0 - out);
	let share = sun_share(air, way_out, table, air.planet.z, direction.y);
	return air.light.rgb * share * (air.sun.w * dimmed * smoothstep(0.0, 0.05, 1.0 - out));
}
