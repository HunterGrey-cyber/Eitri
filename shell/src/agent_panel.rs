//! The agent panel's WebKitGTK half: the view and its content-security and network policy, the page and
//! process implementations the panel's logic drives (`eitri_panel::panel_page`), the pump's GLib timer, the
//! application hold that outlives a closing window and the reload action. The panel's logic -- tabs, sessions,
//! the trust gate, turn review, the page protocol -- is `eitri_panel::agent_panel`.

use eitri_core::agent_backend::BackendKind;
use eitri_panel::agent_panel::{PanelInit, ShutdownWatch, CLOSE_WATCH_POLL};
use eitri_panel::panel_document::PanelDocument;
use eitri_panel::panel_page::{PageSurface, PanelHost, PanelPage};
use eitri_panel::panel_wake::{NextTick, TickSchedule};
#[cfg(test)]
use gtk4::glib::translate::ToGlibPtr;
use gtk4::prelude::*;
use gtk4::Application;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use webkit6::prelude::*;
use webkit6::{NetworkProxyMode, NetworkProxySettings, NetworkSession, UserContentManager, WebView};

// What the rest of `shell` reaches through `crate::agent_panel::`.
pub(crate) use eitri_panel::agent_panel::{AgentPanelHandle, ChatMoveEvent, HintInbound, ViewId};

/// The embedded, single-file `agent-ui/web` production build -- `shell/build.rs`
/// guarantees this file exists and is current by the time `shell` itself compiles.
const AGENT_UI_HTML: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../agent-ui/web/dist/index.html"));

/// The bundle with its content security policy, computed once on first use.
static PANEL_DOCUMENT: std::sync::LazyLock<PanelDocument> =
    std::sync::LazyLock::new(|| PanelDocument::new(AGENT_UI_HTML));

pub(crate) fn panel_document() -> &'static PanelDocument {
    &PANEL_DOCUMENT
}

/// How opaque a chat page's view is until its page has painted. WebKit's first buffer is drawn before
/// the page has anything in it, black under any theme. Zero opacity makes GTK skip the widget's
/// snapshot, which is where WebKit acknowledges a frame to its web process, so the web process would
/// stall on that first buffer and show it the moment the view is revealed. At 1/255 GTK still
/// snapshots the view, frames keep flowing, and the colour behind the view changes by at most one level.
const NEARLY_HIDDEN: f64 = 1.0 / 255.0;

/// Whether a chat page's view has been shown yet: once, by the first of the page's own `painted`
/// message, the fallback timer counted from its first map and the end of its web process.
struct FirstPaint {
    built: Instant,
    shown: Cell<bool>,
    fallback_armed: Cell<bool>,
}

impl FirstPaint {
    fn reveal(&self) -> Option<Duration> {
        if self.shown.replace(true) {
            None
        } else {
            Some(self.built.elapsed())
        }
    }
}

fn reveal_chat_page(first_paint: &FirstPaint, webview: &WebView, view: ViewId, reason: &str) {
    if let Some(elapsed) = first_paint.reveal() {
        webview.set_opacity(1.0);
        eprintln!(
            "[agent_panel] view {}: shown after {reason} at {} ms",
            view.number(),
            elapsed.as_millis()
        );
    }
}

/// Keeps the process alive until `watch` is done, WITHOUT anything waiting for it.
///
/// **The mechanism, because the previous two versions of this code got its premise wrong.** A
/// window close that has teardown left to do has two bad options if it insists on a wait: return
/// from `connect_close_request` immediately and let the process exit with `claude`, the sidecar and
/// `node` still running, or block the GTK main thread -- which keeps the window mapped and
/// unresponsive for as long as the wait lasts, because `window.connect_close_request` runs ON that
/// thread and nothing is destroyed until it returns. The first round of this branch moved the WORK
/// to a worker and kept a 3s wait on the main thread; the second raised that wait to 15s while
/// declaring the main loop no longer waited. It did. That is a 15-second frozen window, not a
/// bound.
///
/// There is a third option and it is the one GLib is built for: `g_application_hold`
/// (`gio::prelude::ApplicationExtManual::hold`) raises the application's use count, so
/// `Application::run` keeps iterating the main loop after the last window is gone instead of
/// returning. **This function's caller** returns at once, the main loop keeps running, and this
/// function's `CLOSE_WATCH_POLL` tick drops the guard once every watched worker reported, died or
/// passed its backstop. Releasing it is what lets `run` return and the process exit -- once nothing
/// else holds the application, that is. One hold covers every entry, a teardown that a finished
/// connect starts included, so the use count cannot touch zero between the two. Nothing anywhere
/// blocks.
///
/// Verified rather than declared, in two places, because this doc is the third attempt at it:
/// `a_hold_keeps_the_application_running_after_its_last_window` (this module, `#[ignore]`d --
/// `Application::run` wants the default main context and must not race the rest of the suite for
/// it) drives a real `gio::Application` with no window at all and shows `run` returning only after
/// the guard drops; `ShutdownWatch`'s own tests pin what each tick decides.
pub(crate) fn hold_until_done(app: &Application, watch: ShutdownWatch) {
    if watch.is_empty() {
        return;
    }
    // Taken BEFORE this function returns, i.e. before `connect_close_request` returns and GTK
    // destroys the last window -- which is the moment the application would otherwise release
    // itself and `run` would return.
    let mut hold = Some(app.hold());
    let mut watch = watch;
    gtk4::glib::timeout_add_local(CLOSE_WATCH_POLL, move || {
        if watch.step(std::time::Instant::now()) {
            return gtk4::glib::ControlFlow::Continue;
        }
        // Dropping the guard IS the release, and it has to happen here rather than be left to the
        // closure's captures falling when GLib frees the removed source: the release is the thing
        // that lets `Application::run` return, so leaving it to the source's own teardown would
        // make process exit depend on GLib freeing a closure whose last act was to ask for exit.
        hold.take();
        gtk4::glib::ControlFlow::Break
    });
}

/// The panel's page in WebKitGTK.
struct WebKitPage(WebView);

/// Each dispatch has its own guard so one rejected envelope cannot drop the rest of a run.
fn dispatch_script(envelopes: &[&str]) -> String {
    let mut script = String::from("{ let failed = false, firstError;\n");
    for envelope in envelopes {
        script.push_str(&format!(
            "try {{ window.__eitriDispatch && window.__eitriDispatch({}); }} catch (e) {{ if (!failed) {{ failed = true; firstError = e; }} }}\n",
            serde_json::to_string(envelope).expect("a string serialises as JSON")
        ));
    }
    script.push_str("if (failed) throw firstError;\n}");
    script
}

impl PageSurface for WebKitPage {
    fn send(&self, envelope_json: &str) {
        self.send_many(&[envelope_json]);
    }

    fn send_many(&self, envelopes: &[&str]) {
        // The grid probe judges what an idle page was sent from this line: a page that is not live can still show
        // an empty document while data reaches it, so the page's own inbound line cannot vouch for it. The page's
        // pointer is the identity the probe logs for each host.
        #[cfg(feature = "probe")]
        for envelope_json in envelopes {
            eprintln!(
                "[agent_panel] page {:#x}: sent {}",
                gtk4::glib::object::ObjectType::as_ptr(&self.0) as usize,
                serde_json::from_str::<serde_json::Value>(envelope_json)
                    .ok()
                    .and_then(|v| v.get("kind").and_then(|k| k.as_str().map(str::to_owned)))
                    .unwrap_or_else(|| "unknown".to_owned())
            );
        }
        let script = dispatch_script(envelopes);
        self.0
            .evaluate_javascript(&script, None, None, None::<&gtk4::gio::Cancellable>, |result| {
                if let Err(e) = result {
                    eprintln!("[agent_panel] dispatch failed: {e}");
                }
            });
    }

    fn is_visible(&self) -> bool {
        self.0.is_mapped()
    }

    fn load_document(&self, html: &str, base_uri: &str) {
        self.0.load_html(html, Some(base_uri));
    }

    /// The view's own background, which shows before the web process has painted anything. WebKit
    /// defaults it to opaque white.
    fn set_background(&self, [r, g, b]: [u8; 3]) {
        self.0.set_background_color(&gtk4::gdk::RGBA::new(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            1.0,
        ));
    }
}

/// The process side: links go to the desktop's handler through GTK.
struct GtkPanelHost;

impl PanelHost for GtkPanelHost {
    fn open_external(&self, url: &str) {
        gtk4::UriLauncher::new(url).launch(None::<&gtk4::Window>, None::<&gtk4::gio::Cancellable>, move |result| {
            if let Err(error) = result {
                eprintln!("[agent_panel] opening a link failed: {error}");
            }
        });
    }
}

/// Why `root` is no project boundary (`agent::project_boundary`), as the line the panel shows; `None` when it is
/// one. Reads the disk, so a window computes it once at start and hands it down.
pub(crate) fn root_note_for(root: &Path) -> Option<String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    agent::project_boundary::refusal(root, home.as_deref(), &agent::project_boundary::Identity::current())
        .map(agent::project_boundary::note)
}

