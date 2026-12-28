//! The flare of the sun between the lenses (`zenith.lens_flare`), on the
//! pictures it makes: 256 pixels square, with a black sky.

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::cast_precision_loss)]

mod common;

use common::{Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, EulerRot, Quat, Vec2};
use serde_json::{Value, json};
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{import::image::TextureUsage, ops::import_texture},
	components::DirectionalLight,
	graph::{GraphDesc, NodeId, SlotRef},
	units::NITS,
};

const TONEMAP: NodeId = NodeId(4);
const SKY: NodeId = NodeId(9);
const RESOLVE: NodeId = NodeId(17);
const SIDE: u32 = 256;
/// Half of the default field of view: the tangent, for a square picture.
const HALF_VIEW: f32 = 0.577_350_26;
/// Some polygons on the line, on both sides of the middle.
fn ghosts() -> Value {
	json!([
		{ "type": "polygon", "place": 0.5, "size": 0.05, "brightness": 0.4 },
		{ "type": "polygon", "place": 1.3, "size": 0.07, "brightness": 0.4 },
		{ "type": "polygon", "place": 1.6, "size": 0.1, "brightness": 0.3 },
	])
}

/// A camera at the origin that looks along -z into the dark, and a sun that
/// stands at `sun` in its picture: -1 to 1, y up.
fn scene(sun: Vec2) -> Option<Scene> {
	let mut scene = Scene::new()?;
	look_at_the_sun(&mut scene, sun);
	Some(scene)
}

fn look_at_the_sun(scene: &mut Scene, sun: Vec2) {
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
}

/// The brightness of every pixel in linear light, with only these `elements` of
/// the flare and a clean lens, if `params` do not say more.
fn flare(scene: &mut Scene, elements: &Value, params: &[(&str, Value)]) -> Vec<[f32; 3]> {
	edit_graph(scene, |desc| {
		let id = new_flare(desc, elements, params);
		desc.connect(SlotRef::new(id, "hdr"), SlotRef::new(TONEMAP, "hdr"));
	});
	scene.render_frames(4);
	in_linear_light(&scene.image())
}

/// The node, instead of the one there was.
fn new_flare(desc: &mut GraphDesc, elements: &Value, params: &[(&str, Value)]) -> NodeId {
	for pass in ["zenith.lens_flare", "zenith.fog", "zenith.sun_probe"] {
		while let Some(id) = desc.nodes.iter().find(|node| node.pass == pass).map(|node| node.id) {
			desc.remove_node(id);
		}
	}
	set_param(desc, SKY, "intensity", 0.0);
	set_param(desc, TONEMAP, "operator", "none");
	let id = desc.add_node("zenith.lens_flare", [1300.0, 300.0]);
	set_param(desc, id, "elements", elements.clone());
	set_param(desc, id, "dirt", 0.0);
	for (name, value) in params {
		set_param(desc, id, name, value.clone());
	}
	desc.connect(SlotRef::new(RESOLVE, "resolved_color"), SlotRef::new(id, "hdr"));
	desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(id, "depth"));
	id
}

