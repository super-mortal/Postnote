use std::mem::size_of;

use windows::Foundation::{IReference, PropertyValue, TimeSpan};
use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionColorBrush, CompositionGeometricClip, CompositionLineGeometry,
    CompositionRoundedRectangleGeometry, CompositionSpriteShape, Compositor, ContainerVisual,
    ShapeVisual, SpriteVisual,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
};
use windows_core::{HSTRING, Interface, h};
use windows_numerics::{Vector2, Vector3};

use crate::d2d_surface::{D2dSurfaceLayer, D3dDriverKind};

/// Rendering backend selectable for M0 A/B memory benchmarking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderBackend {
    /// Pure `Windows.UI.Composition` (`HostBackdropBrush` + geometric clip +
    /// spring animations). Zero D3D11 / D2D / DirectWrite initialization.
    CompositionOnly,
    /// Hardware `D3D11CreateDevice(HARDWARE)` + Direct2D + DirectWrite via
    /// `CompositionGraphicsDevice`.
    HardwareD3D11D2D,
    /// Software `D3D11CreateDevice(WARP)` + Direct2D + DirectWrite via
    /// `CompositionGraphicsDevice` (avoids vendor GPU UMD DLLs).
    WarpD3D11D2D,
}

impl RenderBackend {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CompositionOnly => "composition",
            Self::HardwareD3D11D2D => "d3d11-d2d",
            Self::WarpD3D11D2D => "warp-d2d",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            Self::CompositionOnly => "纯 Composition（无 D3D11）",
            Self::HardwareD3D11D2D => "硬件 D3D11 + D2D + DWrite",
            Self::WarpD3D11D2D => "WARP D3D11 + D2D + DWrite",
        }
    }
}

/// GPU-side spring parameters for `SpringVector2/3NaturalMotionAnimation`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringParams {
    pub damping_ratio: f32,
    pub period_ms: u32,
}

impl Default for SpringParams {
    fn default() -> Self {
        Self {
            // Mist Porcelain: critically damped feel, no visible overshoot.
            damping_ratio: 0.90,
            period_ms: 56,
        }
    }
}

/// Premultiplied/straight 8-bit RGBA color passed from `postnote-ui` themes
/// into `Windows.UI.Composition` brushes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    fn to_winrt(self) -> Color {
        Color {
            A: self.a,
            R: self.r,
            G: self.g,
            B: self.b,
        }
    }
}

/// GPU Composition shell appearance colors driven by the active theme (`Dark` / `Light` / `theme.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellAppearance {
    pub tint: Rgba8,
    pub border: Rgba8,
    pub idle_dot: Rgba8,
}

impl Default for ShellAppearance {
    fn default() -> Self {
        Self {
            // Mist Porcelain dark defaults (theme.rs overrides these per active theme).
            tint: Rgba8::new(30, 30, 35, 230),
            border: Rgba8::new(255, 255, 255, 26),
            idle_dot: Rgba8::new(76, 194, 255, 240),
        }
    }
}

/// Screen edge a collapsed island shape is anchored to. The composition layer
/// extends the rounded clip beyond the outer window edge by the corner radius
/// and lets the HWND boundary clip it, producing a square outer edge with
/// rounded inner corners while keeping spring-animated `CornerRadius`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockSide {
    Top,
    Bottom,
    Left,
    Right,
}

/// Target geometry & visual state for the island inside the HWND canvas.
#[derive(Debug, Clone, Copy)]
pub struct IslandMorphTarget {
    /// Top-left offset of the visible pill/panel body inside the HWND canvas (physical px).
    pub offset_x: f32,
    pub offset_y: f32,
    /// Visible width and height of the body (physical px).
    pub width: f32,
    pub height: f32,
    /// Dynamic inner corner radius (physical px).
    pub corner_radius: f32,
    /// `Some(edge)` for a docked collapsed shape (square outer edge / rounded
    /// inner corners); `None` for the uniformly-rounded expanded panel.
    pub dock_side: Option<DockSide>,
    /// Uniform hover scale applied around the pill center (1.0 normal, ~1.06 hover).
    pub hover_scale: f32,
    /// Expanded content opacity (0.0 when collapsed, 1.0 when expanded).
    pub content_opacity: f32,
    /// Collapsed dock content (hover capsule / alert card) opacity.
    pub dock_content_opacity: f32,
    /// Whether to animate with GPU springs or snap immediately.
    pub animate: bool,
}

struct WinRtGuard;

impl WinRtGuard {
    fn init() -> windows_core::Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_SINGLETHREADED)?;
        }
        Ok(Self)
    }
}