/// `backend_kind` is `main()`'s own choice: `BackendKind::from_env`
/// is called there, before any window exists, so `--legacy`/`EITRI_AGENT_BACKEND=legacy` on a
/// release build can exit 1 naming the reason before touching GTK at all. This function no longer
/// makes that choice itself -- it only prints it.
///
/// `unavailable`: `Some(notice)` when WebKit's sandbox cannot start in this process
/// (`webkit_sandbox::Decision::Unavailable`). Then no `WebView` -- nor anything else of WebKit's --
/// is built: the panel's place is `webkit_sandbox::notice_widget(notice)`, and the handle carries the
/// same state with no page (`AgentPanelHandle::with_pages`'s own doc), no pump.
/// Otherwise the handle is built first and the base view's page built for it by [`build_chat_page`].
///
/// The companion window's panel, whose page is built at once: it has no mode to wait for. A main window takes
/// [`make_panel_handle`] and [`build_base_page`] instead. `base_page` false: the handle without a page, as when
/// WebKit cannot start, and an empty place in its stead.
pub(crate) fn build_agent_panel(
    project_dir: PathBuf,
    editor_context: eitri_core::editor_context::ContextSource,
    scratch: Option<eitri_core::scratch::ScratchDir>,
    backend_kind: BackendKind,
    unavailable: Option<&str>,
    base_page: bool,
    root_note: Option<String>,
    related: Option<&WebView>,
    tab_role: eitri_core::window_link::pair::Role,
    theme: eitri_core::theme::ThemeTokens,
) -> (gtk4::Widget, AgentPanelHandle) {
    let init = PanelInit {
        project_dir,
        editor_context,
        scratch,
        backend_kind,
        document: &PANEL_DOCUMENT,
        tab_role,
        theme,
        root_note,
    };
    if !base_page {
        let handle = AgentPanelHandle::new(init, false, Rc::new(GtkPanelHost));
        return (gtk4::Box::new(gtk4::Orientation::Vertical, 0).upcast(), handle);
    }
    if let Some(notice) = unavailable {
        let handle = AgentPanelHandle::new(init, false, Rc::new(GtkPanelHost));
        handle.say_no_panel();
        return (crate::webkit_sandbox::notice_widget(notice), handle);
    }
    let handle = AgentPanelHandle::new(init, true, Rc::new(GtkPanelHost));
    crate::diagram_renderer::install(&handle);
    install_attachments(&handle);
    let (webview, _page) = build_chat_page(&handle, ViewId::BASE, related);

    // Started once, at construction, rather than when a session starts: it is also what collects a
    // finished background connect. Previously it was started inside the handler that constructs the
    // backend, which meant a second start attempt after a failure installed a SECOND timer on the
    // same state -- every later event would then be dispatched twice. One timer serves every page.
    start_pump_timer(handle.clone());

    (webview.upcast(), handle)
}

/// The window's panel with no page yet: whether it gets one is decided at a later start step, and a hub and a page
/// window never do (`build_base_page`). `AgentPanelHandle::open_pages` makes up for what this leaves out.
pub(crate) fn make_panel_handle(
    project_dir: PathBuf,
    editor_context: eitri_core::editor_context::ContextSource,
    scratch: Option<eitri_core::scratch::ScratchDir>,
    backend_kind: BackendKind,
    root_note: Option<String>,
    tab_role: eitri_core::window_link::pair::Role,
    theme: eitri_core::theme::ThemeTokens,
) -> AgentPanelHandle {
    let init = PanelInit {
        project_dir,
        editor_context,
        scratch,
        backend_kind,
        document: &PANEL_DOCUMENT,
        tab_role,
        theme,
        root_note,
    };
    let handle = AgentPanelHandle::new(init, false, Rc::new(GtkPanelHost));
    crate::diagram_renderer::install(&handle);
    handle
}

/// The window's attachment desk, for a panel with pages: composer images are staged, decoded in a child of this
/// executable (`eitri attachment-decoder`, dispatched first in `main`) and read back on the desk's own thread,
/// which also sweeps the staging that processes now gone left behind. Nothing of it runs on this thread.
fn install_attachments(handle: &AgentPanelHandle) {
    #[cfg(target_os = "linux")]
    handle.install_attachments(eitri_core::attachments::start_desk(
        None,
        eitri_core::attachments::DecoderCommand::this_executable(),
        handle.waker(),
    ));
}

/// The base view's page and the pump that drives every page after it. The page exists only because the window
/// controller said so (`HostOp::BuildBasePage`), so this has one caller.
pub(crate) fn build_base_page(handle: &AgentPanelHandle) -> (WebView, Rc<PanelPage>) {
    handle.open_pages();
    install_attachments(handle);
    let built = build_chat_page(handle, ViewId::BASE, None);
    // One timer serves every page; `build_agent_panel`'s start of it says why it starts here.
    start_pump_timer(handle.clone());
    built
}

/// A hub's panel has no page and no pump of its own, but every chat window's turn review draws in its editor: this
/// pump is what answers their opens and sends back what the overlay finds.
pub(crate) fn start_review_pump(handle: &AgentPanelHandle) {
    handle.drive_review_without_pages();
    start_pump_timer(handle.clone());
}

/// Files dropped on a chat page go to the host, never to the page: WebKitGTK hands a page only a dropped file's link
/// and an HTML anchor spelling its full path, and none of its bytes. This target runs in the capture phase, ahead of
/// WebKit's own, and takes only a file list, so a dragged text still reaches the page as before. It only names the
/// files: reading, staging and decoding run on the window's attachment desk.
fn accept_file_drops(webview: &WebView, handle: &AgentPanelHandle, view: ViewId) {
    let target = gtk4::DropTarget::new(gtk4::gdk::FileList::static_type(), gtk4::gdk::DragAction::COPY);
    target.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let handle = handle.clone();
    target.connect_drop(move |_, value, _, _| {
        let Ok(list) = value.get::<gtk4::gdk::FileList>() else {
            return false;
        };
        // A file that is not native (a remote location, a link dragged from a browser) has no path this process can
        // read; asking for one could wait on the session's file daemon, so it is not asked.
        let files = list.files().into_iter().map(|file| {
            let path = file.is_native().then(|| file.path()).flatten();
            (path, file.basename())
        });
        take_drop(&handle, view, files)
    });
    webview.add_controller(target);
}

/// What a drop on `view`'s page hands the panel: the files this computer has (a path), each named by its base name.
/// A drop with none (links alone) is declined, and nothing is said or read.
fn take_drop(
    handle: &AgentPanelHandle,
    view: ViewId,
    files: impl IntoIterator<Item = (Option<PathBuf>, Option<PathBuf>)>,
) -> bool {
    let files: Vec<_> = files
        .into_iter()
        .filter(|(path, _)| path.is_some())
        .map(|(path, basename)| dropped_file(path, basename))
        .collect();
    if files.is_empty() {
        return false;
    }
    handle.drop_files(view, files);
    true
}

/// One dropped file as the panel takes it: its path when it has one, and its base name as the chip's text.
fn dropped_file(path: Option<PathBuf>, basename: Option<PathBuf>) -> eitri_core::tab_set::DroppedFile {
    let name = basename
        .or_else(|| path.as_deref().and_then(Path::file_name).map(PathBuf::from))
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    eitri_core::tab_set::DroppedFile { path, name }
}

/// The one way a chat page is built: its own `UserContentManager`, the CSP floor, the ephemeral
/// network session with the proxy backstop (with `related`, the related page's process and session,
/// which WebKit shares, so no session of its own is set), the navigation and form-submission lock, the link handler, and the `eitriAgent` handler,
/// which carries `view` -- the only place a message's page is decided. Attaches the page to `handle` as
/// `view` and loads its document. The page's `PanelPage` comes back with it, so a page that goes idle
/// and is reused under the same view is attached again as the same page.
///
/// Every chat page of the window -- the base view's and each extra view's -- comes from here, so a page
/// cannot be built without the policy or with a handler that answers for another view: the view is
/// moved into the handler's closure when the page is built and is never read from page content.
pub(crate) fn build_chat_page(
    handle: &AgentPanelHandle,
    view: ViewId,
    related: Option<&WebView>,
) -> (WebView, Rc<PanelPage>) {
    // Its own content manager: a manager shared between two pages would deliver one page's messages to
    // the other page's handler too, and the handler is what says which view a message came from.
    let content_manager = UserContentManager::new();
    content_manager.add_script(&crate::page_primary::chat_selection_script());
    // A CSP floor the page cannot loosen, plus a network backstop behind it -- see
    // `panel_content_security_policy` and `PANEL_NETWORK_PROXY_URI`'s doc comments.
    let builder = WebView::builder()
        .user_content_manager(&content_manager)
        .default_content_security_policy(panel_content_security_policy());
    let webview = match related {
        // The first page gets the ephemeral session pointed at the unreachable proxy.
        None => {
            let network_session = NetworkSession::new_ephemeral();
            network_session.set_proxy_settings(
                NetworkProxyMode::Custom,
                Some(&NetworkProxySettings::new(Some(PANEL_NETWORK_PROXY_URI), &[])),
            );
            builder.network_session(&network_session).build()
        }
        // `related-view` is construct-only: it can be given here and nowhere later. The page then shares
        // the related page's web process and its network session, so the proxy backstop with it. WebKit
        // ignores a session given together with a related view (and logs a critical for it), so none is.
        Some(related) => builder.related_view(related).build(),
    };
    // Shown once its page has painted (`reveal_chat_page`): until then what is behind the view shows.
    webview.set_opacity(NEARLY_HIDDEN);
    let first_paint = Rc::new(FirstPaint {
        built: Instant::now(),
        shown: Cell::new(false),
        fallback_armed: Cell::new(false),
    });
    webview.set_hexpand(true);
    webview.set_vexpand(true);
    let page = Rc::new(PanelPage::new(Rc::new(WebKitPage(webview.clone()))));
    handle.attach_page(view, page.clone());
    accept_file_drops(&webview, handle, view);

    // Security: never let this WebView itself navigate away from its one embedded document.
    // Even sanitized markdown can legitimately contain an external link (a click), and a script
    // that got past sanitization anyway (defense-in-depth) might try to redirect the page --
    // either way, navigating this WebView to a remote origin would hand that origin the same
    // UserContentManager and therefore the same `eitriAgent` bridge this panel uses to relay
    // permission decisions. Hand link clicks to the panel (`link_clicked`, which opens a web page or
    // mail draft in the system's handler) and keep this WebView on its embedded document for the
    // panel's whole lifetime.
    {
        let handle = handle.clone();
        webview.connect_decide_policy(move |_webview, decision, decision_type| {
            if decision_type == webkit6::PolicyDecisionType::NavigationAction {
                if let Some(nav_decision) = decision.downcast_ref::<webkit6::NavigationPolicyDecision>() {
                    if let Some(action) = nav_decision.navigation_action() {
                        match action.navigation_type() {
                            webkit6::NavigationType::LinkClicked => {
                                let uri = action.request().and_then(|r| r.uri());
                                handle.link_clicked(view, uri.as_deref());
                                nav_decision.ignore();
                                return true;
                            }
                            webkit6::NavigationType::FormSubmitted | webkit6::NavigationType::FormResubmitted => {
                                // DOMPurify's default config deliberately keeps <form action="...">
                                // intact -- a sanitized-but-attacker-styled form submit button is a
                                // real, click-required (not zero-click) way to navigate this panel to
                                // a remote origin that would inherit the same bridge, and the link-click
                                // guard above does not cover it. There is no legitimate reason this panel's own
                                // embedded document would ever submit a form anywhere.
                                nav_decision.ignore();
                                return true;
                            }
                            _ => {}
                        }
                    }
                }
            }
            false
        });
    }

    content_manager.register_script_message_handler("eitriAgent", None);
    {
        let handle = handle.clone();
        let first_paint = first_paint.clone();
        // Weak: the page owns this handler, so a strong reference here would keep the page alive forever.
        let page_widget = webview.downgrade();
        // `view` is moved in here, once: whatever the page posts, it is this page's view's message.
        content_manager.connect_script_message_received(Some("eitriAgent"), move |_manager, js_value| {
            let raw = js_value.to_str();
            // A copy's text for the primary selection: only a widget reaches its display's selection. One of
            // this kind that is not well formed is dropped here too, since the panel would log its text.
            if eitri_core::agent_bridge::is_primary_copy(&raw) {
                if let Some(text) = eitri_core::agent_bridge::primary_copy(&raw) {
                    if let Some(widget) = page_widget.upgrade() {
                        crate::host_clipboard::write_text(&widget.primary_clipboard(), text);
                    }
                }
                return;
            }
            if eitri_core::agent_bridge::is_first_paint(&raw) {
                if let Some(widget) = page_widget.upgrade() {
                    reveal_chat_page(&first_paint, &widget, view, "first paint");
                }
                return;
            }
            handle.page_message(view, &raw);
        });
    }

    // An off-screen page runs no animation frames, so it cannot report a paint until its view maps.
    // Counting the fallback from the build would show the view before its page has painted.
    {
        let first_paint = first_paint.clone();
        webview.connect_map(move |webview| {
            if first_paint.shown.get() || first_paint.fallback_armed.replace(true) {
                return;
            }
            let page_widget = webview.downgrade();
            let first_paint = first_paint.clone();
            gtk4::glib::timeout_add_local_once(Duration::from_secs(3), move || {
                if let Some(widget) = page_widget.upgrade() {
                    reveal_chat_page(&first_paint, &widget, view, "fallback");
                }
            });
        });
    }

    handle.load_document(view);

    // Back on screen: whatever finished in the tab the page shows while it was away has been seen
    // (the tray's `agent •`).
    {
        let handle = handle.clone();
        webview.connect_map(move |_| handle.page_shown(view));
    }

    // Recover this WebView's own crash automatically (guarded) instead of leaving the chat
    // blank until the user finds `\u{21bb}`/`prefix r` by hand. See `AgentPanelHandle::page_gone`'s
    // own doc. An end the host asked for itself is no crash.
    {
        let handle = handle.clone();
        webview.connect_web_process_terminated(move |webview, reason| {
            reveal_chat_page(&first_paint, webview, view, "web process gone");
            if reason == webkit6::WebProcessTerminationReason::TerminatedByApi {
                return;
            }
            handle.page_gone(view, &format!("{reason:?}"));
        });
    }

    (webview, page)
}

