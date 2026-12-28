//! The flare of the sun between the lenses (`zenith.lens_flare`), on the
//! pictures it makes: 256 pixels square, with a black sky.

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::cast_precision_loss)]

mod common;

use common::{Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, EulerRot, Quat, Vec2};
use zenith_components::Transform;
use zenith_renderer::{
	components::DirectionalLight,
	graph::{NodeId, SlotRef},
};

const TONEMAP: NodeId = NodeId(4);
const SKY: NodeId = NodeId(9);
const RESOLVE: NodeId = NodeId(17);
const SIDE: u32 = 256;
/// Half of the default field of view: the tangent, for a square picture.
const HALF_VIEW: f32 = 0.577_350_26;
/// All the strengths.
const PARTS: [&str; 4] = ["ghosts", "rings", "rainbows", "glow"];

/// A camera at the origin that looks along -z into the dark, and a sun that
/// stands at `sun` in its picture: -1 to 1, y up.
fn scene(sun: Vec2) -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.resize((SIDE, SIDE));
	scene.look(DVec3::ZERO, 0.0, 0.0);
	let (x, y) = (sun.x * HALF_VIEW, sun.y * HALF_VIEW);
	let (yaw, pitch) = ((-x).atan2(1.0), (y / x.hypot(1.0)).atan());
	// The light travels the other way.
	let to_sun = Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0);
	scene.world.world_mut().spawn((
		DirectionalLight {
			shadows: false,
			..DirectionalLight::default()
		},
		Transform {
			orientation: to_sun * Quat::from_rotation_y(std::f32::consts::PI),
			..Transform::default()
		},
	));
	Some(scene)
}

/// The brightness of every pixel in linear light, with only `parts` of the
/// flare.
fn flare(scene: &mut Scene, parts: &[&str], params: &[(&str, serde_json::Value)]) -> Vec<[f32; 3]> {
	edit_graph(scene, |desc| {
		let old = desc.nodes.iter().find(|node| node.pass == "zenith.lens_flare");
		if let Some(id) = old.map(|node| node.id) {
			desc.remove_node(id);
		}
		set_param(desc, SKY, "intensity", 0.0);
		set_param(desc, TONEMAP, "operator", "none");
		let id = desc.add_node("zenith.lens_flare", [1300.0, 300.0]);
		for part in PARTS {
			set_param(desc, id, part, if parts.contains(&part) { 1.0 } else { 0.0 });
		}
		for (name, value) in params {
			set_param(desc, id, name, value.clone());
		}
		desc.connect(SlotRef::new(RESOLVE, "resolved_color"), SlotRef::new(id, "hdr"));
		desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(id, "depth"));
		desc.connect(SlotRef::new(id, "hdr"), SlotRef::new(TONEMAP, "hdr"));
	});
	scene.render_frames(4);
	let linear = |value: u8| (f32::from(value) / 255.0).powf(2.2);
	let image = scene.image();
	image.iter().map(|&[r, g, b, _]| [r, g, b].map(linear)).collect()
}

fn at(picture: &[[f32; 3]], x: f32, y: f32) -> [f32; 3] {
	let pixel = |v: f32| {
		#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // kept in the picture
		let at = (v.mul_add(0.5, 0.5) * SIDE as f32).clamp(0.0, SIDE as f32 - 1.0) as usize;
		at
	};
	picture[pixel(-y) * SIDE as usize + pixel(x)]
}

fn total(picture: &[[f32; 3]]) -> f32 {
	picture.iter().flatten().sum()
}

#[test]
fn the_flare_lies_on_the_line_from_the_sun_through_the_middle() {
	let Some(mut scene) = scene(Vec2::new(-0.6, 0.5)) else {
		return;
	};
	let none = flare(&mut scene, &PARTS, &[("intensity", 0.0.into())]);
	assert!(total(&none) < 1.0, "the sky is black: {}", total(&none));
	let glow = flare(&mut scene, &["glow"], &[]);
	let near = at(&glow, -0.6, 0.5)[0];
	assert!(near > 0.1, "it glows at the sun: {near}");
	assert!(at(&glow, 0.6, -0.5)[0] < 0.01, "and not on the other side");
	// The mean place of the light of the polygons across the line is on the
	// line, and most of it is on the other side of the middle.
	let ghosts = flare(&mut scene, &["ghosts"], &[]);
	let along = Vec2::new(0.6, -0.5).normalize();
	let (mut sum, mut aside, mut beyond) = (0.0, 0.0, 0.0);
	for (i, color) in ghosts.iter().enumerate() {
		let place = Vec2::new((i % SIDE as usize) as f32, (i / SIDE as usize) as f32) + 0.5;
		let place = (place / SIDE as f32 * 2.0 - 1.0) * Vec2::new(1.0, -1.0);
		let light: f32 = color.iter().sum();
		sum += light;
		aside = light.mul_add(place.perp_dot(along), aside);
		if place.dot(along) > 0.0 {
			beyond += light;
		}
	}
	assert!(sum > 10.0, "there are polygons: {sum}");
	assert!((aside / sum).abs() < 0.03, "{} beside the line", aside / sum);
	assert!(beyond > sum * 0.6, "{beyond} of {sum} beyond the middle");
	// Twice as bright, twice the light.
	let twice = total(&flare(&mut scene, &["ghosts"], &[("intensity", 2.0.into())]));
	assert!((twice / sum - 2.0).abs() < 0.15, "{sum}, then {twice}");
}