fn in_linear_light(image: &[[u8; 4]]) -> Vec<[f32; 3]> {
	let linear = |value: u8| (f32::from(value) / 255.0).powf(2.2);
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
	let none = flare(&mut scene, &ghosts(), &[("intensity", 0.0.into())]);
	assert!(total(&none) < 1.0, "the sky is black: {}", total(&none));
	let spot = json!([{ "type": "spot", "size": 0.8, "brightness": 2 }]);
	let glow = flare(&mut scene, &spot, &[]);
	let near = at(&glow, -0.6, 0.5)[0];
	assert!(near > 0.1, "it glows at the sun: {near}");
	let across = at(&glow, 0.6, -0.5)[0];
	assert!(across < 0.05 * near, "and hardly on the other side: {across}");
	// The mean place of the light of the polygons across the line is on the
	// line, and most of it is on the other side of the middle.
	let drawn = flare(&mut scene, &ghosts(), &[]);
	let along = Vec2::new(0.6, -0.5).normalize();
	let (mut sum, mut aside, mut beyond) = (0.0, 0.0, 0.0);
	for (i, color) in drawn.iter().enumerate() {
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
	let twice = total(&flare(&mut scene, &ghosts(), &[("intensity", 2.0.into())]));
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
		let with = total(&flare(&mut scene, &ghosts(), &[]));
		let without = total(&flare(&mut scene, &ghosts(), &[("intensity", 0.0.into())]));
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
		light.push(total(&flare(&mut scene, &ghosts(), &[])));
	}
	assert!(light[0] > 10.0 && light[2] < 0.01, "{light:?}");
	let edge = light[1] / light[0];
	assert!((0.3..0.7).contains(&edge), "half of the sun: {light:?}");
}

