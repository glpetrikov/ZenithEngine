//! From the source inside a container to CPU structures: what the GPU cache
//! uploads, and what physics or sound can read without a GPU.

pub mod gltf;
mod gltf_rig;
pub mod image;
pub mod mesh;
pub mod obj;
pub mod rig;
pub mod split;

#[cfg(test)]
mod gltf_rig_tests;
