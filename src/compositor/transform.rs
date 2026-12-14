/// Wayland output transforms. The backend selects the transform applied to
/// virtual-pointer input; overlay coordinates are already in displayed space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputTransform {
    Normal,
    Rotate90,
    Rotate180,
    Rotate270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl OutputTransform {
    /// Convert displayed output-local physical coordinates to absolute input.
    /// Clamp in displayed space first, then undo the compositor's transform.
    pub(super) fn pointer_position(self, point: (i32, i32), size: (f64, f64)) -> (u32, u32) {
        let (w, h) = size;
        let x = f64::from(point.0).clamp(0.0, (w - 1.0).max(0.0)) / w;
        let y = f64::from(point.1).clamp(0.0, (h - 1.0).max(0.0)) / h;
        // Inverse of the compositor's forward transform on normalized points.
        // Reflections (including the diagonal ones) are their own inverses.
        let (x, y) = match self {
            Self::Normal => (x, y),
            Self::Rotate90 => (y, 1.0 - x),
            Self::Rotate180 => (1.0 - x, 1.0 - y),
            Self::Rotate270 => (1.0 - y, x),
            Self::Flipped => (1.0 - x, y),
            Self::Flipped90 => (y, x),
            Self::Flipped180 => (x, 1.0 - y),
            Self::Flipped270 => (1.0 - y, 1.0 - x),
        };
        let extent = f64::from(super::POINTER_EXTENT);
        ((x * extent).round() as u32, (y * extent).round() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::OutputTransform::*;
    use super::*;

    fn normalized(t: OutputTransform, point: (i32, i32), size: (f64, f64)) -> (f64, f64) {
        let (x, y) = t.pointer_position(point, size);
        let extent = f64::from(super::super::POINTER_EXTENT);
        (f64::from(x) / extent, f64::from(y) / extent)
    }

    fn near(actual: (f64, f64), expected: (f64, f64)) {
        assert!(
            (actual.0 - expected.0).abs() < 1e-7,
            "{actual:?} != {expected:?}"
        );
        assert!(
            (actual.1 - expected.1).abs() < 1e-7,
            "{actual:?} != {expected:?}"
        );
    }

    #[test]
    fn absolute_input_undoes_all_eight_transforms() {
        for (transform, expected) in [
            (Normal, (0.2, 0.3)),
            (Rotate90, (0.3, 0.8)),
            (Rotate180, (0.8, 0.7)),
            (Rotate270, (0.7, 0.2)),
            (Flipped, (0.8, 0.3)),
            (Flipped90, (0.3, 0.2)),
            (Flipped180, (0.2, 0.7)),
            (Flipped270, (0.7, 0.8)),
        ] {
            near(normalized(transform, (200, 150), (1000.0, 500.0)), expected);
        }
    }

    #[test]
    fn nested_niri_vertical_flip_targets_the_button_instead_of_the_bottom() {
        near(
            normalized(Flipped180, (555, 129), (1700.0, 1382.0)),
            (555.0 / 1700.0, 1.0 - 129.0 / 1382.0),
        );
    }

    #[test]
    fn portrait_fractional_output_uses_displayed_dimensions() {
        // 864x1536 logical pixels at 125%, rather than raw 1920x1080 mode.
        near(
            normalized(Rotate90, (270, 960), (1080.0, 1920.0)),
            (0.5, 0.75),
        );
        // Logical rounding can make the scaled extent differ from the mode.
        near(
            normalized(Flipped180, (740, 174), (1360.0 * 1.25, 1106.0 * 1.25)),
            (740.0 / 1700.0, 1.0 - 174.0 / 1382.5),
        );
    }

    #[test]
    fn clipping_precedes_rotation_and_preserves_the_zero_edge() {
        near(
            normalized(Rotate90, (-10, 900), (1000.0, 500.0)),
            (499.0 / 500.0, 1.0),
        );
        near(
            normalized(Flipped180, (1001, -10), (1000.0, 500.0)),
            (999.0 / 1000.0, 1.0),
        );
    }
}
