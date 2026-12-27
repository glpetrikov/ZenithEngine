//! What is made ready for the GPU between extract and render: the assets of
//! the frame ([`assets`]), the matrices and buffers of every view
//! ([`views`]) and what each view draws, sorted and batched
//! ([`draw_lists`]).

pub mod assets;
pub mod cascades;
pub mod cluster;
pub mod culling;
pub mod draw_lists;
pub mod lights;
pub mod lods;
pub mod sprite_lists;
pub mod views;

pub use assets::{ProjectRes, ReloadShaders};
pub use draw_lists::{DrawLists, InstanceData, MeshBatch, MeshList, ViewDrawLists};
pub use lights::{GpuLight, LightsUniform};
pub use lods::Fade;
pub use sprite_lists::{SpriteBatch, SpriteInstance, SpriteList, SpriteLists};
pub use views::{CameraUniform, ORIGIN_STEP, PreparedView, PreparedViews};
