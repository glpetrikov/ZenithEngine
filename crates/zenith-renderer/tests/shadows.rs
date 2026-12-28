//! The shadows of the lights, on the pictures they make.

// A test fails by panicking.
#![allow(clippy::expect_used)]

mod common;

use common::{SIZE, Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, EulerRot, Quat, Vec3};
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	RenderSettings,
	assets::{
		AssetId, builtin,
		json::{BlendMode, MaterialData, Transmission},
		ops,
	},
	components::{DirectionalLight, LampUnit, Model, PointLight, SpotLight},
	graph::NodeId,
	units::NITS,
};

/// The node of the shadow map of the sun in the built-in graph.
const SHADOW: NodeId = NodeId(8);
/// The one of the shadows of the point and spot lights.
const LIGHT_SHADOWS: NodeId = NodeId(20);
/// The one of the contact shadows of the sun.
const CONTACT_SHADOWS: NodeId = NodeId(22);

fn brightness(pixel: [u8; 4]) -> i32 {
	i32::from(pixel[0]) + i32::from(pixel[1]) + i32::from(pixel[2])
}

/// A sun that shines down and to the right (`yaw` and `pitch` in radians).
fn spawn_sun(scene: &mut Scene, yaw: f32, pitch: f32) {
	scene.world.world_mut().spawn((
		DirectionalLight {
			shadows: true,
			..DirectionalLight::default()
		},
		Transform {
			orientation: Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0),
			..Transform::default()
		},
	));
}

fn set_shadows(scene: &mut Scene, on: bool) {
	let mut lights = scene.world.world_mut().query::<&mut DirectionalLight>();
	for mut light in lights.iter_mut(scene.world.world_mut()) {
		light.shadows = on;
	}
}

/// A wall behind a box, `gap` in front of it; the sun shines from the left, so
/// the edge of the shadow is to the right of the box.
fn wall_scene(gap: f64) -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.spawn_box(DVec3::new(0.0, 0.0, -1.1), DVec3::new(20.0, 20.0, 0.2));
	// Off to the left by as much as the shadow goes to the right.
	scene.spawn_box(DVec3::new(-gap, 0.0, -1.0 + gap), DVec3::new(0.8, 6.0, 0.02));
	spawn_sun(&mut scene, -std::f32::consts::FRAC_PI_4, 0.0);
	Some(scene)
}

/// How dark each pixel of the middle row is made by the shadow, 0 to 1 (1: the
/// darkest there is).
#[allow(clippy::cast_precision_loss)] // sums of three bytes
fn shade(scene: &mut Scene) -> Vec<f32> {
	let row = |scene: &mut Scene, on| {
		set_shadows(scene, on);
		scene.render_frames(3);
		let at = (SIZE / 2 * SIZE) as usize;
		scene.image()[at..at + SIZE as usize]
			.iter()
			.map(|p| brightness(*p))
			.collect::<Vec<_>>()
	};
	let lit = row(scene, false);
	let shaded = row(scene, true);
	let loss: Vec<f32> = lit
		.iter()
		.zip(&shaded)
		.map(|(lit, shaded)| (lit - shaded) as f32 / (*lit).max(1) as f32)
		.collect();
	let most = loss.iter().copied().fold(0.01, f32::max);
	loss.into_iter().map(|loss| loss / most).collect()
}

/// The share of the light of the lamps that the shadow takes from each pixel of
/// the middle row. The light of a lamp is not even, so it is measured, too.
#[allow(clippy::cast_precision_loss)] // sums of three bytes
fn lamp_share(scene: &mut Scene) -> Vec<f32> {
	let row = |scene: &mut Scene| {
		scene.render_frames(4);
		let at = (SIZE / 2 * SIZE) as usize;
		scene.image()[at..at + SIZE as usize]
			.iter()
			.map(|p| brightness(*p))
			.collect::<Vec<_>>()
	};
	set_lamp_shadows(scene, true);
	let shaded = row(scene);
	set_lamp_shadows(scene, false);
	let lit = row(scene);
	set_lamp_intensity(scene, 0.0);
	let dark = row(scene);

	lit.iter()
		.zip(&shaded)
		.zip(&dark)
		.map(|((lit, shaded), dark)| {
			let lamp = lit - dark;
			if lamp > 20 {
				(lit - shaded) as f32 / lamp as f32
			} else {
				0.0
			}
		})
		.collect()
}

/// The pixels that are neither in the light nor in the full shadow.
fn soft_pixels(shade: &[f32]) -> usize {
	shade.iter().filter(|x| (0.1..0.9).contains(*x)).count()
}

