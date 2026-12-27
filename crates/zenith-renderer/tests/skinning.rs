//! Models that move in themselves: the vertices follow the bones and the morph
//! targets in every pass, and the velocity knows it. And the levels of detail.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/rigged.rs"]
mod rigged;

use std::sync::{Arc, Mutex};

use bevy_ecs::entity::Entity;
use common::{SIZE, Scene, edit_graph, id_of};
use glam::{DVec3, Mat4, Quat, Vec3};
use zenith_components::{Time, Transform};
use zenith_error::ZResult;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	Renderer,
	assets::{
		AssetId,
		import::{
			mesh::{ModelImport, rig},
			rig::Rig,
		},
		ops,
	},
	cache::GpuCache,
	components::{DirectionalLight, Model, PointLight, Pose},
	graph::{
		ExecContext, GraphDesc, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext, RenderPass,
		SlotKind, SlotRef,
	},
	prepare::Fade,
	wgpu,
};

/// The textures the probe was given: the velocity and the entities.
static SEEN: Mutex<Vec<(&str, wgpu::Texture)>> = Mutex::new(Vec::new());
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Sits in the chain of the picture and keeps the G-buffer it is given.
#[derive(Default)]
struct Probe;

impl RenderPass for Probe {
	fn describe() -> PassDesc {
		PassDesc::new("test.skin_probe", "Probe", PassCategory::Post)
			.input(InputDesc::read("velocity", SlotKind::Color).optional())
			.input(InputDesc::read("entity_id", SlotKind::Color).optional())
			.input(InputDesc::write("color", SlotKind::Color))
			.output(OutputDesc::pass_through("color", SlotKind::Color, "color"))
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		seen.clear();
		for slot in ["velocity", "entity_id"] {
			if let Some(view) = ctx.texture(slot) {
				seen.push((slot, view.texture().clone()));
			}
		}
		PassAction::Run
	}

	fn exec(&self, _: &mut ExecContext<'_>) -> ZResult<()> {
		Ok(())
	}
}

/// The arm in a scene, seen from the front, 5 m away.
struct Arm {
	scene: Scene,
	rig: Rig,
	model: Model,
	entity: Entity,
}

impl Arm {
	fn new() -> Option<Self> {
		Self::with_lods(false)
	}

	fn with_lods(lods: bool) -> Option<Self> {
		let glb = rigged::arm_with(lods);
		let rig = rig(&glb, &ModelImport::for_format("glb"))
			.expect("read the rig")
			.expect("there is one");
		let mut mesh = None;
		let mut scene = Scene::with_own_assets(|project, registry, sources| {
			let file = sources.join("Arm.glb");
			std::fs::write(&file, &glb).expect("write the model");
			let folder = ZPath::new("Assets://").expect("a path");
			ops::import_model(project, registry, &file, &folder).expect("import it");
			mesh = Some(id_of(registry, "Assets://Arm.zenithmodel"));
		})?;
		let model = Model {
			mesh: mesh.expect("the model"),
			material: scene.material,
		};
		scene.look(DVec3::new(0.0, 1.2, 5.0), 0.0, 0.0);
		let entity = scene
			.world
			.world_mut()
			.spawn((model.clone(), Transform::default()))
			.id();
		Some(Self {
			scene,
			rig,
			model,
			entity,
		})
	}

	/// The pose with `Upper` turned by `turn`, then all of it moved by `all`.
	fn pose(&self, turn: Quat, all: Mat4, fat: f32) -> Pose {
		let mut joints = self.rig.rest();
		let upper = joints[2];
		// The rest matrix of a joint is in centimeters.
		joints[2] = upper * Mat4::from_quat(turn);
		let joints: Vec<Mat4> = joints.into_iter().map(|joint| all * joint).collect();
		Pose {
			bones: self.rig.bones.iter().map(|bone| bone.matrix(&joints)).collect(),
			morphs: Arc::new([fat]),
		}
	}

	fn put(&mut self, pose: Pose) {
		self.scene.world.world_mut().entity_mut(self.entity).insert(pose);
	}