/// Whether a trust question is on screen, as the last tick saw it, and who is told when that changes. The first-start
/// screen gives the keys up while one is, so it asks nothing of the panel: the pump tells it after each tick, and
/// only when the answer differs from the one before.
#[derive(Default)]
struct TrustWatch {
    last: Cell<bool>,
    on_change: RefCell<Option<Rc<dyn Fn(bool)>>>,
}

impl TrustWatch {
    /// `Some(open)` when `open` differs from what the previous tick saw, and `open` is now what was seen.
    fn seen(&self, open: bool) -> Option<bool> {
        (self.last.replace(open) != open).then_some(open)
    }
}

thread_local! {
    /// The GTK thread's one panel pump has one watch.
    static TRUST_WATCH: Rc<TrustWatch> = Rc::default();
}

/// Calls `on_change` with the new state each time a tick finds a trust question opened or closed. One callback per
/// window: a second call replaces the first.
pub(crate) fn on_trust_question_change(on_change: Rc<dyn Fn(bool)>) {
    TRUST_WATCH.with(|watch| *watch.on_change.borrow_mut() = Some(on_change));
}

/// After a tick: reads the panel's trust question and tells the callback if it changed. The callback runs with no
/// borrow of the watch held.
fn trust_after_tick(handle: &AgentPanelHandle) {
    let (changed, on_change) = TRUST_WATCH.with(|watch| {
        (
            watch.seen(handle.trust_question_open()),
            watch.on_change.borrow().clone(),
        )
    });
    if let (Some(open), Some(on_change)) = (changed, on_change) {
        on_change(open);
    }
}

/// Runs the panel's tick when it says: a watch on its wake's descriptor, and one one-shot timer armed for
/// the earliest moment anything asked for (`eitri_panel::panel_wake`). An idle panel is not woken at all.
struct PumpTimer {
    handle: AgentPanelHandle,
    schedule: RefCell<TickSchedule>,
    timer: RefCell<Option<gtk4::glib::SourceId>>,
    watch: RefCell<Option<gtk4::glib::SourceId>>,
    /// Each timer and the watch hold the pump through this, so it lives as long as something can run it.
    me: std::rc::Weak<PumpTimer>,
    #[cfg(test)]
    now: Cell<Instant>,
    #[cfg(test)]
    armed_wait: Cell<Option<Duration>>,
    #[cfg(test)]
    wake_wait: Cell<Option<Duration>>,
}

#[cfg(test)]
thread_local! {
    static TEST_PUMP: RefCell<Option<std::rc::Weak<PumpTimer>>> = const { RefCell::new(None) };
}

impl PumpTimer {
    fn now(&self) -> Instant {
        #[cfg(test)]
        {
            self.now.get()
        }
        #[cfg(not(test))]
        {
            Instant::now()
        }
    }

    /// The wake's descriptor is readable: take it and arm the timer if the tick is due sooner.
    fn on_wake(&self) -> gtk4::glib::ControlFlow {
        if let Some(due) = self.handle.take_wake(self.now()) {
            let armed = self.schedule.borrow_mut().on_wake(due);
            if let Some(at) = armed {
                self.arm(at);
                #[cfg(test)]
                self.wake_wait.set(self.armed_wait.get());
            }
        }
        gtk4::glib::ControlFlow::Continue
    }

    /// The timer fired: run the tick and arm what it asks for next.
    fn on_timer(&self) {
        *self.timer.borrow_mut() = None;
        self.schedule.borrow_mut().fired();
        let next = self.handle.run_tick(self.now());
        trust_after_tick(&self.handle);
        if next == NextTick::Stop {
            if let Some(watch) = self.watch.borrow_mut().take() {
                watch.remove();
            }
            return;
        }
        let armed = self.schedule.borrow_mut().after_tick(next);
        if let Some(at) = armed {
            self.arm(at);
        }
    }

    /// Replaces the armed timer with one for `at`.
    fn arm(&self, at: Instant) {
        if let Some(old) = self.timer.borrow_mut().take() {
            old.remove();
        }
        let Some(pump) = self.me.upgrade() else { return };
        let wait = timer_wait(at, self.now());
        #[cfg(test)]
        self.armed_wait.set(Some(wait));
        let id = gtk4::glib::timeout_add_local_once(wait, move || pump.on_timer());
        *self.timer.borrow_mut() = Some(id);
    }
}

/// How long a GLib timer waits to fire at `at`: rounded UP to a whole millisecond, since GLib counts in
/// milliseconds and drops the rest, and a timer that fires before a deadline costs a tick that finds nothing
/// due and has to be armed again.
fn timer_wait(at: Instant, now: Instant) -> std::time::Duration {
    let nanos = at.saturating_duration_since(now).as_nanos();
    std::time::Duration::from_millis(u64::try_from(nanos.div_ceil(1_000_000)).unwrap_or(u64::MAX))
}

fn start_pump_timer(handle: AgentPanelHandle) {
    let Some(fd) = handle.wake_fd() else {
        // No wake (no page, or the socket pair could not be made): the tick runs on its steady cadence.
        gtk4::glib::timeout_add_local(AgentPanelHandle::TICK, move || {
            let alive = handle.tick();
            trust_after_tick(&handle);
            if alive {
                gtk4::glib::ControlFlow::Continue
            } else {
                gtk4::glib::ControlFlow::Break
            }
        });
        return;
    };
    let pump = std::rc::Rc::new_cyclic(|me| PumpTimer {
        handle,
        schedule: RefCell::new(TickSchedule::new()),
        timer: RefCell::new(None),
        watch: RefCell::new(None),
        me: me.clone(),
        #[cfg(test)]
        now: Cell::new(Instant::now()),
        #[cfg(test)]
        armed_wait: Cell::new(None),
        #[cfg(test)]
        wake_wait: Cell::new(None),
    });
    #[cfg(test)]
    TEST_PUMP.with(|slot| *slot.borrow_mut() = Some(Rc::downgrade(&pump)));
    let watched = {
        let pump = pump.clone();
        neovide_editor::fd_watch::add_local(
            fd,
            gtk4::glib::IOCondition::IN | gtk4::glib::IOCondition::ERR | gtk4::glib::IOCondition::HUP,
            gtk4::glib::ffi::G_PRIORITY_DEFAULT,
            move |_| pump.on_wake(),
        )
    };
    match watched {
        Ok(watch) => *pump.watch.borrow_mut() = Some(watch),
        Err(neovide_editor::fd_watch::NotOwner) => {
            // Not on the main context's own thread, where nothing could watch the descriptor: the tick
            // runs on its steady cadence, as it always did.
            let handle = pump.handle.clone();
            gtk4::glib::timeout_add_local(AgentPanelHandle::TICK, move || {
                let alive = handle.tick();
                trust_after_tick(&handle);
                if alive {
                    gtk4::glib::ControlFlow::Continue
                } else {
                    gtk4::glib::ControlFlow::Break
                }
            });
            return;
        }
    }
    // The first tick at once: whatever the window set up before the loop runs is sent by it.
    pump.schedule.borrow_mut().on_wake(Instant::now());
    pump.arm(Instant::now());
}

