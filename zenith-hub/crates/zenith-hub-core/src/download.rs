use std::{
	fmt::Write as _,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::{
	HubError, Result,
	manifest::{self, Build},
	paths, versions,
};

/// How often progress is reported while downloading.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Sent to the frontend as the "install-progress" event.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgress {
	pub version: String,
	pub stage: InstallStage,
	pub downloaded: u64,
	pub total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallStage {
	Downloading,
	Verifying,
	Extracting,
	Done,
}

/// Downloads, verifies and extracts `version` into versions/<version>/.
///
/// # Errors
/// The manifest or the archive cannot be fetched, the checksum does not match,
/// or the files cannot be written.
pub async fn install<F>(manifest_url: &str, version: &str, mut on_progress: F) -> Result<()>
where
	F: FnMut(InstallProgress) + Send,
{
	versions::validate(version)?;
	let manifest = manifest::fetch(manifest_url).await?;
	let platform = manifest::current_platform();
	let entry = manifest
		.versions
		.iter()
		.find(|v| v.version == version)
		.ok_or_else(|| HubError::VersionNotFound(version.to_string()))?;
	let build = entry
		.builds
		.get(&platform)
		.ok_or_else(|| HubError::NoBuild(version.to_string(), platform.clone()))?;

	let mut report = |stage, downloaded, total| {
		on_progress(InstallProgress {
			version: version.to_string(),
			stage,
			downloaded,
			total,
		});
	};

	let downloads = paths::downloads_dir()?;
	tokio::fs::create_dir_all(&downloads).await?;
	let archive = downloads.join(format!("{version}-{platform}.zip"));
	let (digest, size) = download(build, &archive, &mut report).await?;

	report(InstallStage::Verifying, size, size);
	if !digest.eq_ignore_ascii_case(&build.sha256) {
		let _ = tokio::fs::remove_file(&archive).await;
		return Err(HubError::Checksum(version.to_string()));
	}

	report(InstallStage::Extracting, size, size);
	let target = paths::version_dir(version)?;
	let staging = paths::versions_dir()?.join(format!(".{version}.partial"));
	let owned = version.to_string();
	tokio::task::spawn_blocking(move || extract(&archive, &staging, &target, &owned))
		.await
		.map_err(|e| HubError::Io(std::io::Error::other(e)))??;

	report(InstallStage::Done, size, size);
	Ok(())
}

/// Streams the build into `archive`, hashing on the way. Returns the sha256 hex
/// and the size.
async fn download<R>(build: &Build, archive: &Path, report: &mut R) -> Result<(String, u64)>
where
	R: FnMut(InstallStage, u64, u64),
{
	let mut part = archive.as_os_str().to_owned();
	part.push(".part");
	let part = PathBuf::from(part);

	let result = async {
		let mut response = reqwest::get(&build.url).await?.error_for_status()?;
		let total = response.content_length().unwrap_or(build.size);
		let mut file = tokio::fs::File::create(&part).await?;
		let mut hasher = Sha256::new();
		let mut downloaded = 0u64;
		let mut last_report = Instant::now();
		report(InstallStage::Downloading, 0, total);

		while let Some(chunk) = response.chunk().await? {
			file.write_all(&chunk).await?;
			hasher.update(&chunk);
			downloaded += chunk.len() as u64;
			if last_report.elapsed() >= PROGRESS_INTERVAL {
				report(InstallStage::Downloading, downloaded, total);
				last_report = Instant::now();
			}
		}
		file.flush().await?;
		report(InstallStage::Downloading, downloaded, total);

		let digest = hasher.finalize().iter().fold(String::new(), |mut hex, byte| {
			let _ = write!(hex, "{byte:02x}");
			hex
		});
		Ok::<_, HubError>((digest, downloaded))
	}
	.await;

	match result {
		Ok(done) => {
			tokio::fs::rename(&part, archive).await?;
			Ok(done)
		}
		Err(e) => {
			let _ = tokio::fs::remove_file(&part).await;
			Err(e)
		}
	}
}

/// Extracts into a staging folder, then moves it into place, so a failed
/// extraction never leaves a broken version behind.
fn extract(archive: &Path, staging: &Path, target: &Path, version: &str) -> Result<()> {
	if staging.exists() {
		std::fs::remove_dir_all(staging)?;
	}
	std::fs::create_dir_all(staging)?;
	let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
	zip.extract(staging)?;

	// Archives often wrap everything in one top folder: use its contents.
	let root = single_wrapper_dir(staging)?.unwrap_or_else(|| staging.to_path_buf());
	if target.exists() {
		std::fs::remove_dir_all(target)?;
	}
	std::fs::rename(&root, target)?;
	if staging.exists() {
		std::fs::remove_dir_all(staging)?;
	}
	std::fs::write(target.join(versions::INSTALLED_MARKER), version)?;
	std::fs::remove_file(archive)?;
	Ok(())
}

/// The only entry of `dir` if it is a folder (and not `bin`, which is part of
/// the layout).
fn single_wrapper_dir(dir: &Path) -> Result<Option<PathBuf>> {
	let entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
	if let [only] = entries.as_slice() {
		let path = only.path();
		if path.is_dir() && only.file_name() != "bin" {
			return Ok(Some(path));
		}
	}
	Ok(None)
}

#[cfg(test)]
mod tests {
	use std::io::Write;

	use super::*;

	fn make_zip(path: &Path, files: &[(&str, &str)]) -> Result<()> {
		let mut zip = zip::ZipWriter::new(std::fs::File::create(path)?);
		for (name, body) in files {
			zip.start_file(*name, zip::write::SimpleFileOptions::default())?;
			zip.write_all(body.as_bytes())?;
		}
		zip.finish()?;
		Ok(())
	}

	#[test]
	fn a_wrapper_folder_is_unwrapped() -> Result<()> {
		let tmp = tempfile::tempdir()?;
		let archive = tmp.path().join("a.zip");
		make_zip(
			&archive,
			&[
				("zenith-0.1.0/zenith_editor.exe", "x"),
				("zenith-0.1.0/assets/a.txt", "y"),
			],
		)?;
		let target = tmp.path().join("0.1.0");
		extract(&archive, &tmp.path().join(".partial"), &target, "0.1.0")?;
		assert!(target.join("zenith_editor.exe").is_file());
		assert!(target.join("assets/a.txt").is_file());
		assert!(target.join(versions::INSTALLED_MARKER).is_file());
		assert!(!tmp.path().join(".partial").exists());
		assert!(!archive.exists());
		Ok(())
	}

	#[test]
	fn a_flat_archive_stays_flat() -> Result<()> {
		let tmp = tempfile::tempdir()?;
		let archive = tmp.path().join("a.zip");
		make_zip(&archive, &[("bin/zenith_editor", "x")])?;
		let target = tmp.path().join("0.2.0");
		extract(&archive, &tmp.path().join(".partial"), &target, "0.2.0")?;
		assert!(target.join("bin/zenith_editor").is_file());
		Ok(())
	}
}
