//! Direct3D 11 + Direct2D + DirectWrite drawing surface integrated into
//! `Windows.UI.Composition` via `ICompositorInterop::CreateGraphicsDevice`.
//!
//! Defaults to `D3D_DRIVER_TYPE_WARP` (bypassing vendor GPU UMD DLL memory tax)
//! while preserving `--backend d3d11-d2d` for A/B hardware comparison.

use windows::Foundation::Size;
use windows::Graphics::DirectX::DirectXAlphaMode;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGraphicsDevice, Compositor, SpriteVisual,
};
use windows::Win32::Foundation::{HMODULE, POINT};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Device,
    ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING, DWriteCreateFactory,
    IDWriteFactory,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIDevice3};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorInterop,
};
use windows_core::{Interface, w};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum D3dDriverKind {
    Hardware,
    Warp,
}

pub struct D2dSurfaceLayer {
    _d3d_device: ID3D11Device,
    dxgi_device: IDXGIDevice,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    dwrite_factory: IDWriteFactory,
    graphics_device: CompositionGraphicsDevice,
    surface: CompositionDrawingSurface,
    visual: SpriteVisual,
    size_px: (f32, f32),
    pill_surface: Option<CompositionDrawingSurface>,
    pill_visual: Option<SpriteVisual>,
    pill_size_px: (f32, f32),
}

impl D2dSurfaceLayer {
    pub fn new(
        compositor: &Compositor,
        driver: D3dDriverKind,
        width_px: f32,
        height_px: f32,
        dpi_scale: f32,
        backend_label: &str,
    ) -> windows_core::Result<Self> {
        let driver_type = match driver {
            D3dDriverKind::Hardware => D3D_DRIVER_TYPE_HARDWARE,
            D3dDriverKind::Warp => D3D_DRIVER_TYPE_WARP,
        };
        let feature_levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];

