//! Installs and launches Minecraft Java packs. Has no UI dependency.

pub mod auth;
pub mod content;
pub mod download;
pub mod fabric;
pub mod font;
pub mod install;
pub mod islands;
pub mod java;
pub mod launch;
pub mod modrinth;
pub mod mrpack;
pub mod pack;
pub mod paths;
pub mod prism;
pub mod scene;
pub mod textures;
pub mod version;

pub use download::{Downloader, Progress};
pub use pack::{Loader, Pack};
pub use paths::Paths;
