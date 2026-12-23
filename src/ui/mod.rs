mod hints_window;
mod panel;
mod results;

use std::future::Future;

use anyhow::{anyhow, Context, Result};
use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{
    point, px, size, AsyncApp, Bounds, Entity, QuitMode, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions, WindowingModes,
};
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use tokio::sync::{mpsc, oneshot};

use crate::compositor::WindowGeometry;
use crate::hints::Hint;
use crate::session::PanelOutcome;

/// Reply slot for a panel-initiated re-scan of the focused window (the
/// element positions go stale once the user scrolls).
pub type HintsReply = oneshot::Sender<Vec<Hint>>;

/// A request from the worker thread to the UI thread.
enum UiRequest {
    /// Show the hint overlay and resolve the user's selection.
    SelectHint {
        geom: WindowGeometry,
        hints: Vec<Hint>,
        reply: oneshot::Sender<Result<Option<Hint>>>,
    },
    Panel {
        geom: WindowGeometry,
        hints: Vec<Hint>,
        /// Lets the panel ask the worker to re-scan after scrolling.
        refetch: mpsc::Sender<HintsReply>,
        reply: oneshot::Sender<Result<PanelOutcome>>,
    },
}

/// Worker-side handle to the UI thread.
#[derive(Clone)]
pub struct UiHandle {
    tx: mpsc::UnboundedSender<UiRequest>,
}

impl UiHandle {
    /// Show hint labels and wait for the user to select one (`None` = Esc).
    pub async fn select_hint(
        &self,
        geom: WindowGeometry,
        hints: Vec<Hint>,
    ) -> Result<Option<Hint>> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(UiRequest::SelectHint { geom, hints, reply })
            .map_err(|_| anyhow!("UI thread is gone"))?;
        rx.await
            .map_err(|_| anyhow!("UI thread dropped the request"))?
    }

    /// Run a panel interaction and wait for its outcome. Re-scan requests
    /// arriving on the paired receiver must be serviced while waiting.
    pub async fn run_panel(
        &self,
        geom: WindowGeometry,
        hints: Vec<Hint>,
        refetch: mpsc::Sender<HintsReply>,
    ) -> Result<PanelOutcome> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(UiRequest::Panel {
                geom,
                hints,
                refetch,
                reply,
            })
            .map_err(|_| anyhow!("UI thread is gone"))?;
        rx.await
            .map_err(|_| anyhow!("UI thread dropped the request"))?
    }
}

/// Run the GPUI event loop on the main thread and the session on a Tokio worker.
pub fn run<F, Fut>(work: F) -> Result<()>
where
    F: FnOnce(UiHandle) -> Fut + Send + 'static,
    Fut: Future<Output = Result<()>>,
{
    let app = gpui_platform::linux(WindowingModes::WAYLAND).with_quit_mode(QuitMode::Explicit);
    let (tx, rx) = mpsc::unbounded_channel();
    let (worker_done, done) = oneshot::channel::<()>();
    let (shutdown, stop) = oneshot::channel::<()>();
    let worker = std::thread::Builder::new()
        .name("peck-worker".into())
        .spawn(move || {
            let _done = worker_done;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("failed to build the Tokio runtime")?
                .block_on(async {
                    tokio::select! {
                        result = work(UiHandle { tx }) => result,
                        _ = stop => Err(anyhow!("GPUI event loop stopped before the worker exited")),
                    }
                })
        })
        .context("failed to spawn the worker thread")?;

    app.run(|cx| {
        gpui_component::init(cx);
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
        cx.spawn(async move |cx| {
            let _ = done.await;
            cx.update(|cx| cx.quit());
        })
        .detach();
        cx.spawn(async move |cx| serve(cx, rx).await).detach();
    });

    let _ = shutdown.send(());
    worker
        .join()
        .map_err(|_| anyhow!("worker thread panicked"))?
}

async fn serve(cx: &mut AsyncApp, mut rx: mpsc::UnboundedReceiver<UiRequest>) {
    while let Some(request) = rx.recv().await {
        match request {
            UiRequest::SelectHint { geom, hints, reply } => {
                let result = hints_window::select(cx, &geom, hints).await;
                let _ = reply.send(result);
            }
            UiRequest::Panel {
                geom,
                hints,
                refetch,
                reply,
            } => {
                let result = panel::run(cx, &geom, hints, refetch).await;
                let _ = reply.send(result);
            }
        }
    }
}

async fn open_overlay<V: Render + 'static>(
    cx: &mut AsyncApp,
    geom: &WindowGeometry,
    namespace: &str,
    build: impl FnOnce(&mut Window, &mut gpui::App) -> Entity<V> + 'static,
) -> Result<WindowHandle<V>> {
    // GPUI 0.3.0 hashes the advertised Wayland connector in PlatformDisplay::uuid.
    let uuid = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_DNS, geom.output_name.as_bytes());
    let (width, height) = geom.output_logical_size;
    cx.update(|cx| -> Result<_> {
        let display = cx
            .displays()
            .into_iter()
            .find(|display| display.uuid().ok() == Some(uuid))
            .with_context(|| format!("GPUI display for {} is unavailable", geom.output_name))?;
        Ok(cx.open_window(
            WindowOptions {
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                display_id: Some(display.id()),
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(width as f32), px(height as f32)),
                ))),
                window_background: WindowBackgroundAppearance::Transparent,
                kind: WindowKind::LayerShell(LayerShellOptions {
                    namespace: namespace.into(),
                    layer: Layer::Overlay,
                    anchor: Anchor::all(),
                    exclusive_zone: Some(px(-1.)),
                    keyboard_interactivity: KeyboardInteractivity::Exclusive,
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                window.set_input_region(Some(&[]));
                build(window, cx)
            },
        ))
    })?
    .await
}

fn close_overlay<V: Render + 'static>(cx: &mut AsyncApp, handle: WindowHandle<V>) -> Result<()> {
    cx.update(|cx| {
        let display = handle.update(cx, |_, window, _| {
            let display = window.display_handle().map(|handle| handle.as_raw());
            window.remove_window();
            display
        })??;
        let RawDisplayHandle::Wayland(display) = display else {
            return Err(anyhow!("Peck overlay has no Wayland display"));
        };

        let backend = unsafe {
            wayland_backend::client::Backend::from_foreign_display(display.display.as_ptr().cast())
        };
        wayland_client::Connection::from_backend(backend)
            .roundtrip()
            .context("failed to synchronize overlay removal with Wayland")?;
        Ok(())
    })
}

/// Intersection area of two `(x, y, w, h)` logical-px rects.
pub(crate) fn overlap_area(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> f64 {
    let w = (a.0 + a.2).min(b.0 + b.2) - a.0.max(b.0);
    let h = (a.1 + a.3).min(b.1 + b.3) - a.1.max(b.1);
    if w > 0.0 && h > 0.0 {
        w * h
    } else {
        0.0
    }
}