        let mut d3d_device: Option<ID3D11Device> = None;
        unsafe {
            D3D11CreateDevice(
                None,
                driver_type,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            )?;
        }
        let d3d_device = d3d_device.expect("D3D11CreateDevice succeeded with device");
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;

        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device)? };

        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        // Exercise D2D device context creation path up-front.
        let _probe_ctx =
            unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)? };
        drop(_probe_ctx);

        let compositor_interop: ICompositorInterop = compositor.cast()?;
        let graphics_device = unsafe { compositor_interop.CreateGraphicsDevice(&d2d_device)? };

        let clamped_w = width_px.max(1.0);
        let clamped_h = height_px.max(1.0);
        let surface = graphics_device.CreateDrawingSurface(
            Size {
                Width: clamped_w,
                Height: clamped_h,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;

        let brush = compositor.CreateSurfaceBrushWithSurface(&surface)?;
        let visual = compositor.CreateSpriteVisual()?;
        visual.SetSize(Vector2 {
            X: clamped_w,
            Y: clamped_h,
        })?;
        visual.SetBrush(&brush)?;

        let mut layer = Self {
            _d3d_device: d3d_device,
            dxgi_device,
            _d2d_factory: d2d_factory,
            _d2d_device: d2d_device,
            dwrite_factory,
            graphics_device,
            surface,
            visual,
            size_px: (clamped_w, clamped_h),
            pill_surface: None,
            pill_visual: None,
            pill_size_px: (0.0, 0.0),
        };

        let _ = layer.redraw(dpi_scale, |dc, dwrite, w_dip, h_dip| {
            draw_island_panel_chrome(dc, dwrite, w_dip, h_dip, backend_label, "准备就绪")
        });

        Ok(layer)
    }

    pub fn visual(&self) -> &SpriteVisual {
        &self.visual
    }

    pub fn pill_visual(&self) -> Option<&SpriteVisual> {
        self.pill_visual.as_ref()
    }

    /// Lazily allocate or resize the compact collapsed-pill alert D2D surface
    /// (shares the existing `CompositionGraphicsDevice`, zero extra D3D devices).
    pub fn ensure_pill_visual(
        &mut self,
        compositor: &Compositor,
        width_px: f32,
        height_px: f32,
    ) -> windows_core::Result<&SpriteVisual> {
        let clamped_w = width_px.max(1.0);
        let clamped_h = height_px.max(1.0);
        if self.pill_surface.is_none() {
            let surf = self.graphics_device.CreateDrawingSurface(
                Size {
                    Width: clamped_w,
                    Height: clamped_h,
                },
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                DirectXAlphaMode::Premultiplied,
            )?;
            let brush = compositor.CreateSurfaceBrushWithSurface(&surf)?;
            let vis = compositor.CreateSpriteVisual()?;
            vis.SetSize(Vector2 {
                X: clamped_w,
                Y: clamped_h,
            })?;
            vis.SetBrush(&brush)?;
            vis.SetOpacity(0.0)?;
            self.pill_surface = Some(surf);
            self.pill_visual = Some(vis);
            self.pill_size_px = (clamped_w, clamped_h);
        } else if (self.pill_size_px.0 - clamped_w).abs() >= 0.5
            || (self.pill_size_px.1 - clamped_h).abs() >= 0.5
        {
            if let Some(surf) = &self.pill_surface {
                surf.Resize(SizeInt32 {
                    Width: clamped_w.round() as i32,
                    Height: clamped_h.round() as i32,
                })?;
            }
            if let Some(vis) = &self.pill_visual {
                vis.SetSize(Vector2 {
                    X: clamped_w,
                    Y: clamped_h,
                })?;
            }
            self.pill_size_px = (clamped_w, clamped_h);
        }
        Ok(self.pill_visual.as_ref().expect("pill visual created"))
    }

    /// Redraw the compact collapsed-pill alert D2D surface in DIP coordinates.
    pub fn redraw_pill<F>(&mut self, dpi_scale: f32, draw_fn: F) -> windows_core::Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, &IDWriteFactory, f32, f32) -> windows_core::Result<()>,
    {
        let Some(surf) = &self.pill_surface else {
            return Ok(());
        };
        let scale = dpi_scale.max(0.5);
        let interop: ICompositionDrawingSurfaceInterop = surf.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        let draw_result = {
            unsafe {
                let dpi = 96.0 * scale;
                dc.SetDpi(dpi, dpi);
                dc.SetTransform(&Matrix3x2 {
                    M11: 1.0,
                    M12: 0.0,
                    M21: 0.0,
                    M22: 1.0,
                    M31: offset.x as f32 / scale,
                    M32: offset.y as f32 / scale,
                });
                dc.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
            }
            let width_dip = self.pill_size_px.0 / scale;
            let height_dip = self.pill_size_px.1 / scale;
            let res = draw_fn(&dc, &self.dwrite_factory, width_dip, height_dip);
            unsafe {
                dc.SetTransform(&Matrix3x2 {
                    M11: 1.0,
                    M12: 0.0,
                    M21: 0.0,
                    M22: 1.0,
                    M31: 0.0,
                    M32: 0.0,
                });
            }
            res
        };
        unsafe {
            interop.EndDraw()?;
        }
        draw_result
    }

    pub fn dwrite_factory(&self) -> &IDWriteFactory {
        &self.dwrite_factory
    }

    pub fn resize(&mut self, width_px: f32, height_px: f32) -> windows_core::Result<()> {
        let clamped_w = width_px.max(1.0);
        let clamped_h = height_px.max(1.0);
        if (self.size_px.0 - clamped_w).abs() < 0.5 && (self.size_px.1 - clamped_h).abs() < 0.5 {
            return Ok(());
        }
        self.surface.Resize(SizeInt32 {
            Width: clamped_w.round() as i32,
            Height: clamped_h.round() as i32,
        })?;
        self.visual.SetSize(Vector2 {
            X: clamped_w,
            Y: clamped_h,
        })?;
        self.size_px = (clamped_w, clamped_h);
        Ok(())
    }

    /// Begin a Direct2D drawing pass configured at the monitor's exact DPI (`96 * dpi_scale`)
    /// so all caller coordinates are in clean DIPs while DirectWrite rasterizes at native DPI.
    pub fn redraw<F>(&mut self, dpi_scale: f32, draw_fn: F) -> windows_core::Result<()>
    where
        F: FnOnce(&ID2D1DeviceContext, &IDWriteFactory, f32, f32) -> windows_core::Result<()>,
    {
        let scale = dpi_scale.max(0.5);
        let interop: ICompositionDrawingSurfaceInterop = self.surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };

        let draw_result = {
            unsafe {
                let dpi = 96.0 * scale;
                dc.SetDpi(dpi, dpi);
                // Atlas offset from BeginDraw is in physical pixels; translate in DIPs so
                // DIP (0, 0) maps to the exact physical pixel (offset.x, offset.y).
                dc.SetTransform(&Matrix3x2 {
                    M11: 1.0,
                    M12: 0.0,
                    M21: 0.0,
                    M22: 1.0,
                    M31: offset.x as f32 / scale,
                    M32: offset.y as f32 / scale,
                });
                dc.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
            }
            let width_dip = self.size_px.0 / scale;
            let height_dip = self.size_px.1 / scale;
            let res = draw_fn(&dc, &self.dwrite_factory, width_dip, height_dip);
            unsafe {
                dc.SetTransform(&Matrix3x2 {
                    M11: 1.0,
                    M12: 0.0,
                    M21: 0.0,
                    M22: 1.0,
                    M31: 0.0,
                    M32: 0.0,
                });
            }
            res
        };

        unsafe {
            interop.EndDraw()?;
        }
        draw_result
    }

    pub fn trim_dxgi(&self) {
        if let Ok(dxgi3) = self.dxgi_device.cast::<IDXGIDevice3>() {
            unsafe {
                dxgi3.Trim();
            }
        }
    }
}

