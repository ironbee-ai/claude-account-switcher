//! The panel that opens under the menu bar icon.
//!
//! It is a borderless window holding a web view, so the look lives in
//! `popover.html`. The page draws whatever JSON it is handed and reports
//! clicks back as short messages; it reads and decides nothing itself.

use std::time::{Duration, Instant};

use anyhow::Result;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSScreen, NSWindow};
use objc2_foundation::{NSPoint, NSRect};
use tao::dpi::LogicalSize;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::platform::macos::{WindowBuilderExtMacOS, WindowExtMacOS};
use tao::window::{Window, WindowBuilder, WindowId};
use wry::{WebView, WebViewBuilder};

use crate::UserEvent;

/// Width of the panel, and the tallest it may grow, in points.
const WIDTH: f64 = 390.0;
const MAX_HEIGHT: f64 = 720.0;
/// Space between the menu bar and the panel, and between the panel and the
/// edge of the screen, in points.
const GAP: f64 = 6.0;
const MARGIN: f64 = 8.0;
/// Clicking the icon while the panel is open first takes focus away from the
/// panel, which closes it, and then arrives as a click, which would open it
/// again. A click this soon after closing is that same click.
const REOPEN_GUARD: Duration = Duration::from_millis(350);

pub struct Panel {
    window: Window,
    webview: WebView,
    /// The page has loaded and can be handed content.
    ready: bool,
    /// The JSON the page should be showing.
    content: Option<String>,
    closed_at: Option<Instant>,
}

impl Panel {
    pub fn new(target: &EventLoopWindowTarget<UserEvent>, proxy: EventLoopProxy<UserEvent>) -> Result<Self> {
        let window = WindowBuilder::new()
            .with_title("Claude accounts")
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_always_on_top(true)
            .with_visible_on_all_workspaces(true)
            .with_visible(false)
            .with_has_shadow(true)
            .with_inner_size(LogicalSize::new(WIDTH, 420.0))
            .build(target)?;
        let webview = WebViewBuilder::new()
            .with_transparent(true)
            // The panel is not the key window when it is first clicked.
            .with_accept_first_mouse(true)
            .with_html(include_str!("popover.html"))
            .with_ipc_handler(move |message| {
                let _ = proxy.send_event(UserEvent::Page(message.body().clone()));
            })
            .build(&window)?;
        Ok(Self { window, webview, ready: false, content: None, closed_at: None })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    /// Open under the icon, or close if it is open.
    pub fn toggle(&mut self) {
        if self.window.is_visible() {
            self.close();
        } else if self.closed_at.is_none_or(|at| at.elapsed() > REOPEN_GUARD) {
            self.open();
        }
    }

    /// Open just below the menu bar, centred on the pointer: the pointer is
    /// on the icon when the icon has just been clicked.
    ///
    /// The position is worked out from AppKit's own screens, in points. The
    /// icon rectangle the tray library reports is scaled by one screen's
    /// factor and lands off-screen when a Retina and a non-Retina display
    /// are used together.
    pub fn open(&mut self) {
        if let Some(main_thread) = MainThreadMarker::new() {
            let pointer = NSEvent::mouseLocation();
            let screens = NSScreen::screens(main_thread);
            let screen = screens
                .iter()
                .find(|screen| contains(screen.frame(), pointer))
                .or_else(|| NSScreen::mainScreen(main_thread));
            if let Some(screen) = screen {
                let (frame, usable) = (screen.frame(), screen.visibleFrame());
                // The usable area ends where the menu bar begins. AppKit
                // measures up from the bottom, so that edge is its top.
                let below_menu_bar = usable.origin.y + usable.size.height - GAP;
                let leftmost = frame.origin.x + MARGIN;
                let rightmost = frame.origin.x + frame.size.width - WIDTH - MARGIN;
                let left = (pointer.x - WIDTH / 2.0).clamp(leftmost, rightmost.max(leftmost));
                // SAFETY: tao hands out its NSWindow, which lives as long as
                // `self.window`, and this runs on the main thread.
                let window = unsafe { &*self.window.ns_window().cast::<NSWindow>() };
                window.setFrameTopLeftPoint(NSPoint::new(left, below_menu_bar));
            }
        }
        self.window.set_visible(true);
        // The glasses fill from empty each time the panel opens.
        let _ = self.webview.evaluate_script("window.opened && window.opened()");
        // Focus is what lets a click elsewhere close the panel again.
        self.window.set_focus();
    }

    pub fn close(&mut self) {
        if self.window.is_visible() {
            self.window.set_visible(false);
            self.closed_at = Some(Instant::now());
        }
    }

    /// The page finished loading: hand it what it should be showing.
    pub fn page_ready(&mut self) {
        self.ready = true;
        self.push();
    }

    /// Replace what the panel shows.
    pub fn show(&mut self, json: String) {
        self.content = Some(json);
        self.push();
    }

    fn push(&self) {
        if let (true, Some(json)) = (self.ready, &self.content) {
            // JSON is valid JavaScript except for two line separators.
            let json = json.replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029");
            let _ = self.webview.evaluate_script(&format!("window.render({json})"));
        }
    }

    /// Make the window as tall as the page says its content is.
    pub fn fit(&self, content_height: f64) {
        if content_height.is_finite() && content_height > 0.0 {
            self.window.set_inner_size(LogicalSize::new(WIDTH, content_height.min(MAX_HEIGHT)));
        }
    }
}

fn contains(frame: NSRect, point: NSPoint) -> bool {
    (frame.origin.x..frame.origin.x + frame.size.width).contains(&point.x)
        && (frame.origin.y..frame.origin.y + frame.size.height).contains(&point.y)
}
