use anyhow::Result;
use gpui::{
    div, prelude::*, px, rgb, App, AsyncApp, AvailableSpace, Context, Div, FocusHandle, FontWeight,
    HighlightStyle, KeyDownEvent, Size, StyledText, Window,
};
use gpui_component::ActiveTheme;
use tokio::sync::oneshot;

use crate::{compositor::WindowGeometry, hints::Hint};

use super::{close_overlay, open_overlay, overlap_area};

pub(super) type Rect = (f64, f64, f64, f64);

pub(super) struct HintLayer {
    pub hints: Vec<Hint>,
    scale: f64,
    pub(super) output: (f64, f64),
}

impl HintLayer {
    pub fn new(geom: &WindowGeometry, hints: Vec<Hint>) -> Self {
        Self {
            hints,
            scale: geom.scale,
            output: (
                f64::from(geom.output_logical_size.0),
                f64::from(geom.output_logical_size.1),
            ),
        }
    }

    fn chip_box(&self, hint: &Hint, chip: Div, window: &mut Window, cx: &mut App) -> Rect {
        let size = chip.into_any_element().layout_as_root(
            Size {
                width: AvailableSpace::MaxContent,
                height: AvailableSpace::MaxContent,
            },
            window,
            cx,
        );
        (
            f64::from(hint.rect.x) / self.scale,
            f64::from(hint.rect.y) / self.scale,
            f64::from(f32::from(size.width)),
            f64::from(f32::from(size.height)),
        )
    }

    pub fn chip_boxes(&self, window: &mut Window, cx: &mut App) -> Vec<Rect> {
        self.hints
            .iter()
            .map(|hint| self.chip_box(hint, chip(&hint.label, 0, false, cx), window, cx))
            .collect()
    }

    pub fn render(
        &self,
        prefix: &str,
        selected: Option<usize>,
        matched: Option<usize>,
        avoid: Option<Rect>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let mut placed: Vec<_> = avoid.into_iter().collect();
        let mut layer = div().absolute().top_0().left_0().size_full();

        for (index, hint) in self.hints.iter().enumerate() {
            if !hint.label.starts_with(prefix) {
                continue;
            }

            let is_match = matched == Some(index);
            let (x, y, width, height) = self.chip_box(
                hint,
                chip(&hint.label, prefix.len(), is_match, cx),
                window,
                cx,
            );
            let max_x = (self.output.0 - width).max(0.);
            let max_y = (self.output.1 - height).max(0.);
            let left = x.clamp(0., max_x);
            let right = (x + f64::from(hint.rect.w) / self.scale - width).clamp(0., max_x);
            let mut top = y.clamp(0., max_y);
            let mut chosen = left;
            'place: for _ in 0..16 {
                for x in [left, right] {
                    if !placed
                        .iter()
                        .any(|&other| overlap_area((x, top, width, height), other) > 0.)
                    {
                        chosen = x;
                        break 'place;
                    }
                }
                top = (top + height).min(max_y);
            }

            placed.push((chosen, top, width, height));
            layer = layer.child(
                chip(&hint.label, prefix.len(), is_match, cx)
                    .absolute()
                    .left(px(chosen as f32))
                    .top(px(top as f32))
                    .w(px(width as f32))
                    .h(px(height as f32)),
            );
        }

        if let Some(hint) = selected.and_then(|index| self.hints.get(index)) {
            let r = &hint.rect;
            layer = layer.child(
                at((
                    f64::from(r.x) / self.scale,
                    f64::from(r.y) / self.scale,
                    f64::from(r.w) / self.scale,
                    f64::from(r.h) / self.scale,
                ))
                .border_2()
                .border_color(rgb(0x38d96e)),
            );
        }
        layer
    }
}

fn chip(label: &str, prefix_len: usize, matched: bool, cx: &App) -> Div {
    let mut text = StyledText::new(label.to_owned());
    if prefix_len != 0 {
        text = text.with_highlights([(
            0..prefix_len,
            HighlightStyle {
                fade_out: Some(0.6),
                ..Default::default()
            },
        )]);
    }

    div()
        .flex()
        .justify_center()
        .items_center()
        .px(px(3.))
        .py(px(1.))
        .font_family(cx.theme().mono_font_family.clone())
        .font_weight(FontWeight::BOLD)
        .text_size(px(11.))
        .line_height(px(13.))
        .text_color(rgb(0x101010))
        .whitespace_nowrap()
        .border_1()
        .border_color(rgb(0x101010))
        .rounded(px(4.))
        .bg(rgb(if matched { 0x00e6ff } else { 0xffc800 }))
        .child(text)
}

pub(super) fn at((x, y, width, height): Rect) -> Div {
    div()
        .absolute()
        .left(px(x as f32))
        .top(px(y as f32))
        .w(px(width as f32))
        .h(px(height as f32))
}

struct Gesture {
    layer: HintLayer,
    typed: String,
    focus: FocusHandle,
    done: Option<oneshot::Sender<Option<Hint>>>,
}

impl Gesture {
    fn finish(&mut self, hint: Option<Hint>) {
        if let Some(done) = self.done.take() {
            let _ = done.send(hint);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        match event.keystroke.key.as_str() {
            "escape" => self.finish(None),
            "backspace" => {
                self.typed.pop();
                cx.notify();
            }
            key => {
                let Some(ch) = key
                    .chars()
                    .next()
                    .filter(|c| key.len() == 1 && c.is_ascii_alphanumeric())
                else {
                    return;
                };
                self.typed.push(ch.to_ascii_lowercase());
                let mut matches = self
                    .layer
                    .hints
                    .iter()
                    .filter(|hint| hint.label.starts_with(&self.typed));
                match (matches.next(), matches.next()) {
                    (Some(hint), None) => self.finish(Some(hint.clone())),
                    (None, _) => {
                        self.typed.pop();
                    }
                    _ => cx.notify(),
                }
            }
        }
    }
}

impl Render for Gesture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(self.layer.render(&self.typed, None, None, None, window, cx))
    }
}

pub async fn select(
    cx: &mut AsyncApp,
    geom: &WindowGeometry,
    hints: Vec<Hint>,
) -> Result<Option<Hint>> {
    let (done, selected) = oneshot::channel();
    let layer = HintLayer::new(geom, hints);
    let window = open_overlay(cx, geom, "peck-hints", move |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Gesture {
                layer,
                typed: String::new(),
                focus,
                done: Some(done),
            }
        })
    })
    .await?;
    match selected.await {
        Ok(hint) => {
            close_overlay(cx, window)?;
            Ok(hint)
        }
        Err(_) => Ok(None),
    }
}