	fn place(&mut self, matrix: Mat4) {
		let (scale, rotation, position) = matrix.to_scale_rotation_translation();
		let transform = Transform {
			position: position.as_dvec3(),
			orientation: rotation,
			scale: scale.as_dvec3(),
		};
		self.scene.world.world_mut().entity_mut(self.entity).insert(transform);
	}

	/// Puts the probe in the chain of the picture.
	fn probe(&mut self) {
		self.scene
			.world
			.world_mut()
			.resource_mut::<Renderer>()
			.passes_mut()
			.register::<Probe>();
		edit_graph(&mut self.scene, |desc| {
			let id_of = |pass: &str| {
				desc.nodes
					.iter()
					.find(|node| node.pass == pass)
					.map_or_else(|| panic!("no {pass}"), |node| node.id)
			};
			let (sprites, resolve, prepass) = (
				id_of("zenith.sprites"),
				id_of("zenith.resolve"),
				id_of("zenith.depth_prepass"),
			);
			let probe = desc.add_node("test.skin_probe", [0.0, 0.0]);
			desc.connect(SlotRef::new(sprites, "color"), SlotRef::new(probe, "color"));
			desc.connect(SlotRef::new(probe, "color"), SlotRef::new(resolve, "color"));
			for slot in ["velocity", "entity_id"] {
				desc.connect(SlotRef::new(prepass, slot), SlotRef::new(probe, slot));
			}
		});
	}

	/// The pixels of the texture `name` of the probe.
	fn seen(&self, name: &str) -> Vec<[u8; 4]> {
		let texture = SEEN
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.iter()
			.find(|(slot, _)| *slot == name)
			.map(|(_, texture)| texture.clone())
			.expect("the probe was given it");
		read(self.scene.world.world().resource::<Renderer>(), &texture)
	}

	/// Which pixels show something.
	fn covered(&self) -> Vec<bool> {
		self.seen("entity_id")
			.iter()
			.map(|id| u32::from_le_bytes(*id) != 0)
			.collect()
	}

	/// How far each pixel moved, in pixels.
	#[allow(clippy::cast_precision_loss)] // a small picture
	fn velocity(&self) -> Vec<(f32, f32)> {
		self.seen("velocity")
			.iter()
			.map(|&[a, b, c, d]| {
				let size = SIZE as f32;
				(half([a, b]) * size, half([c, d]) * size)
			})
			.collect()
	}

	fn posed_count(&self) -> (usize, usize) {
		self.scene.world.world().resource::<GpuCache>().posed_count()
	}
}

/// The value of a 16 bit float.
fn half(bytes: [u8; 2]) -> f32 {
	let bits = u16::from_le_bytes(bytes);
	let (exponent, rest) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023) / 1024.0);
	let size = if exponent == 0 {
		rest * 2.0_f32.powi(-14)
	} else {
		(1.0 + rest) * 2.0_f32.powi(exponent - 15)
	};
	if bits >> 15 == 1 { -size } else { size }
}

/// The pixels of a texture, of 4 bytes each.
fn read(renderer: &Renderer, texture: &wgpu::Texture) -> Vec<[u8; 4]> {
	let device = renderer.device();
	let row = texture.width() * 4;
	assert_eq!(row % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT, 0, "the rows are padded");
	let buffer = device.create_buffer(&wgpu::BufferDescriptor {
		label: Some("read back"),
		size: u64::from(row * texture.height()),
		usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
		mapped_at_creation: false,
	});
	let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
	encoder.copy_texture_to_buffer(
		texture.as_image_copy(),
		wgpu::TexelCopyBufferInfo {
			buffer: &buffer,
			layout: wgpu::TexelCopyBufferLayout {
				offset: 0,
				bytes_per_row: Some(row),
				rows_per_image: Some(texture.height()),
			},
		},
		texture.size(),
	);
	renderer.queue().submit([encoder.finish()]);
	buffer.map_async(wgpu::MapMode::Read, .., |result| result.expect("map the buffer"));
	device
		.poll(wgpu::PollType::wait_indefinitely())
		.expect("wait for the GPU");
	let bytes = buffer.get_mapped_range(..).expect("read the buffer");
	bytes.as_chunks::<4>().0.to_vec()
}

