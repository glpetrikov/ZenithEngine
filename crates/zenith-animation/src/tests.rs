//! The systems on a world without a GPU.

mod body;
pub mod far;
mod moving;
mod retargeting;
mod states;
mod things;

use bevy_ecs::{entity::Entity, schedule::ScheduleLabel};
use glam::{DVec3, Mat4, Quat, Vec3};
use zenith_components::{Name, Time, Transform};
use zenith_error::{ZResult, ZenithError};
use zenith_renderer::{
	assets::AssetId,
	components::{Model, Pose},
};

use super::*;
use crate::clip::tests::arm;

const ARM: AssetId = AssetId::from_bytes([1; 16]);
const PERSON: AssetId = AssetId::from_bytes([2; 16]);

#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct Frame;

pub struct Stage {
	pub world: World,
	schedule: Schedule,
	pub entity: Entity,
}

impl Stage {
	fn new(animator: Animator) -> ZResult<Self> {
		Self::with(ARM, arm()?, animator)
	}

	/// The person of the tests, on its way along +z.
	pub fn person(animator: Animator) -> ZResult<Self> {
		Self::with(PERSON, crate::person::rig(), animator)
	}

	fn with(id: AssetId, rig: zenith_renderer::assets::import::rig::Rig, animator: Animator) -> ZResult<Self> {
		let mut world = World::new();
		world.init_resource::<Time>();
		insert_resources(&mut world);
		world.resource_mut::<RigCache>().insert(id, rig)?;
		let mut schedule = Schedule::new(Frame);
		add_systems(&mut schedule);
		let model = Model { mesh: id, material: id };
		let entity = world.spawn((model, animator, Transform::default())).id();
		let mut stage = Self {
			world,
			schedule,
			entity,
		};
		stage.frame(0.0);
		Ok(stage)
	}

	pub fn frame(&mut self, delta: f32) {
		self.world.resource_mut::<Time>().advance(delta);
		self.schedule.run(&mut self.world);
	}

	pub fn animator(&mut self, change: impl FnOnce(&mut Animator)) {
		if let Some(mut animator) = self.world.get_mut::<Animator>(self.entity) {
			change(&mut animator);
		}
	}

	pub fn get<T: bevy_ecs::component::Component>(&self) -> ZResult<&T> {
		self.world
			.get::<T>(self.entity)
			.ok_or_else(|| ZenithError::Other(format!("no {}", std::any::type_name::<T>())))
	}

	/// The joint `name` in the space of the model.
	fn joint(&self, name: &str) -> ZResult<Mat4> {
		self.get::<Skeleton>()?
			.joint(name)
			.ok_or_else(|| ZenithError::Other(format!("no {name}")))
	}

	fn place(&self, name: &str) -> ZResult<Vec3> {
		Ok(self.joint(name)?.w_axis.truncate())
	}

	/// Where the upper half of the arm points.
	fn tip(&self) -> ZResult<Vec3> {
		let joint = self.get::<Skeleton>()?.joint("Upper").unwrap_or(Mat4::NAN);
		Ok(joint.y_axis.truncate().normalize())
	}

	pub fn position(&self) -> ZResult<DVec3> {
		Ok(self.get::<Transform>()?.position)
	}
}

/// `Vec3::Y` turned by `degrees` to -x.
fn bent(degrees: f32) -> Vec3 {
	Quat::from_rotation_z(degrees.to_radians()) * Vec3::Y
}

fn near(a: Vec3, b: Vec3) {
	assert!((a - b).length() < 3e-3, "{a} is not {b}");
}

#[test]
fn a_clip_moves_the_bones_with_the_time() -> ZResult<()> {
	let mut stage = Stage::new(Animator::new("Bend"))?;
	near(stage.tip()?, Vec3::Y);
	assert!(
		stage
			.get::<Pose>()?
			.bones
			.iter()
			.all(|bone| bone.abs_diff_eq(Mat4::IDENTITY, 1e-3))
	);
	stage.frame(0.5);
	near(stage.tip()?, bent(45.0));
	stage.frame(0.5);
	near(stage.tip()?, bent(90.0));
	// A vertex at the tip, 2 m up, is now 1 m to the left at the height of 1.
	let bones = &stage.get::<Pose>()?.bones;
	near(bones[1].transform_point3(Vec3::Y * 2.0), Vec3::new(-1.0, 1.0, 0.0));
	// It loops.
	stage.frame(1.5);
	near(stage.tip()?, bent(45.0));
	Ok(())
}

