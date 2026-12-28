//! The graph a camera is filmed with, made out of its own.

use zenith_renderer::graph::{GraphDesc, LinkDesc, NodeId, SlotRef};

const FILM: &str = "zenith.film";

/// Changes `desc` so that it films: `zenith.film` comes in front of the tone
/// mapping, or of the end of a graph without one.
///
/// If a frame is made of many `pictures`, what smooths the edges and the
/// motion over the frames is taken out: the film does both, and what was put
/// together from other frames would only blur it.
///
/// `false`: there is no place for it.
pub fn prepare(desc: &mut GraphDesc, pictures: u32) -> bool {
	calm_probes(desc, pictures);
	if pictures > 1 {
		for (pass, through) in [
			("zenith.taa", &[("color", "hdr")][..]),
			("zenith.upscale", &[("color", "hdr"), ("full_depth", "depth")]),
			("zenith.motion_blur", &[("color", "hdr")]),
		] {
			for node in nodes(desc, pass) {
				take_out(desc, node, through);
			}
		}
	}
	let Some((end, slot)) = nodes(desc, "zenith.tonemap")
		.first()
		.map(|node| (*node, "hdr"))
		.or_else(|| nodes(desc, "zenith.output").first().map(|node| (*node, "color")))
	else {
		return false;
	};
	let Some(source) = source(desc, end, slot) else {
		return false;
	};
	let exposure = self::source(desc, end, "exposure");
	let film = desc.add_node(FILM, [0.0, 0.0]);
	desc.connect(source, SlotRef::new(film, "hdr"));
	desc.connect(SlotRef::new(film, "color"), SlotRef::new(end, slot));
	if let Some(exposure) = exposure {
		desc.connect(exposure, SlotRef::new(film, "exposure"));
	}
	let numbers = desc.node(end).map_or_default(|end| end.params.clone());
	if let Some(film) = desc.node_mut(film) {
		for name in ["ev100", "exposure"] {
			if let Some(value) = numbers.get(name) {
				film.params.insert(name.into(), value.clone());
			}
		}
	}
	true
}

/// The probes of the bounced light send few rays a picture, as a game has no
/// time for more, and forget soon: the light on a still wall wanders slowly, by
/// more than a tenth of its brightness. A film has the time. What the graph
/// says itself stays.
fn calm_probes(desc: &mut GraphDesc, pictures: u32) {
	// All that go into the buffer of the rays, so each is filled every second
	// picture; it was every twelfth, 16 times. So the memory is not longer than
	// that of the view, unless a frame has many pictures.
	let numbers = [
		("probes_per_frame", 3072),
		("memory", pictures.saturating_mul(16).clamp(96, 256)),
	];
	for node in nodes(desc, "zenith.light_probes") {
		let Some(node) = desc.node_mut(node) else {
			continue;
		};
		for (name, value) in numbers {
			if !node.params.contains_key(name) {
				node.params.insert(name.into(), value.into());
			}
		}
	}
}

fn nodes(desc: &GraphDesc, pass: &str) -> Vec<NodeId> {
	let of_pass = desc.nodes.iter().filter(|node| node.pass == pass);
	of_pass.map(|node| node.id).collect()
}

/// What is linked to the input `slot` of `node`.
fn source(desc: &GraphDesc, node: NodeId, slot: &str) -> Option<SlotRef> {
	let mut links = desc.links.iter();
	links
		.find(|link| link.to.0 == node && link.to.1 == slot)
		.map(|link| link.from.clone())
}

/// Takes `node` out; what read one of its outputs reads the input that is
/// named with it.
fn take_out(desc: &mut GraphDesc, node: NodeId, through: &[(&str, &str)]) {
	let instead: Vec<(&str, Option<SlotRef>)> = through
		.iter()
		.map(|(output, input)| (*output, source(desc, node, input)))
		.collect();
	let from_it = |link: &LinkDesc| {
		let found = instead.iter().find(|(output, _)| link.from.1 == *output)?;
		found.1.clone()
	};
	for link in &mut desc.links {
		if link.from.0 == node
			&& let Some(source) = from_it(link)
		{
			link.from = source;
		}
	}
	desc.remove_node(node);
}

#[cfg(test)]
#[allow(clippy::expect_used)] // tests may panic
mod tests {
	use zenith_renderer::graph::{GraphId, GraphRegistry, PassRegistry, Severity};

	use super::*;

	const HOUSE: &str = include_str!("../../../Sandbox/House/Assets/Graphs/House.zenithgraph");

	#[test]
	fn the_graph_of_the_house_films_with_one_picture_and_with_many() {
		let mut passes = PassRegistry::new();
		zenith_renderer::passes::register(&mut passes);
		for pictures in [1, 16] {
			let many = pictures > 1;
			let mut desc = GraphDesc::parse(HOUSE).expect("the graph");
			let id = GraphId(desc.uuid);
			assert!(prepare(&mut desc, pictures), "there is a tone mapping");
			assert_eq!(nodes(&desc, FILM).len(), 1);
			assert_eq!(nodes(&desc, "zenith.upscale").is_empty(), many);
			let mut graphs = GraphRegistry::new();
			let errors: Vec<_> = graphs
				.set(desc, &passes)
				.iter()
				.filter(|found| found.severity == Severity::Error)
				.cloned()
				.collect();
			assert!(errors.is_empty(), "{errors:?}");
			let entry = graphs.get(id).expect("the graph");
			assert!(entry.compiled.is_some());
		}
	}

	#[test]
	fn the_bounced_light_is_calmer_unless_the_graph_says_how() {
		let number = |desc: &GraphDesc, name: &str| {
			let node = nodes(desc, "zenith.light_probes")[0];
			desc.node(node).and_then(|node| node.params.get(name)?.as_u64())
		};
		let mut desc = GraphDesc::parse(HOUSE).expect("the graph");
		let mut own = desc.clone();
		assert!(prepare(&mut desc, 16));
		assert_eq!(number(&desc, "probes_per_frame"), Some(3072));
		assert_eq!(number(&desc, "memory"), Some(256));

		let node = nodes(&own, "zenith.light_probes")[0];
		let node = own.node_mut(node).expect("the probes");
		node.params.insert("memory".into(), 8.into());
		assert!(prepare(&mut own, 16));
		assert_eq!(number(&own, "memory"), Some(8));
	}
}