/// The pixel that shows the point `at` (z = 0) of a scene the arm is in: the
/// camera is 5 m away, 1.2 m up, with 60 degrees of view.
#[allow(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	clippy::cast_precision_loss
)]
fn pixel_of(x: f32, y: f32) -> usize {
	let scale = SIZE as f32 / 2.0 / (5.0 * 30.0_f32.to_radians().tan());
	let middle = SIZE as f32 / 2.0;
	let (x, y) = (x.mul_add(scale, middle) as u32, (1.2 - y).mul_add(scale, middle) as u32);
	(y * SIZE + x) as usize
}

/// A sun that casts shadows.
fn sun() -> DirectionalLight {
	DirectionalLight {
		shadows: true,
		..DirectionalLight::default()
	}
}

fn guard() -> std::sync::MutexGuard<'static, ()> {
	ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How different two pictures are: the mean over all channels, and the share of
/// the pixels where one differs by more than 8.
#[allow(clippy::cast_precision_loss)] // a small picture
fn difference(a: &[[u8; 4]], b: &[[u8; 4]]) -> (f32, f32) {
	let (mut sum, mut far) = (0.0, 0.0);
	for (a, b) in a.iter().zip(b) {
		let apart = [0, 1, 2].map(|at| f32::from(a[at].abs_diff(b[at])));
		sum += apart.iter().sum::<f32>() / 3.0;
		if apart.iter().any(|apart| *apart > 8.0) {
			far += 1.0;
		}
	}
	(sum / a.len() as f32, far / a.len() as f32)
}

#[test]
fn bones_at_rest_change_nothing() {
	let _guard = guard();
	let Some(mut arm) = Arm::new() else {
		return;
	};
	arm.scene.render_frames(30);
	let plain = arm.scene.image();
	assert_eq!(arm.posed_count(), (0, 0));
	arm.put(arm.pose(Quat::IDENTITY, Mat4::IDENTITY, 0.0));
	arm.scene.render_frames(30);
	assert_eq!(arm.posed_count(), (1, 0), "a pose that stays is not written again");
	let (mean, far) = difference(&plain, &arm.scene.image());
	assert!(mean < 0.5 && far < 0.01, "{mean}, {far}");
}

#[test]
fn bones_that_all_turn_are_the_model_turned() {
	// The places, the normals and the light on them: the same picture, whether
	// the entity turns or its bones do.
	let _guard = guard();
	let Some(mut arm) = Arm::new() else {
		return;
	};
	arm.scene.world.world_mut().spawn((
		sun(),
		Transform {
			orientation: Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.6),
			..Transform::default()
		},
	));
	let all = Mat4::from_scale_rotation_translation(
		Vec3::new(1.0, 1.0, 1.6),
		Quat::from_rotation_z(0.6) * Quat::from_rotation_y(0.8),
		Vec3::new(0.5, 0.1, 0.0),
	);
	arm.place(all);
	arm.scene.render_frames(40);
	let turned = arm.scene.image();
	arm.place(Mat4::IDENTITY);
	arm.put(arm.pose(Quat::IDENTITY, all, 0.0));
	arm.scene.render_frames(40);
	let posed = arm.scene.image();
	let (mean, far) = difference(&turned, &posed);
	assert!(mean < 0.5 && far < 0.01, "{mean}, {far}");
	arm.put(arm.pose(Quat::IDENTITY, Mat4::IDENTITY, 0.0));
	arm.scene.render_frames(40);
	let (mean, _) = difference(&turned, &arm.scene.image());
	assert!(mean > 3.0, "the test sees a difference: {mean}");
}