impl Drop for WinRtGuard {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}

/// Manages the `Windows.UI.Composition` visual tree, `HostBackdropBrush`,
/// dynamic `CompositionRoundedRectangleGeometry` clip, GPU spring animations,
/// and optional D2D/DirectWrite drawing surface.
/// Stop every subchannel animation that `start_vec2_spring` may have started on a
/// rounded-rectangle geometry. Stopping only the composite property (e.g. "Offset")
/// leaves "Offset.X"/"Offset.Y" subchannel springs alive, which then keep overriding
/// a later instant `SetOffset` and can push the docked sliver outside its HWND.
fn stop_geometry_animations(geometry: &CompositionRoundedRectangleGeometry) {
    for prop in [
        "Size",
        "Size.X",
        "Size.Y",
        "CornerRadius",
        "CornerRadius.X",
        "CornerRadius.Y",
        "Offset",
        "Offset.X",
        "Offset.Y",
    ] {
        let _ = geometry.StopAnimation(&HSTRING::from(prop));
    }
}

pub struct CompositionIsland {
    _winrt: WinRtGuard,
    _dispatcher_controller: DispatcherQueueController,
    compositor: Compositor,
    _target: DesktopWindowTarget,
    root_container: ContainerVisual,
    island_root: ContainerVisual,
    clipped_container: ContainerVisual,
    clip_geometry: CompositionRoundedRectangleGeometry,
    border_geometry: CompositionRoundedRectangleGeometry,
    backdrop_visual: SpriteVisual,
    tint_visual: SpriteVisual,
    tint_brush: CompositionColorBrush,
    border_visual: ShapeVisual,
    border_brush: CompositionColorBrush,
    outer_line_visual: ShapeVisual,
    outer_line_geometry: CompositionLineGeometry,
    idle_dot_visual: SpriteVisual,
    idle_dot_brush: CompositionColorBrush,
    pure_expanded_layer: ContainerVisual,
    d2d_layer: Option<D2dSurfaceLayer>,
    backend: RenderBackend,
    canvas_size: (f32, f32),
    current_scale: f32,
    used_native_spring: bool,
    pill_visual_attached: bool,
}

impl CompositionIsland {
    pub fn new(
        hwnd: HWND,
        backend: RenderBackend,
        canvas_width: f32,
        canvas_height: f32,
        expanded_width: f32,
        expanded_height: f32,
        dpi_scale: f32,
    ) -> windows_core::Result<Self> {
        let winrt = WinRtGuard::init()?;

        let options = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };
        let dispatcher_controller = unsafe { CreateDispatcherQueueController(options)? };

        let compositor = Compositor::new()?;
        let desktop_interop: ICompositorDesktopInterop = compositor.cast()?;
        let target = unsafe { desktop_interop.CreateDesktopWindowTarget(hwnd, true)? };

        let root_container = compositor.CreateContainerVisual()?;
        root_container.SetSize(Vector2 {
            X: canvas_width,
            Y: canvas_height,
        })?;
        target.SetRoot(&root_container)?;

        let island_root = compositor.CreateContainerVisual()?;
        island_root.SetSize(Vector2 {
            X: canvas_width,
            Y: canvas_height,
        })?;
        root_container.Children()?.InsertAtTop(&island_root)?;

        // Dynamic rounded-rectangle geometry driving both the Acrylic clip and glass border.
        let clip_geometry = compositor.CreateRoundedRectangleGeometry()?;
        let geometric_clip: CompositionGeometricClip =
            compositor.CreateGeometricClipWithGeometry(&clip_geometry)?;

        let clipped_container = compositor.CreateContainerVisual()?;
        clipped_container.SetSize(Vector2 {
            X: canvas_width,
            Y: canvas_height,
        })?;
        clipped_container.SetClip(&geometric_clip)?;
        island_root.Children()?.InsertAtTop(&clipped_container)?;

        // Layer 1: Win11 real-time HostBackdropBrush (Acrylic behind the pill).
        let backdrop_brush = compositor.CreateHostBackdropBrush()?;
        let backdrop_visual = compositor.CreateSpriteVisual()?;
        backdrop_visual.SetSize(Vector2 {
            X: canvas_width,
            Y: canvas_height,
        })?;
        backdrop_visual.SetBrush(&backdrop_brush)?;
        clipped_container
            .Children()?
            .InsertAtTop(&backdrop_visual)?;

        let default_appearance = ShellAppearance::default();

