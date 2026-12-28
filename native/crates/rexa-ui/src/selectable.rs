//! Styled text that can be selected with the mouse and copied (Cmd+C).
//!
//! `gpui_base::SelectableText` only takes plain text; this is the same element
//! over a `StyledText`, so highlight runs (bold, inline code, SQL colouring)
//! survive. Each run joins the window-wide text selection drawn by
//! `gpui_base::Root`, so a drag can span several runs and copy them together.

use std::ops::Range;

use gpui::{
    App, BorderStyle, Bounds, Corners, Edges, Element, ElementId, GlobalElementId, HighlightStyle,
    Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, PaintQuad, Pixels,
    SharedString, StyledText, Window, transparent_black,
};
use gpui_base::{TextSelectionHandle, TextSelectionRegistration, TextSelectionRun};

pub struct SelectableStyledText {
    id: ElementId,
    text: SharedString,
    styled: StyledText,
    order: u64,
}

impl SelectableStyledText {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self { id: id.into(), styled: StyledText::new(text.clone()), text, order: 0 }
    }

    pub fn highlights(mut self, highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>) -> Self {
        self.styled = StyledText::new(self.text.clone()).with_highlights(highlights);
        self
    }

    /// Shape runs with the same font overrides as an interactive StyledText.
    pub fn font_family_overrides(mut self, overrides: impl IntoIterator<Item = (Range<usize>, SharedString)>) -> Self {
        self.styled = self.styled.with_font_family_overrides(overrides);
        self
    }

    /// Shared with decorations that need the final positions of the wrapped glyphs.
    pub fn layout(&self) -> &gpui::TextLayout {
        self.styled.layout()
    }

    /// Reading order among runs, so a drag across several copies them in order.
    pub fn document_order(mut self, order: u64) -> Self {
        self.order = order;
        self
    }
}

impl IntoElement for SelectableStyledText {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for SelectableStyledText {
    type RequestLayoutState = TextSelectionHandle;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, TextSelectionHandle) {
        let id = global_id.expect("SelectableStyledText has an id");
        // The state is an `Option` so the handle can be built with `cx` outside the closure.
        let kept = window.with_element_state(id, |kept: Option<Option<TextSelectionHandle>>, _| {
            let kept = kept.flatten();
            (kept.clone(), kept)
        });
        let handle = kept.unwrap_or_else(|| TextSelectionHandle::new(self.text.clone(), cx));
        window.with_element_state(id, |_: Option<Option<TextSelectionHandle>>, _| ((), Some(handle.clone())));
        handle.set_fallback_copy_text(self.text.to_string(), cx);
        let (layout_id, ()) = self.styled.request_layout(global_id, inspector_id, window, cx);
        (layout_id, handle)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut TextSelectionHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        self.styled.prepaint(global_id, inspector_id, bounds, &mut (), window, cx);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let registration = TextSelectionRegistration::new(hitbox.clone(), bounds)
            .with_document_order(self.order)
            .with_text_bounds(vec![bounds])
            .with_rendered_element(handle, window, cx);
        handle.register(registration, window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut TextSelectionHandle,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.set_cursor_style(gpui::CursorStyle::IBeam, hitbox);
        let layout = self.styled.layout().clone();
        let projection = handle.update_runs(
            &[TextSelectionRun::new(self.text.clone(), layout.clone(), bounds).with_document_order(self.order)],
            cx,
        );
        let color = gpui_base::Theme::global(cx).tokens.colors.selection;
        for range in projection.ranges().iter().flatten().cloned() {
            paint_selection(&layout, range, color, window);
        }
        self.styled.paint(global_id, inspector_id, bounds, &mut (), &mut (), window, cx);
    }
}

fn paint_selection(layout: &gpui::TextLayout, range: Range<usize>, color: Hsla, window: &mut Window) {
    let (Some(start), Some(end)) = (layout.position_for_index(range.start), layout.position_for_index(range.end)) else {
        return;
    };
    let bounds = layout.bounds();
    let line = layout.line_height();
    let mut quads = Vec::new();
    if start.y == end.y {
        quads.push(Bounds::from_corners(start, gpui::point(end.x, end.y + line)));
    } else {
        quads.push(Bounds::from_corners(start, gpui::point(bounds.right(), start.y + line)));
        if end.y > start.y + line {
            quads.push(Bounds::from_corners(gpui::point(bounds.left(), start.y + line), gpui::point(bounds.right(), end.y)));
        }
        quads.push(Bounds::from_corners(gpui::point(bounds.left(), end.y), gpui::point(end.x, end.y + line)));
    }
    for b in quads {
        window.paint_quad(PaintQuad {
            bounds: b,
            background: color.into(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
            border_color: transparent_black(),
            border_style: BorderStyle::default(),
        });
    }
}
