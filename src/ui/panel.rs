use std::time::Duration;

use anyhow::Result;
use gpui::{
    div, prelude::*, px, rgb, AsyncApp, Context, Div, Entity, FontWeight, Keystroke, Render,
    Subscription, Window,
};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    kbd::Kbd,
    ActiveTheme, Theme,
};
use tokio::sync::{mpsc, oneshot};
use wayland_client::protocol::wl_pointer::Axis;

use super::hints_window::{at, HintLayer, Rect};
use super::results::{Item, Results, Row};
use super::{close_overlay, open_overlay, overlap_area};
use crate::compositor::WindowGeometry;
use crate::hints::Hint;
use crate::pointer::{VirtualPointer, BTN_LEFT, BTN_RIGHT};
use crate::session::PanelOutcome;

/// Panel sizing, logical px.
const PANEL_MIN_W: f64 = 540.0;
const PANEL_MAX_W: f64 = 640.0;
const MARGIN: f64 = 8.0;
const MAX_ROWS: usize = 10;
const ROW_H: f64 = 30.0;
const INPUT_H: f64 = 34.;
const INPUT_TOP: f64 = 8.;
const INPUT_BOTTOM: f64 = 4.;
const CHROME_H: f64 = INPUT_TOP + INPUT_H + INPUT_BOTTOM + 2.;

const SCROLL_SETTLE: Duration = Duration::from_millis(200);
/// How long a click waits for a second `Return` to become a double click.
const GRACE_MS: u64 = 300;

/// Non-text keys the panel feeds the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelKey {
    Return {
        ctrl: bool,
    },
    Escape,
    Up,
    Down,
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
    CtrlPressed,
    CtrlReleased,
    ScrollReleased,
    /// Any other key press (still disarms a pending Ctrl tap).
    Other,
}

#[derive(Debug, Clone)]
pub enum Event {
    Query(String),
    Key(PanelKey),
    GraceElapsed,
    NewHints(Vec<Item>),
}

/// Side effects for the shell to execute, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Redraw,
    /// Clear the query entry (round-trips as an `Event::Query("")`).
    ClearQuery,
    /// Warp the cursor to output-local physical (x, y).
    Warp(i32, i32),
    /// Click `button` at physical (x, y) (the shell warps there first).
    Click {
        button: u32,
        at: (i32, i32),
    },
    /// Scroll the focused window (the shell warps to its center first).
    Scroll {
        horizontal: bool,
        amount: i32,
    },
    ArmGrace,
    Refetch,
    Finish(CoreOutcome),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreOutcome {
    Dismissed {
        scrolls: u32,
        warped: bool,
    },
    Clicked {
        index: usize,
        at: (i32, i32),
        double: bool,
    },
    RightClicked {
        index: usize,
        at: (i32, i32),
    },
}

pub struct PanelCore {
    items: Vec<Item>,
    results: Results,
    query: String,
    cursor: usize,
    /// The item whose hint label the query types out *exactly*, if any —
    /// only then does the hint chip light up.
    hint_match: Option<usize>,
    /// Armed by a bare Ctrl press; cleared by any other key.
    ctrl_tap_armed: bool,
    /// `Some(target index)` while the double-click grace window is open.
    grace: Option<usize>,
    /// Scrolling has invalidated the element positions: hints are cleared
    /// and selection disabled until a re-scan lands.
    stale: bool,
    /// A re-scan is in flight (between [`Effect::Refetch`] and
    /// [`Event::NewHints`]) — shown in the status line.
    refetching: bool,
    scrolls: u32,
    warped: bool,
}

impl PanelCore {
    pub fn new(items: Vec<Item>) -> Self {
        Self {
            results: Results::new(items.len()),
            items,
            query: String::new(),
            cursor: 0,
            hint_match: None,
            ctrl_tap_armed: false,
            grace: None,
            stale: false,
            refetching: false,
            scrolls: 0,
            warped: false,
        }
    }

    /// The item the action keys operate on: the grace target while a click is
    /// pending, else a typed-out hint, else the list cursor.
    pub fn selected(&self) -> Option<usize> {
        self.grace
            .or(self.hint_match)
            .or_else(|| self.results.item(self.cursor))
    }