/// The panel's Content-Security-Policy: a floor the page cannot loosen, applied two ways -- as the
/// `WebView`'s own `default-content-security-policy` (`build_chat_page`) and as the first element
/// of `<head>` (`PanelDocument::themed`), so it is in force before the single-file build's own inlined
/// `<script>`/`<style>` run. Model output rendered in the panel is untrusted; this is defence in
/// depth behind the markdown sanitizer, for whatever gets past it. Both copies carry the same
/// string: the browser enforces both, so a script allowed by only one would still be blocked.
///
/// Scripts are pinned by the SHA-256 of the bundle's own inline script(s), with no `'unsafe-inline'`
/// for scripts, so an injected inline handler, `javascript:` URL or `<script>` does not run -- and
/// script in this page can answer permission cards, so that matters. Styles keep `'unsafe-inline'`:
/// the theme block `PanelDocument::themed` inserts and the bundle's own `<style>` need it, and a style
/// cannot act on the host. The hash is computed from the embedded `AGENT_UI_HTML` at first use
/// (`PanelDocument::new`, `eitri_panel::panel_csp`), not carried in from the build script: `include_str!` follows the built
/// file while the build script reruns only when its inputs change, so the two could describe
/// different bundles, and the panel would silently never start. A document the extractor refuses
/// gets `script-src 'none'` and a stderr line, never inline script by keyword.
///
/// Checked what the panel legitimately loads before picking each other directive: `agent-ui/web/src`
/// has no `fetch`/`XMLHttpRequest`/`WebSocket`/`eval`/`new Function`, and `index.css` has no
/// `@font-face`/`url(` -- every font is a locally-installed one named by `font-family`, resolved by
/// WebKit's own font matching, never loaded as a resource. So `connect-src 'none'` and `media-src
/// 'none'` cost the panel nothing today. `img-src data:`/`font-src data:` stay open only for a
/// future inline `data:` use, never a remote load. `frame-src`/`object-src 'none'` and
/// `form-action`/`base-uri 'none'` match `connect_decide_policy`'s existing navigation guard, which
/// already refuses any `FormSubmitted`/`LinkClicked` navigation of this WebView itself.
///
/// `evaluate_javascript` from Rust (`PageSurface::send`) bypasses CSP by design -- it is this
/// panel's own push channel, not page-originated content -- so the dispatch path this panel relies
/// on is unaffected.
fn panel_content_security_policy() -> &'static str {
    PANEL_DOCUMENT.csp()
}

/// A backstop for the CSP: an ephemeral
/// `NetworkSession` (per `WebKitWebsiteDataManager:is-ephemeral`, all data -- cookies, cache, storage
/// -- is held in memory for the session's lifetime and never written to disk; it is non-persistent,
/// not absent) whose proxy is the "discard" port on loopback, so any request that gets past the CSP
/// above and the sanitizer dies at a closed port. **This is a backstop, not the boundary** --
/// the CSP is.
pub(crate) const PANEL_NETWORK_PROXY_URI: &str = "http://127.0.0.1:9";

/// Installs `app.reload-agent-panel`, which the top bar's `↻` and `prefix r`
/// fire, for the panel `handle` owns.
///
/// The affordance deliberately lives OUTSIDE the WebView. A reload button drawn by the panel's own
/// page would be drawn by the very thing that has stopped responding -- missing exactly when it is
/// needed -- and until now a wedged panel could only be recovered by closing the window, which also
/// takes the editor, the nvim child and the agent session with it.
///
/// It binds no accelerator: `Ctrl+Shift+R` was removed with every other `Ctrl+Shift` chord.
///
/// **Not verified, and stated here so nobody reads a constraint into the call site:** `main.rs`
/// calls this before building the top bar, whose `⟳` button is a `GtkActionable` pointed at this
/// action. An earlier version of this comment claimed the order was load-bearing -- that a button
/// pointed at an action that does not exist yet renders permanently insensitive. That claim was
/// never tested here, and upstream GTK4's own `gtk/gtkactionhelper.c` appears to contradict it:
/// `GtkActionHelper` implements `GtkActionObserver` (`action_added`, `action_removed`,
/// `action_enabled_changed`) and calls `gtk_widget_set_sensitive` when an action appears. That is
/// read from the GNOME repository's `main`, not from the GTK actually installed here, and it is not
/// the same thing as having watched a late-registered action light the button up. So the ordering
/// is most likely free, on documentary evidence rather than observation. It is kept as it is because it is the conservative one, not
/// because anything in this repository has demonstrated that the other order breaks. Whether the
/// button is in fact sensitive on screen still needs an interactive check.
///
/// **Known limitation while `shell` can still run two windows in one process:** the action is
/// process-global (`app.add_action`) and this handle is per-window, so a second `activate` running
/// `build_ui` again silently REPLACES the first window's action -- after which window 1's `⟳` and
/// Ctrl+Shift+R reload window 2's panel. `ApplicationFlags::NON_UNIQUE`
/// makes that unreachable by giving each launch its own process, so this only matters if a second
/// window is ever hosted in one process again.
///
/// `keys_view` names the chat view the reload is for when it runs: the one with the keys, else the base
/// view's, so `prefix r` in an extra view reloads that view's page and never another's.
pub(crate) fn install_reload_action(app: &Application, handle: &AgentPanelHandle, keys_view: Rc<dyn Fn() -> ViewId>) {
    let action = gtk4::gio::SimpleAction::new("reload-agent-panel", None);
    // Cloned because the caller still needs its own handle afterwards -- `connect_close_request`
    // takes it by move.
    let handle = handle.clone();
    action.connect_activate(move |_, _| handle.reload_document_by_hand(keys_view()));
    app.add_action(&action);
}

#[cfg(test)]
mod tests {
    mod node_cache {
        include!("../node_cache.rs");
    }
    use super::*;

    #[test]
    fn the_trust_tick_posts_only_changes() {
        let watch = TrustWatch::default();
        assert_eq!(watch.seen(false), None, "nothing open at the start is no change");
        assert_eq!(watch.seen(true), Some(true));
        assert_eq!(watch.seen(true), None, "the same answer again is not posted");
        assert_eq!(watch.seen(false), Some(false));
        assert_eq!(watch.seen(false), None);

        // The callback hears each change once, through the thread's watch.
        let heard: Rc<RefCell<Vec<bool>>> = Rc::default();
        let sink = heard.clone();
        on_trust_question_change(Rc::new(move |open| sink.borrow_mut().push(open)));
        let (changed, on_change) = TRUST_WATCH.with(|w| (w.seen(true), w.on_change.borrow().clone()));
        on_change.unwrap()(changed.unwrap());
        assert_eq!(*heard.borrow(), vec![true]);
        TRUST_WATCH.with(|w| *w.on_change.borrow_mut() = None);
    }

    #[test]
    fn first_paint_reveals_only_once() {
        let first_paint = FirstPaint {
            built: Instant::now(),
            shown: Cell::new(false),
            fallback_armed: Cell::new(false),
        };
        assert!(first_paint.reveal().is_some());
        assert!(first_paint.reveal().is_none());
        assert!(first_paint.reveal().is_none());
    }

    #[test]
    fn nearly_hidden_still_allows_snapshots() {
        assert!(NEARLY_HIDDEN * 255.0 >= 1.0);
        assert!(NEARLY_HIDDEN * 255.0 < 2.0);
    }

    #[test]
    fn chat_page_waits_for_paint_and_reveals_only_through_its_guard() {
        use eitri_core::source_scan as scan;
        let code = webkit_half();
        let builds = scan::functions(&code, "build_chat_page");
        assert_eq!(builds.len(), 1);
        let build: String = builds[0].split_whitespace().collect();
        assert_eq!(build.matches(".set_opacity(NEARLY_HIDDEN)").count(), 1);
        assert!(build.find(".set_opacity(NEARLY_HIDDEN)").unwrap() < build.find("handle.load_document(view)").unwrap());
        assert_eq!(build.matches("is_first_paint(").count(), 1);
        let painted = build.find("is_first_paint(").unwrap();
        assert!(painted < build.find(".page_message(").unwrap());
        let open = painted + build[painted..].find('{').unwrap();
        let branch = scan::braced(&build, open);
        assert!(branch.contains("page_widget.upgrade()"));
        assert!(branch.find("reveal_chat_page(").unwrap() < branch.find("return;").unwrap());
        assert!(branch.ends_with("return;}"));
        assert_eq!(build.matches("timeout_add_local_once(").count(), 1);
        assert!(build.contains("Duration::from_secs(3)"));
        let fallback_maps: Vec<&str> = build
            .match_indices("connect_map(")
            .map(|(at, _)| {
                let open = at + build[at..].find('{').unwrap();
                scan::braced(&build, open)
            })
            .filter(|body| body.contains("timeout_add_local_once("))
            .collect();
        assert_eq!(fallback_maps.len(), 1);
        let mapped = fallback_maps[0];
        assert!(!scan::without(&build, &fallback_maps).contains("timeout_add_local_once("));
        assert!(mapped.contains("fallback_armed.replace(true)"));
        let at = mapped.find("timeout_add_local_once(").unwrap();
        let open = at + mapped[at..].find('{').unwrap();
        let fallback = scan::braced(mapped, open);
        assert!(fallback.contains("reveal_chat_page(&first_paint,&widget,view,"));
        let at = build.find("connect_web_process_terminated(").unwrap();
        let open = at + build[at..].find('{').unwrap();
        let terminated = scan::braced(&build, open);
        assert!(terminated.find("reveal_chat_page(").unwrap() < terminated.find("TerminatedByApi").unwrap());

        let reveals = scan::functions(&code, "reveal_chat_page");
        assert_eq!(reveals.len(), 1);
        let reveal: String = reveals[0].split_whitespace().collect();
        assert_eq!(reveal.matches(".set_opacity(1.0)").count(), 1);
        let outside = scan::without(&code, &reveals);
        let outside: String = outside.split_whitespace().collect();
        assert!(!outside.contains(".set_opacity(1.0)"));
    }