        // Layer 2: Smoked Dynamic Island tint over the Acrylic backdrop.
        let tint_brush: CompositionColorBrush =
            compositor.CreateColorBrushWithColor(default_appearance.tint.to_winrt())?;
        let tint_visual = compositor.CreateSpriteVisual()?;
        tint_visual.SetSize(Vector2 {
            X: canvas_width,
            Y: canvas_height,
        })?;
        tint_visual.SetBrush(&tint_brush)?;
        clipped_container.Children()?.InsertAtTop(&tint_visual)?;

        // Layer 3: Subtle idle indicator dot (visible when collapsed).
        let dot_size = (6.0 * dpi_scale).round();
        let dot_geo = compositor.CreateRoundedRectangleGeometry()?;
        dot_geo.SetSize(Vector2 {
            X: dot_size,
            Y: dot_size,
        })?;
        dot_geo.SetCornerRadius(Vector2 {
            X: dot_size * 0.5,
            Y: dot_size * 0.5,
        })?;
        let dot_clip = compositor.CreateGeometricClipWithGeometry(&dot_geo)?;
        let idle_dot_brush =
            compositor.CreateColorBrushWithColor(default_appearance.idle_dot.to_winrt())?;
        let idle_dot_visual = compositor.CreateSpriteVisual()?;
        idle_dot_visual.SetSize(Vector2 {
            X: dot_size,
            Y: dot_size,
        })?;
        idle_dot_visual.SetClip(&dot_clip)?;
        idle_dot_visual.SetBrush(&idle_dot_brush)?;
        clipped_container
            .Children()?
            .InsertAtTop(&idle_dot_visual)?;

        // Layer 4: Expanded UI layer (pure Composition placeholders OR D2D/DirectWrite surface).
        let pure_expanded_layer =
            build_pure_composition_panel(&compositor, expanded_width, expanded_height, dpi_scale)?;
        pure_expanded_layer.SetOpacity(0.0)?;

        let d2d_layer = match backend {
            RenderBackend::CompositionOnly => {
                clipped_container
                    .Children()?
                    .InsertAtTop(&pure_expanded_layer)?;
                None
            }
            RenderBackend::HardwareD3D11D2D => {
                let layer = D2dSurfaceLayer::new(
                    &compositor,
                    D3dDriverKind::Hardware,
                    expanded_width,
                    expanded_height,
                    dpi_scale,
                    backend.display_label(),
                )?;
                layer.visual().SetOpacity(0.0)?;
                clipped_container.Children()?.InsertAtTop(layer.visual())?;
                Some(layer)
            }
            RenderBackend::WarpD3D11D2D => {
                let layer = D2dSurfaceLayer::new(
                    &compositor,
                    D3dDriverKind::Warp,
                    expanded_width,
                    expanded_height,
                    dpi_scale,
                    backend.display_label(),
                )?;
                layer.visual().SetOpacity(0.0)?;
                clipped_container.Children()?.InsertAtTop(layer.visual())?;
                Some(layer)
            }
        };

        // Layer 5: Crisp 1px luminous glass border tracking the dynamic rounded rect.
        let border_geometry = compositor.CreateRoundedRectangleGeometry()?;
        let border_brush =
            compositor.CreateColorBrushWithColor(default_appearance.border.to_winrt())?;
        let border_shape: CompositionSpriteShape =
            compositor.CreateSpriteShapeWithGeometry(&border_geometry)?;
        border_shape.SetStrokeBrush(&border_brush)?;
        border_shape.SetStrokeThickness((1.0 * dpi_scale).max(1.0))?;

        let border_visual = compositor.CreateShapeVisual()?;
        border_visual.SetSize(Vector2 {
            X: canvas_width,
            Y: canvas_height,
        })?;
        border_visual.Shapes()?.Append(&border_shape)?;
        island_root.Children()?.InsertAtTop(&border_visual)?;

        // Layer 5b: Straight luminous stroke along the docked outer edge (the
        // extended rounded clip keeps the rest of the outline on the inner sides).
        let outer_line_geometry = compositor.CreateLineGeometry()?;
        outer_line_geometry.SetStart(Vector2 { X: -10.0, Y: -10.0 })?;
        outer_line_geometry.SetEnd(Vector2 { X: -10.0, Y: -10.0 })?;
        let outer_line_shape: CompositionSpriteShape =
            compositor.CreateSpriteShapeWithGeometry(&outer_line_geometry)?;
        outer_line_shape.SetStrokeBrush(&border_brush)?;
        outer_line_shape.SetStrokeThickness((1.0 * dpi_scale).max(1.0))?;
        let outer_line_visual = compositor.CreateShapeVisual()?;
        outer_line_visual.SetSize(Vector2 {
            X: canvas_width,
            Y: canvas_height,
        })?;
        outer_line_visual.Shapes()?.Append(&outer_line_shape)?;
        outer_line_visual.SetOpacity(0.0)?;
        island_root.Children()?.InsertAtTop(&outer_line_visual)?;