#[test]
fn every_filter_and_number_of_cascades_puts_the_shadow_in_the_same_place() {
	let Some(mut scene) = wall_scene(1.0) else {
		return;
	};
	scene.render_frames(4);
	let whole = shade(&mut scene);
	let dark = whole.iter().filter(|x| **x > 0.5).count();
	assert!((8..32).contains(&dark), "a shadow of a part of the row: {whole:?}");
	for filter in ["hard", "soft", "contact_hardening"] {
		for cascades in 1..=4 {
			edit_graph(&mut scene, |desc| {
				set_param(desc, SHADOW, "filter", filter);
				set_param(desc, SHADOW, "cascades", cascades);
				set_param(desc, SHADOW, "distance", 30.0);
			});
			let other = shade(&mut scene);
			let differ = whole
				.iter()
				.zip(&other)
				.filter(|(a, b)| (**a > 0.5) != (**b > 0.5))
				.count();
			assert!(differ <= 2, "{filter}, {cascades} cascades: {differ} pixels differ");
		}
	}
}

#[test]
fn a_wide_filter_makes_a_soft_edge() {
	let Some(mut scene) = wall_scene(1.0) else {
		return;
	};
	scene.render_frames(4);
	let mut soft = |filter: &str, softness: f64| {
		edit_graph(&mut scene, |desc| {
			set_param(desc, SHADOW, "filter", filter);
			set_param(desc, SHADOW, "softness", softness);
			set_param(desc, SHADOW, "samples", 32);
		});
		soft_pixels(&shade(&mut scene))
	};
	let hard = soft("hard", 0.0);
	let wide = soft("soft", 0.3);
	assert!(hard <= 2, "a hard edge is a pixel wide: {hard}");
	assert!(wide >= hard + 4, "hard {hard}, soft {wide}");
}

#[test]
fn a_shadow_gets_softer_with_the_distance_to_its_caster() {
	let mut soft = [0; 2];
	for (soft, gap) in soft.iter_mut().zip([0.1, 1.5]) {
		let Some(mut scene) = wall_scene(gap) else {
			return;
		};
		scene.render_frames(4);
		edit_graph(&mut scene, |desc| {
			set_param(desc, SHADOW, "filter", "contact_hardening");
			set_param(desc, SHADOW, "softness", 0.5);
			set_param(desc, SHADOW, "sun_angle", 8.0);
			set_param(desc, SHADOW, "samples", 32);
		});
		*soft = soft_pixels(&shade(&mut scene));
	}
	assert!(soft[1] >= soft[0] + 3, "near and far caster: {soft:?}");
}

#[test]
fn the_shadow_of_a_lamp_gets_softer_with_the_distance_to_its_caster() {
	let corner = Vec3::new(1.0, 0.0, -1.0);
	for spot in [None, Some(corner)] {
		// The width of the edges for a caster at the wall and away from it,
		// with a small lamp and with a large one.
		let mut soft = [[0; 2]; 2];
		for (row, size) in soft.iter_mut().zip([0.02, 0.5]) {
			for (soft, gap) in row.iter_mut().zip([0.4, 1.5]) {
				let Some(mut scene) = Scene::new() else {
					return;
				};
				small_maps(&mut scene);
				scene.spawn_box(DVec3::new(0.0, 0.0, -1.1), DVec3::new(20.0, 20.0, 0.2));
				// On the way of the light to the middle of the wall.
				scene.spawn_box(DVec3::new(-gap, 0.0, -1.0 + gap), DVec3::new(0.6, 6.0, 0.02));
				spawn_lamp(&mut scene, DVec3::new(-3.0, 0.0, 2.0), spot);
				set_lamp_intensity(&mut scene, 100.0);
				edit_graph(&mut scene, |desc| {
					set_param(desc, LIGHT_SHADOWS, "filter", "contact_hardening");
					set_param(desc, LIGHT_SHADOWS, "softness", 0.6);
					set_param(desc, LIGHT_SHADOWS, "light_size", size);
					set_param(desc, LIGHT_SHADOWS, "samples", 32);
				});
				scene.render_frames(4);
				// The other edge is behind the caster if that is near, up to
				// the middle.
				let share = &lamp_share(&mut scene)[SIZE as usize / 2..];
				assert!(
					share[1] > 0.9,
					"{spot:?}, {size}, {gap}: a full shadow in the middle, {share:?}"
				);
				*soft = soft_pixels(share);
			}
		}
		let [small, large] = soft;
		assert!(
			large[1] >= large[0] + 3,
			"{spot:?}, small and large lamps, near and far casters: {small:?}, {large:?}"
		);
		assert!(
			large[1] >= small[1] + 3,
			"{spot:?}, small and large lamps: {small:?}, {large:?}"
		);
	}
}