#[test]
fn what_stands_still_keeps_its_pose() -> ZResult<()> {
	let mut stage = Stage::new(Animator::new("Bend"))?;
	stage.frame(0.3);
	let before = std::sync::Arc::clone(&stage.get::<Pose>()?.bones);
	stage.frame(0.0);
	assert!(std::sync::Arc::ptr_eq(&before, &stage.get::<Pose>()?.bones));
	stage.animator(|animator| animator.playing = false);
	stage.frame(0.3);
	assert!(std::sync::Arc::ptr_eq(&before, &stage.get::<Pose>()?.bones));
	Ok(())
}

#[test]
fn a_new_clip_fades_in() -> ZResult<()> {
	let mut animator = Animator::new("Bend");
	animator.layers[0].fade = 0.4;
	let mut stage = Stage::new(animator)?;
	stage.frame(1.0);
	stage.animator(|animator| animator.play("Jump"));
	stage.frame(0.0);
	near(stage.tip()?, bent(90.0));
	stage.frame(0.2);
	// Half of `Jump`, which leaves the arm straight.
	let part = stage.tip()?.angle_between(Vec3::Y).to_degrees();
	assert!((30.0..45.0).contains(&part), "{part}");
	stage.frame(0.2);
	near(stage.tip()?, Vec3::Y);
	Ok(())
}

#[test]
fn a_clip_that_does_not_loop_stops_at_its_end() -> ZResult<()> {
	let mut animator = Animator::new("Jump");
	animator.layers[0].looping = false;
	let mut stage = Stage::new(animator)?;
	stage.frame(0.7);
	assert!(!stage.get::<AnimatorState>()?.is_finished(0));
	stage.frame(9.0);
	assert!(stage.get::<AnimatorState>()?.is_finished(0));
	let lower = stage.get::<Skeleton>()?.joint("Lower").unwrap_or(Mat4::NAN);
	near(lower.w_axis.truncate(), Vec3::Y);
	Ok(())
}

#[test]
fn a_layer_covers_only_its_mask() -> ZResult<()> {
	let mut animator = Animator::new("Jump");
	animator.layers.push(Layer {
		clip: "Bend".into(),
		mask: vec!["Upper".into()],
		weight: 0.5,
		..Layer::default()
	});
	let mut stage = Stage::new(animator)?;
	stage.frame(0.99);
	let part = stage.tip()?.angle_between(Vec3::Y).to_degrees();
	assert!((part - 45.0).abs() < 1.5, "{part}");
	// The lower half is still up in the air.
	let lower = stage.get::<Skeleton>()?.joint("Lower").unwrap_or(Mat4::NAN);
	near(lower.w_axis.truncate(), Vec3::Y);
	Ok(())
}

#[test]
fn an_additive_layer_goes_on_top() -> ZResult<()> {
	let mut animator = Animator::new("Bend");
	animator.layers.push(Layer {
		clip: "Bend".into(),
		additive: true,
		weight: 0.5,
		..Layer::default()
	});
	let mut stage = Stage::new(animator)?;
	stage.frame(1.0);
	let part = stage.tip()?.angle_between(Vec3::Y).to_degrees();
	// Half of a quarter turn, as the library adds it.
	assert!((part - 135.0).abs() < 1.0, "{part}");
	Ok(())
}

