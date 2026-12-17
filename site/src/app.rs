use leptos::prelude::*;
use leptos_meta::{MetaTags, Stylesheet, Title, provide_meta_context};
use leptos_router::{
	ParamSegment, StaticSegment,
	components::{Route, Router, Routes},
};

use crate::pages::{
	blog::{BlogList, BlogPost},
	home::HomePage,
};

pub fn shell(options: LeptosOptions) -> impl IntoView {
	view! {
		<!DOCTYPE html>
		<html lang="en">
			<head>
				<meta charset="utf-8"/>
				<meta name="viewport" content="width=device-width, initial-scale=1"/>
				<AutoReload options=options.clone()/>
				<HydrationScripts options/>
				<MetaTags/>
			</head>
			<body>
				<App/>
			</body>
		</html>
	}
}

#[component]
pub fn App() -> impl IntoView {
	provide_meta_context();
	view! {
		<Stylesheet id="leptos" href="/pkg/zenith-site.css"/>
		<Title text="Zenith Engine"/>
		<Router>
			<Header/>
			<main>
				<Routes fallback=|| view! { <section class="page"><h1>"404"</h1><p>"Page not found."</p></section> }>
					<Route path=StaticSegment("") view=HomePage/>
					<Route path=StaticSegment("blog") view=BlogList/>
					<Route path=(StaticSegment("blog"), ParamSegment("slug")) view=BlogPost/>
				</Routes>
			</main>
			<Footer/>
		</Router>
	}
}
#[component]
fn Header() -> impl IntoView {
	view! {
		<header class="site-header">
			// The logo is public/logo.svg (copy of zenith_full.svg), drawn by CSS.
			<a href="/" class="brand"><span class="logo"></span><span>"Zenith Engine"</span></a>
			<nav>
				<a href="/blog">"Devlog"</a>
				<a href="https://github.com/glpetrikov/ZenithEngine">"GitHub"</a>
			</nav>
		</header>
	}
}

#[component]
fn Footer() -> impl IntoView {
	view! {
		<footer class="site-footer">
			"Zenith Engine. Open source under Apache 2.0 or Blue Oak 1.0.0."
		</footer>
	}
}