#[test]
fn a_surface_does_not_shade_itself() {
	for (yaw, pitch) in [(0.0, -0.2), (0.7, -0.6), (2.0, -1.3)] {
		let Some(mut scene) = Scene::new() else {
			return;
		};
		// A bare floor, seen up to the end of the shadows.
		scene.spawn_box(DVec3::new(0.0, -0.5, 0.0), DVec3::new(300.0, 1.0, 300.0));
		scene.look(DVec3::new(0.0, 2.0, 0.0), 0.0, -0.15);
		spawn_sun(&mut scene, yaw, pitch);
		scene.render_frames(4);
		for (filter, softness) in [("hard", 0.0), ("soft", 0.03), ("soft", 0.5), ("contact_hardening", 0.5)] {
			edit_graph(&mut scene, |desc| {
				set_param(desc, SHADOW, "filter", filter);
				set_param(desc, SHADOW, "softness", softness);
			});
			set_shadows(&mut scene, false);
			scene.render_frames(3);
			let lit = scene.image();
			set_shadows(&mut scene, true);
			scene.render_frames(3);
			let shaded = scene.image();
			let worst = lit
				.iter()
				.zip(&shaded)
				.map(|(a, b)| brightness(*a) - brightness(*b))
				.max()
				.expect("pixels");
			assert!(
				worst <= 6,
				"sun {yaw} {pitch}, {filter} {softness}: darker by {worst} of 765"
			);
		}
	}
}

#[test]
fn there_are_shadows_far_away_up_to_the_distance() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	// A large box on a floor 60 m away, and the sun from the left.
	scene.spawn_box(DVec3::new(0.0, -0.5, 0.0), DVec3::new(300.0, 1.0, 300.0));
	scene.spawn_box(DVec3::new(0.0, 5.0, -60.0), DVec3::new(10.0, 10.0, 10.0));
	scene.look(DVec3::new(0.0, 20.0, 0.0), 0.0, -0.3);
	spawn_sun(&mut scene, -1.4, -0.6);
	scene.render_frames(4);
	let darkened = |scene: &mut Scene, distance: f64| {
		edit_graph(scene, |desc| set_param(desc, SHADOW, "distance", distance));
		set_shadows(scene, false);
		scene.render_frames(3);
		let lit = scene.image();
		set_shadows(scene, true);
		scene.render_frames(3);
		lit.iter()
			.zip(&scene.image())
			.filter(|(a, b)| brightness(**a) - brightness(**b) > 20)
			.count()
	};
	assert!(darkened(&mut scene, 100.0) > 40);
	assert_eq!(darkened(&mut scene, 30.0), 0, "it is farther than the shadows go");
}

/// Spawns a point or a spot light (one that shines along `direction`).
fn spawn_lamp(scene: &mut Scene, position: DVec3, spot: Option<Vec3>) {
	let world = scene.world.world_mut();
	let mut transform = Transform {
		position,
		..Transform::default()
	};
	if let Some(direction) = spot {
		transform.orientation = Quat::from_rotation_arc(Vec3::NEG_Z, direction.normalize());
		world.spawn((
			SpotLight {
				intensity: 60.0 * NITS,
				unit: LampUnit::Candela,
				inner_angle: 0.7,
				outer_angle: 0.8,
				..SpotLight::default()
			},
			transform,
		));
	} else {
		world.spawn((
			PointLight {
				intensity: 60.0 * NITS,
				unit: LampUnit::Candela,
				..PointLight::default()
			},
			transform,
		));
	}
}

fn set_lamp_shadows(scene: &mut Scene, on: bool) {
	let world = scene.world.world_mut();
	for mut light in world.query::<&mut PointLight>().iter_mut(world) {
		light.shadows = on;
	}
	for mut light in world.query::<&mut SpotLight>().iter_mut(world) {
		light.shadows = on;
	}
}

/// Lamps of this strength that reach 30 m.
fn set_lamp_intensity(scene: &mut Scene, intensity: f32) {
	let world = scene.world.world_mut();
	for mut light in world.query::<&mut PointLight>().iter_mut(world) {
		light.intensity = intensity * NITS;
		light.range = 30.0;
	}
	for mut light in world.query::<&mut SpotLight>().iter_mut(world) {
		light.intensity = intensity * NITS;
		light.range = 30.0;
	}
}

/// How much darker the shadows of the lamps make each pixel.
fn lamp_shade(scene: &mut Scene) -> Vec<i32> {
	set_lamp_shadows(scene, false);
	scene.render_frames(4);
	let lit = scene.image();
	set_lamp_shadows(scene, true);
	scene.render_frames(4);
	lit.iter()
		.zip(&scene.image())
		.map(|(a, b)| brightness(*a) - brightness(*b))
		.collect()
}

