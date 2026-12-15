use anyhow::{anyhow, Context, Result};
use niri_ipc::socket::Socket;
use niri_ipc::{Request, Response, Window};

use super::{Compositor, OutputTransform, WindowGeometry};

pub(super) struct Niri;

fn request(req: Request) -> Result<Response> {
    Socket::connect()
        .context("failed to connect to niri socket ($NIRI_SOCKET)")?
        .send(req)
        .context("niri IPC send failed")?
        .map_err(|e| anyhow!("niri returned an error: {e}"))
}

impl Compositor for Niri {
    fn probe_availability(&self) -> Result<()> {
        match request(Request::Version)? {
            Response::Version(_) => Ok(()),
            other => Err(anyhow!("unexpected niri response to Version: {other:?}")),
        }
    }

    /// Resolve the focused window's geometry.
    fn focused_window_geometry(&self) -> Result<WindowGeometry> {
        let window = match request(Request::FocusedWindow)? {
            Response::FocusedWindow(Some(w)) => w,
            Response::FocusedWindow(None) => {
                return Err(anyhow!(
                    "no focused window (a layer-shell surface may hold focus)"
                ))
            }
            other => {
                return Err(anyhow!(
                    "unexpected niri response to FocusedWindow: {other:?}"
                ))
            }
        };

        let output = match request(Request::FocusedOutput)? {
            Response::FocusedOutput(Some(o)) => o,
            Response::FocusedOutput(None) => return Err(anyhow!("focused window has no output")),
            other => {
                return Err(anyhow!(
                    "unexpected niri response to FocusedOutput: {other:?}"
                ))
            }
        };

        let content_origin = content_origin(&window)?;

        let logical = output
            .logical
            .ok_or_else(|| anyhow!("focused output has no logical geometry (disabled?)"))?;

        Ok(WindowGeometry {
            output_name: output.name,
            output_logical_size: (logical.width, logical.height),
            pointer_transform: pointer_transform(logical.transform),
            scale: logical.scale,
            content_origin,
            window_size: window.layout.window_size,
        })
    }
}

/// Compute the client window-geometry top-left in output-local logical px.
fn content_origin(window: &Window) -> Result<(f64, f64)> {
    let layout = &window.layout;
    let (x, y) = layout.tile_pos_in_workspace_view.ok_or_else(|| {
        anyhow!(
            "focused window position unavailable: the tile may be outside the workspace view; \
             tiled windows require Niri with PR #4711"
        )
    })?;
    let (dx, dy) = layout.window_offset_in_tile;
    Ok((x + dx, y + dy))
}

// Niri applies the output transform to absolute input, including virtual pointers.
fn pointer_transform(transform: niri_ipc::Transform) -> OutputTransform {
    use niri_ipc::Transform as NiriTransform;
    match transform {
        NiriTransform::Normal => OutputTransform::Normal,
        NiriTransform::_90 => OutputTransform::Rotate90,
        NiriTransform::_180 => OutputTransform::Rotate180,
        NiriTransform::_270 => OutputTransform::Rotate270,
        NiriTransform::Flipped => OutputTransform::Flipped,
        NiriTransform::Flipped90 => OutputTransform::Flipped90,
        NiriTransform::Flipped180 => OutputTransform::Flipped180,
        NiriTransform::Flipped270 => OutputTransform::Flipped270,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use niri_ipc::WindowLayout;

    fn window(is_floating: bool, position: Option<(f64, f64)>) -> Window {
        Window {
            id: 1,
            title: None,
            app_id: None,
            pid: None,
            workspace_id: Some(1),
            is_focused: true,
            is_floating,
            is_urgent: false,
            focus_timestamp: None,
            layout: WindowLayout {
                pos_in_scrolling_layout: (!is_floating).then_some((3, 2)),
                tile_size: (800.0, 600.0),
                window_size: (797, 597),
                tile_pos_in_workspace_view: position,
                window_offset_in_tile: (1.5, 1.5),
            },
        }
    }

    #[test]
    fn partially_visible_windows_keep_fractional_output_local_coordinates() {
        for is_floating in [false, true] {
            // A partially clipped tile, with a top strut and fractional borders.
            // Column/row indices must not trigger layout reconstruction or IPC.
            let window = window(is_floating, Some((-100.25, 40.5)));
            assert_eq!(content_origin(&window).unwrap(), (-98.75, 42.0));
        }
    }

    #[test]
    fn missing_position_is_an_error_instead_of_a_guessed_origin() {
        for is_floating in [false, true] {
            let error = content_origin(&window(is_floating, None)).unwrap_err();
            assert!(error.to_string().contains("position unavailable"));
        }
    }
}