#[test]
fn a_bent_arm_is_drawn_where_its_bones_are() {
	let _guard = guard();
	let Some(mut arm) = Arm::new() else {
		return;
	};
	arm.probe();
	arm.scene.render_frames(20);
	let covered = arm.covered();
	assert!(covered[pixel_of(0.0, 1.7)], "it stands");
	assert!(!covered[pixel_of(-0.7, 1.0)], "nothing to the side");

	arm.put(arm.pose(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2), Mat4::IDENTITY, 0.0));
	arm.scene.render_frames(2);
	let covered = arm.covered();
	assert!(!covered[pixel_of(0.0, 1.7)], "nothing above");
	assert!(covered[pixel_of(-0.7, 1.0)], "the upper half points to the left");
	assert!(covered[pixel_of(-1.2, 1.0)], "with the hat on its tip");
	assert!(covered[pixel_of(0.0, 0.3)], "the lower half stands");
	// Another that shares the model stands in another pose.
	let other = arm.pose(Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2), Mat4::IDENTITY, 0.0);
	arm.scene
		.world
		.world_mut()
		.spawn((arm.model.clone(), Transform::default(), other));
	arm.scene.render_frames(2);
	let covered = arm.covered();
	assert!(covered[pixel_of(-0.7, 1.0)] && covered[pixel_of(0.7, 1.0)]);
	assert_eq!(arm.posed_count().0, 2);
	// And one without a pose, or with that of something else, stands.
	arm.put(Pose {
		bones: Arc::new([Mat4::IDENTITY]),
		morphs: Arc::default(),
	});
	arm.scene.render_frames(2);
	assert!(arm.covered()[pixel_of(0.0, 1.7)]);
	assert_eq!(arm.posed_count().0, 1);
}

#[test]
fn a_morph_target_widens_the_arm() {
	let _guard = guard();
	let Some(mut arm) = Arm::new() else {
		return;
	};
	arm.probe();
	arm.put(arm.pose(Quat::IDENTITY, Mat4::IDENTITY, 0.0));
	arm.scene.render_frames(20);
	assert!(!arm.covered()[pixel_of(0.38, 0.5)]);
	arm.put(arm.pose(Quat::IDENTITY, Mat4::IDENTITY, 1.0));
	arm.scene.render_frames(2);
	let covered = arm.covered();
	assert!(covered[pixel_of(0.38, 0.5)] && covered[pixel_of(-0.38, 1.5)]);
	assert!(!covered[pixel_of(0.38, 2.2)], "the hat stays as it is");
}

#[test]
fn the_velocity_is_that_of_the_vertices() {
	let _guard = guard();
	let Some(mut arm) = Arm::new() else {
		return;
	};
	arm.probe();
	arm.put(arm.pose(Quat::IDENTITY, Mat4::IDENTITY, 0.0));
	arm.scene.render_frames(20);
	let at = |x: f32, y: f32, velocity: &[(f32, f32)]| velocity[pixel_of(x, y)];
	let still = arm.velocity();
	let (x, y) = at(0.0, 1.0, &still);
	assert!(x.hypot(y) < 0.01, "{x}, {y}");

	// All of it goes 0.1 m to the right: 1 pixel is 2 * 5 * tan(30) / 64 m, and
	// what is 0.25 m nearer (the front of the arm) goes a little further.
	let moved = Mat4::from_translation(Vec3::new(0.1, 0.0, 0.0));
	arm.put(arm.pose(Quat::IDENTITY, moved, 0.0));
	arm.scene.render_frames(1);
	let (x, y) = at(0.1, 1.0, &arm.velocity());
	let expected = 0.1 * 64.0 / (2.0 * 4.75 * 30.0_f32.to_radians().tan());
	assert!(
		(x - expected).abs() < 0.02 && y.abs() < 0.02,
		"{x}, {y} is not {expected}"
	);

	// It stops: nothing moves from the next frame on.
	arm.scene.render_frames(1);
	let (x, y) = at(0.1, 1.0, &arm.velocity());
	assert!(x.hypot(y) < 0.01, "{x}, {y}");
	assert_eq!(arm.posed_count(), (1, 0), "that does not take another write");

	// The upper half turns, the lower one stands: only what is up moves, the
	// further up the more.
	arm.put(arm.pose(Quat::from_rotation_z(0.05), moved, 0.0));
	arm.scene.render_frames(1);
	let velocity = arm.velocity();
	let (low, middle, high) = (
		at(0.1, 0.4, &velocity).0,
		at(0.1, 1.4, &velocity).0,
		at(0.1, 1.9, &velocity).0,
	);
	assert!(low.abs() < 0.01, "{low}");
	assert!(middle < -0.1 && high < middle * 1.5, "{middle}, {high}");
}

