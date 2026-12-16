//! Safe RAII rendering layer built on `Windows.UI.Composition` with
//! WARP software `D3D11 + Direct2D + DirectWrite` as the default hybrid backend
//! (retaining `composition` and `d3d11-d2d` for A/B memory benchmarking).

mod composition;
mod d2d_surface;

pub use composition::{
    CompositionIsland, IslandMorphTarget, RenderBackend, Rgba8, ShellAppearance, SplitBubbleTarget,
    SpringParams,
};
pub use d2d_surface::draw_island_panel_chrome;

/// Helper bridging `postnote-platform` DPI queries into renderer scale factors.
pub fn dpi_scale_for_hwnd(hwnd: windows::Win32::Foundation::HWND) -> f32 {
    (postnote_platform::window_dpi(hwnd) as f32 / 96.0).max(1.0)
}
