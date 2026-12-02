#![cfg(windows)]

mod gpu;
mod surfaces;
mod wallpaper;

pub use gpu::ComApartment;
pub use surfaces::Renderer;
pub use wallpaper::Wallpapers;