/// Maps for a point light and two spot lights in the small atlas of the tests.
fn small_maps(scene: &mut Scene) {
	edit_graph(scene, |desc| {
		set_param(desc, LIGHT_SHADOWS, "spot_size", 256);
		set_param(desc, LIGHT_SHADOWS, "point_size", 256);
	});
}

/// The middle of the picture, and a pixel well away from it.
const MIDDLE: usize = ((SIZE / 2) * SIZE + SIZE / 2) as usize;
const ASIDE: usize = ((SIZE / 2) * SIZE + 4) as usize;

#[test]
fn a_box_between_a_lamp_and_a_wall_shades_the_wall_on_every_side_of_the_lamp() {
	// The camera is at the lamp and a bit to the side, looking at the wall past
	// a box, for each way a map of a point light looks.
	for direction in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z] {
		for spot in [None, Some(direction)] {
			let Some(mut scene) = Scene::new() else {
				return;
			};
			let way = direction.as_dvec3();
			small_maps(&mut scene);
			let flat = |thin: f64, wide: f64| way.abs() * (thin - wide) + DVec3::splat(wide);
			scene.spawn_box(way * 5.0, flat(0.2, 12.0));
			scene.spawn_box(way * 2.0, flat(0.1, 0.6));
			spawn_lamp(&mut scene, DVec3::ZERO, spot);
			// Between the box and the wall, so the box itself is not seen.
			{
				let mut extra = scene
					.world
					.world_mut()
					.resource_mut::<zenith_renderer::extract::ExtraViews>();
				extra.0[0].position = way * 2.5;
				extra.0[0].rotation = Quat::from_rotation_arc(Vec3::NEG_Z, direction);
			}
			let shade = lamp_shade(&mut scene);
			assert!(
				shade[MIDDLE] > 30,
				"{direction}, {spot:?}: the wall behind the box, {}",
				shade[MIDDLE]
			);
			assert!(
				shade[ASIDE].abs() <= 3,
				"{direction}, {spot:?}: the wall beside it, {}",
				shade[ASIDE]
			);
		}
	}
}

#[test]
fn a_lamp_does_not_make_a_surface_shade_itself() {
	for spot in [None, Some(Vec3::new(0.3, -1.0, -0.4))] {
		let Some(mut scene) = Scene::new() else {
			return;
		};
		small_maps(&mut scene);
		// A corner: the floor and a wall, both lit at a slant.
		scene.spawn_box(DVec3::new(0.0, -0.5, 0.0), DVec3::new(30.0, 1.0, 30.0));
		scene.spawn_box(DVec3::new(0.0, 0.0, -4.0), DVec3::new(30.0, 20.0, 1.0));
		scene.look(DVec3::new(0.0, 3.0, 4.0), 0.0, -0.4);
		spawn_lamp(&mut scene, DVec3::new(-1.0, 2.0, 0.0), spot);
		for (filter, softness) in [("hard", 0.0), ("soft", 0.02), ("soft", 0.2), ("contact_hardening", 0.2)] {
			edit_graph(&mut scene, |desc| {
				set_param(desc, LIGHT_SHADOWS, "light_size", 0.2);
				set_param(desc, LIGHT_SHADOWS, "filter", filter);
				set_param(desc, LIGHT_SHADOWS, "softness", softness);
			});
			let mut shade = lamp_shade(&mut scene);
			if softness > 0.1 {
				// A wide blur at the foot of the wall reaches the wall from the
				// floor and the floor from the wall: a soft dark line there is
				// right.
				let foot = 27 * SIZE as usize..33 * SIZE as usize;
				shade[foot].fill(0);
			}
			let (at, worst) = shade
				.iter()
				.enumerate()
				.max_by_key(|(_, darker)| **darker)
				.expect("pixels");
			assert!(
				*worst <= 8,
				"{spot:?}, {filter} {softness}: darker by {worst} of 765 at {}, {}; {} such pixels",
				at % SIZE as usize,
				at / SIZE as usize,
				shade.iter().filter(|darker| **darker > 8).count()
			);
		}
	}
}