        Ok(Self {
            _winrt: winrt,
            _dispatcher_controller: dispatcher_controller,
            compositor,
            _target: target,
            root_container,
            island_root,
            clipped_container,
            clip_geometry,
            border_geometry,
            backdrop_visual,
            tint_visual,
            tint_brush,
            border_visual,
            border_brush,
            outer_line_visual,
            outer_line_geometry,
            idle_dot_visual,
            idle_dot_brush,
            pure_expanded_layer,
            d2d_layer,
            backend,
            canvas_size: (canvas_width, canvas_height),
            current_scale: 1.0,
            used_native_spring: false,
            pill_visual_attached: false,
        })
    }

    pub fn backend(&self) -> RenderBackend {
        self.backend
    }

    pub fn used_native_spring(&self) -> bool {
        self.used_native_spring
    }

    /// Resize the outer visual canvas to match the HWND size.
    pub fn set_canvas_size(&mut self, width: f32, height: f32) -> windows_core::Result<()> {
        if (self.canvas_size.0 - width).abs() < 0.5 && (self.canvas_size.1 - height).abs() < 0.5 {
            return Ok(());
        }
        self.canvas_size = (width, height);
        let sz = Vector2 {
            X: width,
            Y: height,
        };
        self.root_container.SetSize(sz)?;
        self.island_root.SetSize(sz)?;
        self.clipped_container.SetSize(sz)?;
        self.backdrop_visual.SetSize(sz)?;
        self.tint_visual.SetSize(sz)?;
        self.border_visual.SetSize(sz)?;
        self.outer_line_visual.SetSize(sz)?;
        Ok(())
    }

    /// Update Composition shell colors (acrylic tint, border, idle dot)
    /// when switching between Dark, Light, or custom `theme.toml` themes.
    pub fn apply_shell_appearance(
        &mut self,
        appearance: ShellAppearance,
    ) -> windows_core::Result<()> {
        self.tint_brush.SetColor(appearance.tint.to_winrt())?;
        self.border_brush.SetColor(appearance.border.to_winrt())?;
        self.idle_dot_brush
            .SetColor(appearance.idle_dot.to_winrt())?;
        Ok(())
    }

    /// Apply a morph target using GPU-driven `SpringVector2/3NaturalMotionAnimation`
    /// or instant placement when `target.animate == false`.
    pub fn apply_morph(
        &mut self,
        target: IslandMorphTarget,
        spring: SpringParams,
    ) -> windows_core::Result<()> {
        let dock_side = target.dock_side;
        let r = if dock_side.is_some() {
            target
                .corner_radius
                .max(0.0)
                .min(target.width * 0.5)
                .min(target.height * 0.5)
        } else {
            target.corner_radius.max(0.0)
        };
        // Docked shapes extend the rounded geometry past the outer window edge
        // by the corner radius; the HWND clips that strip, leaving square outer
        // corners and rounded inner corners while staying spring-animatable.
        let (geom_x, geom_y, geom_w, geom_h) = match dock_side {
            Some(DockSide::Top) => (
                target.offset_x,
                target.offset_y - r,
                target.width,
                target.height + r,
            ),
            Some(DockSide::Bottom) => (
                target.offset_x,
                target.offset_y,
                target.width,
                target.height + r,
            ),
            Some(DockSide::Left) => (
                target.offset_x - r,
                target.offset_y,
                target.width + r,
                target.height,
            ),
            Some(DockSide::Right) => (
                target.offset_x,
                target.offset_y,
                target.width + r,
                target.height,
            ),
            None => (
                target.offset_x,
                target.offset_y,
                target.width,
                target.height,
            ),
        };

        let size = Vector2 {
            X: geom_w.max(1.0),
            Y: geom_h.max(1.0),
        };
        let radius = Vector2 { X: r, Y: r };
        let offset = Vector2 {
            X: geom_x,
            Y: geom_y,
        };

        let border_inset = 0.5_f32;
        let border_size = Vector2 {
            X: (size.X - border_inset * 2.0).max(1.0),
            Y: (size.Y - border_inset * 2.0).max(1.0),
        };
        let border_radius = Vector2 {
            X: (r - border_inset).max(0.0),
            Y: (r - border_inset).max(0.0),
        };
        let border_offset = Vector2 {
            X: geom_x + border_inset,
            Y: geom_y + border_inset,
        };

        let (line_start, line_end) = match dock_side {
            Some(DockSide::Top) => {
                let y = target.offset_y + border_inset;
                (
                    Vector2 {
                        X: target.offset_x + border_inset,
                        Y: y,
                    },
                    Vector2 {
                        X: target.offset_x + target.width - border_inset,
                        Y: y,
                    },
                )
            }
            Some(DockSide::Bottom) => {
                let y = target.offset_y + target.height - border_inset;
                (
                    Vector2 {
                        X: target.offset_x + border_inset,
                        Y: y,
                    },
                    Vector2 {
                        X: target.offset_x + target.width - border_inset,
                        Y: y,
                    },
                )
            }
            Some(DockSide::Left) => {
                let x = target.offset_x + border_inset;
                (
                    Vector2 {
                        X: x,
                        Y: target.offset_y + border_inset,
                    },
                    Vector2 {
                        X: x,
                        Y: target.offset_y + target.height - border_inset,
                    },
                )
            }
            Some(DockSide::Right) => {
                let x = target.offset_x + target.width - border_inset;
                (
                    Vector2 {
                        X: x,
                        Y: target.offset_y + border_inset,
                    },
                    Vector2 {
                        X: x,
                        Y: target.offset_y + target.height - border_inset,
                    },
                )
            }
            None => (
                Vector2 { X: -10.0, Y: -10.0 },
                Vector2 { X: -10.0, Y: -10.0 },
            ),
        };

        // Keep scale anchored at the current island visual center.
        self.island_root.SetCenterPoint(Vector3 {
            X: target.offset_x + target.width * 0.5,
            Y: target.offset_y + target.height * 0.5,
            Z: 0.0,
        })?;

        // Position the expanded content layer and collapsed dock content at the
        // visible body top-left.
        let content_offset = Vector3 {
            X: target.offset_x,
            Y: target.offset_y,
            Z: 0.0,
        };
        self.pure_expanded_layer.SetOffset(content_offset)?;
        if let Some(d2d) = &self.d2d_layer {
            d2d.visual().SetOffset(content_offset)?;
            if let Some(pv) = d2d.pill_visual() {
                pv.SetOffset(content_offset)?;
            }
        }

        if target.animate {
            let s1 = self.start_vec2_spring(&self.clip_geometry, h!("Size"), size, spring)?;
            let s2 =
                self.start_vec2_spring(&self.clip_geometry, h!("CornerRadius"), radius, spring)?;
            let s3 = self.start_vec2_spring(&self.clip_geometry, h!("Offset"), offset, spring)?;
            self.used_native_spring = s1 && s2 && s3;

            self.start_vec2_spring(&self.border_geometry, h!("Size"), border_size, spring)?;
            self.start_vec2_spring(
                &self.border_geometry,
                h!("CornerRadius"),
                border_radius,
                spring,
            )?;
            self.start_vec2_spring(&self.border_geometry, h!("Offset"), border_offset, spring)?;

            self.start_line_endpoint_spring(&self.outer_line_geometry, "Start", line_start, spring);
            self.start_line_endpoint_spring(&self.outer_line_geometry, "End", line_end, spring);

            if (self.current_scale - target.hover_scale).abs() > 0.001 {
                let hover_spring = SpringParams {
                    damping_ratio: 0.68,
                    period_ms: 42,
                };
                self.start_visual_scale_spring(target.hover_scale, hover_spring)?;
                self.current_scale = target.hover_scale;
            }

            self.animate_opacity(target.content_opacity, target.dock_content_opacity)?;
            let line_op = self.compositor.CreateScalarKeyFrameAnimation()?;
            line_op.InsertKeyFrame(1.0, if dock_side.is_some() { 1.0 } else { 0.0 })?;
            line_op.SetDuration(TimeSpan {
                Duration: 120 * 10_000,
            })?;
            self.outer_line_visual
                .StartAnimation(h!("Opacity"), &line_op)?;
        } else {
            self.commit_geometry_instant(&self.clip_geometry, size, radius, offset)?;
            self.commit_geometry_instant(
                &self.border_geometry,
                border_size,
                border_radius,
                border_offset,
            )?;

            let _ = self.outer_line_geometry.StopAnimation(h!("Start.X"));
            let _ = self.outer_line_geometry.StopAnimation(h!("Start.Y"));
            let _ = self.outer_line_geometry.StopAnimation(h!("End.X"));
            let _ = self.outer_line_geometry.StopAnimation(h!("End.Y"));
            self.outer_line_geometry.SetStart(line_start)?;
            self.outer_line_geometry.SetEnd(line_end)?;
            self.outer_line_visual.StopAnimation(h!("Opacity"))?;
            self.outer_line_visual
                .SetOpacity(if dock_side.is_some() { 1.0 } else { 0.0 })?;

            let _ = self.island_root.StopAnimation(h!("Scale"));
            let _ = self.island_root.StopAnimation(h!("Scale.X"));
            let _ = self.island_root.StopAnimation(h!("Scale.Y"));
            self.island_root.SetScale(Vector3 {
                X: target.hover_scale,
                Y: target.hover_scale,
                Z: 1.0,
            })?;
            self.current_scale = target.hover_scale;

            self.idle_dot_visual.StopAnimation(h!("Opacity"))?;
            self.idle_dot_visual.SetOpacity(0.0)?;
            if let Some(d2d) = &self.d2d_layer {
                d2d.visual().StopAnimation(h!("Opacity"))?;
                d2d.visual().SetOpacity(target.content_opacity)?;
                if let Some(pv) = d2d.pill_visual() {
                    pv.StopAnimation(h!("Opacity"))?;
                    pv.SetOpacity(target.dock_content_opacity)?;
                }
            } else {
                self.pure_expanded_layer.StopAnimation(h!("Opacity"))?;
                self.pure_expanded_layer
                    .SetOpacity(target.content_opacity)?;
            }
        }

        Ok(())
    }

    /// Configure and redraw the collapsed dock content surface (hover capsule
    /// hint or verification card), or hide it when `active == false`.
    pub fn set_collapsed_content<F>(
        &mut self,
        active: bool,
        width_px: f32,
        height_px: f32,
        dpi_scale: f32,
        draw_fn: F,
    ) -> windows_core::Result<()>
    where
        F: FnOnce(
            &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
            &windows::Win32::Graphics::DirectWrite::IDWriteFactory,
            f32,
            f32,
        ) -> windows_core::Result<()>,
    {
        if active {
            if let Some(d2d) = self.d2d_layer.as_mut() {
                let newly_created = d2d.pill_visual().is_none();
                d2d.ensure_pill_visual(&self.compositor, width_px, height_px)?;
                if newly_created
                    && !self.pill_visual_attached
                    && let Some(pv) = d2d.pill_visual()
                {
                    self.clipped_container.Children()?.InsertAtTop(pv)?;
                    self.pill_visual_attached = true;
                }
                d2d.redraw_pill(dpi_scale, draw_fn)?;
            }
        } else if let Some(d2d) = &self.d2d_layer
            && let Some(pv) = d2d.pill_visual()
        {
            pv.SetOpacity(0.0)?;
        }
        Ok(())
    }
    /// Ask DXGI (if initialized) to trim idle working set buffers.
    pub fn trim_graphics_memory(&self) {
        if let Some(d2d) = &self.d2d_layer {
            d2d.trim_dxgi();
        }
    }

    /// Borrow the shared `IDWriteFactory` when running a Direct2D backend.
    pub fn dwrite_factory(&self) -> Option<&windows::Win32::Graphics::DirectWrite::IDWriteFactory> {
        self.d2d_layer.as_ref().map(|d2d| d2d.dwrite_factory())
    }

    /// Resize the expanded D2D content surface (physical px) on DPI/layout changes.
    pub fn resize_content_surface(
        &mut self,
        width_px: f32,
        height_px: f32,
    ) -> windows_core::Result<()> {
        if let Some(d2d) = self.d2d_layer.as_mut() {
            d2d.resize(width_px, height_px)?;
        }
        Ok(())
    }

    /// Redraw the expanded D2D content surface at the given monitor DPI scale.
    pub fn redraw_content<F>(&mut self, dpi_scale: f32, draw_fn: F) -> windows_core::Result<()>
    where
        F: FnOnce(
            &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
            &windows::Win32::Graphics::DirectWrite::IDWriteFactory,
            f32,
            f32,
        ) -> windows_core::Result<()>,
    {
        if let Some(d2d) = self.d2d_layer.as_mut() {
            d2d.redraw(dpi_scale, draw_fn)?;
        }
        Ok(())
    }

    /// Force a rounded-rectangle geometry to an exact instant value, replacing any
    /// in-flight subchannel springs (StopAnimation alone can leave a Composition
    /// spring visually driving the geometry even though the base getter updates).
    fn commit_geometry_instant(
        &self,
        geometry: &CompositionRoundedRectangleGeometry,
        size: Vector2,
        radius: Vector2,
        offset: Vector2,
    ) -> windows_core::Result<()> {
        stop_geometry_animations(geometry);
        geometry.SetSize(size)?;
        geometry.SetCornerRadius(radius)?;
        geometry.SetOffset(offset)?;
        for (property, value) in [
            (h!("Size"), size),
            (h!("CornerRadius"), radius),
            (h!("Offset"), offset),
        ] {
            let anim_x = self.compositor.CreateScalarKeyFrameAnimation()?;
            anim_x.InsertKeyFrame(1.0, value.X)?;
            let _ = anim_x.SetDuration(TimeSpan { Duration: 1 });
            let prop_x = HSTRING::from(format!("{property}.X"));
            let _ = geometry.StartAnimation(&prop_x, &anim_x);
            let anim_y = self.compositor.CreateScalarKeyFrameAnimation()?;
            anim_y.InsertKeyFrame(1.0, value.Y)?;
            let _ = anim_y.SetDuration(TimeSpan { Duration: 1 });
            let prop_y = HSTRING::from(format!("{property}.Y"));
            let _ = geometry.StartAnimation(&prop_y, &anim_y);
        }
        Ok(())
    }

    fn make_scalar_spring(
        &self,
        final_value: f32,
        spring: SpringParams,
    ) -> windows_core::Result<windows::UI::Composition::SpringScalarNaturalMotionAnimation> {
        let anim = self.compositor.CreateSpringScalarAnimation()?;
        let boxed: IReference<f32> = PropertyValue::CreateSingle(final_value)?.cast()?;
        anim.SetFinalValue(&boxed)?;
        anim.SetDampingRatio(spring.damping_ratio)?;
        anim.SetPeriod(TimeSpan {
            Duration: spring.period_ms as i64 * 10_000,
        })?;
        Ok(anim)
    }

    fn start_visual_scale_spring(
        &self,
        scale: f32,
        spring: SpringParams,
    ) -> windows_core::Result<()> {
        let anim_x = self.make_scalar_spring(scale, spring)?;
        let anim_y = self.make_scalar_spring(scale, spring)?;
        self.island_root.StartAnimation(h!("Scale.X"), &anim_x)?;
        self.island_root.StartAnimation(h!("Scale.Y"), &anim_y)?;
        Ok(())
    }

    fn start_vec2_spring(
        &self,
        geometry: &CompositionRoundedRectangleGeometry,
        property: &windows_core::HSTRING,
        final_value: Vector2,
        spring: SpringParams,
    ) -> windows_core::Result<bool> {
        let prop_x = windows_core::HSTRING::from(format!("{property}.X"));
        let prop_y = windows_core::HSTRING::from(format!("{property}.Y"));
        let anim_x = self.make_scalar_spring(final_value.X, spring)?;
        let anim_y = self.make_scalar_spring(final_value.Y, spring)?;

        if geometry.StartAnimation(&prop_x, &anim_x).is_ok()
            && geometry.StartAnimation(&prop_y, &anim_y).is_ok()
        {
            return Ok(true);
        }

        // Fallback to GPU spring-overshoot cubic-bezier keyframe animation if a
        // Windows build does not support sub-channel spring targeting on geometry.
        let easing = self.compositor.CreateCubicBezierEasingFunction(
            Vector2 { X: 0.34, Y: 1.32 },
            Vector2 { X: 0.64, Y: 1.0 },
        )?;
        let kf = self.compositor.CreateVector2KeyFrameAnimation()?;
        kf.InsertKeyFrameWithEasingFunction(1.0, final_value, &easing)?;
        kf.SetDuration(TimeSpan {
            Duration: 340 * 10_000,
        })?;
        geometry.StartAnimation(property, &kf)?;
        Ok(false)
    }

    fn start_line_endpoint_spring(
        &self,
        geometry: &CompositionLineGeometry,
        endpoint: &str,
        final_value: Vector2,
        spring: SpringParams,
    ) {
        let prop_x = windows_core::HSTRING::from(format!("{endpoint}.X"));
        let prop_y = windows_core::HSTRING::from(format!("{endpoint}.Y"));
        let start_ok = self
            .make_scalar_spring(final_value.X, spring)
            .and_then(|anim| geometry.StartAnimation(&prop_x, &anim));
        let end_ok = self
            .make_scalar_spring(final_value.Y, spring)
            .and_then(|anim| geometry.StartAnimation(&prop_y, &anim));
        if start_ok.is_err() || end_ok.is_err() {
            let _ = geometry.StopAnimation(&prop_x);
            let _ = geometry.StopAnimation(&prop_y);
            if endpoint == "Start" {
                let _ = geometry.SetStart(final_value);
            } else {
                let _ = geometry.SetEnd(final_value);
            }
        }
    }

    fn animate_opacity(
        &self,
        target_content_opacity: f32,
        dock_content_opacity: f32,
    ) -> windows_core::Result<()> {
        let content_anim = self.compositor.CreateScalarKeyFrameAnimation()?;
        content_anim.InsertKeyFrame(1.0, target_content_opacity)?;
        content_anim.SetDuration(TimeSpan {
            Duration: 180 * 10_000,
        })?;

        let dot_anim = self.compositor.CreateScalarKeyFrameAnimation()?;
        dot_anim.InsertKeyFrame(1.0, 0.0)?;
        dot_anim.SetDuration(TimeSpan {
            Duration: 120 * 10_000,
        })?;

        self.idle_dot_visual
            .StartAnimation(h!("Opacity"), &dot_anim)?;
        if let Some(d2d) = &self.d2d_layer {
            d2d.visual().StartAnimation(h!("Opacity"), &content_anim)?;
            if let Some(pv) = d2d.pill_visual() {
                let pill_anim = self.compositor.CreateScalarKeyFrameAnimation()?;
                pill_anim.InsertKeyFrame(1.0, dock_content_opacity)?;
                pill_anim.SetDuration(TimeSpan {
                    Duration: 150 * 10_000,
                })?;
                pv.StartAnimation(h!("Opacity"), &pill_anim)?;
            }
        } else {
            self.pure_expanded_layer
                .StartAnimation(h!("Opacity"), &content_anim)?;
        }
        Ok(())
    }
}

