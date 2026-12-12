//! Where a HINT's label for a top-bar item stands.
//!
//! The key that starts a HINT from the prefix also ends the prefix, and the prefix's strip leaves the top bar with
//! it: the items after the strip move, in a layout that runs with the next frame. A position read when the labels
//! are built is the one the item had before that layout, so the labels of the top bar are placed a second time once
//! that frame is drawn.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::graphene;
use gtk4::prelude::*;

/// Moves each label to its item's left edge in `overlay` again after the next frame is drawn, once. A label taken
/// out of the overlay by then (its HINT ended) is left alone.
pub(crate) fn place_again_once_laid_out(overlay: &gtk4::Overlay, labels: Vec<(gtk4::Label, gtk4::Widget)>) {
    if labels.is_empty() {
        return;
    }
    let Some(clock) = overlay.frame_clock() else { return };
    let overlay = overlay.downgrade();
    // Held weakly: a HINT that ends before the frame comes (a window unmapped meanwhile paints none) frees its labels.
    let labels: Vec<_> = labels
        .iter()
        .map(|(label, widget)| (label.downgrade(), widget.downgrade()))
        .collect();
    let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
    let held = handler.clone();
    let id = clock.connect_after_paint(move |clock| {
        if let Some(id) = held.borrow_mut().take() {
            clock.disconnect(id);
        }
        let Some(overlay) = overlay.upgrade() else { return };
        for (label, widget) in &labels {
            let (Some(label), Some(widget)) = (label.upgrade(), widget.upgrade()) else {
                continue;
            };
            if label.parent().is_none() {
                continue;
            }
            if let Some(point) = widget.compute_point(&overlay, &graphene::Point::new(0.0, 0.0)) {
                let x = point.x().max(0.0).round() as i32;
                if label.margin_start() != x {
                    label.set_margin_start(x);
                }
            }
        }
    });
    *handler.borrow_mut() = Some(id);
    clock.request_phase(gtk4::gdk::FrameClockPhase::AFTER_PAINT);
}