    pub fn on_event(&mut self, event: Event) -> Vec<Effect> {
        // A pending Ctrl tap survives only a bare press+release.
        if !matches!(
            event,
            Event::Key(PanelKey::CtrlPressed)
                | Event::Key(PanelKey::CtrlReleased)
                | Event::GraceElapsed
        ) {
            self.ctrl_tap_armed = false;
        }

        // Grace window open: the click was already sent; only a second Return
        // (double click), Escape, or the timer finish the interaction.
        if let Some(target) = self.grace {
            let at = self.items[target].center;
            return match event {
                Event::Key(PanelKey::Return { ctrl: false }) => vec![
                    Effect::Click {
                        button: BTN_LEFT,
                        at,
                    },
                    Effect::Finish(CoreOutcome::Clicked {
                        index: target,
                        at,
                        double: true,
                    }),
                ],
                Event::GraceElapsed | Event::Key(PanelKey::Escape) => {
                    vec![Effect::Finish(CoreOutcome::Clicked {
                        index: target,
                        at,
                        double: false,
                    })]
                }
                _ => vec![],
            };
        }

        match event {
            Event::GraceElapsed => vec![], // expired timer with no grace open
            Event::Query(q) => {
                self.query = q.to_lowercase();
                if !self.stale {
                    self.hint_match = self.results.filter(&self.items, &self.query);
                }
                self.cursor = 0;
                vec![Effect::Redraw]
            }
            Event::NewHints(items) => {
                self.items = items;
                self.stale = false;
                self.refetching = false;
                self.hint_match = self.results.filter(&self.items, &self.query);
                self.cursor = 0;
                vec![Effect::Redraw]
            }
            Event::Key(key) => self.on_key(key),
        }
    }

    fn on_key(&mut self, key: PanelKey) -> Vec<Effect> {
        match key {
            PanelKey::Escape => {
                if self.query.is_empty() {
                    vec![Effect::Finish(CoreOutcome::Dismissed {
                        scrolls: self.scrolls,
                        warped: self.warped,
                    })]
                } else {
                    vec![Effect::ClearQuery]
                }
            }
            PanelKey::Return { ctrl } => {
                let Some(index) = self.selected() else {
                    return vec![];
                };
                let at = self.items[index].center;
                if ctrl {
                    vec![
                        Effect::Click {
                            button: BTN_RIGHT,
                            at,
                        },
                        Effect::Finish(CoreOutcome::RightClicked { index, at }),
                    ]
                } else {
                    self.grace = Some(index);
                    vec![
                        Effect::Click {
                            button: BTN_LEFT,
                            at,
                        },
                        Effect::ArmGrace,
                        Effect::Redraw,
                    ]
                }
            }
            PanelKey::Up => self.move_cursor(-1),
            PanelKey::Down => self.move_cursor(1),
            PanelKey::ScrollUp => self.scroll(false, -1),
            PanelKey::ScrollDown => self.scroll(false, 1),
            PanelKey::ScrollLeft => self.scroll(true, -1),
            PanelKey::ScrollRight => self.scroll(true, 1),
            PanelKey::CtrlPressed => {
                self.ctrl_tap_armed = true;
                vec![]
            }
            PanelKey::ScrollReleased => {
                if self.stale && !self.refetching {
                    self.refetching = true;
                    vec![Effect::Redraw, Effect::Refetch]
                } else {
                    vec![]
                }
            }
            PanelKey::CtrlReleased => {
                if !std::mem::take(&mut self.ctrl_tap_armed) {
                    return vec![];
                }
                let Some(index) = self.selected() else {
                    return vec![];
                };
                self.warped = true;
                let (x, y) = self.items[index].center;
                vec![Effect::Warp(x, y)]
            }
            PanelKey::Other => vec![],
        }
    }

    fn move_cursor(&mut self, delta: i32) -> Vec<Effect> {
        if self.results.len() == 0 {
            return vec![];
        }
        let max = (self.results.len() - 1) as i32;
        let new = (self.cursor as i32 + delta).clamp(0, max) as usize;
        if new == self.cursor && self.hint_match.is_none() {
            return vec![];
        }
        self.cursor = new;
        // Explicit navigation overrides a hint match.
        self.hint_match = None;
        vec![Effect::Redraw]
    }

    fn scroll(&mut self, horizontal: bool, amount: i32) -> Vec<Effect> {
        self.scrolls += 1;
        let interrupted = std::mem::take(&mut self.refetching);
        // The first scroll invalidates every element position: clear the
        // hints and the list until the post-scroll re-scan arrives.
        if !self.stale || interrupted {
            self.stale = true;
            self.results.clear();
            self.hint_match = None;
            return vec![Effect::Scroll { horizontal, amount }, Effect::Redraw];
        }
        vec![Effect::Scroll { horizontal, amount }]
    }
}