#[test]
fn a_light_that_does_not_fit_in_the_atlas_shines_without_a_shadow() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_box(DVec3::new(0.0, 0.0, -5.0), DVec3::new(12.0, 12.0, 0.2));
	scene.spawn_box(DVec3::new(0.0, 0.0, -2.0), DVec3::new(0.6, 0.6, 0.1));
	spawn_lamp(&mut scene, DVec3::ZERO, None);
	scene.look(DVec3::new(0.0, 0.0, -2.5), 0.0, 0.0);
	// The atlas of the tests is 1024 wide: four such maps, and it needs six.
	edit_graph(&mut scene, |desc| set_param(desc, LIGHT_SHADOWS, "point_size", 512));
	assert!(lamp_shade(&mut scene).iter().all(|darker| *darker == 0));
	small_maps(&mut scene);
	assert!(lamp_shade(&mut scene)[MIDDLE] > 30, "with smaller maps it fits");
}

/// A scene with a material that is a grate: 4 x 4 square holes in every face of
/// a cube, each half as wide as its cell, cut by the alpha of the texture.
fn grate_scene() -> Option<(Scene, AssetId)> {
	let mut grate = None;
	let scene = Scene::with_own_assets(|project, registry, sources| {
		let picture = image::RgbaImage::from_fn(64, 64, |x, y| {
			let hole = |at: u32| (4..12).contains(&(at % 16));
			image::Rgba([120, 130, 140, if hole(x) && hole(y) { 0 } else { 255 }])
		});
		let file = sources.join("grate.png");
		picture.save(&file).expect("write the picture");
		let folder = ZPath::new("Assets://").expect("a path");
		let texture = ops::import_texture(project, registry, &file, &folder, None).expect("import it");
		let id = AssetId::generate().expect("an id");
		let material = MaterialData {
			base_color_texture: Some(texture.id),
			blend: BlendMode::Mask,
			double_sided: true,
			..MaterialData::new(id)
		};
		project
			.write(
				&ZPath::new("Assets://Grate.zenithmaterial").expect("a path"),
				material.to_text().expect("write it").as_bytes(),
			)
			.expect("write the material");
		grate = Some(id);
	})?;
	Some((scene, grate?))
}

/// The shadow of a ball of glass is dark with a light spot in the middle, where
/// the light is gathered; that of a glass that does not ask for one is not
/// there.
#[test]
fn a_glass_ball_has_a_shadow_with_a_light_spot_in_the_middle() {
	const SHADING: AssetId = AssetId::from_bytes([0xa1; 16]);
	const CLEAR: AssetId = AssetId::from_bytes([0xa2; 16]);
	for lamp in [false, true] {
		for (material, shades) in [(SHADING, true), (CLEAR, false)] {
			let Some(mut scene) = Scene::with_own_assets(|project, _, _| {
				for (id, shadow) in [(SHADING, 1.0), (CLEAR, 0.0)] {
					let data = MaterialData {
						transmission: Some(Transmission {
							shadow,
							..Transmission::default()
						}),
						..MaterialData::new(id)
					};
					let path = ZPath::new(&format!("Assets://glass{shadow}.zenithmaterial")).expect("a path");
					let text = data.to_text().expect("the text");
					project.write(&path, text.as_bytes()).expect("write a material");
				}
			}) else {
				return;
			};
			small_maps(&mut scene);
			scene.spawn_box(DVec3::new(0.0, 0.0, -1.1), DVec3::new(20.0, 20.0, 0.2));
			// Behind the camera. A lamp makes the shadow 2.5 times larger.
			let size = if lamp { 0.64 } else { 1.6 };
			scene.world.world_mut().spawn((
				Model {
					mesh: builtin::SPHERE,
					material,
				},
				Transform {
					position: DVec3::new(0.0, 0.0, 2.0),
					scale: DVec3::splat(size),
					..Transform::default()
				},
			));
			scene.look(DVec3::new(0.0, 0.0, 1.5), 0.0, 0.0);
			if lamp {
				spawn_lamp(&mut scene, DVec3::new(0.0, 0.0, 4.0), None);
			} else {
				spawn_sun(&mut scene, 0.0, 0.0);
			}
			scene.render_frames(6);
			let mut row = |on| {
				set_lamp_shadows(&mut scene, on);
				set_shadows(&mut scene, on);
				scene.render_frames(4);
				let at = (SIZE / 2 * SIZE) as usize;
				scene.image()[at..at + SIZE as usize].to_vec()
			};
			let (shaded, lit) = (row(true), row(false));
			let loss: Vec<i32> = lit
				.iter()
				.zip(&shaded)
				.map(|(lit, shaded)| brightness(*lit) - brightness(*shaded))
				.collect();
			let dark = loss.iter().filter(|loss| **loss > 30).count();
			if shades {
				let middle = loss.len() / 2;
				assert!(loss[middle].abs() <= 6, "lamp {lamp}, the spot: {loss:?}");
				assert!(loss[2].abs() <= 3, "lamp {lamp}, beside it: {loss:?}");
				assert!(dark > loss.len() / 4, "lamp {lamp}, the shadow: {loss:?}");
				let edges = loss.windows(2).filter(|w| (w[0] > 15) != (w[1] > 15)).count();
				assert_eq!(edges, 4, "lamp {lamp}, a ring: {loss:?}");
			} else {
				assert_eq!(dark, 0, "lamp {lamp}, no shadow: {loss:?}");
			}
		}
	}
}

