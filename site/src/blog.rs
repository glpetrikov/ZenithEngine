use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PostMeta {
	pub slug: String,
	pub title: String,
	pub date: String,
	pub summary: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Post {
	pub meta: PostMeta,
	pub html: String,
}

/// Reads the content dir on every call, so a new .md file shows up without a
/// rebuild.
#[server]
pub async fn list_posts() -> Result<Vec<PostMeta>, ServerFnError> {
	let mut posts = Vec::new();
	let mut dir = tokio::fs::read_dir(storage::content_dir()).await?;
	while let Some(entry) = dir.next_entry().await? {
		let path = entry.path();
		if path.extension().and_then(|e| e.to_str()) != Some("md") {
			continue;
		}
		let Some(slug) = path.file_stem().and_then(|s| s.to_str()) else {
			continue;
		};
		if !storage::is_valid_slug(slug) {
			continue;
		}
		let raw = tokio::fs::read_to_string(&path).await?;
		posts.push(storage::parse(slug, &raw).0);
	}
	// Dates are YYYY-MM-DD, so string order is date order. Newest first.
	posts.sort_by(|a, b| b.date.cmp(&a.date));
	Ok(posts)
}

#[server]
pub async fn get_post(slug: String) -> Result<Option<Post>, ServerFnError> {
	if !storage::is_valid_slug(&slug) {
		return Ok(None);
	}
	let path = format!("{}/{}.md", storage::content_dir(), slug);
	let Ok(raw) = tokio::fs::read_to_string(&path).await else {
		return Ok(None);
	};
	let (meta, body) = storage::parse(&slug, &raw);
	Ok(Some(Post {
		meta,
		html: storage::markdown_to_html(&body),
	}))
}
#[cfg(feature = "ssr")]
pub mod storage {
	use super::PostMeta;

	pub fn content_dir() -> String {
		std::env::var("ZENITH_CONTENT_DIR").unwrap_or_else(|_| "content/posts".into())
	}

	/// Lowercase letters, digits and dashes only, so a slug can never leave the
	/// content dir.
	pub fn is_valid_slug(slug: &str) -> bool {
		!slug.is_empty()
			&& slug
				.chars()
				.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
	}

	/// Splits "key: value" header lines (before the first "---" line) from the
	/// markdown body.
	pub fn parse(slug: &str, raw: &str) -> (PostMeta, String) {
		let raw = raw.replace("\r\n", "\n");
		let mut meta = PostMeta {
			slug: slug.into(),
			title: slug.into(),
			date: String::new(),
			summary: String::new(),
		};
		let Some((head, body)) = raw.split_once("\n---\n") else {
			return (meta, raw);
		};
		for line in head.lines() {
			if let Some((key, value)) = line.split_once(':') {
				let value = value.trim().to_string();
				match key.trim() {
					"title" => meta.title = value,
					"date" => meta.date = value,
					"summary" => meta.summary = value,
					_ => {}
				}
			}
		}
		(meta, body.to_string())
	}

	pub fn markdown_to_html(md: &str) -> String {
		use pulldown_cmark::{Options, Parser, html};
		let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
		let mut out = String::new();
		html::push_html(&mut out, Parser::new_ext(md, opts));
		out
	}
}