/// Choose the panel's top-left corner (logical px, output-local).
///
/// Horizontally centered on the focused window. Vertically, nine candidate
/// slots spanning the window's height are scored by the lexicographic key
/// (total overlap area with the hint chips, in-window preference, distance
/// from the window's center): a zero-overlap slot always beats a more
/// central one, and among equals the most central wins. When every
/// in-window slot is covered by chips (a dense page), slots beside the
/// window  compete too, so the panel moves off the window entirely if the
/// output has room.
pub fn place_panel(
    panel: (f64, f64),
    window: (f64, f64, f64, f64),
    output: (f64, f64),
    chips: &[(f64, f64, f64, f64)],
) -> (f64, f64) {
    let (pw, ph) = panel;
    let (wx, wy, ww, wh) = window;
    let (ow, oh) = output;
    let clamp_x = |x: f64| x.clamp(MARGIN, (ow - pw - MARGIN).max(MARGIN));
    let clamp_y = |y: f64| y.clamp(MARGIN, (oh - ph - MARGIN).max(MARGIN));

    const SLOTS: usize = 9;
    let cx = clamp_x(wx + (ww - pw) / 2.0);
    let span = (wh - ph).max(0.0);
    let in_window = (0..SLOTS).map(|i| {
        (
            cx,
            clamp_y(wy + span * i as f64 / (SLOTS - 1) as f64),
            false,
        )
    });
    let side_y = clamp_y(wy + (wh - ph) / 2.0);
    let beside = [wx + ww + MARGIN, wx - pw - MARGIN]
        .into_iter()
        .filter(|&x| x >= MARGIN && x + pw <= ow - MARGIN)
        .map(move |x| (x, side_y, true));

    // Scored slot: ((overlap, beside, distance) sort key, (x, y) corner).
    type Scored = ((f64, bool, f64), (f64, f64));
    let (wcx, wcy) = (wx + ww / 2.0, wy + wh / 2.0);
    let mut best: Option<Scored> = None;
    for (x, y, beside) in in_window.chain(beside) {
        let overlap: f64 = chips.iter().map(|c| overlap_area((x, y, pw, ph), *c)).sum();
        let dist = (x + pw / 2.0 - wcx).hypot(y + ph / 2.0 - wcy);
        let key = (overlap, beside, dist);
        if best.as_ref().is_none_or(|b| key < b.0) {
            best = Some((key, (x, y)));
        }
    }
    // SLOTS >= 1, so at least the first in-window slot is always present.
    best.unwrap().1
}

/// Build the core's items from located hints.
fn items_from(hints: &[Hint]) -> Vec<Item> {
    hints
        .iter()
        .map(|h| Item {
            label: h.label.clone(),
            center: h.rect.center(),
            text: format!("{} {:?}", h.element.name, h.element.role),
        })
        .collect()
}

struct Panel {
    core: PanelCore,
    layer: HintLayer,
    bounds: Option<Rect>,
    target: Rect,
    query: Entity<InputState>,
    _query_changes: Subscription,
    _shortcuts: Subscription,
    first_row: usize,
    visible_rows: usize,
    events: mpsc::UnboundedSender<Event>,
    ctrl: bool,
    scroll_modifiers: bool,
}

impl Panel {
    fn outcome(&self, outcome: CoreOutcome) -> PanelOutcome {
        match outcome {
            CoreOutcome::Dismissed { scrolls, warped } => {
                PanelOutcome::Dismissed { scrolls, warped }
            }
            CoreOutcome::Clicked { index, at, double } => PanelOutcome::Clicked {
                element: self.layer.hints[index].element.clone(),
                at,
                double,
            },
            CoreOutcome::RightClicked { index, at } => PanelOutcome::RightClicked {
                element: self.layer.hints[index].element.clone(),
                at,
            },
        }
    }

    fn shortcut(stroke: &Keystroke) -> PanelKey {
        let ctrl = stroke.modifiers.control;
        let scroll = ctrl && stroke.modifiers.shift;
        match stroke.key.as_str() {
            "escape" => PanelKey::Escape,
            "enter" => PanelKey::Return { ctrl },
            "up" => PanelKey::Up,
            "down" => PanelKey::Down,
            "p" if ctrl => PanelKey::Up,
            "n" if ctrl => PanelKey::Down,
            "h" if scroll => PanelKey::ScrollLeft,
            "j" if scroll => PanelKey::ScrollDown,
            "k" if scroll => PanelKey::ScrollUp,
            "l" if scroll => PanelKey::ScrollRight,
            _ => PanelKey::Other,
        }
    }

    fn status(&self) -> Div {
        let status = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .flex_none()
            .px(px(10.))
            .py(px(6.))
            .text_size(px(11.));
        let shortcut = |keys: &'static str, label: &'static str| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .child(Kbd::label(keys))
                .child(label)
        };
        if self.core.grace.is_some() {
            return status.child(shortcut("↵", "again to double-click"));
        }
        if self.core.refetching {
            return status.child("Re-scanning…");
        }