/// Pure `Windows.UI.Composition` placeholder UI for the expanded panel when
/// running without D3D11/D2D, demonstrating pure Composition layout primitives.
fn build_pure_composition_panel(
    compositor: &Compositor,
    width: f32,
    height: f32,
    dpi_scale: f32,
) -> windows_core::Result<ContainerVisual> {
    let container = compositor.CreateContainerVisual()?;
    container.SetSize(Vector2 {
        X: width,
        Y: height,
    })?;

    let pad = 16.0 * dpi_scale;
    let tab_h = 28.0 * dpi_scale;
    let tab_w = 88.0 * dpi_scale;

    // Active tab pill ("便签")
    let tab1 = make_rounded_rect_visual(
        compositor,
        pad,
        pad,
        tab_w,
        tab_h,
        tab_h * 0.5,
        Color {
            A: 56,
            R: 56,
            G: 189,
            B: 248,
        },
    )?;
    container.Children()?.InsertAtTop(&tab1)?;

    // Secondary tab pill ("邮件")
    let tab2 = make_rounded_rect_visual(
        compositor,
        pad + tab_w + 8.0 * dpi_scale,
        pad,
        tab_w,
        tab_h,
        tab_h * 0.5,
        Color {
            A: 24,
            R: 255,
            G: 255,
            B: 255,
        },
    )?;
    container.Children()?.InsertAtTop(&tab2)?;

    // Content card placeholder 1
    let card_w = (width - pad * 2.0).max(40.0);
    let card_y = pad + tab_h + 14.0 * dpi_scale;
    let card1 = make_rounded_rect_visual(
        compositor,
        pad,
        card_y,
        card_w,
        66.0 * dpi_scale,
        12.0 * dpi_scale,
        Color {
            A: 22,
            R: 255,
            G: 255,
            B: 255,
        },
    )?;
    container.Children()?.InsertAtTop(&card1)?;

    // Content card placeholder 2
    let card2 = make_rounded_rect_visual(
        compositor,
        pad,
        card_y + 78.0 * dpi_scale,
        card_w,
        (height - (card_y + 78.0 * dpi_scale) - pad).max(32.0),
        12.0 * dpi_scale,
        Color {
            A: 15,
            R: 255,
            G: 255,
            B: 255,
        },
    )?;
    container.Children()?.InsertAtTop(&card2)?;

    Ok(container)
}

fn make_rounded_rect_visual(
    compositor: &Compositor,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Color,
) -> windows_core::Result<SpriteVisual> {
    let geo = compositor.CreateRoundedRectangleGeometry()?;
    geo.SetSize(Vector2 { X: w, Y: h })?;
    geo.SetCornerRadius(Vector2 { X: r, Y: r })?;
    let clip = compositor.CreateGeometricClipWithGeometry(&geo)?;

    let visual = compositor.CreateSpriteVisual()?;
    visual.SetOffset(Vector3 { X: x, Y: y, Z: 0.0 })?;
    visual.SetSize(Vector2 { X: w, Y: h })?;
    visual.SetClip(&clip)?;
    visual.SetBrush(&compositor.CreateColorBrushWithColor(color)?)?;
    Ok(visual)
}
