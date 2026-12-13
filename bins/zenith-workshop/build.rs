fn main() -> std::io::Result<()> {
	println!("cargo:rerun-if-changed=Resources/Icons/zenith.ico");
	if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
		winresource::WindowsResource::new()
			.set_icon("Resources/Icons/zenith.ico")
			.compile()?;
	}
	Ok(())
}