    #[test]
    fn one_script_dispatches_every_envelope_each_in_its_own_try() {
        let envelopes = [r#"{"kind":"tabs"}"#, r#"{"); throw 1; ("}"#, "draft\nwith a newline"];
        let script = dispatch_script(&envelopes);
        assert_eq!(script.matches("__eitriDispatch(").count(), 3);
        let lines: Vec<_> = script.lines().skip(1).take(envelopes.len()).collect();
        assert_eq!(lines.len(), envelopes.len());
        for (line, envelope) in lines.into_iter().zip(envelopes) {
            let argument = line
                .strip_prefix("try { window.__eitriDispatch && window.__eitriDispatch(")
                .unwrap()
                .strip_suffix("); } catch (e) { if (!failed) { failed = true; firstError = e; } }")
                .unwrap();
            assert_eq!(serde_json::from_str::<String>(argument).unwrap(), envelope);
        }
    }

    #[test]
    fn a_throwing_dispatch_still_delivers_the_rest_and_reports_the_first_error() {
        let script = dispatch_script(&["first", "second", "third"]);
        let result = node_cache::command("node", std::path::Path::new(env!("OUT_DIR")))
            .arg("-e")
            .arg(
                r#"
const assert = require('node:assert/strict');
const vm = require('node:vm');
for (const first of [new Error('first'), undefined, null, false, 0]) {
    const seen = [];
    const context = vm.createContext({window: {__eitriDispatch(envelope) {
        seen.push(envelope);
        if (envelope === 'first') throw first;
        if (envelope === 'third') throw new Error('last');
    }}});
    for (let run = 0; run < 2; run++) {
        let failed = false;
        try { vm.runInContext(process.argv[1], context); }
        catch (e) { failed = true; assert.equal(e, first); }
        assert.equal(failed, true);
    }
    assert.deepEqual(seen, ['first', 'second', 'third', 'first', 'second', 'third']);
}
"#,
            )
            .arg(script)
            .output()
            .expect("Node.js runs the dispatch script");
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    }

    #[test]
    fn agent_panel_puts_envelopes_in_the_page_only_through_the_funnel() {
        // `PanelPage::send` and `AgentPanelHandle::dispatch` hand over what the cadence holds
        // before they send; `set_theme`'s own send is the other direct one and carries no stream
        // state. Any further direct send would let an envelope overtake a held one -- a snapshot
        // ahead of the events before it draws them twice. The one script that reaches the page is
        // the WebKit surface's own.
        the_panels_logic_sends_only_through_the_funnel(&panel_code());
        let shell = webkit_half();
        assert_eq!(
            shell.matches(".evaluate_javascript(").count(),
            1,
            "the WebKit half sends to the page outside `PageSurface::send`"
        );
        let surface = impl_blocks(&shell, "implPageSurfaceforWebKitPage");
        assert_eq!(surface.len(), 1);
        assert_eq!(surface[0].matches(".evaluate_javascript(").count(), 1);
        assert_eq!(shell.matches(".send_direct(").count(), 0);
    }

    /// Panics unless `panel`, the panel's logic, sends to a page only through `PanelPage`'s funnel.
    fn the_panels_logic_sends_only_through_the_funnel(panel: &str) {
        assert_eq!(
            panel.matches(".evaluate_javascript(").count(),
            0,
            "the panel's logic sends to the page outside the funnel"
        );
        let flat: String = panel.split_whitespace().collect();
        assert_eq!(flat.matches(".surface.send_many(").count(), 1);
        let page = impl_blocks(panel, "implPanelPage");
        assert_eq!(page.len(), 1);
        assert_eq!(
            page[0]
                .split_whitespace()
                .collect::<String>()
                .matches(".surface.send_many(")
                .count(),
            1
        );
        assert!(!flat.contains("sink().send_many("));
        assert!(
            flat.contains("page.flush();page.send_direct("),
            "AgentPanelHandle::dispatch hands over what is held first"
        );
        assert_eq!(
            panel.matches(".send_direct(").count(),
            2,
            "a direct send past the pacer other than `set_theme` and `dispatch`"
        );
        assert!(
            !panel.contains("pacer_for("),
            "the pacer is the page's own, never looked up by the page's view"
        );
    }

    #[test]
    fn a_send_past_the_funnel_in_a_second_file_of_the_panel_fails_the_scan() {
        use eitri_core::source_scan::Source;
        let file = |path: &str, text: &str| Source {
            path: path.to_owned(),
            text: text.to_owned(),
        };
        let funnel = "fn dispatch(page: &P) { page.flush(); page.send_direct(p); }\n\
                      fn set_theme(page: &P) { page.send_direct(t); }\n\
                      impl PanelPage { fn send_many(&self) { self.surface.send_many(p); } }\n";
        let clean = [file("panel/src/a.rs", funnel), file("panel/src/b.rs", "fn other() {}")];
        the_panels_logic_sends_only_through_the_funnel(&panel_code_of(&clean));
        let read = [
            file("panel/src/a.rs", funnel),
            file("panel/src/b.rs", "fn late(view: &W) { view.evaluate_javascript(s); }"),
        ];
        let code = panel_code_of(&read);
        let failure = std::panic::catch_unwind(|| the_panels_logic_sends_only_through_the_funnel(&code)).unwrap_err();
        let why = failure.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(why.contains("outside the funnel"), "{why}");
    }

    #[test]
    fn only_the_pumps_stream_payload_is_ever_held() {
        assert_eq!(
            panel_code().matches(".send_stream(").count(),
            1,
            "`send_stream` is the pump's alone; everything else is never delayed"
        );
        assert_eq!(webkit_half().matches(".send_stream(").count(), 0);
    }

    /// The code (comments and literals blanked, no test module) of the panel's logic: every file of
    /// `panel/src`, which holds the panel's message handler. The logic is spread over that crate's files, so
    /// a scan of it reads them all.
    fn panel_code() -> String {
        use eitri_core::source_scan as scan;
        let sources = scan::rust_sources(&["panel/src"]);
        scan::require_anchors(&sources, &["fn handle_inbound_message(", "struct AgentPanelState"]);
        panel_code_of(&sources)
    }

    /// The code of every file of `sources`, comments, literals and test modules left out, joined.
    fn panel_code_of(sources: &[eitri_core::source_scan::Source]) -> String {
        use eitri_core::source_scan as scan;
        sources
            .iter()
            .map(|source| {
                let code = scan::code_only(&source.text);
                scan::without(&code, &scan::modules(&code, "tests")) + "\n"
            })
            .collect()
    }

    /// The code (no test module) of the WebKit half: the one file under `shell/src` that defines `WebKitPage`.
    fn webkit_half() -> String {
        use eitri_core::source_scan as scan;
        let sources = scan::rust_sources(&["shell/src"]);
        let code = scan::code_only(&scan::file_with(&sources, "struct WebKitPage").text);
        scan::without(&code, &scan::modules(&code, "tests"))
    }

    /// The braced body of every `impl` whose header, with the whitespace removed, is `header_flat`.
    fn impl_blocks<'a>(code: &'a str, header_flat: &str) -> Vec<&'a str> {
        use eitri_core::source_scan as scan;
        code.match_indices("impl")
            .filter(|(at, _)| {
                !code[..*at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
            })
            .filter_map(|(at, _)| {
                let open = at + code[at..].find('{')?;
                let flat: String = code[at..open].split_whitespace().collect();
                (flat == header_flat).then(|| scan::braced(code, open))
            })
            .collect()
    }

    /// The one place a document is handed to the WebKit view hands it the base it was given: the panel's
    /// loads all name `PANEL_BASE_URI` (`eitri_panel::agent_panel`'s own test), so a `load_html` that
    /// substituted another base would undo them.
    #[test]
    fn the_webkit_page_hands_load_html_the_base_it_is_given() {
        use eitri_core::source_scan as scan;
        let code = webkit_half();
        assert_eq!(
            code.matches(".load_html(").count(),
            1,
            "a document load around PageSurface"
        );
        let surface = impl_blocks(&code, "implPageSurfaceforWebKitPage");
        assert_eq!(surface.len(), 1);
        let load_document = scan::functions(surface[0], "load_document");
        assert_eq!(load_document.len(), 1);
        let flat: String = load_document[0].split_whitespace().collect();
        assert!(flat.contains(".load_html(html,Some(base_uri))"), "{flat}");
    }

    /// A hold keeps the application dispatching after activation until a source releases it.
    #[test]
    #[ignore = "runs a real gio main loop on the default main context; must not race the rest of the suite"]
    fn a_hold_keeps_the_application_running_after_its_last_window() {
        let _turn = crate::layout_state::default_context_turn();
        use gtk4::gio;
        let released = Rc::new(Cell::new(false));
        let held = gio::Application::new(None, gio::ApplicationFlags::NON_UNIQUE);
        let observed = released.clone();
        held.connect_activate(move |app| {
            let hold = app.hold();
            let observed = observed.clone();
            gtk4::glib::idle_add_local_once(move || {
                observed.set(true);
                drop(hold);
            });
        });
        let expired = Rc::new(Cell::new(false));
        let expired_in_timer = expired.clone();
        let quitting = held.clone();
        let guard = gtk4::glib::timeout_add_local_once(Duration::from_secs(60), move || {
            expired_in_timer.set(true);
            quitting.quit();
        });
        held.run_with_args(&["shell-hold"]);
        if let Some(source) = gtk4::glib::MainContext::default().find_source_by_id(&guard) {
            source.destroy();
        }
        assert!(!expired.get(), "the application never released its hold");
        assert!(released.get(), "run returned before the hold's release source ran");
    }

    /// The document this panel loads -- at startup, and again on every `reload_document()` -- has to
    /// actually carry the frontend and the global Rust dispatches into. A stale or truncated
    /// `agent-ui/web/dist/index.html` (build.rs's mtime freshness check going wrong, a half-written
    /// build output) would produce a WebView that loads without error and can never receive a single
    /// envelope -- which presents exactly as the wedged panel `reload_document` exists to recover
    /// from, so the recovery would silently reproduce the fault.
    ///
    /// What this does NOT prove: that the reload itself works. Re-injection is a real `load_html`
    /// call on a real `WebView`. `WebViewExt::reload()` does NOT work for a substitute-data load
    /// like this one.
    #[test]
    fn the_embedded_panel_document_carries_the_frontend_and_its_dispatch_entry_point() {
        assert!(
            AGENT_UI_HTML.contains("__eitriDispatch"),
            "the embedded document never installs the global Rust pushes into -- every envelope would be dropped"
        );
        assert!(
            AGENT_UI_HTML.contains("eitriAgent"),
            "the embedded document never posts through the script-message handler -- no command could reach Rust"
        );
    }