/// Bones that move leave no more of a trail in the temporal anti-aliasing than
/// an entity that moves, and that is none to speak of (`tests/post.rs`).
#[test]
fn moving_bones_leave_no_trail() {
	let _guard = guard();
	let taa = |desc: &mut GraphDesc| {
		let node = |pass: &str| {
			desc.nodes
				.iter()
				.find(|node| node.pass == pass)
				.map_or_else(|| panic!("no {pass}"), |node| node.id)
		};
		let (prepass, resolve, tonemap) = (
			node("zenith.depth_prepass"),
			node("zenith.resolve"),
			node("zenith.tonemap"),
		);
		let taa = desc.add_node("zenith.taa", [0.0, 0.0]);
		desc.connect(SlotRef::new(resolve, "resolved_color"), SlotRef::new(taa, "hdr"));
		desc.connect(SlotRef::new(taa, "color"), SlotRef::new(tonemap, "hdr"));
		desc.connect(SlotRef::new(prepass, "velocity"), SlotRef::new(resolve, "velocity"));
		desc.connect(
			SlotRef::new(resolve, "resolved_velocity"),
			SlotRef::new(taa, "velocity"),
		);
		desc.connect(SlotRef::new(resolve, "resolved_depth"), SlotRef::new(taa, "depth"));
	};
	let picture = |bones: bool| {
		let mut arm = Arm::new()?;
		arm.scene.world.world_mut().spawn((sun(), Transform::default()));
		edit_graph(&mut arm.scene, taa);
		for step in 0..40_u8 {
			let at = Mat4::from_translation(Vec3::new(f32::from(step.max(16) - 16).mul_add(0.05, -0.6), 0.0, 0.0));
			if bones {
				arm.put(arm.pose(Quat::IDENTITY, at, 0.0));
			} else {
				arm.place(at);
			}
			arm.scene.render_frames(1);
		}
		Some(arm.scene.image())
	};
	let (Some(entity), Some(bones)) = (picture(false), picture(true)) else {
		return;
	};
	let (mean, far) = difference(&entity, &bones);
	assert!(mean < 0.5 && far < 0.01, "{mean}, {far}");
}

#[test]
fn the_shadow_bends_with_the_arm() {
	let _guard = guard();
	let Some(mut arm) = Arm::new() else {
		return;
	};
	// A wall behind it, and the sun from the camera.
	arm.scene
		.spawn_box(DVec3::new(0.0, 1.0, -1.0), DVec3::new(8.0, 8.0, 0.2));
	arm.scene.world.world_mut().spawn((
		sun(),
		Transform {
			orientation: Quat::from_rotation_y(-0.5),
			..Transform::default()
		},
	));
	arm.put(arm.pose(Quat::IDENTITY, Mat4::IDENTITY, 0.0));
	arm.scene.render_frames(40);
	let straight = arm.scene.image();
	arm.put(arm.pose(Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2), Mat4::IDENTITY, 0.0));
	arm.scene.render_frames(40);
	let bent = arm.scene.image();
	// The light goes to the right as it goes in: the shadow on the wall (0.9 m
	// behind) is 0.5 m to the right of what casts it.
	// As light, not as the sRGB steps of the picture.
	let light = |picture: &[[u8; 4]], x: f32, y: f32| (f32::from(picture[pixel_of(x, y)][1]) / 255.0).powf(2.2);
	// The wall is 5.9 m away: a point of it is seen nearer to the middle.
	let wall = |x: f32, y: f32| (x * 5.0 / 5.9, (y - 1.2).mul_add(5.0 / 5.9, 1.2));
	let (x, y) = wall(0.5, 1.8);
	let (lit, dark) = (light(&bent, x, y), light(&straight, x, y));
	assert!(dark * 2.0 < lit, "above: {dark} in the shadow, {lit} without");
	let (x, y) = wall(1.75, 1.0);
	let (lit, dark) = (light(&straight, x, y), light(&bent, x, y));
	assert!(dark * 2.0 < lit, "to the side: {dark} in the shadow, {lit} without");
}

