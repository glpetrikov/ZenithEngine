//! What the animation does, drawn with lines: [`AnimationDebug`] for all
//! bodies, [`ShowAnimation`] for one.

mod letters;

use bevy_ecs::{
	change_detection::{Res, ResMut},
	component::Component,
	resource::Resource,
	system::Query,
};
use glam::{DVec3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use zenith_components::IsActive;
use zenith_renderer::{
	DebugDraw, Stroke,
	extract::{ExtractedViews, ViewSource},
	places::{Place, Placed, Places},
};

use crate::{
	components::{Goal, GoalKind, Ik},
	footing::Footing,
	player::{AnimatorState, Skeleton, active},
};

/// What is drawn of a body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[allow(clippy::struct_excessive_bools)] // each is on or off by itself
pub struct Show {
	/// The bones, over all that is in front of them.
	pub skeleton: bool,
	/// The axes of the joints: x red, y green, z blue.
	pub axes: bool,
	pub names: bool,
	/// Where the goals of [`Ik`] are and how much of each is met, and which
	/// feet stand ([`Footing`]).
	pub goals: bool,
	/// The states, the clips and their weights, layer by layer, and what is
	/// saved because the body is far away.
	pub states: bool,
}

impl Show {
	pub const ALL: Self = Self {
		skeleton: true,
		axes: true,
		names: true,
		goals: true,
		states: true,
	};

	const fn with(self, other: Self) -> Self {
		Self {
			skeleton: self.skeleton || other.skeleton,
			axes: self.axes || other.axes,
			names: self.names || other.names,
			goals: self.goals || other.goals,
			states: self.states || other.states,
		}
	}
}

/// What is drawn of every body. The graph of the view has to have
/// `zenith.lines`.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnimationDebug(pub Show);

/// What is drawn of this one, besides that.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShowAnimation(pub Show);

const BONE: [f32; 4] = [0.9, 0.75, 0.2, 1.0];
const TEXT: [f32; 4] = [0.95, 0.95, 0.95, 1.0];
const REACHED: [f32; 4] = [0.15, 0.9, 0.3, 1.0];
const LEFT_OUT: [f32; 4] = [0.5, 0.5, 0.5, 1.0];
const LOCKED: [f32; 4] = [0.95, 0.25, 0.1, 1.0];

/// From one color to the other.
fn between(a: [f32; 4], b: [f32; 4], share: f32) -> [f32; 4] {
	std::array::from_fn(|at| (b[at] - a[at]).mul_add(share, a[at]))
}

/// The eye the letters are turned to.
#[derive(Clone, Copy)]
struct Eye {
	position: DVec3,
	rotation: Quat,
	/// How high a line of text is at a distance of one meter, in meters.
	line: f64,
}

impl Eye {
	/// How high a line of text is at `place`: the same on the screen
	/// everywhere.
	fn line_at(&self, place: DVec3) -> f64 {
		self.line * place.distance(self.position).max(0.1)
	}

	/// `lines` over each other, the last one on `place`.
	fn write(&self, draw: &mut DebugDraw, place: DVec3, lines: &[String], stroke: Stroke) {
		let line = self.line_at(place);
		let rotation = self.rotation.as_dquat();
		for (at, text) in lines.iter().rev().enumerate() {
			#[allow(clippy::cast_precision_loss)] // a few lines
			let from = place + rotation * DVec3::Y * (at as f64 * line * 1.6);
			for [a, b] in letters::strokes(text) {
				let point = |at: glam::Vec2| from + rotation * (at.extend(0.0).as_dvec3() * line);
				draw.line(point(a), point(b), stroke);
			}
		}
	}
}

/// Draws what is asked for, after the poses are made.
#[allow(clippy::needless_pass_by_value, clippy::type_complexity)] // a system
pub fn show(
	all: Option<Res<AnimationDebug>>,
	views: Option<Res<ExtractedViews>>,
	draw: Option<ResMut<DebugDraw>>,
	places: Places,
	bodies: Query<(
		&AnimatorState,
		&Skeleton,
		Option<&Ik>,
		Option<&Footing>,
		Option<&ShowAnimation>,
		Placed,
		Option<&IsActive>,
	)>,
) {
	let Some(mut draw) = draw else {
		return;
	};
	let all = all.map_or_else(Show::default, |all| all.0);
	let eye = views
		.iter()
		.flat_map(|views| &views.0)
		.find(|view| view.source != ViewSource::Probe)
		.map(|view| Eye {
			position: view.position,
			rotation: view.rotation,
			line: 0.012,
		});
	for (state, skeleton, ik, footing, own, placed, is_active) in &bodies {
		let show = own.map_or(all, |own| own.0.with(all));
		if show == Show::default() || !active(is_active) || skeleton.joints().is_empty() {
			continue;
		}
		let body = Body {
			place: places.of(placed),
			skeleton,
		};
		if show.skeleton {
			body.bones(&mut draw);
		}
		if show.axes {
			body.axes(&mut draw);
		}
		if show.goals {
			for (at, goal) in ik.iter().flat_map(|ik| &ik.goals).enumerate() {
				if let Some((target, weight)) = state.goal(at) {
					body.goal(&mut draw, goal, target, weight);
				}
			}
			if footing.is_some() {
				body.feet(&mut draw, state);
			}
		}
		let Some(eye) = eye else {
			continue;
		};
		if show.names {
			for (joint, (name, _)) in skeleton.joints().iter().zip(skeleton.names()) {
				let stroke = Stroke::new(TEXT).width(1.0).on_top();
				eye.write(&mut draw, body.at(joint.w_axis.truncate()), &[name.to_string()], stroke);
			}
		}
		if show.states {
			let lines = state.describe();
			eye.write(&mut draw, body.top(), &lines, Stroke::new(TEXT).on_top());
		}
	}
}

struct Body<'a> {
	place: Place,
	skeleton: &'a Skeleton,
}

