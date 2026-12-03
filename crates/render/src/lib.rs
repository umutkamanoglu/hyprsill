#![cfg(windows)]

mod capture;
mod gpu;
mod panels;
mod surfaces;
mod wallpaper;
pub use capture::Capture;
pub use panels::{PanelAction, PanelKind, ShellPanels};

pub use gpu::ComApartment;
pub use surfaces::Renderer;
pub use wallpaper::Wallpapers;
