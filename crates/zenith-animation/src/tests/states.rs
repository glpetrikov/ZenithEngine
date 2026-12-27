//! A body that goes through the states of a file.

use std::sync::Arc;

use zenith_filesystem::{Project, ZPath};
use zenith_renderer::{ProjectRes, assets::AssetRegistry};

use super::*;

const FILE: &str = include_str!("../../tests/data/person.zenithanimator");
/// So many frames are between two looks at the files, and one more.
const LOOK: usize = 31;

fn stage() -> ZResult<Stage> {
	let graph = AnimatorGraph::parse(FILE)?;
	let mut stage = Stage::person(Animator {
		root_motion: true,
		..Animator::with_graph(graph.uuid)
	})?;
	stage.world.resource_mut::<RigCache>().insert_graph(graph)?;
	stage.world.entity_mut(stage.entity).insert(Locomotion::default());
	stage.frame(0.0);
	Ok(stage)
}

impl Stage {
	fn state(&self, layer: &str) -> ZResult<String> {
		let state = self.get::<AnimatorState>()?.state(layer);
		Ok(state.map_or_else(String::new, |(name, _)| name.to_string()))
	}

	fn want(&mut self, velocity: Vec3, facing: Option<Vec3>) {
		if let Some(mut body) = self.world.get_mut::<Locomotion>(self.entity) {
			body.velocity = velocity;
			body.facing = facing;
		}
	}

	/// `seconds` go by. Returns the states of `layer` that were seen; the head
	/// does not jump.
	fn go(&mut self, seconds: f32, layer: &str) -> ZResult<Vec<String>> {
		let mut seen: Vec<String> = Vec::new();
		#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a few seconds
		for _ in 0..(seconds * 50.0) as usize {
			let before = self.position()? + self.place("Head")?.as_dvec3();
			self.frame(0.02);
			let way = (self.position()? + self.place("Head")?.as_dvec3() - before).length();
			assert!(way < 0.1, "the head jumps by {way} in {seen:?}");
			let state = self.state(layer)?;
			if seen.last() != Some(&state) {
				seen.push(state);
			}
		}
		Ok(seen)
	}

	fn faces(&self) -> ZResult<f32> {
		let forward = self.get::<Transform>()?.orientation * Vec3::Z;
		Ok(forward.x.atan2(forward.z).to_degrees())
	}
}

#[test]
fn it_starts_goes_and_stops() -> ZResult<()> {
	let mut stage = stage()?;
	assert_eq!(stage.go(0.3, "Body")?, ["Idle"]);
	assert_eq!(stage.position()?, DVec3::ZERO);
	stage.want(Vec3::Z * 1.5, None);
	assert_eq!(stage.go(1.5, "Body")?, ["Start", "Go"]);
	let start = stage.position()?;
	assert_eq!(stage.go(2.0, "Body")?, ["Go"]);
	let way = stage.position()? - start;
	assert!((way.z - 3.0).abs() < 0.1, "{way}");
	// The feet are heard.
	assert!(
		stage
			.world
			.resource::<AnimationEvents>()
			.0
			.iter()
			.all(|event| event.clip == "Walk")
	);
	stage.want(Vec3::ZERO, None);
	assert_eq!(stage.go(1.5, "Body")?, ["Stop", "Idle"]);
	let start = stage.position()?;
	stage.go(0.5, "Body")?;
	assert!((stage.position()? - start).length() < 1e-4);
	Ok(())
}

#[test]
fn it_turns_on_the_spot_to_where_it_should_face() -> ZResult<()> {
	let mut stage = stage()?;
	stage.want(Vec3::ZERO, Some(Vec3::new(1.0, 0.0, -0.4)));
	assert_eq!(stage.go(2.0, "Body")?, ["Turn left", "Idle"]);
	let faces = stage.faces()?;
	assert!((faces - 111.8).abs() < 3.0, "{faces}");
	stage.want(Vec3::ZERO, Some(Vec3::Z));
	assert_eq!(stage.go(2.0, "Body")?, ["Turn right", "Idle"]);
	assert!(stage.faces()?.abs() < 3.0, "{}", stage.faces()?);
	Ok(())
}

#[test]
fn the_arms_have_states_of_their_own() -> ZResult<()> {
	let mut stage = stage()?;
	let mut other = self::stage()?;
	for stage in [&mut stage, &mut other] {
		stage.want(Vec3::Z * 1.5, None);
		stage.go(1.5, "Body")?;
	}
	stage.animator(|animator| animator.trigger("Wave"));
	stage.animator(|animator| animator.set("Aim", 1.0));
	let hand = stage.go(0.5, "Hand")?;
	other.go(0.5, "Hand")?;
	assert_eq!(hand, ["Wave"]);
	assert_eq!(stage.state("Arms")?, "Aim");
	assert!(stage.get::<Animator>()?.get("Wave").abs() < 1e-6, "it is used up");
	for joint in ["Hips", "LeftFoot", "RightFoot"] {
		near(stage.place(joint)?, other.place(joint)?);
	}
	assert!(stage.place("RightHand")?.y > stage.place("RightArm")?.y, "it waves");
	assert!(stage.place("LeftHand")?.z > 0.3, "it aims");
	// The hand lets go, the other goes on aiming.
	assert_eq!(stage.go(0.6, "Hand")?, ["Wave", "Free"]);
	assert_eq!(stage.state("Arms")?, "Aim");
	stage.animator(|animator| animator.set("Aim", 0.0));
	stage.go(0.6, "Arms")?;
	other.go(1.2, "Arms")?;
	near(stage.place("LeftHand")?, other.place("LeftHand")?);
	Ok(())
}