#[test]
fn a_grate_casts_the_shadow_of_a_grate_and_not_of_a_board() {
	enum Lit {
		Sun,
		Lamp,
		Spot,
	}
	for lit in [Lit::Sun, Lit::Lamp, Lit::Spot] {
		for solid in [false, true] {
			let Some((mut scene, grate)) = grate_scene() else {
				return;
			};
			small_maps(&mut scene);
			scene.spawn_box(DVec3::new(0.0, 0.0, -1.1), DVec3::new(20.0, 20.0, 0.2));
			let material = if solid { scene.material } else { grate };
			// Behind the camera. A lamp makes the shadow 2.5 times larger. The
			// middle row of the picture goes through holes.
			let side = if matches!(lit, Lit::Sun) { 4.0 } else { 1.6 };
			scene.spawn_box_of(material, DVec3::new(0.0, side / 8.0, 2.0), DVec3::new(side, side, 0.02));
			scene.look(DVec3::new(0.0, 0.0, 1.5), 0.0, 0.0);
			let lamp = DVec3::new(0.0, 0.0, 4.0);
			match lit {
				Lit::Sun => spawn_sun(&mut scene, 0.0, 0.0),
				Lit::Lamp => spawn_lamp(&mut scene, lamp, None),
				Lit::Spot => spawn_lamp(&mut scene, lamp, Some(Vec3::NEG_Z)),
			}
			scene.render_frames(4);
			set_lamp_shadows(&mut scene, true);
			set_shadows(&mut scene, true);
			scene.render_frames(4);
			let shaded = scene.image();
			set_lamp_shadows(&mut scene, false);
			set_shadows(&mut scene, false);
			scene.render_frames(4);
			let row = (SIZE / 2 * SIZE) as usize..((SIZE / 2 + 1) * SIZE) as usize;
			let loss: Vec<i32> = scene.image()[row.clone()]
				.iter()
				.zip(&shaded[row])
				.map(|(lit, shaded)| brightness(*lit) - brightness(*shaded))
				.collect();
			let dark = loss.iter().filter(|loss| **loss > 30).count();
			let light = loss.iter().filter(|loss| loss.abs() <= 3).count();
			if solid {
				assert_eq!(dark, loss.len(), "a board shades all of the row: {loss:?}");
			} else {
				// Half of the row is bars and half is holes, in turns.
				let quarter = loss.len() / 4;
				assert!(dark >= quarter && light >= quarter, "bars and holes: {loss:?}");
				let edges = loss.windows(2).filter(|w| (w[0] > 15) != (w[1] > 15)).count();
				assert!((3..=8).contains(&edges), "{edges} edges of bars: {loss:?}");
			}
		}
	}
}

#[test]
#[ignore = "writes pictures of the shadow of a grate to target/tmp"]
fn write_grate_shadow_pictures() {
	let mut pictures = Vec::new();
	for lamp in [false, true] {
		let Some((mut scene, grate)) = grate_scene() else {
			return;
		};
		scene.resize((512, 384));
		scene.spawn_box(DVec3::new(0.0, -0.5, 0.0), DVec3::new(60.0, 1.0, 60.0));
		scene.spawn_box_of(grate, DVec3::new(-0.6, 1.0, 0.0), DVec3::new(2.0, 2.0, 0.04));
		scene.spawn_box(DVec3::new(1.6, 0.5, 0.0), DVec3::ONE);
		scene.look(DVec3::new(0.0, 2.2, 5.0), 0.0, -0.3);
		if lamp {
			spawn_lamp(&mut scene, DVec3::new(-0.6, 2.6, -2.0), None);
			set_lamp_shadows(&mut scene, true);
		} else {
			spawn_sun(&mut scene, 2.7, -0.7);
		}
		edit_graph(&mut scene, |desc| {
			set_param(desc, SHADOW, "size", 4096);
			// In the small atlas of the tests a point light has no room.
			set_param(desc, LIGHT_SHADOWS, "size", 4096);
		});
		scene.render_frames(10);
		pictures.push(scene.image());
	}
	write_sheet("grate_shadows", (512, 384), &pictures);
}