        status
            .child(shortcut("↵", "click"))
            .child(shortcut("Ctrl ↵", "right-click"))
            .child(shortcut("↵ ↵", "double-click"))
            .child(shortcut("Ctrl", "warp"))
            .child(shortcut("Ctrl Shift HJKL", "scroll"))
            .child(shortcut(
                "Esc",
                if self.core.query.is_empty() {
                    "dismiss"
                } else {
                    "clear"
                },
            ))
    }

    fn row(&self, row: Row, theme: &Theme) -> Div {
        let mut element = div()
            .h(px(ROW_H as f32))
            .flex()
            .items_center()
            .px(px(6.))
            .rounded(px(6.));
        match row {
            Row::Header(text) => element
                .text_size(px(10.))
                .text_color(theme.muted_foreground)
                .child(text),
            Row::Item(index) => {
                let matched = self.core.hint_match == Some(index);
                if self.core.selected() == Some(index) {
                    element = element.bg(theme.list_active);
                }
                let hint = &self.layer.hints[index];
                element
                    .gap(px(6.))
                    .child(
                        div()
                            .px(px(5.))
                            .rounded(px(4.))
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(11.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0x101010))
                            .bg(rgb(if matched { 0x00e6ff } else { 0xffc800 }))
                            .child(hint.label.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(13.))
                            .child(hint.element.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(format!("{:?}", hint.element.role)),
                    )
            }
        }
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Measure the full legend once so shorter status messages never move the panel.
        let bounds = if let Some(bounds) = self.bounds {
            bounds
        } else {
            let width = (self.target.2 * 0.6)
                .clamp(PANEL_MIN_W, PANEL_MAX_W)
                .min((self.layer.output.0 - 2. * MARGIN).max(1.));
            let footer = self
                .status()
                .w(px((width - 2.).max(0.) as f32))
                .into_any_element()
                .layout_as_root(gpui::AvailableSpace::min_size(), window, cx);
            let chrome = CHROME_H + f64::from(f32::from(footer.height));
            let available = self.layer.output.1 - 2. * MARGIN - chrome;
            self.visible_rows = self.visible_rows.min((available / ROW_H).max(1.) as usize);
            let height = chrome + self.visible_rows as f64 * ROW_H;
            let chips = self.layer.chip_boxes(window, cx);
            let (x, y) = place_panel((width, height), self.target, self.layer.output, &chips);
            let bounds = (x, y, width, height);
            self.bounds = Some(bounds);
            bounds
        };
        let theme = cx.theme();
        let results = &self.core.results;
        let total = results.row_count();
        let mut list = div().mx(px(8.)).flex_1().min_h_0().overflow_hidden();
        if total == 0 {
            self.first_row = 0;
            let message = div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground);
            if !self.core.refetching {
                list = list.child(if self.core.stale {
                    message
                        .child("release")
                        .child(Kbd::label("Ctrl Shift"))
                        .child("to re-scan")
                } else if self.layer.hints.is_empty() {
                    message.child("no accessible elements")
                } else {
                    message.child("no matches")
                });
            }
        } else {
            let selected = results.row_for_cursor(self.core.cursor);
            self.first_row = self
                .first_row
                .min(total.saturating_sub(self.visible_rows))
                .clamp((selected + 1).saturating_sub(self.visible_rows), selected);
            let end = (self.first_row + self.visible_rows).min(total);
            list =
                list.children((self.first_row..end).map(|row| self.row(results.row(row), theme)));
        }

        let panel = at(bounds)
            .font_family(theme.font_family.clone())
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .text_color(theme.popover_foreground)
            .child(
                div()
                    .mx(px(8.))
                    .mt(px(INPUT_TOP as f32))
                    .mb(px(INPUT_BOTTOM as f32))
                    .flex_none()
                    .child(
                        Input::new(&self.query)
                            .h(px(INPUT_H as f32))
                            .aria_label("Search"),
                    ),
            )
            .child(list)
            .child(self.status().text_color(theme.muted_foreground));

        div()
            .size_full()
            .on_modifiers_changed(
                cx.listener(|this, event: &gpui::ModifiersChangedEvent, _, _| {
                    let scrolling = event.control && event.shift;
                    if this.scroll_modifiers && !scrolling {
                        let _ = this.events.send(Event::Key(PanelKey::ScrollReleased));
                    }
                    this.scroll_modifiers = scrolling;
                    if this.ctrl != event.control {
                        this.ctrl = event.control;
                        let key = if event.control {
                            PanelKey::CtrlPressed
                        } else {
                            PanelKey::CtrlReleased
                        };
                        let _ = this.events.send(Event::Key(key));
                    }
                }),
            )
            .when(!self.core.stale, |root| {
                root.child(self.layer.render(
                    &self.core.query,
                    self.core.selected(),
                    self.core.hint_match,
                    Some(bounds),
                    window,
                    cx,
                ))
            })
            .child(panel)
    }
}

