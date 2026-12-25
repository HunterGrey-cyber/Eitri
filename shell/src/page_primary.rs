//! The primary selection (what a middle click pastes) against the pages the window shows.
//!
//! WebKitGTK puts whatever a page selects on the primary selection, also when a script selected it with nobody
//! touching the page (`WebEditorClient::updateGlobalSelection`), and has no setting for it. A page could so change what
//! the next middle click pastes into a terminal. Chromium and Firefox write it only for what the person selected.
//!
//! [`guard`] is put on every view of a page that is not Eitri's own chat. While none of these views had a key, a button
//! or a touch within [`PERSON_MS`], a selection a page wrote is taken back at once: the window's own last selection
//! returns, and where another program held it before, the primary selection is left empty, since that program's text is
//! gone by then and Eitri does not read other programs' selections to keep them.
//!
//! The chat page cannot be told from another page by what WebKit writes, and a key typed in the chat must not let another
//! page's script through, so an act there lends nothing: the chat page itself says what the person selected in it
//! ([`chat_selection_script`]), as it does for its copies.
//!
//! What stays open: for that moment after a key or a click in a page, any page's script counts as the person.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::gdk::{self, EventType, ModifierType};
use gtk4::glib;
use gtk4::prelude::*;

/// How long after a key, a button or a touch in a page its selection still counts as the person's: the page's process
/// answers the event later than the window gets it.
const PERSON_MS: u64 = 1_000;

/// How long a button may stay down with no further event and still select: a drag held still past the page's edge goes
/// on selecting while the page scrolls. Bounded, since a drag that leaves for another program never sends its release.
const HELD_MS: u64 = 20_000;

/// What the person does in a page that may select in it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    /// A key pressed, a held one's repeats too. A button already down stays down.
    Key,
    /// A button or a finger down, or moving while down.
    Hold,
    /// A button or a finger up.
    Release,
}

/// When the person last acted in one of the window's pages.
#[derive(Default)]
struct Person {
    last: Cell<Option<Instant>>,
    /// When a button or a finger that is still down last pressed or moved. Apart from `last`: a drag that left for another
    /// program never tells its release, and a key much later must not go on with it.
    held: Cell<Option<Instant>>,
}

impl Person {
    fn acts(&self, now: Instant, act: Act) {
        match act {
            Act::Key => {}
            Act::Hold => self.held.set(Some(now)),
            // A release belongs to the page only after its press there.
            Act::Release if self.held.take().is_none() => return,
            Act::Release => {}
        }
        self.last.set(Some(now));
    }

    fn selects(&self, now: Instant) -> bool {
        let within = |at: Option<Instant>, ms| {
            at.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(ms))
        };
        within(self.last.get(), PERSON_MS) || within(self.held.get(), HELD_MS)
    }
}

/// Tells the shell what the person selected in the chat page once the pointer or a key goes up, as the page's own copies
/// do (`copy_primary`, `agent_bridge::primary_copy`). A text over that message's limit is left out.
const CHAT_SELECTION_JS: &str = include_str!("chat_selection.js");

/// [`CHAT_SELECTION_JS`] for a chat page's content manager.
pub(crate) fn chat_selection_script() -> webkit6::UserScript {
    let max = eitri_core::agent_bridge::PRIMARY_COPY_MAX_BYTES.to_string();
    webkit6::UserScript::new(
        &CHAT_SELECTION_JS.replace("<= MAX_BYTES", &format!("<= {max}")),
        webkit6::UserContentInjectedFrames::TopFrame,
        webkit6::UserScriptInjectionTime::Start,
        &[],
        &[],
    )
}

/// The primary selection of the window's display, and what goes back on it.
struct Keeper {
    person: Person,
    /// The last selection made in this window that was not a page's own doing; `None` once another program has it.
    kept: RefCell<Option<gdk::ContentProvider>>,
    /// Set while the keeper itself writes, whose `changed` it hears too.
    writing: Cell<bool>,
}

thread_local! {
    static KEEPER: RefCell<Option<Rc<Keeper>>> = const { RefCell::new(None) };
}