/// How much darker the contact shadows make each pixel.
fn contact_shade(scene: &mut Scene) -> Vec<i32> {
	let mut image = |intensity: f64| {
		edit_graph(scene, |desc| set_param(desc, CONTACT_SHADOWS, "intensity", intensity));
		scene.render_frames(4);
		scene.image()
	};
	let (without, with) = (image(0.0), image(1.0));
	without
		.iter()
		.zip(&with)
		.map(|(a, b)| brightness(*a) - brightness(*b))
		.collect()
}

fn set_samples(scene: &mut Scene, msaa: u32) {
	scene.world.world_mut().insert_resource(RenderSettings {
		msaa,
		..RenderSettings::default()
	});
}

#[test]
fn a_pebble_the_shadow_map_misses_has_a_contact_shadow() {
	for msaa in [1, 4] {
		let Some(mut scene) = Scene::new() else {
			return;
		};
		set_samples(&mut scene, msaa);
		scene.spawn_box(DVec3::new(0.0, -0.75, 0.0), DVec3::new(20.0, 1.0, 20.0));
		// 6 cm wide, on the floor.
		scene.spawn_box(DVec3::new(0.0, 0.03, 0.0), DVec3::splat(0.04));
		// From the left. Its shadow is 11 cm long.
		spawn_sun(&mut scene, -std::f32::consts::FRAC_PI_2, -0.5);
		scene.look(DVec3::new(0.0, 0.35, 0.5), 0.0, -0.6);
		// The floor is looked up above the pebble.
		edit_graph(&mut scene, |desc| set_param(desc, SHADOW, "bias", 0.2));
		scene.render_frames(4);
		let shade = contact_shade(&mut scene);
		let side = SIZE as usize;
		let count = |columns: std::ops::Range<usize>| {
			shade
				.iter()
				.enumerate()
				.filter(|(at, darker)| columns.contains(&(at % side)) && **darker > 30)
				.count()
		};
		let (left, right) = (count(0..side / 2 - 4), count(side / 2 + 4..side));
		assert!(right >= 20, "{msaa} samples: {right} dark pixels behind the pebble");
		assert_eq!(left, 0, "{msaa} samples: the side of the sun is lit");
		let far = shade[..].iter().enumerate().filter(|(at, _)| at % side > side * 7 / 8);
		assert!(far.clone().all(|(_, darker)| darker.abs() <= 2), "the shadow ends");
	}
}

#[test]
fn a_contact_shadow_does_not_shade_a_surface_with_itself() {
	for msaa in [1, 4] {
		// Down to a sun that almost touches the floor.
		for pitch in [-1.2, -0.5, -0.1, -0.02] {
			for height in [0.3, 3.0] {
				let Some(mut scene) = Scene::new() else {
					return;
				};
				set_samples(&mut scene, msaa);
				scene.spawn_box(DVec3::new(0.0, -0.75, 0.0), DVec3::new(200.0, 1.0, 200.0));
				spawn_sun(&mut scene, -0.9, pitch);
				scene.look(DVec3::new(0.0, height, 0.0), 0.3, -0.25);
				edit_graph(&mut scene, |desc| {
					set_param(desc, CONTACT_SHADOWS, "length", 1.0);
					set_param(desc, CONTACT_SHADOWS, "distance", 1000.0);
				});
				scene.render_frames(4);
				let worst = contact_shade(&mut scene).into_iter().map(i32::abs).max();
				assert!(
					worst <= Some(1),
					"{msaa} samples, the sun at {pitch}, the eye at {height}: {worst:?}"
				);
			}
		}
	}
}

#[test]
#[ignore = "writes pictures of contact shadows to target/tmp"]
fn write_contact_shadow_pictures() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.resize((512, 384));
	scene.spawn_box(DVec3::new(0.0, -0.75, 0.0), DVec3::new(60.0, 1.0, 60.0));
	for i in 0..40_u32 {
		// Spread without a pattern to see.
		let share = |by: f64| (f64::from(i) * by).fract();
		let side = share(0.37).mul_add(0.05, 0.015);
		scene.spawn_box(
			DVec3::new(
				share(0.618).mul_add(2.4, -1.2),
				side * 0.75,
				share(0.755).mul_add(-2.0, 0.3),
			),
			DVec3::splat(side),
		);
	}
	scene.spawn_box(DVec3::new(0.3, 0.225, -0.6), DVec3::splat(0.3));
	spawn_sun(&mut scene, -1.0, -0.5);
	scene.look(DVec3::new(0.0, 0.7, 1.2), 0.0, -0.5);
	let mut pictures = Vec::new();
	for intensity in [0.0, 1.0] {
		edit_graph(&mut scene, |desc| {
			set_param(desc, SHADOW, "size", 4096);
			set_param(desc, CONTACT_SHADOWS, "intensity", intensity);
		});
		scene.render_frames(5);
		pictures.push(scene.image());
	}
	write_sheet("contact_shadows", (512, 384), &pictures);
}