/// Run one panel interaction in a click-through layer surface. The query and
/// chips share its coordinate space, and only this surface owns the keyboard.
pub async fn run(
    cx: &mut AsyncApp,
    geom: &WindowGeometry,
    hints: Vec<Hint>,
    refetch: mpsc::Sender<super::HintsReply>,
) -> Result<PanelOutcome> {
    let vp = VirtualPointer::new(geom)?;
    let core = PanelCore::new(items_from(&hints));
    let win = (
        geom.content_origin.0,
        geom.content_origin.1,
        f64::from(geom.window_size.0),
        f64::from(geom.window_size.1),
    );
    let win_center =
        crate::geometry::correct((0, 0, geom.window_size.0, geom.window_size.1), geom).center();
    let visible_rows = hints.len().clamp(1, MAX_ROWS);
    let layer = HintLayer::new(geom, hints);

    let (events, mut input) = mpsc::unbounded_channel();
    let window = open_overlay(cx, geom, "peck-panel", move |window, cx| {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search…"));
        let handle = window.window_handle();
        let keys = events.clone();
        // Input binds Enter, Escape and arrows before ordinary key-down listeners run.
        let shortcuts = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != handle || event.keystroke.key == "control" {
                return;
            }
            let key = Panel::shortcut(&event.keystroke);
            let _ = keys.send(Event::Key(key));
            if key != PanelKey::Other {
                cx.stop_propagation();
                window.prevent_default();
            }
        });
        let panel = cx.new(|cx: &mut Context<Panel>| {
            let changes = cx.subscribe(&query, |panel, query, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = query.read(cx).value().to_string();
                    let _ = panel.events.send(Event::Query(value));
                }
            });
            Panel {
                core,
                layer,
                bounds: None,
                target: win,
                query: query.clone(),
                _query_changes: changes,
                _shortcuts: shortcuts,
                first_row: 0,
                visible_rows,
                events,
                ctrl: false,
                scroll_modifiers: false,
            }
        });
        query.update(cx, |query, cx| query.focus(window, cx));
        panel
    })
    .await?;

    let mut grace = None;
    let mut scan = None;
    let result = loop {
        let event = tokio::select! {
            event = input.recv() => event,
            _ = wait_for(&mut grace) => {
                grace = None;
                Some(Event::GraceElapsed)
            }
            hints = wait_for(&mut scan) => {
                scan = None;
                window.update(cx, |panel, _, cx| {
                    panel.layer.hints = hints;
                    panel.core.on_event(Event::NewHints(items_from(&panel.layer.hints)));
                    cx.notify();
                })?;
                continue;
            }
        };
        let Some(event) = event else {
            return Ok(PanelOutcome::Dismissed {
                scrolls: 0,
                warped: false,
            });
        };
        let mut wheel = None;
        let result = window.update(cx, |panel, window, cx| -> Result<_> {
            let first_scroll = !panel.core.stale;
            for effect in panel.core.on_event(event) {
                match effect {
                    Effect::Redraw => cx.notify(),
                    Effect::ClearQuery => panel
                        .query
                        .update(cx, |query, cx| query.replace_all("", window, cx)),
                    Effect::Warp(x, y) => vp.warp(x, y)?,
                    Effect::Click { button, at } => {
                        vp.warp(at.0, at.1)?;
                        vp.click(button)?;
                    }
                    Effect::Scroll { horizontal, amount } => {
                        // Dropping the previous receiver cancels a scan of outdated positions.
                        scan = None;
                        let axis = if horizontal {
                            Axis::HorizontalScroll
                        } else {
                            Axis::VerticalScroll
                        };
                        vp.warp(win_center.0, win_center.1)?;
                        wheel = Some((axis, amount, first_scroll));
                    }
                    Effect::ArmGrace => {
                        grace = Some(
                            cx.background_executor()
                                .timer(Duration::from_millis(GRACE_MS)),
                        );
                    }
                    Effect::Refetch => {
                        // Allow smooth scrolling to settle before reading element bounds.
                        let delay = cx.background_executor().timer(SCROLL_SETTLE);
                        let sender = &refetch;
                        scan = Some(Box::pin(async move {
                            delay.await;
                            rescan(sender).await
                        }));
                    }
                    Effect::Finish(outcome) => return Ok(Some(panel.outcome(outcome))),
                }
            }
            Ok(None)
        })?;
        match result {
            Ok(None) => {
                if let Some((axis, amount, first_scroll)) = wheel {
                    // Firefox can drop the first wheel event while processing pointer enter.
                    if first_scroll {
                        cx.background_executor()
                            .timer(Duration::from_millis(20))
                            .await;
                    }
                    if let Err(error) = vp.scroll(axis, amount) {
                        break Err(error);
                    }
                }
            }
            Ok(Some(outcome)) => break Ok(outcome),
            Err(error) => break Err(error),
        }
    };
    close_overlay(cx, window)?;
    result
}

async fn wait_for<F: std::future::Future + Unpin>(task: &mut Option<F>) -> F::Output {
    match task {
        Some(task) => task.await,
        None => std::future::pending().await,
    }
}