#[test]
fn a_wall_before_the_sun_puts_the_flare_out_softly() {
	let sun = Vec2::new(-0.5, 0.0);
	let Some(mut scene) = scene(sun) else {
		return;
	};
	// A wall 10 m away with its right edge at `edge` in the picture.
	let distance = 10.0;
	let half = f64::from(HALF_VIEW) * distance;
	let mut wall = None;
	let mut light = Vec::new();
	let edges = [-0.6, -0.54, -0.52, -0.5, -0.48, -0.46, -0.4];
	for edge in edges {
		if let Some(wall) = wall {
			scene.world.world_mut().despawn(wall);
		}
		let width = 6.0;
		let model = zenith_renderer::components::Model {
			mesh: zenith_renderer::assets::builtin::CUBE,
			material: scene.material,
		};
		let transform = Transform {
			position: DVec3::new(half.mul_add(edge, -width / 2.0), 0.0, -distance),
			scale: DVec3::new(width, 40.0, 0.01),
			..Transform::default()
		};
		wall = Some(scene.world.world_mut().spawn((model, transform)).id());
		let with = total(&flare(&mut scene, &["ghosts"], &[]));
		let without = total(&flare(&mut scene, &["ghosts"], &[("intensity", 0.0.into())]));
		light.push(with - without);
	}
	assert!(light[0] > 10.0, "beside the wall it shines: {light:?}");
	assert!(
		light[6].abs() < 0.01 * light[0],
		"behind it there is nothing: {light:?}"
	);
	assert!(light.is_sorted_by(|a, b| *a >= b - 0.01 * light[0]), "{light:?}");
	let middle = light[3] / light[0];
	assert!(
		(0.3..0.7).contains(&middle),
		"half of the sun, half of the light: {light:?}"
	);
	let step = light.windows(2).map(|w| w[0] - w[1]).fold(0.0, f32::max);
	assert!(step < 0.5 * light[0], "no jump: {light:?}");
}

#[test]
fn it_goes_out_when_the_sun_leaves_the_picture() {
	let mut light = Vec::new();
	for x in [0.9, 1.0, 1.1] {
		let Some(mut scene) = scene(Vec2::new(-x, 0.2)) else {
			return;
		};
		light.push(total(&flare(&mut scene, &["ghosts"], &[])));
	}
	assert!(light[0] > 10.0 && light[2] < 0.01, "{light:?}");
	let edge = light[1] / light[0];
	assert!((0.3..0.7).contains(&edge), "half of the sun: {light:?}");
}

#[test]
fn a_ghost_has_as_many_corners_as_the_aperture_has_blades() {
	// Near the middle, so the small ones are inside of the large one.
	let sun = Vec2::new(-0.02, 0.02);
	let Some(mut scene) = scene(sun) else {
		return;
	};
	for blades in [5_u16, 6, 7, 8] {
		let picture = flare(&mut scene, &["ghosts"], &[("blades", blades.into())]);
		// The large one, around the place across from the sun.
		let middle = -sun * 1.05;
		let radius_at = |angle: f32| {
			let way = Vec2::from_angle(angle);
			(20..80)
				.rev()
				.map(|step| step as f32 * 0.01)
				.find(|&far| {
					let place = middle + way * far;
					at(&picture, place.x, place.y)[0] > 0.01
				})
				.unwrap_or(0.0)
		};
		// How much of a wave with `count` tops there is in the outline.
		let wave = |count: u16| {
			let mut sum = Vec2::ZERO;
			for degree in 0..360_u16 {
				let angle = f32::from(degree).to_radians();
				sum += Vec2::from_angle(angle * f32::from(count)) * radius_at(angle);
			}
			sum.length()
		};
		let own = wave(blades);
		for other in (3..=9).filter(|other| *other != blades) {
			assert!(
				own > 2.0 * wave(other),
				"{blades} blades: {own}, {other}: {}",
				wave(other)
			);
		}
	}
}

#[test]
fn the_rings_are_red_and_the_rainbows_have_all_colors() {
	let Some(mut scene) = scene(Vec2::new(-0.5, 0.4)) else {
		return;
	};
	let rings = flare(&mut scene, &["rings"], &[]);
	let sum = |of: usize| rings.iter().map(|color| color[of]).sum::<f32>();
	assert!(
		sum(0) > 1.0 && sum(0) > 4.0 * (sum(1) + sum(2)),
		"{} {} {}",
		sum(0),
		sum(1),
		sum(2)
	);
	let lit = rings.iter().filter(|color| color[0] > 0.01).count();
	assert!(lit < rings.len() / 8, "they are thin: {lit} pixels");
	let rainbows = flare(&mut scene, &["rainbows"], &[]);
	for (of, name) in ["red", "green", "blue"].iter().enumerate() {
		let pure = rainbows.iter().filter(|color| {
			let others = color.iter().sum::<f32>() - color[of];
			color[of] > 0.02 && color[of] > 1.5 * others
		});
		let count = pure.count();
		assert!(count > 10, "{name}: {count} pixels");
	}
}

#[test]
#[ignore = "writes pictures of the flare to target/tmp"]
fn write_lens_flare_pictures() {
	let mut pictures = Vec::new();
	for (sun, parts) in [
		(Vec2::new(-0.65, 0.6), &PARTS[..]),
		(Vec2::new(-0.65, 0.6), &PARTS[..1]),
		(Vec2::new(-0.65, 0.6), &PARTS[1..3]),
		(Vec2::new(0.2, 0.3), &PARTS[..]),
	] {
		let Some(mut scene) = scene(sun) else {
			return;
		};
		flare(&mut scene, parts, &[]);
		pictures.push(scene.image());
	}
	write_sheet("lens-flare", (SIDE, SIDE), &pictures);
}