    /// The first frame of a freshly loaded document must already be in nvim's colours: the theme
    /// is parsed before the script that renders anything, and nothing else in the document moves.
    #[test]
    fn the_panel_document_carries_its_theme_before_its_script() {
        let tokens = eitri_core::theme::ThemeTokens::fallback();
        let html = PANEL_DOCUMENT.themed(&tokens.css_vars());
        let csp_at = html
            .find("<meta http-equiv=\"Content-Security-Policy\"")
            .expect("the CSP meta is inserted");
        let style_at = html
            .find("<style id=\"nv-theme\">")
            .expect("the theme block is inserted");
        let script_at = html.find("<script").expect("the single-file build inlines its script");
        assert!(
            csp_at < style_at,
            "the CSP must be in force before the theme style, or it would not cover it"
        );
        assert!(
            style_at < script_at,
            "the theme must be parsed before the script that renders"
        );
        assert_eq!(html.matches("<style id=\"nv-theme\">").count(), 1);
        assert!(html.contains(&format!("--nv-bg:{};", tokens.bg.hex())));
        let end = style_at + html[style_at..].find("</style>").unwrap() + "</style>".len();
        // The CSP meta and the theme style are inserted back to back at the same point `<head>`
        // used to sit -- removing both must reconstruct the untouched embedded document.
        assert_eq!(format!("{}{}", &html[..csp_at], &html[end..]), AGENT_UI_HTML);
    }

