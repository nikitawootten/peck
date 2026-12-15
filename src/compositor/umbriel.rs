use std::env;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize};

use super::{Compositor, OutputTransform, WindowGeometry};

fn socket_path() -> Option<PathBuf> {
    if let Some(path) = env::var_os("UMBRIEL_SOCKET").filter(|path| !path.is_empty()) {
        return Some(path.into());
    }

    let runtime_dir = env::var_os("XDG_RUNTIME_DIR").filter(|path| !path.is_empty())?;
    let display = env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty())?;
    let mut name = OsString::from("umbriel-");
    name.push(PathBuf::from(display).file_name()?);
    name.push(".sock");
    Some(PathBuf::from(runtime_dir).join(name))
}

pub(super) struct Umbriel;

impl Umbriel {
    fn request<T: DeserializeOwned>(&self, cmd: &str) -> Result<T> {
        let path = socket_path()
            .context("set UMBRIEL_SOCKET or both XDG_RUNTIME_DIR and WAYLAND_DISPLAY")?;
        let mut stream = UnixStream::connect(&path)
            .with_context(|| format!("failed to connect to Umbriel socket {path:?}"))?;
        let timeout = Some(Duration::from_secs(2));
        stream.set_read_timeout(timeout)?;
        stream.set_write_timeout(timeout)?;
        writeln!(stream, "{}", serde_json::json!({ "cmd": cmd }))
            .with_context(|| format!("failed to send Umbriel {cmd} request"))?;

        let mut line = String::new();
        BufReader::new(stream)
            .read_line(&mut line)
            .with_context(|| format!("failed to read Umbriel {cmd} reply"))?;
        match serde_json::from_str(&line).with_context(|| format!("invalid Umbriel {cmd} reply"))? {
            Reply::Ok(value) => Ok(value),
            Reply::Err(error) => bail!("Umbriel {cmd}: {error}"),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Reply<T> {
    Ok(T),
    Err(String),
}

#[derive(Deserialize)]
struct Window {
    output: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[derive(Deserialize)]
struct Output {
    name: String,
    enabled: bool,
    position: Position,
    logical_size: Size,
    scale: f64,
}

#[derive(Deserialize)]
struct Position {
    x: i32,
    y: i32,
}

#[derive(Deserialize)]
struct Size {
    width: u32,
    height: u32,
}

impl Compositor for Umbriel {
    fn probe_availability(&self) -> Result<()> {
        self.request::<Vec<Output>>("outputs")?;
        Ok(())
    }

    fn focused_window_geometry(&self) -> Result<WindowGeometry> {
        let window: Window = self.request("focused-window")?;
        ensure!(
            !window.output.is_empty(),
            "focused window has no Umbriel output"
        );
        let outputs: Vec<Output> = self.request("outputs")?;
        window_geometry(window, outputs)
    }
}

fn window_geometry(window: Window, outputs: Vec<Output>) -> Result<WindowGeometry> {
    let output = outputs
        .into_iter()
        .find(|output| output.enabled && output.name == window.output)
        .with_context(|| {
            format!(
                "focused window's Umbriel output {:?} is unavailable",
                window.output
            )
        })?;
    let Size { width, height } = output.logical_size;
    ensure!(
        width > 0 && height > 0 && output.scale.is_finite() && output.scale > 0.0,
        "Umbriel output has invalid dimensions or scale"
    );
    ensure!(
        window.w > 0 && window.h > 0,
        "Umbriel window has invalid dimensions"
    );

    Ok(WindowGeometry {
        output_name: output.name,
        output_logical_size: (width, height),
        // Umbriel maps the virtual pointer to the output's oriented layout box.
        pointer_transform: OutputTransform::Normal,
        scale: output.scale,
        content_origin: (
            f64::from(window.x) - f64::from(output.position.x),
            f64::from(window.y) - f64::from(output.position.y),
        ),
        window_size: (window.w, window.h),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_windows_output_and_preserves_clipped_coordinates() {
        let window = serde_json::from_str(
            r#"{"output":"DP-2","x":-1950,"y":160,"w":800,"h":600,"focused":false}"#,
        )
        .unwrap();
        let outputs = serde_json::from_str(
            r#"[
                {"name":"DP-1","enabled":true,"focused":true,"position":{"x":0,"y":0},
                 "logical_size":{"width":1920,"height":1080},"scale":1.0},
                {"name":"DP-2","enabled":true,"position":{"x":-1920,"y":100},
                 "logical_size":{"width":864,"height":1536},"scale":1.25,"transform":"90"}
            ]"#,
        )
        .unwrap();

        let geometry = window_geometry(window, outputs).unwrap();
        assert_eq!(geometry.output_name, "DP-2");
        assert_eq!(geometry.content_origin, (-30.0, 60.0));
        assert_eq!(geometry.window_size, (800, 600));
        assert_eq!(geometry.pointer_position((270, 960)), (1 << 22, 1 << 23));
    }
}
