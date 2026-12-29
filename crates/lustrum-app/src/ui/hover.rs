use std::{rc::Rc, time::Duration};

use gpui_kit::{AnyTooltip, AnyView, App, Bounds, Context, Entity, Pixels, Point, Task, Window};

const DELAY: Duration = Duration::from_millis(300);

/// A view that draws many things itself, and explains the one that the pointer rests on.
pub trait Hoverable: Sized + 'static {
    /// Which of the things it is, until there is new data.
    type Target: Copy + PartialEq + 'static;

    fn hover(&mut self) -> &mut Hover<Self::Target>;
    fn target_at(&self, pointer: Point<Pixels>, window: &Window) -> Option<Self::Target>;

    fn point_at(&mut self, pointer: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let target = self.target_at(pointer, window);
        let hover = self.hover();
        hover.pointer = pointer;
        hover.is_pointing = true;
        hover.change_target(target, cx);
    }

    /// To be called before each frame, because what is below the pointer can change without it moving.
    fn look_again(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let hover = self.hover();
        let has_moved = std::mem::replace(&mut hover.bounds, bounds) != bounds;
        let is_stale = std::mem::take(&mut hover.is_stale) || has_moved;
        let pointer = hover.pointer;
        if hover.is_pointing && pointer != window.mouse_position() {
            // It moved while the view was hidden, which isn't told of that.
            hover.forget(cx);
        } else if hover.is_pointing && is_stale {
            let seen = window.content_mask().bounds.intersect(&bounds);
            let target = self.target_at(pointer, window).filter(|_| seen.contains(&pointer));
            self.hover().change_target(target, cx);
        }
    }
}

pub struct Hover<T> {
    target: Option<T>,
    pointer: Point<Pixels>,
    is_pointing: bool,
    bounds: Bounds<Pixels>,
    has_rested: bool,
    is_stale: bool,
    opening: Option<Task<()>>,
    text: Option<(T, AnyView)>,
}

impl<T> Hover<T> {
    pub fn new() -> Self {
        Self {
            target: None,
            pointer: Point::default(),
            is_pointing: false,
            bounds: Bounds::default(),
            has_rested: false,
            is_stale: false,
            opening: None,
            text: None,
        }
    }
}

impl<T: Copy + PartialEq + 'static> Hover<T> {
    pub fn target(&self) -> Option<T> {
        self.target
    }

    pub fn pointer(&self) -> Point<Pixels> {
        self.pointer
    }

    pub fn explained(&self) -> Option<T> {
        self.target.filter(|_| self.has_rested)
    }

    fn change_target<V: Hoverable<Target = T>>(&mut self, target: Option<T>, cx: &mut Context<V>) {
        if target.is_none() {
            self.close_text();
        }
        if target == self.target {
            return;
        }
        self.target = target;
        self.opening = None;
        cx.notify();
        if target.is_some() && !self.has_rested {
            self.opening = Some(cx.spawn(async move |view, cx| {
                cx.background_executor().timer(DELAY).await;
                view.update(cx, |view, cx| {
                    view.hover().has_rested = true;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// Until the pointer moves again.
    pub fn forget<V: Hoverable<Target = T>>(&mut self, cx: &mut Context<V>) {
        self.change_target(None, cx);
        self.is_pointing = false;
    }

    /// Until the pointer is on something else.
    pub fn close_text(&mut self) {
        self.has_rested = false;
        self.opening = None;
        self.text = None;
    }

    /// `target` is what the same thing is in the new data.
    pub fn renew(&mut self, target: Option<T>) {
        self.target = target;
        self.renew_text();
        self.is_stale = true;
    }

    pub fn renew_text(&mut self) {
        self.text = None;
    }

    #[cfg(test)]
    pub fn shown(&self) -> Option<T> {
        self.text.as_ref().map(|(target, _)| *target)
    }
}

pub fn text_about<V: Hoverable>(
    view: &Entity<V>,
    target: Option<V::Target>,
    window: &mut Window,
    cx: &mut App,
    make: impl FnOnce(V::Target, &mut Window, &mut App) -> Option<AnyView>,
) -> Option<AnyView> {
    let kept = view.update(cx, |view, _| {
        let text = &mut view.hover().text;
        text.take_if(|(about, _)| Some(*about) != target);
        text.clone()
    });
    if let Some((_, text)) = kept {
        return Some(text);
    }
    let target = target?;
    let text = make(target, window, cx)?;
    view.update(cx, |view, _| view.hover().text = Some((target, text.clone())));
    Some(text)
}

pub fn show_text(text: AnyView, pointer: Point<Pixels>, window: &mut Window) {
    window.set_tooltip(AnyTooltip {
        view: text,
        mouse_position: pointer,
        check_visible_and_update: Rc::new(|_, _, _| true),
    });
}