/// Holds the script of the page in `view` off the primary selection. Call it after the view's other controllers are
/// added: GTK asks the newest first, and one that stops a key would hide it from this one.
pub(crate) fn guard(view: &impl IsA<gtk4::Widget>) {
    let keeper = keeper(view.as_ref());
    let watch = gtk4::EventControllerLegacy::new();
    watch.set_propagation_phase(gtk4::PropagationPhase::Capture);
    watch.connect_event(move |_, event| {
        if let Some(act) = act_of(event.event_type(), event.modifier_state()) {
            keeper.person.acts(Instant::now(), act);
        }
        glib::Propagation::Proceed
    });
    view.add_controller(watch);
}

/// What an event is to the page it is in. The pointer passing over the page is nothing, and so is a key going up: what a
/// key selects comes with its press.
fn act_of(kind: EventType, state: ModifierType) -> Option<Act> {
    match kind {
        EventType::KeyPress => Some(Act::Key),
        EventType::ButtonPress | EventType::TouchBegin | EventType::TouchUpdate => Some(Act::Hold),
        EventType::ButtonRelease | EventType::TouchEnd | EventType::TouchCancel => Some(Act::Release),
        EventType::MotionNotify if state.contains(ModifierType::BUTTON1_MASK) => Some(Act::Hold),
        _ => None,
    }
}

/// The window's one keeper, listening from the first page on.
fn keeper(widget: &gtk4::Widget) -> Rc<Keeper> {
    KEEPER.with_borrow_mut(|slot| {
        slot.get_or_insert_with(|| {
            let keeper = Rc::new(Keeper {
                person: Person::default(),
                kept: RefCell::new(None),
                writing: Cell::new(false),
            });
            let primary = widget.display().primary_clipboard();
            keeper.changed(&primary);
            let heard = keeper.clone();
            primary.connect_changed(move |primary| heard.changed(primary));
            keeper
        })
        .clone()
    })
}

impl Keeper {
    fn changed(&self, primary: &gdk::Clipboard) {
        if self.writing.get() {
            return;
        }
        let content = primary.content().filter(|_| primary.is_local());
        let by_page = content.as_ref().is_some_and(is_a_pages);
        if !by_page || self.person.selects(Instant::now()) {
            self.kept.replace(content);
            return;
        }
        let back = self.kept.borrow().clone();
        self.writing.set(true);
        if let Err(e) = primary.set_content(back.as_ref()) {
            eprintln!("[clipboard] could not take a page's own selection back: {e}");
        }
        self.writing.set(false);
    }
}

/// Whether WebKit made `content`: it always offers a union, a selection's with WebKit's own type in it and a link's or an
/// image's with a string or HTML (`Clipboard::write`, `ClipboardGtk4.cpp`). Eitri's own union (`host_clipboard`) offers
/// bytes of plain text only, and GTK's widgets and `set_text` offer no union.
fn is_a_pages(content: &gdk::ContentProvider) -> bool {
    let formats = content.formats();
    content.type_().name() == "GdkContentProviderUnion"
        && (formats.contains_type(glib::Type::STRING)
            || formats.contain_mime_type("text/html")
            || formats.contain_mime_type(WEBKIT_TYPE))
}

