//! A film out of the engine, the same each time. The plan is in
//! `docs/renderer-plan.md`, stage 36.
//!
//! A [`Film`] is a list of shots (a camera, from when to when) with how it is
//! filmed: the size, the frames a second, how many pictures a frame is made
//! of. A [`Recorder`] runs a world through it with a clock of its own and
//! gives out the frames; [`Files`] writes them down.
//!
//! ```ignore
//! let film = Film::parse(&text)?;
//! let mut recorder = Recorder::open(renderer, &project, &film)?;
//! let files = Files::new(folder, "shot", Format::Png)?;
//! recorder.record(.., |frame| files.write(&frame))?;
//! ```
//!
//! A host with a world of its own (an editor, a game) gives it to
//! [`Recorder::new`] with the schedule that draws it.

mod files;
mod graph;
mod recorder;
mod script;

pub use files::{Files, Format};
pub use recorder::{Frame, Recorder};
pub use script::{Film, Shot};
