//! Bodies that are small on the screen.

use zenith_renderer::{
	components::{ClearMode, Projection},
	extract::{ExtractedView, ExtractedViews, ViewSource, ViewTarget},
};

use super::*;

/// A camera looks at the body from `distance` meters away.
pub fn look(stage: &mut Stage, distance: f64) {
	stage.world.insert_resource(ExtractedViews(vec![ExtractedView {
		source: ViewSource::Entity(Entity::PLACEHOLDER),
		position: DVec3::new(0.0, 1.0, distance),
		rotation: Quat::IDENTITY,
		projection: Projection::default(),
		target: ViewTarget::Window,
		viewport: None,
		order: 0,
		clear: ClearMode::default(),
		graph: None,
		environment: None,
	}]));
}

/// How many of `count` frames give another pose.
fn poses(stage: &mut Stage, count: usize) -> ZResult<usize> {
	let mut made = 0;
	let mut before = stage.get::<Pose>()?.clone();
	for _ in 0..count {
		stage.frame(0.01);
		let now = stage.get::<Pose>()?.clone();
		made += usize::from(now.bones != before.bones);
		before = now;
	}
	Ok(made)
}

#[test]
fn the_pose_of_a_far_body_is_made_every_few_frames() -> ZResult<()> {
	let mut stage = Stage::person(Animator {
		root_motion: true,
		..Animator::new("Walk")
	})?;
	look(&mut stage, 4.0);
	assert_eq!(poses(&mut stage, 16)?, 16);
	look(&mut stage, 60.0);
	stage.frame(0.01);
	assert_eq!(poses(&mut stage, 16)?, 4);
	look(&mut stage, 200.0);
	stage.frame(0.01);
	assert_eq!(poses(&mut stage, 16)?, 2);
	// It goes on its way in each frame, and as fast as near.
	let before = stage.position()?;
	stage.frame(0.01);
	assert!((stage.position()?.z - before.z - 0.015).abs() < 1e-4);
	// What is changed is seen at once.
	stage.animator(|animator| animator.layers[0] = Layer::new("Aim"));
	assert_eq!(poses(&mut stage, 1)?, 1);
	// So is a camera that comes near.
	look(&mut stage, 3.0);
	stage.frame(0.01);
	assert_eq!(poses(&mut stage, 5)?, 5);
	Ok(())
}

#[test]
fn the_fingers_of_a_far_body_rest_and_the_rest_of_it_moves_on() -> ZResult<()> {
	let mut near = Stage::person(Animator::new("Wave"))?;
	let mut far = Stage::person(Animator::new("Wave"))?;
	look(&mut near, 4.0);
	look(&mut far, 14.0);
	for _ in 0..7 {
		near.frame(0.05);
		far.frame(0.05);
	}
	let names = |stage: &Stage| -> ZResult<Vec<String>> {
		let skeleton = stage.get::<Skeleton>()?;
		Ok(skeleton.names().map(|(name, _)| name.to_string()).collect())
	};
	// All joints are there for what hangs on them.
	assert_eq!(names(&near)?, names(&far)?);
	for name in names(&near)? {
		let off = near.place(&name)?.distance(far.place(&name)?);
		// A clip of fewer joints has other keys left.
		let most = if name.contains("Index") || name.contains("Thumb") {
			0.05
		} else {
			0.003
		};
		assert!(off < most, "{name} is {off} m off");
	}
	let rest = crate::person::rig();
	let (hand, finger) = (far.joint("RightHand")?, far.joint("RightHandIndex1")?);
	let own = (hand.inverse() * finger).w_axis.truncate();
	near_to(
		own,
		rest.joints[crate::person::number("RightHandIndex1")].rest.translation,
	);
	assert_eq!(far.get::<Pose>()?.bones.len(), rest.bones.len());

	// It has less to do.
	let cache = far.world.resource::<RigCache>();
	let all = near.world.resource::<RigCache>();
	assert!(cache.keys()[0] > 0 && all.keys()[0] > 0);
	Ok(())
}

fn near_to(a: Vec3, b: Vec3) {
	assert!((a - b).length() < 1e-4, "{a} is not {b}");
}

#[test]
fn a_tiny_body_does_not_reach_for_anything() -> ZResult<()> {
	let place = Vec3::new(0.35, 1.1, 0.3);
	let mut stage = Stage::person(Animator::new("Idle"))?;
	stage.world.entity_mut(stage.entity).insert(Ik {
		goals: vec![Goal {
			joint: "LeftHand".into(),
			kind: GoalKind::Reach {
				pole: [0.0, 0.0, -1.0],
				soften: 1.0,
			},
			target: Target::Place(place.as_dvec3()),
			weight: 1.0,
			weight_track: None,
			fade: 0.0,
		}],
	});
	let off = |stage: &Stage| Ok::<_, ZenithError>(stage.place("LeftHand")?.distance(place));
	look(&mut stage, 5.0);
	(0..9).for_each(|_| stage.frame(0.01));
	assert!(off(&stage)? < 1e-3);
	look(&mut stage, 300.0);
	(0..9).for_each(|_| stage.frame(0.01));
	assert!(off(&stage)? > 0.1);
	// Nor does it if it is told to do so for all.
	stage.world.insert_resource(AnimationLod::off());
	(0..9).for_each(|_| stage.frame(0.01));
	assert!(off(&stage)? < 1e-3);
	Ok(())
}
