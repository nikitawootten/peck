use anyhow::Result;

mod niri;
mod transform;

use transform::OutputTransform;

/// Normalization range for absolute pointer input, sized for subpixel precision.
pub const POINTER_EXTENT: u32 = 1 << 24;

/// Supplies client geometry.
pub trait Compositor: Send + Sync {
    fn focused_window_geometry(&self) -> Result<WindowGeometry>;
}

pub fn default_backend() -> Box<dyn Compositor> {
    Box::new(niri::Niri)
}

/// Resolved geometry for the focused window
#[derive(Debug, Clone)]
pub struct WindowGeometry {
    /// Output the window is on.
    pub output_name: String,
    /// Displayed output size in logical px, after rotation and scaling.
    pub output_logical_size: (u32, u32),
    /// Transform the compositor applies to absolute virtual-pointer input.
    /// Backends accepting already-oriented coordinates use Normal.
    pointer_transform: OutputTransform,
    /// Output scale factor (logical → physical).
    pub scale: f64,
    /// Client window-geometry top-left in **output-local logical px**,
    /// excluding compositor decorations and client surface shadows.
    pub content_origin: (f64, f64),
    /// Client window-geometry size in logical px.
    pub window_size: (i32, i32),
}

impl WindowGeometry {
    /// Map displayed output-local physical pixels to absolute pointer input.
    pub fn pointer_position(&self, point: (i32, i32)) -> (u32, u32) {
        let (width, height) = self.output_logical_size;
        let size = (
            f64::from(width) * self.scale,
            f64::from(height) * self.scale,
        );
        self.pointer_transform.pointer_position(point, size)
    }
}
