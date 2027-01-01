use std::{
	cell::{Cell, RefCell},
	sync::Once,
};

static HOOK: Once = Once::new();

// Route panics into the engine log so scripts do not die silently
#[doc(hidden)]
pub fn __install_panic_hook() {
	HOOK.call_once(|| {
		std::panic::set_hook(Box::new(|info| {
			crate::log::error(&info.to_string());
		}));
	});
}

extern crate self as zenith_sdk;

#[doc(hidden)]
pub mod bindings {
	wit_bindgen::generate!({
		path: "../wit",
		world: "script",
		generate_all,
		pub_export_macro: true,
		export_macro_name: "__export_zenith_script",
		default_bindings_module: "zenith_sdk::bindings",
		runtime_path: "zenith_sdk::__private::wit_bindgen::rt",
	});
}

#[doc(hidden)]
pub mod __private {
	pub use wit_bindgen;

	pub use crate::{
		ScriptHost,
		bindings::exports::zenith::main::zenith_script::{Guest, ZenithScript as ZenithScriptHandle},
	};
}

pub mod log {
	pub use crate::bindings::zenith::logging::log::{debug, error, info, trace, warn};
}

/// Safe without Steam: actions do nothing, questions answer `None`, `false`
/// or an empty list
pub mod steam {
	pub use crate::bindings::zenith::steam::steam::*;
}

pub mod time {
	use std::cell::Cell;

	thread_local! {
		static DELTA: Cell<f32> = const { Cell::new(0.0) };
		static FIXED_DELTA: Cell<f32> = const { Cell::new(0.0) };
	}

	#[doc(hidden)]
	pub fn __set(delta: f32, fixed_delta: f32) {
		DELTA.set(delta);
		FIXED_DELTA.set(fixed_delta);
	}

	/// Seconds since the previous frame
	pub fn delta() -> f32 {
		DELTA.get()
	}

	/// Seconds per fixed step
	pub fn fixed_delta() -> f32 {
		FIXED_DELTA.get()
	}
}

pub mod prelude {
	pub use crate::{ZenithScript, debug, error, info, steam, time, trace, warn, zenith_register};
}

/// Trait every Zenith script implements
pub trait ZenithScript: 'static {
	fn new() -> Self
	where
		Self: Sized;

	fn ready_to_go(&mut self) {}
	fn frame(&mut self) {}
	fn fixed_frame(&mut self) {}
	fn late_frame(&mut self) {}
	fn on_enable(&mut self) {}
	fn on_disable(&mut self) {}
	fn on_destroy(&mut self) {}
}

#[doc(hidden)]
pub struct ScriptHost {
	inner: RefCell<Box<dyn ZenithScript>>,
	destroyed: Cell<bool>,
}

impl ScriptHost {
	pub fn new(script: Box<dyn ZenithScript>) -> Self {
		Self {
			inner: RefCell::new(script),
			destroyed: Cell::new(false),
		}
	}
}
impl bindings::exports::zenith::main::zenith_script::GuestZenithScript for ScriptHost {
	fn ready_to_go(&self) {
		self.inner.borrow_mut().ready_to_go();
	}
	fn frame(&self) {
		self.inner.borrow_mut().frame();
	}
	fn fixed_frame(&self) {
		self.inner.borrow_mut().fixed_frame();
	}
	fn late_frame(&self) {
		self.inner.borrow_mut().late_frame();
	}
	fn on_enable(&self) {
		self.inner.borrow_mut().on_enable();
	}
	fn on_disable(&self) {
		self.inner.borrow_mut().on_disable();
	}
	fn on_destroy(&self) {
		if self.destroyed != true.into() {
			self.inner.borrow_mut().on_destroy();
		}
	}
}

#[macro_export]
macro_rules! zenith_register {
	($($ty:ident),+ $(,)?) => {
		struct __ZenithComponent;

		impl $crate::__private::Guest for __ZenithComponent {
			type ZenithScript = $crate::__private::ScriptHost;

			fn list_scripts() -> ::std::vec::Vec<::std::string::String> {
				::std::vec![$(::std::string::String::from(::std::stringify!($ty))),+]
			}

			fn create(name: ::std::string::String) -> ::std::option::Option<$crate::__private::ZenithScriptHandle> {
				$crate::__install_panic_hook();

				$(
					if name == ::std::stringify!($ty) {
						let script = <$ty as $crate::ZenithScript>::new();
						let host = $crate::__private::ScriptHost::new(::std::boxed::Box::new(script));
						return ::std::option::Option::Some($crate::__private::ZenithScriptHandle::new(host));
					}
				)+
				::std::option::Option::None
			}

			fn update_time(delta: f32, fixed_delta: f32) {
				$crate::time::__set(delta, fixed_delta);
			}
		}

		$crate::bindings::__export_zenith_script!(__ZenithComponent);
	};
}

#[macro_export]
macro_rules! trace { ($($arg:tt)*) => { $crate::log::trace(&::std::format!($($arg)*)) }; }
#[macro_export]
macro_rules! debug { ($($arg:tt)*) => { $crate::log::debug(&::std::format!($($arg)*)) }; }
#[macro_export]
macro_rules! info { ($($arg:tt)*) => { $crate::log::info(&::std::format!($($arg)*)) }; }
#[macro_export]
macro_rules! warn { ($($arg:tt)*) => { $crate::log::warn(&::std::format!($($arg)*)) }; }
#[macro_export]
macro_rules! error { ($($arg:tt)*) => { $crate::log::error(&::std::format!($($arg)*)) }; }