#[test]
fn a_parameter_brings_a_layer_in() -> ZResult<()> {
	let mut stage = stage()?;
	stage.go(0.2, "Body")?;
	let lean = |stage: &Stage| Ok::<_, ZenithError>(stage.place("Head")?.z);
	let straight = lean(&stage)?;
	stage.animator(|animator| animator.set("Hurt", 1.0));
	stage.go(0.3, "Body")?;
	assert!(lean(&stage)? > straight + 0.05, "{} {straight}", lean(&stage)?);
	let at = stage.get::<AnimatorState>()?.layer("Lean");
	assert_eq!(at, Some(3));
	assert!((stage.get::<AnimatorState>()?.weight(3) - 1.0).abs() < 1e-3);
	Ok(())
}

#[test]
fn a_transition_waits_for_the_one_before_it() -> ZResult<()> {
	let mut stage = stage()?;
	let since = |stage: &Stage| {
		let state = stage.get::<AnimatorState>()?.state("Hand");
		Ok::<_, ZenithError>(state.map_or(f32::NAN, |(_, time)| time))
	};
	stage.animator(|animator| animator.trigger("Wave"));
	stage.frame(0.02);
	// Still fading in: the trigger waits.
	stage.animator(|animator| animator.trigger("Wave"));
	stage.frame(0.1);
	assert!(since(&stage)? > 0.09);
	assert!(stage.get::<Animator>()?.get("Wave") > 0.0);
	// Now it begins again.
	stage.frame(0.12);
	assert!(since(&stage)? < 1e-6, "{}", since(&stage)?);
	assert!(stage.get::<Animator>()?.get("Wave").abs() < 1e-6);
	Ok(())
}

#[test]
fn a_file_that_is_saved_is_played_at_once() -> ZResult<()> {
	let dir = tempfile::tempdir().map_err(|error| ZenithError::Other(error.to_string()))?;
	let project = Project::create(dir.path().join("Game"))?;
	let path = ZPath::new("Assets://Person.zenithanimator")?;
	project.write(&path, FILE.as_bytes())?;
	let registry = AssetRegistry::scan(&project)?;
	let id = AnimatorGraph::parse(FILE)?.uuid;
	assert_eq!(registry.id_of(&path), Some(id));

	let mut stage = Stage::person(Animator::default())?;
	stage.world.insert_resource(ProjectRes(Arc::new(project)));
	stage.world.insert_resource(registry);
	stage.animator(|animator| animator.graph = Some(id));
	stage.go(0.4, "Body")?;
	assert_eq!(stage.state("Body")?, "Idle");
	let save = |stage: &Stage, text: &str| stage.world.resource::<ProjectRes>().0.write(&path, text.as_bytes());
	let time = |stage: &Stage| {
		let state = stage.get::<AnimatorState>()?;
		Ok::<_, ZenithError>((
			state.time(0).unwrap_or(f32::NAN),
			state.state("Body").map(|(_, time)| time),
		))
	};

	// Another weight: the state goes on where it is.
	let (before, _) = time(&stage)?;
	save(
		&stage,
		&FILE.replace("\"weight_fade\": 0.1", "\"weight_fade\": 0.0, \"weight\": 0.5"),
	)?;
	stage.animator(|animator| animator.set("Hurt", 1.0));
	(0..LOOK).for_each(|_| stage.frame(0.001));
	assert!((stage.get::<AnimatorState>()?.weight(3) - 0.5).abs() < 1e-3);
	let (after, _) = time(&stage)?;
	assert!((after - before - 0.031).abs() < 1e-3, "{before} {after}");

	// A file with an error changes nothing.
	save(&stage, &FILE.replace("\"start\": \"Idle\"", "\"start\": \"Nothing\""))?;
	(0..LOOK).for_each(|_| stage.frame(0.001));
	assert!((stage.get::<AnimatorState>()?.weight(3) - 0.5).abs() < 1e-3);
	assert_eq!(stage.state("Body")?, "Idle");

	// The state plays another clip now: it goes over to it.
	save(
		&stage,
		&FILE.replace(
			r#""name": "Idle", "motion": "Idle""#,
			r#""name": "Idle", "motion": "Aim""#,
		),
	)?;
	(0..LOOK).for_each(|_| stage.frame(0.001));
	assert_eq!(stage.state("Body")?, "Idle");
	stage.go(0.4, "Body")?;
	assert!(stage.place("LeftHand")?.z > 0.3, "{}", stage.place("LeftHand")?);

	// Its state is gone: it begins again.
	let gone = FILE
		.replace("\"Idle\"", "\"Rest\"")
		.replace("\"motion\": \"Rest\"", "\"motion\": \"Idle\"")
		.replace("\"clip\": \"Rest\"", "\"clip\": \"Idle\"");
	save(&stage, &gone)?;
	(0..LOOK).for_each(|_| stage.frame(0.001));
	assert_eq!(stage.state("Body")?, "Rest");
	Ok(())
}

#[test]
fn a_graph_and_layers_of_the_animator_go_together() -> ZResult<()> {
	let mut stage = stage()?;
	stage.animator(|animator| {
		animator.layers = vec![Layer {
			mask: vec!["RightArm".into()],
			..Layer::new("Wave")
		}];
	});
	stage.go(0.5, "Body")?;
	assert!(stage.place("RightHand")?.y > stage.place("RightArm")?.y);
	// Without its graph the layers of the animator stay.
	stage.animator(|animator| animator.graph = None);
	stage.frame(0.02);
	assert_eq!(stage.get::<AnimatorState>()?.state("Body"), None);
	assert!(stage.get::<AnimatorState>()?.time(0).is_some_and(|time| time > 0.4));
	assert!(stage.place("RightHand")?.y > stage.place("RightArm")?.y);
	Ok(())
}