#[test]
fn a_far_model_is_drawn_at_its_last_level() {
	let _guard = guard();
	let Some(mut arm) = Arm::with_lods(true) else {
		return;
	};
	arm.probe();
	let batches = |arm: &Arm| -> Vec<(AssetId, u32)> {
		let world = arm.scene.world.world();
		let key = world.resource::<zenith_renderer::extract::ExtractedViews>().0[0].key();
		world
			.resource::<zenith_renderer::prepare::DrawLists>()
			.get(key)
			.expect("the lists")
			.opaque
			.batches
			.iter()
			.map(|batch| (batch.mesh, batch.part))
			.collect()
	};
	arm.scene.render_frames(20);
	let near = batches(&arm);
	assert!(arm.covered()[pixel_of(0.0, 1.7)]);
	let parts: Vec<_> = {
		let cache = arm.scene.world.world().resource::<GpuCache>();
		let mesh = cache.mesh(arm.model.mesh).expect("it is loaded");
		mesh.parts.iter().map(|part| part.levels.clone()).collect()
	};
	assert_eq!(
		parts,
		[1..u8::MAX, 0..1, 0..u8::MAX],
		"the levels of the arm, then the hat"
	);
	assert_eq!(near.iter().map(|(_, part)| *part).collect::<Vec<_>>(), [1, 2]);
	// 20 m away it is a small thing. Bent or not, it keeps its level.
	arm.scene.look(DVec3::new(0.3, 1.2, 20.0), 0.0, 0.0);
	arm.put(arm.pose(Quat::from_rotation_z(1.0), Mat4::IDENTITY, 0.0));
	arm.scene.render_frames(2);
	assert_eq!(batches(&arm).iter().map(|(_, part)| *part).collect::<Vec<_>>(), [0, 2]);
	assert!(arm.covered().iter().any(|covered| *covered));
	assert_eq!(arm.posed_count().0, 1, "the levels take the same pose");
}

/// An arm in the sun before a wall, and the time goes on.
fn arm_that_goes_away() -> Option<Arm> {
	let mut arm = Arm::with_lods(true)?;
	arm.probe();
	arm.scene
		.spawn_box(DVec3::new(0.0, 1.0, -1.0), DVec3::new(40.0, 40.0, 0.2));
	arm.scene.world.world_mut().spawn((
		sun(),
		Transform {
			orientation: Quat::from_rotation_y(-0.5),
			..Transform::default()
		},
	));
	arm.scene.world.world_mut().insert_resource(Time::default());
	arm.scene.render_frames(20);
	Some(arm)
}

impl Arm {
	/// A frame of `seconds`, from `distance` meters away.
	fn frame(&mut self, seconds: f32, distance: f64) {
		self.scene.look(DVec3::new(0.0, 1.2, distance), 0.0, 0.0);
		self.scene.world.world_mut().resource_mut::<Time>().advance(seconds);
		self.scene.render_frames(1);
	}

	/// How the parts are drawn.
	fn fades(&self) -> Vec<Fade> {
		let world = self.scene.world.world();
		let key = world.resource::<zenith_renderer::extract::ExtractedViews>().0[0].key();
		let lists = world.resource::<zenith_renderer::prepare::DrawLists>();
		let batches = &lists.get(key).expect("the lists").opaque.batches;
		let own = batches.iter().filter(|batch| batch.mesh == self.model.mesh);
		own.map(|batch| batch.fade).collect()
	}

	/// Which pixels show the arm.
	fn own(&self) -> Vec<bool> {
		let id = self.entity.index_u32() + 1;
		let seen = self.seen("entity_id");
		seen.iter().map(|pixel| u32::from_le_bytes(*pixel) == id).collect()
	}
}

