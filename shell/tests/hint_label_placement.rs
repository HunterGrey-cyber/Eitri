//! A HINT's label for a top-bar item stands on its item when the prefix strip left the bar in the same turn.
//!
//! **What this holds.** `prefix f` starts a HINT and ends the prefix. The strip that showed the prefix's keys is
//! hidden then, the project name after it moves left, and that layout runs with the next frame; the labels are built
//! before it, from positions the items no longer have. `hint_place::place_again_once_laid_out` (compiled in from
//! `src/` below) moves a top-bar label to its item once that frame is drawn. This builds a bar shaped like the
//! product's (a wide strip, then the name), hides the strip, places a label from the position read at once, as the
//! coordinator does, and reads where the label is after the frame.
//!
//! Needs a display, and never the real desktop: it starts its own `Xvfb` (`support/own_x_server.rs`), pointed to
//! before GTK initialises, with any inherited `WAYLAND_DISPLAY`/`DISPLAY` dropped --
//!
//!     cargo test -p shell --test hint_label_placement -- --ignored
//!
//! A plain `main` (`harness = false`), because GTK must own the main thread.

use gtk4::graphene;
use gtk4::prelude::*;

#[path = "support/own_x_server.rs"]
mod own_x_server;

#[allow(dead_code)]
#[path = "support/frame_turns.rs"]
mod frame_turns;

#[path = "../src/hint_place.rs"]
mod hint_place;

/// The strip's width while the prefix is up: what the name moves left by when it goes.
const STRIP_WIDTH: i32 = 600;

fn left_edge(widget: &impl IsA<gtk4::Widget>, overlay: &gtk4::Overlay) -> Result<i32, String> {
    let point = widget
        .compute_point(overlay, &graphene::Point::new(0.0, 0.0))
        .ok_or("the widget has no position in the overlay")?;
    Ok(point.x().round() as i32)
}

/// `(where the name stood with the strip up, where it stands without it, the label's left edge after the frame)`.
fn placed() -> Result<(i32, i32, i32), String> {
    let app = gtk4::Application::builder()
        .application_id("cn.huntergrey.eitri.test.hintlabel")
        .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk4::gio::Cancellable>)
        .map_err(|e| e.to_string())?;
    let window = gtk4::ApplicationWindow::new(&app);
    window.set_default_size(1000, 300);

    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let strip = gtk4::Label::new(Some("prefix keys"));
    strip.set_size_request(STRIP_WIDTH, -1);
    let name = gtk4::Label::new(Some("project"));
    bar.append(&strip);
    bar.append(&name);
    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.append(&bar);
    let body = gtk4::Label::new(Some("pane"));
    body.set_vexpand(true);
    column.append(&body);
    let overlay = gtk4::Overlay::new();
    overlay.set_child(Some(&column));
    window.set_child(Some(&overlay));
    window.present();
    frame_turns::settle();

    // The key that starts the HINT ends the prefix: the strip goes, and the labels are built in the same turn.
    strip.set_visible(false);
    let before = left_edge(&name, &overlay)?;
    let label = gtk4::Label::new(Some("a"));
    label.set_can_target(false);
    label.set_halign(gtk4::Align::Start);
    label.set_valign(gtk4::Align::Start);
    label.set_margin_start(before.max(0));
    overlay.add_overlay(&label);
    hint_place::place_again_once_laid_out(&overlay, vec![(label.clone(), name.clone().upcast())]);
    frame_turns::settle();

    let after = left_edge(&name, &overlay)?;
    let at = left_edge(&label, &overlay)?;
    window.destroy();
    frame_turns::settle();
    Ok((before, after, at))
}

fn main() {
    // Mirrors `#[ignore]` under a plain `main`: `cargo test --workspace` needs no display.
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == "--ignored" || a == "--include-ignored") {
        println!("hint_label_placement: ignored (drives real GTK on a display); run with `-- --ignored`");
        return;
    }
    // Its own Xvfb, GTK initialised on it and checked to be on it -- never an inherited display.
    let server = own_x_server::init_gtk("hint_label_placement", "1024x768x24");
    match placed() {
        // The case is only the one in question if the name really moved after its position was read.
        Ok((before, after, _)) if before - after < STRIP_WIDTH / 2 => {
            eprintln!("hint_label_placement: FAILED: the name did not move with the strip ({before} -> {after})");
            server.exit(1);
        }
        Ok((before, after, at)) if at == after => {
            println!("hint_label_placement: ok (name {before} -> {after}, label at {at})");
        }
        Ok((before, after, at)) => {
            eprintln!("hint_label_placement: FAILED: the label is at {at}, its item at {after} (it stood at {before})");
            server.exit(1);
        }
        Err(e) => {
            eprintln!("hint_label_placement: FAILED: {e}");
            server.exit(1);
        }
    }
}
