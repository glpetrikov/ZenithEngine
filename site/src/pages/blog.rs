use leptos::prelude::*;
use leptos_meta::Title;
use leptos_router::hooks::use_params_map;

use crate::blog::{get_post, list_posts};

#[component]
pub fn BlogList() -> impl IntoView {
	let posts = Resource::new(|| (), |_| list_posts());
	view! {
		<Title text="Devlog - Zenith Engine"/>
		<section class="page">
			<h1>"Devlog"</h1>
			<Suspense fallback=|| view! { <p class="muted">"Loading..."</p> }>
				{move || Suspend::new(async move {
					match posts.await {
						Ok(list) if list.is_empty() => view! { <p class="muted">"No posts yet."</p> }.into_any(),
						Ok(list) => view! {
							<ul class="post-list">
								{list.into_iter().map(|p| view! {
									<li>
										<a href=format!("/blog/{}", p.slug)>{p.title}</a>
										<span class="date">{p.date}</span>
										<p>{p.summary}</p>
									</li>
								}).collect_view()}
							</ul>
						}.into_any(),
						Err(e) => view! { <p class="error">{e.to_string()}</p> }.into_any(),
					}
				})}
			</Suspense>
		</section>
	}
}
#[component]
pub fn BlogPost() -> impl IntoView {
	let params = use_params_map();
	let slug = move || params.read().get("slug").unwrap_or_default();
	let post = Resource::new(slug, get_post);
	view! {
		<article class="page post">
			<Suspense fallback=|| view! { <p class="muted">"Loading..."</p> }>
				{move || Suspend::new(async move {
					match post.await {
						Ok(Some(p)) => view! {
							<Title text=format!("{} - Zenith Engine", p.meta.title)/>
							<h1>{p.meta.title}</h1>
							<span class="date">{p.meta.date}</span>
							// Posts are our own markdown files, so raw HTML is fine here.
							<div class="post-body" inner_html=p.html></div>
						}.into_any(),
						Ok(None) => view! {
							<p>"Post not found."</p>
							<a href="/blog">"Back to the devlog"</a>
						}.into_any(),
						Err(e) => view! { <p class="error">{e.to_string()}</p> }.into_any(),
					}
				})}
			</Suspense>
		</article>
	}
}
