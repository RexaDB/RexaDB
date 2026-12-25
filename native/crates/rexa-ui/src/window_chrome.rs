//! The parts of the window frame the app draws itself: the drag strip and, where
//! the OS adds no buttons, the old app's `<WindowControls>` (window-controls.tsx).

use crate::theme::veil;
use crate::{with_alpha, ActiveTokens, Tooltip, Tw};
use gpui::{
    div, prelude::*, px, svg, AnyElement, App, Decorations, Hsla, InteractiveElement, MouseButton, Stateful, Window,
    WindowControlArea,
};

/// Room on the left for the macOS traffic lights; other systems have none.
pub const LEADING_INSET: f32 = if cfg!(target_os = "macos") { 72. } else { 8. };

/// Makes an element move the window, and maximize it on double click.
pub trait DragRegion: InteractiveElement + Sized {
    fn window_drag_region(self) -> Self {
        // Windows moves the window itself wherever it is told the area is a title
        // bar; `start_window_move` covers macOS and Linux and does nothing there.
        self.window_control_area(WindowControlArea::Drag).on_mouse_down(MouseButton::Left, |e, window, _| {
            if e.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
    }
}

impl<E: InteractiveElement> DragRegion for E {}

/// Whether the app has to draw the window buttons. macOS has its traffic lights,
/// and most Linux desktops add their own title bar.
pub fn draws_controls(window: &Window) -> bool {
    cfg!(target_os = "windows") || (cfg!(target_os = "linux") && matches!(window.window_decorations(), Decorations::Client { .. }))
}

/// Minimize, maximize and close. Linux gets close only, like the old app.
pub fn window_controls(window: &Window, cx: &App) -> Option<AnyElement> {
    if !draws_controls(window) {
        return None;
    }
    let row = div().flex().flex_shrink_0().items_center().gap(px(2.));
    let close = control("Close", "ui/window-close.svg", 12., WindowControlArea::Close, cx);
    if cfg!(target_os = "linux") {
        return Some(row.child(close).into_any_element());
    }
    let (label, icon) = if window.is_maximized() { ("Restore", "ui/window-restore.svg") } else { ("Maximize", "ui/window-maximize.svg") };
    Some(
        row.child(control("Minimize", "ui/window-minimize.svg", 12., WindowControlArea::Min, cx))
            .child(control(label, icon, 14., WindowControlArea::Max, cx))
            .child(close)
            .into_any_element(),
    )
}

/// A bare top strip (`app-drag-region h-9 px-3`) for screens without a header.
pub fn title_strip(window: &Window, cx: &App) -> Stateful<gpui::Div> {
    div()
        .id("title-strip")
        .h_9()
        .w_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .px_3()
        .window_drag_region()
        .children(window_controls(window, cx))
}

/// size-6 rounded-md text-muted-foreground, hover:bg-muted or, for close, hover:bg-destructive.
fn control(label: &'static str, icon: &'static str, size: f32, area: WindowControlArea, cx: &App) -> impl IntoElement {
    let t = cx.tokens();
    let (hover_bg, hover_text): (Hsla, Hsla) = match area {
        WindowControlArea::Close => (t.destructive, gpui::white()),
        _ => (if t.dark { veil(0.06) } else { with_alpha(t.foreground, 0.08) }, t.foreground),
    };
    let button = div()
        .id(label)
        .group(label)
        .size_6()
        .flex()
        .items_center()
        .justify_center()
        .tw_rounded_md()
        .hover(move |s| s.bg(hover_bg))
        // Keeps the drag region underneath from claiming the click.
        .occlude()
        .child(svg().path(icon).size(px(size)).text_color(t.muted_foreground).group_hover(label, move |s| s.text_color(hover_text)));
    let button = if cfg!(target_os = "windows") {
        // Windows runs the button itself, which also gives Maximize its snap layouts.
        button.window_control_area(area)
    } else {
        button.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(move |_, window, _| match area {
            WindowControlArea::Min => window.minimize_window(),
            WindowControlArea::Max => window.zoom_window(),
            WindowControlArea::Close => window.remove_window(),
            WindowControlArea::Drag => {}
        })
    };
    Tooltip::studio(label).id(icon).child(button)
}