/// Draw the expanded island's top tabs, backend badge, and subtle bottom status line
/// in panel-local DIP coordinates.
pub fn draw_island_panel_chrome(
    dc: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    width_dip: f32,
    height_dip: f32,
    backend_badge: &str,
    status_text: &str,
) -> windows_core::Result<()> {
    unsafe {
        let pad = 14.0_f32;
        let tab_h = 26.0_f32;
        let tab_w = 70.0_f32;

        let accent_brush = dc.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 0.22,
                g: 0.74,
                b: 0.97,
                a: 0.30,
            },
            None,
        )?;
        let subtle_brush = dc.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.09,
            },
            None,
        )?;
        let text_primary = dc.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 0.95,
                g: 0.97,
                b: 1.0,
                a: 0.96,
            },
            None,
        )?;
        let text_muted = dc.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 0.72,
                g: 0.77,
                b: 0.86,
                a: 0.78,
            },
            None,
        )?;

        // Tab 1: 便签 (active)
        let tab1_rect = D2D_RECT_F {
            left: pad,
            top: pad,
            right: pad + tab_w,
            bottom: pad + tab_h,
        };
        dc.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: tab1_rect,
                radiusX: tab_h * 0.5,
                radiusY: tab_h * 0.5,
            },
            &accent_brush,
        );

        // Tab 2: 邮件
        let tab2_rect = D2D_RECT_F {
            left: tab1_rect.right + 8.0,
            top: pad,
            right: tab1_rect.right + 8.0 + tab_w,
            bottom: pad + tab_h,
        };
        dc.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: tab2_rect,
                radiusX: tab_h * 0.5,
                radiusY: tab_h * 0.5,
            },
            &subtle_brush,
        );

        let tab_fmt = dwrite.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            12.5,
            w!("zh-CN"),
        )?;
        tab_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;

        let tab1_text: Vec<u16> = "便签".encode_utf16().collect();
        dc.DrawText(
            &tab1_text,
            &tab_fmt,
            &D2D_RECT_F {
                left: tab1_rect.left,
                top: tab1_rect.top + 4.5,
                right: tab1_rect.right,
                bottom: tab1_rect.bottom,
            },
            &text_primary,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );

        let tab2_text: Vec<u16> = "邮件".encode_utf16().collect();
        dc.DrawText(
            &tab2_text,
            &tab_fmt,
            &D2D_RECT_F {
                left: tab2_rect.left,
                top: tab2_rect.top + 4.5,
                right: tab2_rect.right,
                bottom: tab2_rect.bottom,
            },
            &text_muted,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );

        // Top-right backend badge
        let badge_fmt = dwrite.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            10.5,
            w!("zh-CN"),
        )?;
        badge_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        let badge_text: Vec<u16> = backend_badge.encode_utf16().collect();
        dc.DrawText(
            &badge_text,
            &badge_fmt,
            &D2D_RECT_F {
                left: tab2_rect.right + 8.0,
                top: pad + 6.0,
                right: width_dip - pad,
                bottom: pad + tab_h,
            },
            &text_muted,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );

        // Bottom status footer
        let status_fmt = dwrite.CreateTextFormat(
            w!("Microsoft YaHei UI"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            10.5,
            w!("zh-CN"),
        )?;
        let status_u16: Vec<u16> = status_text.encode_utf16().collect();
        dc.DrawText(
            &status_u16,
            &status_fmt,
            &D2D_RECT_F {
                left: pad + 2.0,
                top: height_dip - 22.0,
                right: width_dip - pad,
                bottom: height_dip - 6.0,
            },
            &text_muted,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    Ok(())
}