    /// The CSP meta is the very first thing inside `<head>` -- nothing (not even the theme style)
    /// may load before it -- and its `content` is exactly the policy the WebView builder applies, so
    /// the two copies cannot drift apart (see `panel_content_security_policy`).
    #[test]
    fn the_panel_documents_csp_meta_is_first_in_head_and_matches_the_policy_constant() {
        let tokens = eitri_core::theme::ThemeTokens::fallback();
        let html = PANEL_DOCUMENT.themed(&tokens.css_vars());
        let head_at = html.find("<head>").expect("the document has a <head>");
        let after_head = head_at + "<head>".len();
        assert!(
            html[after_head..].starts_with("<meta http-equiv=\"Content-Security-Policy\""),
            "the CSP meta must be the very first thing after <head>, before even the theme style"
        );
        let expected_meta = format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">",
            panel_content_security_policy()
        );
        assert!(html.contains(&expected_meta), "{html}");
        assert_eq!(html.matches("Content-Security-Policy").count(), 1);
    }

    /// Pins the policy string itself against silent drift, and each directive's presence against
    /// the reasoning in `panel_content_security_policy`'s doc comment: `default-src 'none'` closes
    /// everything not named, scripts are only the bundle's own (by hash), and nothing here reopens
    /// network access for the panel (`connect-src`, `frame-src`, `object-src`, `media-src` all
    /// `'none'`; images/fonts limited to `data:`).
    #[test]
    fn the_panel_csp_closes_every_directive_it_does_not_explicitly_reopen() {
        let policy = panel_content_security_policy();
        let hashes = eitri_panel::panel_csp::inline_script_hashes(AGENT_UI_HTML)
            .expect("the embedded bundle's scripts can be pinned")
            .join(" ");
        assert_eq!(
            policy,
            format!(
                "default-src 'none'; script-src {hashes}; style-src 'unsafe-inline'; img-src data:; \
                 font-src data:; media-src 'none'; connect-src 'none'; frame-src 'none'; object-src 'none'; \
                 form-action 'none'; base-uri 'none'"
            )
        );
        assert!(policy.starts_with("default-src 'none';"));
        for directive in [
            "connect-src 'none'",
            "frame-src 'none'",
            "object-src 'none'",
            "media-src 'none'",
        ] {
            assert!(policy.contains(directive), "{directive} missing from {policy}");
        }
        // No directive allows an https:/http: remote load -- every source list is 'none', a hash, an
        // inline keyword for styles, or `data:`. Base64 has no `*`, so a hash cannot trip the last one.
        assert!(!policy.contains("https:"));
        assert!(!policy.contains("http:"));
        assert!(!policy.contains('*'));
    }

    /// The policy's `script-src` names exactly the bundle's inline script, by a hash computed here a
    /// second time without the extractor: the first `<script` start tag's body, hashed with `sha2`
    /// rather than GLib. If a rebuilt bundle and the pinned hash ever disagree, this fails instead of
    /// the panel silently never starting.
    #[test]
    fn the_panel_csp_pins_the_embedded_bundles_script_by_hash() {
        use sha2::Digest;
        let tag_at = AGENT_UI_HTML.find("<script").expect("the bundle inlines a script");
        let body_at = tag_at + AGENT_UI_HTML[tag_at..].find('>').expect("its start tag ends") + 1;
        let body_end = body_at + AGENT_UI_HTML[body_at..].find("</script").expect("it is closed");
        let expected = format!(
            "'sha256-{}'",
            gtk4::glib::base64_encode(&sha2::Sha256::digest(&AGENT_UI_HTML.as_bytes()[body_at..body_end]))
        );
        let hashes = eitri_panel::panel_csp::inline_script_hashes(AGENT_UI_HTML);
        assert!(
            matches!(&hashes, Ok(list) if !list.is_empty()),
            "the embedded bundle's scripts cannot be pinned: {hashes:?}"
        );
        let policy = panel_content_security_policy();
        let script_src = policy
            .split(';')
            .map(str::trim)
            .find_map(|directive| directive.strip_prefix("script-src "))
            .expect("the policy has a script-src directive");
        let sources: Vec<&str> = script_src.split_whitespace().collect();
        assert_eq!(sources.first().copied(), Some(expected.as_str()), "{policy}");
        assert_eq!(Ok(sources.iter().map(ToString::to_string).collect::<Vec<_>>()), hashes);
    }

    /// Scripts are allowed only by hash: no keyword or scheme in `script-src` that would let an
    /// injected inline handler, `javascript:` URL or `<script>` run.
    #[test]
    fn the_panel_csp_script_src_allows_nothing_but_hashes() {
        let policy = panel_content_security_policy();
        assert!(policy.starts_with("default-src 'none';"), "{policy}");
        let script_src = policy
            .split(';')
            .map(str::trim)
            .find_map(|directive| directive.strip_prefix("script-src "))
            .expect("the policy has a script-src directive");
        let sources: Vec<&str> = script_src.split_whitespace().collect();
        assert!(!sources.is_empty(), "{policy}");
        for source in sources {
            for forbidden in [
                "'unsafe-inline'",
                "'unsafe-eval'",
                "'unsafe-hashes'",
                "'strict-dynamic'",
            ] {
                assert_ne!(source, forbidden, "{policy}");
            }
            let digest = source
                .strip_prefix("'sha256-")
                .and_then(|rest| rest.strip_suffix('\''))
                .unwrap_or_else(|| panic!("script-src allows something other than a hash: {source} in {policy}"));
            // A SHA-256 digest is 32 bytes: 44 base64 characters, the last one padding.
            assert!(
                digest.len() == 44
                    && digest.ends_with('=')
                    && digest
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')),
                "not a SHA-256 digest: {source} in {policy}"
            );
        }
    }

    /// The `WebView` itself must be built with the same policy as a floor the page cannot loosen --
    /// source-scanned the same way
    /// `the_panel_document_is_loaded_in_a_secure_context_that_never_resolves` pins `load_html`,
    /// since constructing a real `WebView` needs a running WebKitGTK display this crate's tests do
    /// not have.
    #[test]
    fn the_webview_builder_applies_the_content_security_policy() {
        let source = include_str!("agent_panel.rs");
        let fn_at = source
            .find("fn build_chat_page(")
            .expect("every chat page is built by build_chat_page");
        let builder_at = source[fn_at..]
            .find("WebView::builder()")
            .map(|i| fn_at + i)
            .expect("the panel's WebView is built through WebView::builder()");
        let build_at = source[builder_at..]
            .find(".build()")
            .map(|i| builder_at + i)
            .expect("the builder chain ends in .build()");
        let chain = &source[builder_at..build_at];
        assert!(
            chain.contains(".default_content_security_policy(panel_content_security_policy())"),
            "the WebView builder chain never applies the panel's CSP: {chain}"
        );
    }

    /// A dropped file keeps its path and is named by its base name; one with no path (not on this computer) is still
    /// named, and the panel makes it a failed chip.
    #[test]
    fn a_dropped_file_is_named_by_its_base_name() {
        assert_eq!(
            dropped_file(
                Some(PathBuf::from("/home/u/Pictures/shot.png")),
                Some(PathBuf::from("shot.png"))
            ),
            eitri_core::tab_set::DroppedFile {
                path: Some(PathBuf::from("/home/u/Pictures/shot.png")),
                name: "shot.png".into(),
            }
        );
        assert_eq!(
            dropped_file(Some(PathBuf::from("/tmp/a.webp")), None).name,
            "a.webp",
            "the path's own name when the file gives none"
        );
        assert_eq!(
            dropped_file(None, Some(PathBuf::from("far.png"))),
            eitri_core::tab_set::DroppedFile {
                path: None,
                name: "far.png".into(),
            }
        );
    }

    /// A drop hands the panel the files this computer has, as requests to the window's desk; a drop of links alone
    /// (nothing native) is declined with nothing read, so it leaves no failed chip holding Send.
    #[test]
    fn a_drop_hands_the_panel_only_the_files_this_computer_has() {
        let handle = AgentPanelHandle::for_host_test(Rc::new(CountingPage::default()));
        let (desk, end) = eitri_core::tab_set::AttachmentDesk::channels();
        handle.install_attachments(desk);
        assert!(
            !take_drop(&handle, ViewId::BASE, [(None, Some(PathBuf::from("example.com")))]),
            "links alone are declined"
        );
        assert!(end.requests.try_recv().is_err());
        assert!(take_drop(
            &handle,
            ViewId::BASE,
            [
                (Some(PathBuf::from("/p/one.png")), Some(PathBuf::from("one.png"))),
                (None, Some(PathBuf::from("link"))),
            ],
        ));
        let Ok(eitri_core::tab_set::DeskRequest::ImportFile { path, .. }) =
            end.requests.recv_timeout(Duration::from_secs(10))
        else {
            panic!("the file goes to the desk")
        };
        assert_eq!(path, PathBuf::from("/p/one.png"));
        assert!(end.requests.try_recv().is_err(), "the link is not");
    }

    /// Every chat page takes file drops through the host's own target, ahead of WebKit's: the page never sees a path.
    #[test]
    fn every_chat_page_takes_file_drops_in_the_capture_phase() {
        let source = include_str!("agent_panel.rs");
        let code = eitri_core::rust_mask::code_only(source);
        let fn_at = code.find(concat!("fn build_chat_page", "(")).expect("build_chat_page");
        let body = eitri_core::source_scan::braced(&code, fn_at + code[fn_at..].find('{').unwrap());
        assert!(
            body.contains(concat!("accept_file_drops", "(&webview, handle, view)")),
            "{body}"
        );
        let target_at = code
            .find(concat!("fn accept_file_drops", "("))
            .expect("accept_file_drops");
        let target = eitri_core::source_scan::braced(&code, target_at + code[target_at..].find('{').unwrap());
        assert!(target.contains("gdk::FileList::static_type()"));
        assert!(target.contains("PropagationPhase::Capture"));
        assert!(target.contains("is_native()"), "no path is asked of a remote file");
    }

    /// The panel's WebView uses an ephemeral `NetworkSession` with a closed loopback proxy,
    /// so requests that pass the CSP and sanitizer still cannot leave.
    /// Check the builder source because constructing a WebView requires a display.
    /// The scan ends at the first page's `.build()`; pages built with a related view inherit
    /// that page's session.
    #[test]
    fn the_webview_builder_applies_the_network_proxy_backstop() {
        assert_eq!(PANEL_NETWORK_PROXY_URI, "http://127.0.0.1:9");
        let source = include_str!("agent_panel.rs");
        // Scoped to `build_chat_page`'s own body, ending at the WebView `.build()` call -- never
        // the whole file. `source` (the whole file, via `include_str!`) includes this very test's own
        // string literals, so searching all of `source` for e.g. "NetworkSession::new_ephemeral()"
        // would always find a match in the assertion below regardless of what the production code
        // does: a mutation that deleted the real call, or swapped in a persistent `NetworkSession`,
        // would still leave this test green. `fn_at` keeps the needles below restricted to code that
        // actually ran before the WebView was built.
        let fn_at = source
            .find("fn build_chat_page(")
            .expect("every chat page is built by build_chat_page");
        let builder_at = source[fn_at..]
            .find("WebView::builder()")
            .map(|i| fn_at + i)
            .expect("the panel's WebView is built through WebView::builder()");
        let build_at = source[builder_at..]
            .find(".build()")
            .map(|i| builder_at + i)
            .expect("the builder chain ends in .build()");
        let scope = &source[fn_at..build_at];
        let chain = &source[builder_at..build_at];
        assert!(
            chain.contains(".network_session(&network_session)"),
            "the WebView builder chain never installs the ephemeral network session: {chain}"
        );
        assert!(
            scope.contains("NetworkSession::new_ephemeral()"),
            "the backstop session must be ephemeral: no cookies, cache or storage"
        );
        assert!(
            scope.contains("NetworkProxyMode::Custom")
                && scope.contains("NetworkProxySettings::new(Some(PANEL_NETWORK_PROXY_URI)"),
            "the ephemeral session must be pointed at the unreachable proxy, not left on WebKit's default"
        );
    }

    /// The files under `shell/src` whose own pages are not chat pages: the grid probe's test pages, the Lua
    /// panels and the plugin pages (each with its own scheme, policy and bridge, `plugin_page.rs`).
    /// Other page builders are pinned individually in the constructor scan.
    const NOT_CHAT_PAGES: &[&str] = &[
        "shell/src/grid_probe/",
        "shell/src/lua/panel.rs",
        "shell/src/plugin_page.rs",
    ];

    /// What builds a page, or hands it a message bridge.
    const PAGE_MAKERS: &[&str] = &[
        "WebView::builder()",
        "WebView::new(",
        "UserContentManager::new()",
        "register_script_message_handler",
    ];

    /// Every chat page comes from `build_chat_page`: in the code of `shell/src` (comments, literals and
    /// test modules blanked), outside the exempt page files, a `WebView` is built, a content manager made
    /// and a message handler registered once each inside `build_chat_page`'s body. The private diagram
    /// renderer has exactly one separate view, content manager and readiness message handler (`ready`/`failed`). The
    /// "Open on a host…" chooser (`project_start/remote.rs`) has one more, built with the panel's own content security
    /// policy and blackhole proxy on an ephemeral session, its navigation held to its entry page, downloads cancelled
    /// and no new windows, whose one handler takes only that page's answers. Any other constructor would be a page
    /// without the policy, or with a handler that answers for some other view.
    #[test]
    fn every_chat_page_is_built_by_the_one_constructor() {
        use eitri_core::source_scan as scan;
        let sources = scan::rust_sources(&["shell/src"]);
        for exempt in NOT_CHAT_PAGES {
            assert!(
                sources.iter().any(|source| source.path.starts_with(exempt)),
                "{exempt} is not under shell/src any more: the list names nothing"
            );
        }
        scan::require_anchors(&sources, &["fn build_chat_page("]);
        let mut found: Vec<(String, &str, usize)> = Vec::new();
        let mut in_constructor = std::collections::BTreeMap::new();
        for source in &sources {
            if NOT_CHAT_PAGES.iter().any(|exempt| source.path.starts_with(exempt)) {
                continue;
            }
            let code = scan::code_only(&source.text);
            let code = scan::without(&code, &scan::modules(&code, "tests"));
            for maker in PAGE_MAKERS {
                let count = code.matches(maker).count();
                if count > 0 {
                    found.push((source.path.clone(), maker, count));
                }
            }
            for body in scan::functions(&code, "build_chat_page") {
                for maker in PAGE_MAKERS {
                    *in_constructor.entry(*maker).or_insert(0) += body.matches(maker).count();
                }
            }
        }
        let expected: Vec<(String, &str, usize)> = [
            ("shell/src/agent_panel.rs", "WebView::builder()", 1),
            ("shell/src/agent_panel.rs", "UserContentManager::new()", 1),
            ("shell/src/agent_panel.rs", "register_script_message_handler", 1),
            ("shell/src/diagram_renderer.rs", "WebView::builder()", 1),
            ("shell/src/diagram_renderer.rs", "UserContentManager::new()", 1),
            ("shell/src/diagram_renderer.rs", "register_script_message_handler", 1),
            ("shell/src/project_start/remote.rs", "WebView::builder()", 1),
            ("shell/src/project_start/remote.rs", "UserContentManager::new()", 1),
            (
                "shell/src/project_start/remote.rs",
                "register_script_message_handler",
                1,
            ),
        ]
        .into_iter()
        .map(|(path, maker, count)| (path.to_string(), maker, count))
        .collect();
        let mut found_sorted = found.clone();
        found_sorted.sort();
        let mut expected_sorted = expected;
        expected_sorted.sort();
        assert_eq!(
            found_sorted, expected_sorted,
            "unexpected page constructor or message handler"
        );
        for maker in [
            "WebView::builder()",
            "UserContentManager::new()",
            "register_script_message_handler",
        ] {
            assert_eq!(
                in_constructor.get(maker),
                Some(&1),
                "{maker} is not inside build_chat_page"
            );
        }
    }

    /// The `eitriAgent` handler is the only place a message's page is decided, and it decides it from
    /// the view the page was built for: `build_chat_page` takes `view: ViewId`, its message closure
    /// hands that `view` to `page_message`, and no message is ever said to come from a fixed view.
    #[test]
    fn the_message_handler_carries_the_pages_own_view() {
        use eitri_core::source_scan as scan;
        let raw = include_str!("agent_panel.rs");
        let production = raw.split("#[cfg(test)]\nmod tests {").next().unwrap_or_default();
        assert_eq!(
            production
                .matches("register_script_message_handler(\"eitriAgent\", None)")
                .count(),
            1,
            "the page's bridge is registered once"
        );
        assert_eq!(
            production
                .matches("connect_script_message_received(Some(\"eitriAgent\")")
                .count(),
            1,
            "the page's bridge is heard once"
        );
        let code = scan::code_only(raw);
        let code = scan::without(&code, &scan::modules(&code, "tests"));
        let fn_at = code.find("fn build_chat_page(").expect("build_chat_page is defined");
        let open = fn_at + code[fn_at..].find('{').expect("its body");
        let signature: String = code[fn_at..open].split_whitespace().collect();
        assert!(signature.contains("view:ViewId"), "{signature}");
        let bodies = scan::functions(&code, "build_chat_page");
        assert_eq!(bodies.len(), 1);
        let body: String = bodies[0].split_whitespace().collect();
        let heard_at = body
            .find(".connect_script_message_received(")
            .expect("the page's messages are heard in build_chat_page");
        let closure = &body[heard_at..];
        let closure = &closure[..closure.find("});").expect("the closure ends")];
        assert!(
            closure.contains("move|"),
            "the view is moved into the handler: {closure}"
        );
        assert!(closure.contains(".page_message(view,"), "{closure}");
        assert_eq!(body.matches(".page_message(").count(), 1, "{body}");
        for call in ["page_message(", "link_clicked(", "page_shown(", "page_gone("] {
            for (at, _) in code.match_indices(call) {
                let rest: String = code[at + call.len()..].split_whitespace().collect();
                assert!(
                    !rest.starts_with("ViewId::"),
                    "a page's {call}..) names a fixed view, not its own"
                );
            }
        }
        assert_eq!(code.matches("fn build_chat_page(").count(), 1);
    }

    /// GLib's own SHA-256 and base64 are an independent oracle for the hash the policy pins.
    #[test]
    fn the_hash_matches_glibs() {
        let mut big = Vec::new();
        for i in 0..(1 << 20) {
            big.push((i % 251) as u8);
        }
        for data in [&b""[..], b"abc", b"window.__eitriDispatch(1)", &big] {
            let mut checksum = gtk4::glib::Checksum::new(gtk4::glib::ChecksumType::Sha256).unwrap();
            checksum.update(data);
            let glib = gtk4::glib::base64_encode(&checksum.digest()).to_string();
            assert_eq!(eitri_panel::panel_csp::sha256_base64(data), glib);
        }
    }

    /// A page for the pump tests: visible, and it keeps what it is sent.
    #[derive(Default)]
    struct CountingPage {
        sent: std::cell::RefCell<Vec<String>>,
    }

    impl eitri_panel::panel_page::PageSurface for CountingPage {
        fn send(&self, envelope_json: &str) {
            self.sent.borrow_mut().push(envelope_json.to_owned());
        }
        fn is_visible(&self) -> bool {
            true
        }
        fn load_document(&self, _html: &str, _base_uri: &str) {}
        fn set_background(&self, _rgb: [u8; 3]) {}
    }

    /// Advances the pump's clock and dispatches its actual GLib sources for a fixed number of turns.
    fn iterate_for(turns: u64) {
        let context = gtk4::glib::MainContext::default();
        for _ in 0..turns {
            TEST_PUMP.with(|slot| {
                let registered = slot.borrow();
                let weak = registered.as_ref().expect("a watched pump was registered");
                let Some(pump) = weak.upgrade() else {
                    return;
                };
                pump.now.set(pump.now.get() + Duration::from_millis(100));
                if let Some(id) = pump.timer.borrow().as_ref() {
                    let source = context.find_source_by_id(id).expect("the armed timer exists");
                    // SAFETY: the source is live and belongs to this context's owning thread.
                    unsafe { gtk4::glib::ffi::g_source_set_ready_time(source.to_glib_none().0, 0) };
                };
            });
            context.iteration(false);
            std::thread::yield_now();
        }
    }

    fn iterate_until(done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        for _ in 0..100_000 {
            if done() {
                return;
            }
            assert!(Instant::now() < deadline, "the pump never handled its wake");
            iterate_for(1);
        }
        panic!("the pump exceeded 100000 dispatch turns");
    }

    #[test]
    fn the_pump_arms_a_due_deadline_without_debouncing() {
        let _turn = crate::layout_state::default_context_turn();
        let context = gtk4::glib::MainContext::default();
        let _owner = context.acquire().expect("the default context");
        let handle = AgentPanelHandle::for_host_test(Rc::new(CountingPage::default()));
        handle.page_message(ViewId::BASE, r#"{"type":"ready","request_id":"r1"}"#);
        start_pump_timer(handle.clone());
        // Finish the startup tick before raising a wake: an earlier armed timer needs no replacement.
        iterate_for(300);
        assert!(handle.ticks_run() > 0, "the startup tick ran");
        TEST_PUMP.with(|slot| {
            let pump = slot.borrow().as_ref().unwrap().upgrade().unwrap();
            assert_eq!(pump.schedule.borrow().armed(), None, "the startup schedule is idle");
            assert!(pump.timer.borrow().is_none(), "no startup timer remains");
            assert!(pump.watch.borrow().is_some(), "the wake descriptor is watched");
            pump.now.set(pump.now() + Duration::from_secs(10));
            pump.wake_wait.set(None);
        });
        handle.wake();
        iterate_until(|| {
            TEST_PUMP.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .wake_wait
                    .get()
                    .is_some()
            })
        });
        TEST_PUMP.with(|slot| {
            assert_eq!(
                slot.borrow().as_ref().unwrap().upgrade().unwrap().wake_wait.get(),
                Some(Duration::ZERO),
                "the wake's due timer has no wait"
            );
        });
        let _watch = handle.shutdown();
        iterate_for(1);
    }

    /// An idle panel (a ready page, one empty tab, nothing happening) on the real pump and glib's loop:
    /// no ticks across repeated timer opportunities.
    #[test]
    fn an_idle_panel_is_not_ticked() {
        let _turn = crate::layout_state::default_context_turn();
        let context = gtk4::glib::MainContext::default();
        let _owner = context.acquire().expect("glib's default main context");
        let page = std::rc::Rc::new(CountingPage::default());
        let handle = AgentPanelHandle::for_host_test(page.clone());
        handle.page_message(ViewId::BASE, r#"{"type":"ready","request_id":"r1"}"#);
        start_pump_timer(handle.clone());
        iterate_for(300);
        let before = handle.ticks_run();
        iterate_for(1000);
        let ticks = handle.ticks_run() - before;

        assert!(ticks <= 1, "an idle panel ticked {ticks} times over 1000 turns");

        // A call into the panel is still answered by a tick, at once, and then it is quiet again.
        let sent = page.sent.borrow().len();
        let before = handle.ticks_run();
        TEST_PUMP.with(|slot| {
            let pump = slot.borrow().as_ref().unwrap().upgrade().unwrap();
            assert_eq!(
                pump.schedule.borrow().armed(),
                None,
                "the idle wake must arm a new timer"
            );
            assert!(pump.timer.borrow().is_none());
            pump.wake_wait.set(None);
        });
        handle.new_tab();
        iterate_until(|| {
            TEST_PUMP.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .unwrap()
                    .upgrade()
                    .unwrap()
                    .wake_wait
                    .get()
                    .is_some()
            })
        });
        TEST_PUMP.with(|slot| {
            assert_eq!(
                slot.borrow().as_ref().unwrap().upgrade().unwrap().wake_wait.get(),
                Some(Duration::ZERO),
                "the wake arms an immediate tick"
            );
        });
        iterate_until(|| handle.ticks_run() > before);
        assert!(handle.ticks_run() > before, "the call woke the tick");
        assert!(page.sent.borrow().len() > sent, "and what it changed reached the page");
        let before = handle.ticks_run();
        iterate_for(500);
        assert!(handle.ticks_run() - before <= 1, "quiet again");

        // The close stops it for good.
        let _watch = handle.shutdown();
        iterate_for(100);
        let before = handle.ticks_run();
        handle.wake();
        iterate_for(200);
        assert_eq!(handle.ticks_run(), before, "nothing runs after the close");
    }

    /// An editor that refuses every call at once: an open comes back answered, with no nvim to run.
    struct RefusingEditor;

    impl eitri_core::editor_rpc::EditorRpc for RefusingEditor {
        fn exec_lua(&self, _: &'static str, _: Vec<rmpv::Value>) -> eitri_core::nvim_rpc::Pending {
            eitri_core::nvim_rpc::Pending::failed(eitri_core::nvim_rpc::RpcError::Unavailable("test".into()))
        }

        fn target(&self) -> Option<u64> {
            Some(1)
        }
    }

    /// A hub has no page, so nothing else ticks its panel: a chat window's open reaches window 1's overlay and only
    /// this pump answers it, on the link, once the overlay has an outcome.
    #[test]
    fn a_page_free_window_pumps_the_reviews_its_editor_serves() {
        use eitri_core::review_editor::{LinkedEvent, OverlayCall, Owner, ShowMeta, Window};
        use eitri_core::wm::PeerId;
        use eitri_panel::agent_panel::ReviewSettled;
        const CHAT_WINDOW: PeerId = PeerId(16);

        let _turn = crate::layout_state::default_context_turn();
        let context = gtk4::glib::MainContext::default();
        let _owner = context.acquire().expect("glib's default main context");
        let handle = AgentPanelHandle::for_host_test_without_pages();
        handle.set_editor_rpc(Rc::new(RefusingEditor));
        handle.set_review_owner(|| Some(Owner::Embedded));
        let heard = Rc::new(RefCell::new(Vec::new()));
        let hearing = heard.clone();
        handle.on_pair_outbound(move |out| hearing.borrow_mut().push(out));
        assert_eq!(handle.wake_fd(), None, "a window with no page has nothing to wake for");
        assert!(!handle.tick(), "and nothing to tick for");

        start_review_pump(&handle);
        assert!(handle.wake_fd().is_some());
        handle.with_turn_review(&mut |flow, _, rpc| {
            let call = OverlayCall::OpenAndShow {
                request_id: format!("w{}:7", CHAT_WINDOW.0),
                path: "/p/a.rs".into(),
                line: None,
                meta: ShowMeta {
                    tab: 1,
                    session: "s1".into(),
                    turn: 1,
                    scope: eitri_core::turn_review::Scope::Turn,
                },
                hunks: None,
            };
            let overlay = flow.local_overlay().expect("window 1 owns the overlay");
            overlay.call_for(
                rpc.expect("an editor"),
                call,
                Window::Linked(CHAT_WINDOW),
                Instant::now(),
            );
            ReviewSettled::default()
        });
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while heard.borrow().is_empty() {
            assert!(Instant::now() < deadline, "the open was never answered");
            iterate_for(5);
        }
        let linked: Vec<LinkedEvent> = heard
            .borrow()
            .iter()
            .flat_map(|out: &eitri_panel::agent_panel::PairOutbound| {
                out.linked.get(&CHAT_WINDOW).cloned().unwrap_or_default()
            })
            .collect();
        assert!(
            matches!(
                &linked[..],
                [LinkedEvent::Answered {
                    op_id: 7,
                    result: Err(_)
                }]
            ),
            "{linked:?}"
        );

        // The close stops it for good.
        let _watch = handle.shutdown();
        iterate_for(100);
        let before = handle.ticks_run();
        handle.wake();
        iterate_for(200);
        assert_eq!(handle.ticks_run(), before, "nothing runs after the close");
    }

    #[test]
    fn a_timer_never_fires_before_its_deadline() {
        let now = Instant::now();
        let ms = std::time::Duration::from_millis;
        assert_eq!(timer_wait(now + std::time::Duration::from_micros(33_400), now), ms(34));
        assert_eq!(timer_wait(now + ms(33), now), ms(33), "a whole millisecond stays");
        assert_eq!(timer_wait(now + std::time::Duration::from_nanos(1), now), ms(1));
        assert_eq!(timer_wait(now, now + ms(5)), ms(0), "a deadline passed fires at once");
    }
}
