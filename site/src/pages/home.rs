use leptos::prelude::*;

struct Feature {
	title: &'static str,
	text: &'static str,
	status: &'static str,
}

// Edit as features land; status is shown in the card corner.
const FEATURES: &[Feature] = &[
	Feature {
		title: "ECS core",
		text: "An entity component system at the heart of the engine keeps game logic fast and simple to reason about.",
		status: "Core",
	},
	Feature {
		title: "Render graph",
		text: "A modern renderer built around a render graph, with shaders written in WGSL.",
		status: "In progress",
	},
	Feature {
		title: "WebAssembly scripting",
		text: "Write gameplay code in any language that compiles to WebAssembly and run it sandboxed.",
		status: "In progress",
	},
	Feature {
		title: "Zenith Workshop",
		text: "A native editor with a viewport, hierarchy, details panel and file browser. Every action can be undone.",
		status: "In progress",
	},
	Feature {
		title: "Native and web",
		text: "Run the same project on Windows and Linux, or right in the browser.",
		status: "Early",
	},
	Feature {
		title: "Physics",
		text: "Built-in physics for your game worlds.",
		status: "Planned",
	},
];

#[component]
pub fn HomePage() -> impl IntoView {
	view! {
		<section class="hero">
			<span class="badge">"Alpha: APIs change often"</span>
			<h1>"Zenith Engine"</h1>
			<p>"An open source game engine written in Rust."</p>
			<div class="actions">
				<a class="button primary" href="/blog">"Read the devlog"</a>
				<a class="button" href="https://github.com/glpetrikov/ZenithEngine">"View on GitHub"</a>
			</div>
		</section>
		<section class="features">
			{FEATURES.iter().map(|f| view! {
				<div class="card">
					<span class="status">{f.status}</span>
					<h3>{f.title}</h3>
					<p>{f.text}</p>
				</div>
			}).collect_view()}
		</section>
	}
}
