//! The studio's `SheetDockContext` (components/ui/sheet.tsx + modern-ui-shell.tsx):
//! `contained` sheets (Insert Row, Add Column, …) are portalled into a dock column
//! next to the content card — a `mt-10 rounded-lg border bg-background` card with a
//! resize gutter, like the AI panel — instead of floating over the tab.
//!
//! A view with an open contained sheet calls [`sync`] from its `render`; the dock then
//! hosts a small [`DockedSheet`] view that renders the sheet from the owner's state
//! (re-rendering whenever the owner notifies). The studio shell draws [`current`].

use gpui::{div, prelude::*, AnyElement, AnyView, App, AppContext, Context, EntityId, Global, Subscription, WeakEntity, Window};
use std::collections::HashSet;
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
    /// Owners whose sheet is open. Used to let a newly opened sheet take the
    /// single dock without letting two open views steal it from each other on
    /// every render.
    open: HashSet<EntityId>,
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
    let (owned, taken, cur_w, was_open) = cx
        .try_global::<SheetDock>()
        .map(|d| (d.owner == Some(me), d.owner.is_some_and(|o| o != me), d.width, d.open.contains(&me)))
        .unwrap_or((false, false, 0., false));
    // One dock (like the original's single portal target). A sheet that has
    // just opened takes over from an unrelated one; an already-open sheet does
    // not steal it back on every render, but does take over once the dock is
    // free again (e.g. the previous owner closed).
    if open && !owned && (!was_open || !taken) {
        let owner = cx.entity().downgrade();
        let render: RenderFn<V> = Rc::new(render);
        cx.defer(move |cx| {
            let Some(strong) = owner.upgrade() else { return };
            let view = cx.new(|cx| {
                let observe = cx.observe(&strong, |_, _, cx| cx.notify());
                DockedSheet { owner: owner.clone(), render, _observe: Some(observe) }
            });
            let mut open = cx.try_global::<SheetDock>().map(|d| d.open.clone()).unwrap_or_default();
            open.insert(me);
            cx.set_global(SheetDock { owner: Some(me), view: Some(view.into()), width, open });
            cx.refresh_windows();
        });
    } else if open && owned && (cur_w - width).abs() > 0.5 {
        cx.defer(move |cx| {
            if let Some(d) = cx.try_global::<SheetDock>() {
                if d.owner == Some(me) {
                    let (view, open) = (d.view.clone(), d.open.clone());
                    cx.set_global(SheetDock { owner: Some(me), view, width, open });
                    cx.refresh_windows();
                }
            }
        });
    } else if open {
        // Keep our open state known so we do not fight the current owner.
        cx.defer(move |cx| {
            let state = cx.try_global::<SheetDock>().map(|d| (d.owner, d.view.clone(), d.width, d.open.clone()));
            if let Some((owner, view, width, mut open)) = state {
                open.insert(me);
                cx.set_global(SheetDock { owner, view, width, open });
            }
        });
    } else if !open && (owned || was_open) {
        cx.defer(move |cx| {
            let state = cx.try_global::<SheetDock>().map(|d| (d.owner, d.view.clone(), d.width, d.open.clone()));
            let Some((owner, view, width, mut open)) = state else { return };
            open.remove(&me);
            if owner == Some(me) {
                cx.set_global(SheetDock { owner: None, view: None, width: 0., open });
                cx.refresh_windows();
            } else {
                cx.set_global(SheetDock { owner, view, width, open });
            }
        });
    } else if taken {
        // Nothing to do: another view owns the dock and we are not open.
    }
}
