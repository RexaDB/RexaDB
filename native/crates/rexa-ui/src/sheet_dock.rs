//! The studio's `SheetDockContext` (components/ui/sheet.tsx + modern-ui-shell.tsx):
//! `contained` sheets (Insert Row, Add Column, …) are portalled into a dock column
//! next to the content card — a `mt-10 rounded-lg border bg-background` card with a
//! resize gutter, like the AI panel — instead of floating over the tab.
//!
//! A view with an open contained sheet calls [`sync`] from its `render`; the dock then
//! hosts a small [`DockedSheet`] view that renders the sheet from the owner's state
//! (re-rendering whenever the owner notifies). The studio shell draws [`current`].

use gpui::{div, prelude::*, AnyElement, AnyView, App, AppContext, Context, EntityId, Global, Subscription, WeakEntity, Window};
use std::rc::Rc;

type RenderFn<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>) -> Option<AnyElement>>;

/// Hosts an owner's sheet inside the dock.
pub struct DockedSheet<V: 'static> {
    owner: WeakEntity<V>,
    render: RenderFn<V>,
    _observe: Option<Subscription>,
}

impl<V: 'static> Render for DockedSheet<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let render = self.render.clone();
        let el = self.owner.update(cx, |v, cx| render(v, window, cx)).ok().flatten();
        if el.is_none() {
            // Owner closed (tab gone) or its sheet is shut: free the dock.
            cx.defer(|cx| clear(cx));
        }
        div().size_full().flex().flex_col().children(el)
    }
}

#[derive(Default)]
pub struct SheetDock {
    pub owner: Option<EntityId>,
    pub view: Option<AnyView>,
    pub width: f32,
}
impl Global for SheetDock {}

/// The docked sheet to draw (view, width), if any.
pub fn current(cx: &App) -> Option<(AnyView, f32)> {
    let d = cx.try_global::<SheetDock>()?;
    Some((d.view.clone()?, d.width))
}

/// Remove whatever sheet is docked (e.g. on tab switch).
pub fn clear(cx: &mut App) {
    if cx.try_global::<SheetDock>().is_some_and(|d| d.owner.is_some()) {
        cx.set_global(SheetDock::default());
        cx.refresh_windows();
    }
}

/// Call from the owner's `render`: docks the sheet while `open`, undocks it when closed.
/// `render` draws the sheet's contents (header, body, footer) from the owner's state.
pub fn sync<V: 'static>(cx: &mut Context<V>, open: bool, width: f32, render: impl Fn(&mut V, &mut Window, &mut Context<V>) -> Option<AnyElement> + 'static) {
    let me = cx.entity_id();
    let (owned, taken, cur_w) = cx
        .try_global::<SheetDock>()
        .map(|d| (d.owner == Some(me), d.owner.is_some_and(|o| o != me), d.width))
        .unwrap_or((false, false, 0.));
    // One dock (like the original's single portal target): first come, first served.
    if open && !owned && !taken {
        let owner = cx.entity().downgrade();
        let render: RenderFn<V> = Rc::new(render);
        cx.defer(move |cx| {
            let Some(strong) = owner.upgrade() else { return };
            let view = cx.new(|cx| {
                let observe = cx.observe(&strong, |_, _, cx| cx.notify());
                DockedSheet { owner: owner.clone(), render, _observe: Some(observe) }
            });
            cx.set_global(SheetDock { owner: Some(me), view: Some(view.into()), width });
            cx.refresh_windows();
        });
    } else if open && owned && (cur_w - width).abs() > 0.5 {
        cx.defer(move |cx| {
            if let Some(d) = cx.try_global::<SheetDock>() {
                if d.owner == Some(me) {
                    let view = d.view.clone();
                    cx.set_global(SheetDock { owner: Some(me), view, width });
                    cx.refresh_windows();
                }
            }
        });
    } else if !open && owned {
        cx.defer(move |cx| {
            if cx.try_global::<SheetDock>().is_some_and(|d| d.owner == Some(me)) {
                cx.set_global(SheetDock::default());
                cx.refresh_windows();
            }
        });
    }
}