impl Body<'_> {
	/// A place of the model in the world.
	fn at(&self, place: Vec3) -> DVec3 {
		self.place.position + self.place.linear * place.as_dvec3()
	}

	/// The place over the head.
	fn top(&self) -> DVec3 {
		let places = self.skeleton.joints().iter().map(|joint| joint.w_axis.truncate());
		let highest = places.fold(Vec3::MIN, |high, at| if at.y > high.y { at } else { high });
		self.at(highest + Vec3::Y * 0.25)
	}

	fn bones(&self, draw: &mut DebugDraw) {
		let joints = self.skeleton.joints();
		let stroke = Stroke::new(BONE).width(2.0).on_top();
		for (joint, (_, parent)) in joints.iter().zip(self.skeleton.names()) {
			let Some(parent) = parent.and_then(|parent| joints.get(parent)) else {
				continue;
			};
			let (from, to) = (self.at(parent.w_axis.truncate()), self.at(joint.w_axis.truncate()));
			let Some(along) = (to - from).try_normalize() else {
				continue;
			};
			// Thick where it begins, as a bone is drawn in the tools.
			let length = from.distance(to);
			let (a, b) = along.any_orthonormal_pair();
			let ring = [a, b, -a, -b].map(|side| from + (along * 0.15 + side * 0.07) * length);
			draw.polyline(ring, true, stroke);
			for corner in ring {
				draw.line(from, corner, stroke);
				draw.line(corner, to, stroke);
			}
		}
	}

	fn axes(&self, draw: &mut DebugDraw) {
		const LENGTH: f32 = 0.05;
		for joint in self.skeleton.joints() {
			let from = joint.w_axis.truncate();
			for (axis, color) in [
				(joint.x_axis, [0.95, 0.15, 0.1, 1.0]),
				(joint.y_axis, [0.2, 0.85, 0.15, 1.0]),
				(joint.z_axis, [0.15, 0.35, 1.0, 1.0]),
			] {
				let to = from + axis.truncate().normalize_or_zero() * LENGTH;
				draw.line(self.at(from), self.at(to), Stroke::new(color).width(2.0).on_top());
			}
		}
	}

	/// A ball at the target, a line from the joint to it, and what the goal is
	/// bent or looks to. The more of it is met, the greener.
	fn goal(&self, draw: &mut DebugDraw, goal: &Goal, target: Vec3, weight: f32) {
		let Some(joint) = self.skeleton.joint(&goal.joint) else {
			return;
		};
		let stroke = Stroke::new(between(LEFT_OUT, REACHED, weight)).width(2.0).on_top();
		let from = joint.w_axis.truncate();
		let target = self.at(target);
		draw.sphere(target, 0.04, stroke);
		draw.line(self.at(from), target, stroke);
		let middle = self
			.skeleton
			.find(&goal.joint)
			.and_then(|joint| self.skeleton.names().nth(joint)?.1)
			.and_then(|parent| self.skeleton.joints().get(parent));
		match &goal.kind {
			GoalKind::Reach { pole, .. } => {
				if let Some(middle) = middle {
					let from = middle.w_axis.truncate();
					let to = from + Vec3::from(*pole).normalize_or_zero() * 0.2;
					draw.arrow(self.at(from), self.at(to), stroke);
				}
			}
			GoalKind::Look { forward, .. } => {
				let way = joint.transform_vector3(Vec3::from(*forward)).normalize_or_zero();
				draw.arrow(self.at(from), self.at(from + way * 0.3), stroke);
			}
			GoalKind::Aim(_) => {}
		}
	}

	/// A ring under each ankle: red while the foot stands.
	fn feet(&self, draw: &mut DebugDraw, state: &AnimatorState) {
		for (ankle, (normal, locked)) in state.feet().into_iter().flatten() {
			let Some(joint) = self.skeleton.joint(ankle) else {
				continue;
			};
			let color = if locked { LOCKED } else { LEFT_OUT };
			let from = self.at(joint.w_axis.truncate());
			let normal = normal.as_dvec3();
			let stroke = Stroke::new(color).width(2.0).on_top();
			draw.circle(from, normal, 0.09, stroke);
			draw.line(from, from + normal * 0.15, stroke);
		}
	}
}