#[test]
fn a_polygon_has_as_many_corners_as_it_has_sides() {
	let Some(mut scene) = scene(Vec2::ZERO) else {
		return;
	};
	for sides in [5_u16, 6, 7, 8] {
		let polygon = json!([{ "type": "polygon", "size": 0.3, "sides": sides, "softness": 0.1 }]);
		let picture = flare(&mut scene, &polygon, &[]);
		let radius_at = |angle: f32| {
			let way = Vec2::from_angle(angle);
			(20..80)
				.rev()
				.map(|step| step as f32 * 0.01)
				.find(|&far| {
					let place = way * far;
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
		let own = wave(sides);
		for other in (3..=9).filter(|other| *other != sides) {
			assert!(
				own > 2.0 * wave(other),
				"{sides} sides: {own}, {other}: {}",
				wave(other)
			);
		}
	}
}

#[test]
fn each_type_has_its_shape() {
	let Some(mut scene) = scene(Vec2::ZERO) else {
		return;
	};
	let mut draw = |element: Value| flare(&mut scene, &json!([element]), &[]);
	let red = |picture: &[[f32; 3]], x: f32, y: f32| at(picture, x, y)[0];

	// The picture is 2 wide here, and 1 in the sizes of the elements.
	let circle = draw(json!({ "type": "circle", "size": 0.3, "softness": 0.2, "brightness": 0.5 }));
	assert!(red(&circle, 0.3, 0.3) > 0.1 && red(&circle, 0.0, 0.0) > 0.1);
	assert!(red(&circle, 0.63, 0.0) < 0.01 && red(&circle, 0.5, 0.5) < 0.01);

	let hollow = json!({ "type": "circle", "size": 0.3, "softness": 0.2, "brightness": 0.5, "hollow": 1 });
	let hollow = draw(hollow);
	assert!(red(&hollow, 0.0, 0.0) < 0.01 && red(&hollow, 0.4, 0.0) > 0.05);

	let soft = draw(json!({ "type": "circle", "size": 0.3, "softness": 1, "brightness": 0.5 }));
	let row = [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6].map(|x| at(&soft, 0.0, x)[1]);
	assert!(row.is_sorted_by(|a, b| a > b), "a hill: {row:?}");

	let ring = draw(json!({ "type": "ring", "size": 0.3, "width": 0.1, "brightness": 0.5 }));
	assert!(red(&ring, 0.0, 0.0) < 0.01 && red(&ring, 0.54, 0.0) > 0.1 && red(&ring, 0.0, 0.7) < 0.01);

	let streak = json!({ "type": "streak", "size": 0.4, "width": 0.05, "brightness": 0.5 });
	let streak = draw(streak);
	assert!(red(&streak, 0.2, 0.0) > 2.0 * red(&streak, 0.6, 0.0));
	assert!(red(&streak, 0.6, 0.0) > 0.001 && red(&streak, 0.0, 0.1) < 0.001);
	let upright = json!({ "type": "streak", "size": 0.4, "width": 0.05, "brightness": 0.5, "rotation": 90 });
	let upright = draw(upright);
	assert!(red(&upright, 0.0, 0.2) > 0.01 && red(&upright, 0.2, 0.0) < 0.001);

	let green = draw(json!({ "type": "spot", "size": 0.3, "color": [0, 1, 0, 1], "brightness": 0.5 }));
	let [r, g, b] = at(&green, 0.0, 0.0);
	assert!(g > 0.1 && r < 0.01 && b < 0.01, "{r} {g} {b}");
}

#[test]
fn a_picture_of_your_own_is_drawn_with_its_shape() {
	let made = Scene::with_own_assets(|project, registry, sources| {
		// Twice as wide as high, the left half black.
		let pixel = |x, _| image::Rgb(if x < 32 { [0; 3] } else { [255, 255, 0] });
		let file = sources.join("Flare.png");
		image::RgbImage::from_fn(64, 32, pixel)
			.save(&file)
			.expect("write the picture");
		let folder = ZPath::new("Assets://Textures").expect("a folder");
		import_texture(project, registry, &file, &folder, Some(TextureUsage::Color)).expect("import it");
	});
	let Some(mut scene) = made else {
		return;
	};
	let path = "Assets://Textures/Flare.zenithtexture";
	common::id_of(scene.world.world().resource(), path);
	look_at_the_sun(&mut scene, Vec2::ZERO);
	let element = json!([{
		"type": "picture", "picture": path, "size": 0.2, "softness": 0, "brightness": 0.5
	}]);
	let mut picture = Vec::new();
	for _ in 0..50 {
		picture = flare(&mut scene, &element, &[]);
		if total(&picture) > 1.0 {
			break;
		}
		std::thread::sleep(std::time::Duration::from_millis(20));
	}
	let [r, g, b] = at(&picture, 0.6, 0.2);
	assert!(r > 0.1 && g > 0.1 && b < 0.01, "{r} {g} {b}");
	assert!(at(&picture, -0.4, 0.0)[0] < 0.01, "the black half");
	assert!(at(&picture, 0.4, 0.6)[0] < 0.01, "no higher than it is");
}

#[test]
fn the_dirt_shows_only_where_the_light_falls() {
	let sun = Vec2::new(-0.6, 0.6);
	let Some(mut scene) = scene(sun) else {
		return;
	};
	let none = json!([]);
	let lit = flare(&mut scene, &none, &[("dirt", 1.0.into()), ("dirt_size", 0.6.into())]);
	let (mut near, mut far) = (0.0, 0.0);
	for (i, color) in lit.iter().enumerate() {
		let place = Vec2::new((i % SIDE as usize) as f32, (i / SIDE as usize) as f32) + 0.5;
		let place = (place / SIDE as f32 * 2.0 - 1.0) * Vec2::new(1.0, -1.0);
		// The size is a share of the height, and the picture is 2 high here.
		if place.distance(sun) < 1.2 {
			near += color.iter().sum::<f32>();
		} else {
			far += color.iter().sum::<f32>();
		}
	}
	assert!(near > 5.0 && far < 0.01, "{near} near the sun, {far} far from it");
	let clean = flare(&mut scene, &none, &[]);
	assert!(total(&clean) < 0.01, "a clean lens");
	// Gray: the color is that of the light.
	let mut lights = scene.world.world_mut().query::<&mut DirectionalLight>();
	for mut light in lights.iter_mut(scene.world.world_mut()) {
		light.color = [1.0, 0.0, 0.0];
	}
	let red = flare(&mut scene, &none, &[("dirt", 1.0.into())]);
	let sum = |of: usize| red.iter().map(|color| color[of]).sum::<f32>();
	assert!(
		sum(0) > 1.0 && sum(1) + sum(2) < 0.01,
		"{} {} {}",
		sum(0),
		sum(1),
		sum(2)
	);
}

/// How much of the light of the flare is left, when the sky is as bright as
/// `sky` papers where the sun is and `seen` papers after all that is before it.
fn left(sky: [f32; 3], seen: Option<[f32; 3]>, clouds: f64) -> Option<[f32; 3]> {
	// As bright as white paper in this sun, in the pictures of the graph.
	let paper = 100_000.0 / std::f32::consts::PI / NITS;
	let mut scene = scene(Vec2::new(-0.5, 0.3))?;
	let mut run = |probes: bool| {
		edit_graph(&mut scene, |desc| {
			let id = new_flare(desc, &ghosts(), &[("clouds", clouds.into())]);
			desc.connect(SlotRef::new(id, "hdr"), SlotRef::new(TONEMAP, "hdr"));
			for (slot, light) in [("sun_in_sky", Some(sky)), ("sun_seen", seen)] {
				let (true, Some(light)) = (probes, light) else {
					continue;
				};
				// A fog that is nothing but its color makes the picture.
				let fog = desc.add_node("zenith.fog", [1200.0, 500.0]);
				let [r, g, b] = light.map(|v| v * paper);
				for (name, value) in [
					("density", json!(1.0)),
					("height_falloff", json!(0.0)),
					("sky_fog", json!(1.0)),
					("color", json!([r, g, b, 1.0])),
				] {
					set_param(desc, fog, name, value);
				}
				let probe = desc.add_node("zenith.sun_probe", [1250.0, 500.0]);
				desc.connect(SlotRef::new(RESOLVE, "resolved_color"), SlotRef::new(fog, "hdr"));
				desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(fog, "depth"));
				desc.connect(SlotRef::new(fog, "color"), SlotRef::new(probe, "color"));
				desc.connect(SlotRef::new(probe, "sun"), SlotRef::new(id, slot));
			}
		});
		scene.render_frames(4);
		let picture = in_linear_light(&scene.image());
		[0, 1, 2].map(|of| picture.iter().map(|color| color[of]).sum::<f32>())
	};
	let (with, without) = (run(true), run(false));
	assert!(without[0] > 10.0, "it shines: {without:?}");
	Some([0, 1, 2].map(|of| with[of] / without[of]))
}

/// The clouds are in the picture of the sky and not in the depth: what counts
/// is how bright the sky is where the sun stands.
#[test]
fn a_cloud_before_the_sun_puts_the_flare_out() {
	let run = |sky: f32, clouds| left([sky; 3], None, clouds).map(|left| left[0]);
	let Some(sun) = run(300.0, 1.0) else {
		return;
	};
	assert!((sun - 1.0).abs() < 0.02, "the disc of the sun: {sun}");
	let thin = run(16.0, 1.0).expect("a GPU");
	assert!((0.2..0.8).contains(&thin), "a thin cloud: {thin}");
	let cloud = run(3.0, 1.0).expect("a GPU");
	assert!(cloud < 0.01, "a cloud: {cloud}");
	let off = run(3.0, 0.0).expect("a GPU");
	assert!((off - 1.0).abs() < 0.02, "switched off: {off}");
	let half = run(3.0, 0.5).expect("a GPU");
	assert!((0.4..0.6).contains(&half), "half: {half}");
}

/// Fog and glass make the disc of the sun darker, and the flare as much.
#[test]
fn what_dims_the_sun_dims_the_flare() {
	let sky = [2000.0; 3];
	let Some(clear) = left(sky, Some(sky), 1.0) else {
		return;
	};
	assert!(
		clear.iter().all(|v| (v - 1.0).abs() < 0.02),
		"nothing before it: {clear:?}"
	);
	let fog = left(sky, Some([600.0; 3]), 1.0).expect("a GPU");
	assert!(fog.iter().all(|v| (v - 0.3).abs() < 0.05), "a fog: {fog:?}");
	let dense = left(sky, Some([3.0; 3]), 1.0).expect("a GPU");
	assert!(dense.iter().all(|v| *v < 0.01), "a dense one: {dense:?}");
	let [r, g, b] = left(sky, Some([1800.0, 200.0, 200.0]), 1.0).expect("a GPU");
	assert!(r > 0.8 && g < 0.2 && b < 0.2, "red glass: {r} {g} {b}");
	// The color of a low sun is not taken for that of a glass.
	let low = [600.0, 200.0, 20.0];
	let low = left(low, Some(low), 1.0).expect("a GPU");
	assert!(low.iter().all(|v| (v - 1.0).abs() < 0.02), "a low sun: {low:?}");
}

/// The whole way: a sky with a sun in it, and a pane of glass before it.
#[test]
fn a_pane_before_the_sun_dims_the_flare() {
	let Some(mut scene) = scene(Vec2::new(-0.5, 0.3)) else {
		return;
	};
	let run = |scene: &mut Scene, brightness: f32| {
		edit_graph(scene, |desc| {
			let elements = json!([{ "type": "circle", "place": 1.8, "size": 0.1, "brightness": brightness }]);
			let id = new_flare(desc, &elements, &[]);
			desc.connect(SlotRef::new(id, "hdr"), SlotRef::new(TONEMAP, "hdr"));
			set_param(desc, SKY, "intensity", 1.0);
			if !desc.nodes.iter().any(|node| node.pass == "zenith.atmosphere") {
				let air = desc.add_node("zenith.atmosphere", [-480.0, -500.0]);
				desc.connect(SlotRef::new(air, "atmosphere"), SlotRef::new(SKY, "atmosphere"));
			}
			for (from, slot) in [
				(SlotRef::new(SKY, "color"), "sun_in_sky"),
				(SlotRef::new(RESOLVE, "resolved_color"), "sun_seen"),
			] {
				let probe = desc.add_node("zenith.sun_probe", [1250.0, 500.0]);
				desc.connect(from, SlotRef::new(probe, "color"));
				desc.connect(SlotRef::new(probe, "sun"), SlotRef::new(id, slot));
			}
		});
		scene.render_frames(8);
		total(&in_linear_light(&scene.image()))
	};
	let light = |scene: &mut Scene| run(scene, 0.6) - run(scene, 0.0);
	let clear = light(&mut scene);
	assert!(clear > 5.0, "it shines: {clear}");
	let to_sun = DVec3::new(-0.5 * f64::from(HALF_VIEW), 0.3 * f64::from(HALF_VIEW), -1.0);
	scene.spawn_glass(to_sun * 3.0, DVec3::new(0.6, 0.6, 0.02));
	let pane = light(&mut scene);
	assert!(
		(0.3..0.8).contains(&(pane / clear)),
		"it takes half: {clear}, behind the pane {pane}"
	);
	for i in 1..6 {
		scene.spawn_glass(to_sun * 0.3f64.mul_add(f64::from(i), 3.0), DVec3::new(0.6, 0.6, 0.02));
	}
	let six = light(&mut scene);
	assert!(six < 0.05 * clear, "six take nearly all: {clear}, then {six}");
}

#[test]
#[ignore = "writes pictures of the flare to target/tmp"]
fn write_lens_flare_pictures() {
	let standard = zenith_renderer::passes::lens_flare::standard();
	let none = json!([]);
	let mut pictures = Vec::new();
	for (sun, elements, dirt) in [
		(Vec2::new(-0.65, 0.6), &standard, 1.0),
		(Vec2::new(-0.65, 0.6), &standard, 0.0),
		(Vec2::new(-0.65, 0.6), &none, 1.0),
		(Vec2::new(0.2, 0.3), &standard, 1.0),
	] {
		let Some(mut scene) = scene(sun) else {
			return;
		};
		scene.resize((2 * SIDE, 2 * SIDE));
		flare(&mut scene, elements, &[("dirt", dirt.into())]);
		pictures.push(scene.image());
	}
	write_sheet("lens-flare", (2 * SIDE, 2 * SIDE), &pictures);
}