async fn rescan(refetch: &mpsc::Sender<super::HintsReply>) -> Vec<Hint> {
    let (reply, receive) = oneshot::channel();
    if refetch.send(reply).await.is_err() {
        return Vec::new();
    }
    receive.await.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, center: (i32, i32), text: &str) -> Item {
        Item {
            label: label.into(),
            center,
            text: text.into(),
        }
    }

    /// Three targets with single-char labels, priority order.
    fn core() -> PanelCore {
        PanelCore::new(vec![
            item("s", (10, 10), "Save document Button"),
            item("a", (20, 20), "Settings Button"),
            item("d", (30, 30), "Close Tab Button"),
        ])
    }

    #[test]
    fn panel_shortcuts_leave_editing_to_input() {
        for (key, expected) in [
            ("enter", PanelKey::Return { ctrl: false }),
            ("ctrl-enter", PanelKey::Return { ctrl: true }),
            ("escape", PanelKey::Escape),
            ("up", PanelKey::Up),
            ("down", PanelKey::Down),
            ("ctrl-shift-h", PanelKey::ScrollLeft),
            ("ctrl-shift-l", PanelKey::ScrollRight),
            ("ctrl-shift-j", PanelKey::ScrollDown),
            ("ctrl-shift-k", PanelKey::ScrollUp),
            ("ctrl-j", PanelKey::Other),
            ("ctrl-a", PanelKey::Other),
            ("ctrl-z", PanelKey::Other),
            ("left", PanelKey::Other),
            ("backspace", PanelKey::Other),
        ] {
            assert_eq!(Panel::shortcut(&Keystroke::parse(key).unwrap()), expected);
        }
    }

    #[test]
    fn empty_query_selects_first_by_priority() {
        let core = core();
        assert_eq!(core.selected(), Some(0));
        assert_eq!(core.results.row_count(), 3);
    }

    #[test]
    fn typed_out_label_engages_hint_match() {
        let mut core = core();
        // "a" fuzzy-matches several items but types out label "a" exactly.
        core.on_event(Event::Query("a".into()));
        assert_eq!(core.hint_match, Some(1));
        assert_eq!(core.selected(), Some(1));
        assert_eq!(core.results.row(1), Row::Item(1));
    }

    #[test]
    fn label_prefix_lists_hints_without_engaging_the_match() {
        let mut core = PanelCore::new(vec![
            item("sa", (10, 10), "Save document Button"),
            item("sd", (20, 20), "Settings Button"),
            item("fa", (30, 30), "Close Tab Button"),
        ]);
        core.on_event(Event::Query("s".into()));
        // Both "sa" and "sd" are reachable hints: own section, above fuzzy.
        assert_eq!(core.results.row(1), Row::Item(0));
        assert_eq!(core.results.row(2), Row::Item(1));
        assert_eq!(core.hint_match, None, "shortcode not typed out yet");
        // The cursor still selects the first listed hint (green outline).
        assert_eq!(core.selected(), Some(0));
        // Typing the label out engages the hint (cyan chip).
        core.on_event(Event::Query("sd".into()));
        assert_eq!(core.hint_match, Some(1));
        assert_eq!(core.selected(), Some(1));
    }

    #[test]
    fn fuzzy_ranks_when_no_hint_matches() {
        let mut core = core();
        core.on_event(Event::Query("sett".into()));
        assert_eq!(core.results.row(0), Row::Item(1));
        assert_eq!(core.selected(), Some(1), "Settings should rank first");
    }

    #[test]
    fn arrows_move_cursor_and_override_hint_match() {
        let mut core = core();
        core.on_event(Event::Query("a".into()));
        assert_eq!(core.selected(), Some(1)); // hint match
        let fx = core.on_event(Event::Key(PanelKey::Down));
        assert_eq!(fx, vec![Effect::Redraw]);
        // Cursor moved past the one-entry hint section into the fuzzy list.
        assert_eq!(core.hint_match, None);
        assert_eq!(core.results.row(2), Row::Header("matches"));
        assert_eq!(core.results.row(3), Row::Item(core.selected().unwrap()));
    }

    #[test]
    fn return_clicks_and_arms_grace() {
        let mut core = core();
        let fx = core.on_event(Event::Key(PanelKey::Return { ctrl: false }));
        assert_eq!(
            fx,
            vec![
                Effect::Click {
                    button: BTN_LEFT,
                    at: (10, 10)
                },
                Effect::ArmGrace,
                Effect::Redraw,
            ]
        );
        // Grace expiry finishes as a single click.
        let fx = core.on_event(Event::GraceElapsed);
        assert_eq!(
            fx,
            vec![Effect::Finish(CoreOutcome::Clicked {
                index: 0,
                at: (10, 10),
                double: false
            })]
        );
    }

    #[test]
    fn second_return_in_grace_double_clicks() {
        let mut core = core();
        core.on_event(Event::Key(PanelKey::Return { ctrl: false }));
        let fx = core.on_event(Event::Key(PanelKey::Return { ctrl: false }));
        assert_eq!(
            fx,
            vec![
                Effect::Click {
                    button: BTN_LEFT,
                    at: (10, 10)
                },
                Effect::Finish(CoreOutcome::Clicked {
                    index: 0,
                    at: (10, 10),
                    double: true
                }),
            ]
        );
    }

    #[test]
    fn grace_ignores_other_input_and_stale_timer_is_noop() {
        let mut graced = core();
        graced.on_event(Event::Key(PanelKey::Return { ctrl: false }));
        assert_eq!(graced.on_event(Event::Key(PanelKey::Down)), vec![]);
        assert_eq!(graced.on_event(Event::Query("x".into())), vec![]);
        // A stale GraceElapsed when no grace is pending does nothing.
        let mut idle = core();
        assert_eq!(idle.on_event(Event::GraceElapsed), vec![]);
    }

    #[test]
    fn ctrl_return_right_clicks_and_finishes() {
        let mut core = core();
        let fx = core.on_event(Event::Key(PanelKey::Return { ctrl: true }));
        assert_eq!(
            fx,
            vec![
                Effect::Click {
                    button: BTN_RIGHT,
                    at: (10, 10)
                },
                Effect::Finish(CoreOutcome::RightClicked {
                    index: 0,
                    at: (10, 10)
                }),
            ]
        );
    }

    #[test]
    fn ctrl_tap_warps_without_finishing() {
        let mut core = core();
        assert_eq!(core.on_event(Event::Key(PanelKey::CtrlPressed)), vec![]);
        let fx = core.on_event(Event::Key(PanelKey::CtrlReleased));
        assert_eq!(fx, vec![Effect::Warp(10, 10)]);
        // Panel still open; dismissing reports the warp.
        let fx = core.on_event(Event::Key(PanelKey::Escape));
        assert_eq!(
            fx,
            vec![Effect::Finish(CoreOutcome::Dismissed {
                scrolls: 0,
                warped: true
            })]
        );
    }

    #[test]
    fn ctrl_chord_does_not_warp() {
        let mut core = core();
        core.on_event(Event::Key(PanelKey::CtrlPressed));
        core.on_event(Event::Key(PanelKey::Down)); // Ctrl+N
        let fx = core.on_event(Event::Key(PanelKey::CtrlReleased));
        assert!(
            !fx.iter().any(|e| matches!(e, Effect::Warp(..))),
            "a Ctrl chord must not count as a tap"
        );
    }

    #[test]
    fn scroll_keys_emit_scrolls_and_are_counted() {
        let mut core = core();
        // The first scroll also clears the now-invalid hints (Redraw).
        let fx = core.on_event(Event::Key(PanelKey::ScrollDown));
        assert_eq!(
            fx,
            vec![
                Effect::Scroll {
                    horizontal: false,
                    amount: 1
                },
                Effect::Redraw,
            ]
        );
        let fx = core.on_event(Event::Key(PanelKey::ScrollLeft));
        assert_eq!(
            fx,
            vec![Effect::Scroll {
                horizontal: true,
                amount: -1
            }]
        );
        let fx = core.on_event(Event::Key(PanelKey::Escape));
        assert_eq!(
            fx,
            vec![Effect::Finish(CoreOutcome::Dismissed {
                scrolls: 2,
                warped: false
            })]
        );
    }

    #[test]
    fn scrolling_invalidates_hints_until_rescan() {
        let mut core = core();
        core.on_event(Event::Key(PanelKey::ScrollDown));
        // Stale: nothing listed, nothing selectable, typing changes nothing.
        assert!(core.stale);
        assert_eq!(core.results.row_count(), 0);
        assert_eq!(core.selected(), None);
        core.on_event(Event::Query("a".into()));
        assert_eq!(core.selected(), None, "stale items must not be matchable");
        assert_eq!(
            core.on_event(Event::Key(PanelKey::Return { ctrl: false })),
            vec![]
        );
        let fx = core.on_event(Event::Key(PanelKey::ScrollReleased));
        assert_eq!(fx, vec![Effect::Redraw, Effect::Refetch]);
    }

    #[test]
    fn scrolling_during_a_scan_requests_fresh_positions_on_release() {
        let mut core = core();
        core.on_event(Event::Key(PanelKey::ScrollDown));
        core.on_event(Event::Key(PanelKey::ScrollReleased));
        assert!(core.refetching);
        assert!(core
            .on_event(Event::Key(PanelKey::ScrollReleased))
            .is_empty());
        core.on_event(Event::Key(PanelKey::ScrollUp));
        assert!(!core.refetching);
        assert_eq!(core.selected(), None);
        assert_eq!(
            core.on_event(Event::Key(PanelKey::ScrollReleased)),
            vec![Effect::Redraw, Effect::Refetch]
        );
        assert!(matches!(
            core.on_event(Event::Key(PanelKey::Escape)).as_slice(),
            [Effect::Finish(CoreOutcome::Dismissed { scrolls: 2, .. })]
        ));
    }

    #[test]
    fn new_hints_replace_stale_items_and_reapply_the_query() {
        let mut core = core();
        core.on_event(Event::Query("sett".into()));
        core.on_event(Event::Key(PanelKey::ScrollDown));
        core.on_event(Event::Key(PanelKey::ScrollReleased));
        // Fresh scan arrives (different positions, new element first).
        let fx = core.on_event(Event::NewHints(vec![
            item("s", (5, 500), "Better Settings Button"),
            item("a", (15, 515), "Save document Button"),
        ]));
        assert_eq!(fx, vec![Effect::Redraw]);
        assert!(!core.stale);
        // The standing query "sett" is reapplied to the new items.
        assert_eq!(core.selected(), Some(0));
        assert_eq!(core.items[0].center, (5, 500));
    }

    #[test]
    fn escape_clears_query_first_then_dismisses() {
        let mut core = core();
        core.on_event(Event::Query("xyz".into()));
        assert_eq!(
            core.on_event(Event::Key(PanelKey::Escape)),
            vec![Effect::ClearQuery]
        );
        // The entry round-trips the clear as an empty Query event.
        core.on_event(Event::Query(String::new()));
        assert_eq!(
            core.on_event(Event::Key(PanelKey::Escape)),
            vec![Effect::Finish(CoreOutcome::Dismissed {
                scrolls: 0,
                warped: false
            })]
        );
    }

    #[test]
    fn empty_panel_scrolls_but_never_clicks() {
        let mut core = PanelCore::new(Vec::new());
        assert_eq!(core.selected(), None);
        assert_eq!(
            core.on_event(Event::Key(PanelKey::Return { ctrl: false })),
            vec![]
        );
        let fx = core.on_event(Event::Key(PanelKey::ScrollDown));
        assert!(matches!(
            fx.as_slice(),
            [Effect::Scroll { .. }, Effect::Redraw]
        ));
    }

    // -- placement --

    #[test]
    fn placement_centers_without_chips() {
        let (x, y) = place_panel(
            (400.0, 300.0),
            (100.0, 50.0, 800.0, 600.0),
            (1920.0, 1080.0),
            &[],
        );
        assert_eq!(x, 100.0 + (800.0 - 400.0) / 2.0);
        assert_eq!(y, 50.0 + (600.0 - 300.0) / 2.0);
    }

    #[test]
    fn placement_avoids_chip_dense_center() {
        // Chips blanket the window's vertical middle; the panel must move off it.
        let chips: Vec<(f64, f64, f64, f64)> = (0..20)
            .map(|i| {
                (
                    120.0 + (i % 5) as f64 * 150.0,
                    250.0 + (i / 5) as f64 * 40.0,
                    40.0,
                    25.0,
                )
            })
            .collect();
        let window = (100.0, 50.0, 800.0, 600.0);
        let (x, y) = place_panel((400.0, 200.0), window, (1920.0, 1080.0), &chips);
        let panel = (x, y, 400.0, 200.0);
        let overlap: f64 = chips.iter().map(|c| overlap_area(panel, *c)).sum();
        assert_eq!(overlap, 0.0, "a zero-overlap slot exists and must win");
    }

    #[test]
    fn placement_falls_back_beside_dense_window() {
        // One chip blankets the whole window: no in-window slot is clean, so
        // the panel moves beside the window — right when there's room.
        let window = (100.0, 50.0, 800.0, 600.0);
        let chips = vec![window];
        let (x, y) = place_panel((400.0, 200.0), window, (1920.0, 1080.0), &chips);
        assert_eq!(x, 100.0 + 800.0 + MARGIN);
        assert_eq!(y, 50.0 + (600.0 - 200.0) / 2.0);

        // No room on the right: fall back to the left side.
        let window = (1112.0, 50.0, 800.0, 600.0);
        let chips = vec![window];
        let (x, _) = place_panel((400.0, 200.0), window, (1920.0, 1080.0), &chips);
        assert_eq!(x, 1112.0 - 400.0 - MARGIN);
    }

    #[test]
    fn placement_dense_fullscreen_window_stays_on_output() {
        // Window covers the output and is blanketed by chips: no side fits,
        // so the least-overlap in-window slot wins and stays on the output.
        let window = (0.0, 0.0, 1920.0, 1080.0);
        let chips = vec![window];
        let (x, y) = place_panel((400.0, 200.0), window, (1920.0, 1080.0), &chips);
        assert!(x >= MARGIN && x + 400.0 <= 1920.0 - MARGIN + 1e-9);
        assert!(y >= MARGIN && y + 200.0 <= 1080.0 - MARGIN + 1e-9);
    }

    #[test]
    fn placement_prefers_in_window_over_beside() {
        // A clean in-window slot exists: the side fallback must not win even
        // though it would also have zero overlap.
        let window = (100.0, 50.0, 800.0, 600.0);
        let chips = vec![(100.0, 50.0, 800.0, 200.0)]; // top third only
        let (x, y) = place_panel((400.0, 200.0), window, (1920.0, 1080.0), &chips);
        assert_eq!(
            x,
            100.0 + (800.0 - 400.0) / 2.0,
            "stays centered on the window"
        );
        let overlap = overlap_area((x, y, 400.0, 200.0), chips[0]);
        assert_eq!(overlap, 0.0);
    }

    #[test]
    fn placement_clamps_to_output() {
        // A window hanging off the output's left edge.
        let (x, y) = place_panel(
            (400.0, 300.0),
            (-300.0, -100.0, 500.0, 350.0),
            (1920.0, 1080.0),
            &[],
        );
        assert!(x >= MARGIN);
        assert!(y >= MARGIN);
        // And a tiny output: the panel still stays on it.
        let (x2, y2) = place_panel(
            (400.0, 300.0),
            (0.0, 0.0, 500.0, 350.0),
            (420.0, 320.0),
            &[],
        );
        assert!(x2 >= MARGIN && y2 >= MARGIN);
        assert!(x2 + 400.0 <= 420.0 - MARGIN + 1e-9);
        assert!(y2 + 300.0 <= 320.0 - MARGIN + 1e-9);
    }
}
