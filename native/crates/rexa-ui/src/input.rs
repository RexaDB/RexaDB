//! components/ui/input.tsx: h-8 rounded-lg border border-input bg-transparent
//! (dark: bg-input/30) px-2.5 py-1 text-sm, placeholder muted-foreground.
//! Text editing comes from gpui-component's `InputState`; this only supplies the chrome.

use crate::theme::with_alpha;
use crate::{ActiveTokens, Tw};
use gpui::{div, prelude::*, px, AnyElement, App, Entity, Focusable, Window};
use gpui_component::input::{Input, InputState};
use gpui_component::Sizable;

#[derive(IntoElement)]
pub struct TextInput {
    state: Entity<InputState>,
    height: f32,
    prefix: Option<AnyElement>,
    suffix: Option<AnyElement>,
    disabled: bool,
    xs: bool,
    center: bool,
    bg: Option<gpui::Hsla>,
}

impl TextInput {
    pub fn new(state: &Entity<InputState>) -> Self {
        Self { state: state.clone(), height: 32., prefix: None, suffix: None, disabled: false, xs: false, center: false, bg: None }
    }
    pub fn h(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
    pub fn prefix(mut self, el: impl IntoElement) -> Self {
        self.prefix = Some(el.into_any_element());
        self
    }
    pub fn suffix(mut self, el: impl IntoElement) -> Self {
        self.suffix = Some(el.into_any_element());
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }
    /// Fill override (e.g. `bg-secondary/30`).
    pub fn bg(mut self, c: gpui::Hsla) -> Self {
        self.bg = Some(c);
        self
    }
    /// `text-center`.
    pub fn center(mut self) -> Self {
        self.center = true;
        self
    }
    /// `text-xs` (12px) instead of the default `text-sm`.
    pub fn xs(mut self) -> Self {
        self.xs = true;
        self
    }
}

impl RenderOnce for TextInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.tokens().clone();
        let focused = self.state.read(cx).focus_handle(cx).is_focused(window);
        div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .min_w_0()
            .h(px(self.height))
            .px(px(10.))
            .tw_rounded_lg()
            .border_1()
            .border_color(if focused { if t.dark { t.border } else { t.ring } } else { t.input })
            .bg(if let Some(bg) = self.bg {
                bg
            } else if self.disabled {
                with_alpha(t.input, if t.dark { 0.8 } else { 0.5 })
            } else if t.dark {
                with_alpha(t.input, 0.3)
            } else {
                t.background
            })
            .map(|d| if self.xs { d.tw_text_xs() } else { d.tw_text_sm() })
            .when(self.disabled, |s| s.opacity(0.5))
            .children(self.prefix)
            .child(
                div().flex_1().min_w_0().mx(px(-crate::controls::INPUT_PX)).child(
                    Input::new(&self.state)
                        .appearance(false)
                        .disabled(self.disabled)
                        .with_size(if self.xs { gpui_component::Size::XSmall } else { gpui_component::Size::Medium })
                        .when(self.center, |i| i.text_center()),
                ),
            )
            .children(self.suffix)
    }
}