/// While a model goes over to another level, the two share its pixels: none is
/// left out, and none is drawn from both.
#[test]
fn a_model_goes_over_to_another_level_without_a_jump() {
	let _guard = guard();
	let Some(mut arm) = arm_that_goes_away() else {
		return;
	};
	arm.scene.resize((320, 320));
	arm.put(arm.pose(Quat::from_rotation_z(1.2), Mat4::IDENTITY, 0.0));
	let mut distance = 5.0;
	arm.frame(0.0, distance);
	assert!(arm.fades().iter().all(|fade| *fade == Fade::Whole));
	let old_far = loop {
		let before = arm.own();
		distance *= 1.02;
		// Half of the time it takes.
		arm.frame(0.15, distance);
		if arm.fades().contains(&Fade::Coming) {
			break before;
		}
		assert!(distance < 40.0, "it has another level far away");
	};
	assert_eq!(arm.fades(), [Fade::Coming, Fade::Going, Fade::Whole]);
	let (half, half_picture) = (arm.own(), arm.scene.image());
	arm.frame(0.2, distance);
	assert!(arm.fades().iter().all(|fade| *fade == Fade::Whole));
	let (new, new_picture) = (arm.own(), arm.scene.image());

	let count = |of: &dyn Fn(usize) -> bool| (0..new.len()).filter(|at| of(*at)).count();
	let all = count(&|at| new[at]);
	let holes = count(&|at| new[at] && old_far[at] && !half[at]);
	assert!(all > 300, "{all} pixels");
	assert!(holes * 200 < all, "{holes} holes in {all} pixels");
	// What only the old one covers is still there in part.
	let only_old = count(&|at| old_far[at] && !new[at]);
	let left = count(&|at| old_far[at] && !new[at] && half[at]);
	assert!(left * 5 > only_old && left * 5 < only_old * 4, "{left} of {only_old}");
	// The shadow on the wall is there, and nothing got dark or bright.
	let (mean, far) = difference(&half_picture, &new_picture);
	assert!(mean < 2.0 && far < 0.05, "{mean}, {far}");
}

/// Writes `target/tmp/lods.png`: the arm on its way to its second level.
#[test]
#[ignore = "a picture to look at"]
fn write_lod_pictures() {
	let Some(mut arm) = arm_that_goes_away() else {
		return;
	};
	arm.scene.resize((320, 320));
	arm.put(arm.pose(Quat::from_rotation_z(1.2), Mat4::IDENTITY, 0.0));
	let mut distance = 5.0;
	arm.frame(0.0, distance);
	while !arm.fades().contains(&Fade::Coming) {
		distance *= 1.02;
		arm.frame(0.05, distance);
	}
	let mut pictures = Vec::new();
	for _ in 0..4 {
		pictures.push(arm.scene.image());
		arm.frame(0.08, distance);
	}
	common::write_sheet("lods", (320, 320), &pictures);
}

/// Writes `target/tmp/arm.png`: the arm at rest, in four moments of its bend,
/// and fat, in a room with a lamp.
#[test]
#[ignore = "a picture to look at"]
fn write_arm_pictures() {
	let Some(mut arm) = Arm::new() else {
		return;
	};
	arm.scene.resize((320, 320));
	arm.scene.look(DVec3::new(1.5, 2.2, 4.5), 0.3, -0.25);
	arm.scene
		.spawn_box(DVec3::new(0.0, -0.1, 0.0), DVec3::new(12.0, 0.2, 12.0));
	arm.scene.world.world_mut().spawn((
		sun(),
		Transform {
			orientation: Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.8),
			..Transform::default()
		},
	));
	arm.scene.world.world_mut().spawn((
		PointLight::default(),
		Transform {
			position: DVec3::new(-2.0, 2.0, 2.0),
			..Transform::default()
		},
	));
	let mut pictures = Vec::new();
	for (turn, fat) in [(0.0, 0.0), (0.5, 0.0), (1.0, 0.0), (1.57, 0.0), (0.5, 1.0)] {
		arm.put(arm.pose(Quat::from_rotation_z(turn), Mat4::IDENTITY, fat));
		arm.scene.render_frames(60);
		pictures.push(arm.scene.image());
	}
	common::write_sheet("arm", (320, 320), &pictures);
}