#[test]
#[ignore = "writes pictures of the shadows of lamps to target/tmp"]
fn write_lamp_shadow_pictures() {
	let mut pictures = Vec::new();
	for spot in [None, Some(Vec3::new(0.2, -0.7, -1.0))] {
		let Some(mut scene) = yard() else {
			return;
		};
		edit_graph(&mut scene, |desc| {
			set_param(desc, LIGHT_SHADOWS, "size", 4096);
			set_param(desc, LIGHT_SHADOWS, "softness", 0.05);
		});
		spawn_lamp(&mut scene, DVec3::new(-0.8, 2.6, 0.5), spot);
		set_lamp_shadows(&mut scene, true);
		scene.render_frames(5);
		pictures.push(scene.image());
	}
	write_sheet("lamp_shadows", (512, 384), &pictures);
}

#[test]
#[ignore = "writes pictures of the shadows of lamps, even and contact hardening, to target/tmp"]
fn write_lamp_contact_hardening_pictures() {
	let mut pictures = Vec::new();
	for (spot, filter) in [
		(None, "soft"),
		(None, "contact_hardening"),
		(Some(Vec3::new(0.35, -0.7, -1.0)), "contact_hardening"),
	] {
		let Some(mut scene) = Scene::new() else {
			return;
		};
		scene.resize((512, 384));
		scene.spawn_box(DVec3::new(0.0, -0.75, 0.0), DVec3::new(60.0, 1.0, 60.0));
		// A pole that stands on the floor, and a board on two legs.
		scene.spawn_box(DVec3::new(-0.9, 0.75, -0.6), DVec3::new(0.08, 1.0, 0.08));
		scene.spawn_box(DVec3::new(0.6, 0.7, -0.6), DVec3::new(0.8, 0.05, 0.5));
		for x in [0.05, 1.15] {
			scene.spawn_box(DVec3::new(x, 0.35, -0.6), DVec3::new(0.05, 0.46, 0.05));
		}
		scene.look(DVec3::new(0.5, 1.6, 1.9), 0.0, -0.6);
		edit_graph(&mut scene, |desc| {
			set_param(desc, LIGHT_SHADOWS, "size", 4096);
			set_param(desc, LIGHT_SHADOWS, "filter", filter);
			let softness = if filter == "soft" { 0.05 } else { 0.6 };
			set_param(desc, LIGHT_SHADOWS, "softness", softness);
			set_param(desc, LIGHT_SHADOWS, "light_size", 0.25);
			set_param(desc, LIGHT_SHADOWS, "samples", 32);
		});
		spawn_lamp(&mut scene, DVec3::new(-1.4, 2.4, 0.8), spot);
		set_lamp_shadows(&mut scene, true);
		scene.render_frames(5);
		pictures.push(scene.image());
	}
	write_sheet("lamp_contact_hardening", (512, 384), &pictures);
}

/// A floor with some boxes and a thin pole, seen from the side.
fn yard() -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.resize((512, 384));
	scene.spawn_box(DVec3::new(0.0, -0.5, 0.0), DVec3::new(200.0, 1.0, 200.0));
	for i in 0..6 {
		let i = f64::from(i);
		scene.spawn_box(
			DVec3::new(i.mul_add(1.5, -3.0), 1.0, i.mul_add(-5.0, -3.0)),
			DVec3::new(1.0, 2.0, 1.0),
		);
	}
	scene.spawn_box(DVec3::new(-2.0, 2.0, -1.0), DVec3::new(0.05, 4.0, 0.05));
	scene.look(DVec3::new(0.0, 2.0, 5.0), 0.0, -0.2);
	Some(scene)
}

#[test]
#[ignore = "writes pictures of the shadows of the sun to target/tmp"]
fn write_sun_shadow_pictures() {
	let Some(mut scene) = yard() else {
		return;
	};
	spawn_sun(&mut scene, -1.0, -0.6);
	scene.render_frames(4);
	let mut pictures = Vec::new();
	for (filter, softness) in [("hard", 0.0), ("soft", 0.03), ("contact_hardening", 0.4)] {
		edit_graph(&mut scene, |desc| {
			set_param(desc, SHADOW, "size", 4096);
			set_param(desc, SHADOW, "filter", filter);
			set_param(desc, SHADOW, "softness", softness);
			set_param(desc, SHADOW, "sun_angle", 3.0);
		});
		scene.render_frames(4);
		pictures.push(scene.image());
	}
	write_sheet("sun_shadows", (512, 384), &pictures);
}