/// What WebKit puts beside every selection it writes (`PasteboardCustomData::gtkType`).
const WEBKIT_TYPE: &str = "org.webkitgtk.WebKit.custom-pasteboard-data";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_act_in_a_page_lends_it_the_selection_and_only_for_a_moment() {
        let person = Person::default();
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        assert!(!person.selects(start), "nobody touched a page yet");
        person.acts(start, Act::Release);
        assert!(!person.selects(start), "a release whose press was elsewhere");
        person.acts(start, Act::Key);
        assert!(person.selects(after(PERSON_MS - 1)));
        assert!(!person.selects(after(PERSON_MS)));
        person.acts(start, Act::Hold);
        person.acts(after(10), Act::Key);
        assert!(
            person.selects(after(HELD_MS - 1)),
            "a drag held still goes on selecting, a key in it or not"
        );
        assert!(!person.selects(after(HELD_MS)), "a release that never came ends it");
        person.acts(after(HELD_MS), Act::Key);
        assert!(
            !person.selects(after(HELD_MS + PERSON_MS)),
            "a later key lends its own second only"
        );
        let later = 2 * HELD_MS;
        person.acts(after(later), Act::Hold);
        person.acts(after(later + 10), Act::Release);
        assert!(person.selects(after(later + 10 + PERSON_MS - 1)));
        assert!(!person.selects(after(later + 10 + PERSON_MS)), "released");
    }

    #[test]
    fn the_pointer_passing_over_a_page_and_a_key_going_up_are_no_acts() {
        let none = ModifierType::empty();
        for kind in [
            EventType::MotionNotify,
            EventType::Scroll,
            EventType::EnterNotify,
            EventType::FocusChange,
            EventType::KeyRelease,
        ] {
            assert_eq!(act_of(kind, none), None, "{kind:?}");
        }
        assert_eq!(
            act_of(EventType::MotionNotify, ModifierType::BUTTON1_MASK),
            Some(Act::Hold)
        );
        assert_eq!(act_of(EventType::ButtonPress, none), Some(Act::Hold));
        assert_eq!(
            act_of(EventType::ButtonRelease, ModifierType::BUTTON1_MASK),
            Some(Act::Release)
        );
        assert_eq!(act_of(EventType::KeyPress, none), Some(Act::Key));
    }

    /// WebKit's shapes are a page's; the window's own copies are not.
    #[test]
    fn webkits_content_is_told_from_the_windows_own() {
        let text = gdk::ContentProvider::for_value(&"words".to_value());
        let html = gdk::ContentProvider::for_bytes("text/html", &glib::Bytes::from_static(b"<b>words</b>"));
        let plain = gdk::ContentProvider::for_bytes("text/plain", &glib::Bytes::from_static(b"words"));
        assert!(is_a_pages(&gdk::ContentProvider::new_union(&[
            html.clone(),
            text.clone()
        ])));
        assert!(is_a_pages(&gdk::ContentProvider::new_union(std::slice::from_ref(
            &html
        ))));
        let picture = gdk::ContentProvider::for_bytes(WEBKIT_TYPE, &glib::Bytes::from_static(b"x"));
        assert!(
            is_a_pages(&gdk::ContentProvider::new_union(&[picture])),
            "a selection with no text"
        );
        assert!(!is_a_pages(&text), "a chat pane's copy");
        assert!(
            !is_a_pages(&gdk::ContentProvider::new_union(&[plain.clone(), plain])),
            "a terminal's copy"
        );
    }

    /// Each place that builds a page's view guards it. The diagram renderer's view is left out: its page is Eitri's
    /// own, is never on screen and selects nothing. So is the chat's, which says itself what the person selected.
    #[test]
    fn every_page_view_is_guarded() {
        use eitri_core::source_scan as scan;
        let made_and_guarded = [
            ("shell/src/agent_panel.rs", "", 1),
            ("shell/src/diagram_renderer.rs", "", 1),
            ("shell/src/lua/panel.rs", "shell/src/lua/panel.rs", 2),
            ("shell/src/plugin_page.rs", "shell/src/plugin_panels.rs", 1),
            (
                "shell/src/project_start/remote.rs",
                "shell/src/project_start/remote.rs",
                1,
            ),
        ];
        let production = |path: &str| {
            let code = scan::code_only(&scan::read_required(path).text);
            scan::without(&code, &scan::modules(&code, "tests"))
        };
        let views = |code: &str| {
            ["WebView::builder()", "WebView::new(", "WebView::default()"]
                .iter()
                .map(|made| code.matches(made).count())
                .sum::<usize>()
        };
        let mut found = Vec::new();
        for source in scan::rust_sources(&["shell/src"]) {
            let count = views(&production(&source.path));
            if count > 0 && !source.path.contains("/grid_probe/") {
                found.push((source.path.clone(), count));
            }
        }
        found.sort();
        let listed: Vec<(String, usize)> = made_and_guarded
            .iter()
            .map(|(made, _, n)| (made.to_string(), *n))
            .collect();
        assert_eq!(found, listed, "a view of a page this list does not name");
        let panel = production("shell/src/agent_panel.rs");
        assert!(panel.contains("page_primary::chat_selection_script()"));
        assert_eq!(CHAT_SELECTION_JS.matches("<= MAX_BYTES").count(), 1);
        for (made, guarded, count) in made_and_guarded.iter().filter(|(_, guarded, _)| !guarded.is_empty()) {
            let guards = production(guarded).matches("page_primary::guard(").count();
            assert_eq!(guards, *count, "{made} makes {count} views, {guarded} guards {guards}");
        }
    }
}
