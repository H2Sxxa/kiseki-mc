//! Universal Minecraft 26.4+ mod crate for the Kiseki Library Mod (NeoForge + Fabric).
//!
//! - [`common`]: 100% loader-agnostic shared MC 26.4 logic (RenderPearl 3-pass renderer,
//!   continuous combat & voxel terrain sync, Brigadier `/kiseki` commands, `kiseki:sync` payload).
//! - [`loader::neoforge`]: Thin NeoForge 26.4 entrypoint, event subscribers, and networking.
//! - [`loader::fabric`]: Thin Fabric 26.4 `ModInitializer` / `ClientModInitializer` and callbacks.

pub mod common;
pub mod loader;

mocha_jvm::export!();