#[cfg(test)]
mod tests {
	use zenith_error::ZResult;

	use super::*;
	use crate::{
		Animator, Target,
		tests::{Stage, far::look},
	};

	fn stage(show: Show) -> ZResult<Stage> {
		let mut stage = Stage::person(Animator::new("Walk"))?;
		stage.world.init_resource::<DebugDraw>();
		stage.world.insert_resource(AnimationDebug(show));
		look(&mut stage, 4.0);
		Ok(stage)
	}

	/// The lines of the next frame.
	fn lines(stage: &mut Stage) -> Vec<(DVec3, DVec3)> {
		stage.world.resource_mut::<DebugDraw>().clear();
		stage.frame(0.1);
		let draw = stage.world.resource::<DebugDraw>();
		draw.lines().iter().map(|line| (line.from, line.to)).collect()
	}

	#[test]
	fn the_bones_are_drawn_where_the_joints_are() -> ZResult<()> {
		let mut stage = stage(Show {
			skeleton: true,
			..Show::default()
		})?;
		let lines = lines(&mut stage);
		// 12 for each of the 29 bones.
		assert_eq!(lines.len(), 29 * 12);
		let place = stage.position()?;
		for joint in stage.get::<Skeleton>()?.joints() {
			let at = place + joint.w_axis.truncate().as_dvec3();
			assert!(
				lines
					.iter()
					.any(|(from, to)| from.distance(at) < 1e-6 || to.distance(at) < 1e-6)
			);
		}
		Ok(())
	}

	#[test]
	fn nothing_is_drawn_unless_it_is_asked_for() -> ZResult<()> {
		let mut stage = stage(Show::default())?;
		assert_eq!(lines(&mut stage).len(), 0);
		let axes = Show {
			axes: true,
			..Show::default()
		};
		stage.world.entity_mut(stage.entity).insert(ShowAnimation(axes));
		assert_eq!(lines(&mut stage).len(), 30 * 3);
		Ok(())
	}

	#[test]
	fn a_goal_is_shown_where_its_target_is() -> ZResult<()> {
		let mut stage = stage(Show {
			goals: true,
			..Show::default()
		})?;
		let target = DVec3::new(0.35, 1.1, 0.3);
		stage.world.entity_mut(stage.entity).insert(Ik {
			goals: vec![Goal {
				joint: "LeftHand".into(),
				kind: GoalKind::Reach {
					pole: [0.0, 0.0, -1.0],
					soften: 1.0,
				},
				target: Target::Place(target),
				weight: 1.0,
				weight_track: None,
				fade: 0.0,
			}],
		});
		assert!(lines(&mut stage).iter().any(|(_, to)| to.distance(target) < 1e-5));
		Ok(())
	}

	#[test]
	fn the_layers_are_told_with_their_clips_and_weights() -> ZResult<()> {
		let mut stage = stage(Show {
			states: true,
			..Show::default()
		})?;
		stage.animator(|animator| {
			animator.layers[0].fade = 0.4;
			animator.play("Run");
		});
		assert!(lines(&mut stage).len() > 40);
		stage.frame(0.1);
		let text = stage.get::<AnimatorState>()?.describe();
		assert_eq!(text[0], "Layer 0  100%");
		assert!(text[1].contains("Walk") && text[2].contains("Run"), "{text:?}");
		Ok(())
	}
}