#[test]
fn a_walk_moves_the_entity() -> ZResult<()> {
	let mut animator = Animator::new("Walk");
	animator.root_motion = true;
	let mut stage = Stage::new(animator)?;
	if let Some(mut transform) = stage.world.get_mut::<Transform>(stage.entity) {
		transform.orientation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
		transform.scale = DVec3::splat(2.0);
	}
	// A second and a half of 2 m a second, along -z and twice as large.
	for _ in 0..15 {
		stage.frame(0.1);
	}
	let position = stage.position()?;
	assert!((position - DVec3::new(0.0, 0.0, -6.0)).length() < 1e-3, "{position}");
	// The model itself stays over its entity.
	let root = stage.get::<Skeleton>()?.joint("Armature").unwrap_or(Mat4::NAN);
	near(root.w_axis.truncate(), Vec3::ZERO);
	Ok(())
}

#[test]
fn a_moment_of_a_clip_is_told_once_a_loop() -> ZResult<()> {
	let mut animator = Animator::new("Walk");
	animator.events = [("Step", 0.0), ("Half", 0.5)]
		.map(|(name, time)| ClipEvent {
			clip: "Walk".into(),
			time,
			name: name.into(),
		})
		.to_vec();
	let mut stage = Stage::new(animator)?;
	let mut told = Vec::new();
	for _ in 0..25 {
		stage.frame(0.08);
		told.extend(
			stage
				.world
				.resource::<AnimationEvents>()
				.0
				.iter()
				.map(|event| event.name.clone()),
		);
	}
	// Two seconds of a clip of one.
	assert_eq!(told, ["Step", "Half", "Step", "Half"]);
	Ok(())
}

#[test]
fn a_clip_moves_the_morph_targets() -> ZResult<()> {
	let mut stage = Stage::new(Animator::new("Grow"))?;
	assert_eq!(&*stage.get::<Pose>()?.morphs, [0.0]);
	stage.frame(0.25);
	let fat = stage.get::<Pose>()?.morphs[0];
	assert!((fat - 0.25).abs() < 1e-5, "{fat}");
	Ok(())
}

#[test]
fn a_joint_reaches_for_an_entity_and_looks_at_it() -> ZResult<()> {
	let mut stage = Stage::new(Animator::new("Bend"))?;
	let place = DVec3::new(1.0e6, 5.0, 0.0);
	if let Some(mut transform) = stage.world.get_mut::<Transform>(stage.entity) {
		transform.position = place;
		transform.orientation = Quat::from_rotation_y(1.0);
	}
	let target = place + DVec3::new(2.0, 1.0, 1.0);
	stage.world.spawn((
		Name { name: "Ball".into() },
		Transform {
			position: target,
			..Transform::default()
		},
	));
	stage.world.entity_mut(stage.entity).insert(Ik {
		goals: vec![Goal {
			joint: "Upper".into(),
			kind: GoalKind::Look {
				forward: [0.0, 1.0, 0.0],
				up: [0.0, 0.0, 1.0],
			},
			target: Target::Named("Ball".into()),
			weight: 1.0,
			weight_track: None,
			fade: 0.0,
		}],
	});
	stage.frame(0.4);
	// The arm points from its middle, 1 m up, to the ball.
	let sight = (target - place - DVec3::Y).as_vec3().normalize();
	near(Quat::from_rotation_y(1.0) * stage.tip()?, sight);
	Ok(())
}

#[test]
fn without_its_animator_a_model_has_no_pose() -> ZResult<()> {
	let mut stage = Stage::new(Animator::new("Bend"))?;
	stage.world.entity_mut(stage.entity).remove::<Animator>();
	stage.frame(0.1);
	assert!(stage.get::<Pose>().is_err());
	Ok(())
}

#[test]
fn a_time_can_be_set() -> ZResult<()> {
	let mut animator = Animator::new("Bend");
	animator.playing = false;
	let mut stage = Stage::new(animator)?;
	if let Some(mut state) = stage.world.get_mut::<AnimatorState>(stage.entity) {
		state.seek(0, 1.0);
	}
	stage.frame(0.0);
	near(stage.tip()?, bent(90.0));
	assert_eq!(stage.get::<AnimatorState>()?.time(0), Some(1.0));
	assert_eq!(stage.get::<AnimatorState>()?.duration(0), Some(2.0));
	Ok(())
}
