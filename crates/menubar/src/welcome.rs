//! The window a new install opens: what cas is about to change in Claude
//! Code's settings, and one button that makes the changes.
//!
//! Like the panel, it is a web view whose look lives in `welcome.html`. The
//! page only asks; the work happens here and the result is handed back.

use anyhow::Result;
use cas_core::settings::{Alias, Hooks, StatusLine};
use cas_core::setup::Outcome;
use objc2_app_kit::NSWindow;
use tao::dpi::LogicalSize;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::platform::macos::WindowExtMacOS;
use tao::window::{Window, WindowBuilder, WindowId};
use wry::{WebView, WebViewBuilder};

use crate::UserEvent;

pub struct Welcome {
    window: Window,
    webview: WebView,
}

impl Welcome {
    pub fn new(target: &EventLoopWindowTarget<UserEvent>, proxy: EventLoopProxy<UserEvent>) -> Result<Self> {
        let window = WindowBuilder::new()
            .with_title("cas")
            .with_resizable(false)
            .with_minimizable(false)
            .with_maximizable(false)
            // Shown once the page has loaded, so it never appears empty.
            .with_visible(false)
            .with_inner_size(LogicalSize::new(480.0, 412.0))
            .build(target)?;
        let webview = WebViewBuilder::new()
            // The window's own background shows through, light or dark.
            .with_transparent(true)
            .with_html(include_str!("welcome.html"))
            .with_ipc_handler(move |message| {
                let _ = proxy.send_event(UserEvent::Welcome(message.body().clone()));
            })
            .build(&window)?;
        Ok(Self { window, webview })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    /// Bring the window to the middle of the screen and in front. The app
    /// has no Dock icon, so nothing else would lead the user to it.
    pub fn show(&self) {
        // SAFETY: tao hands out its NSWindow, which lives as long as
        // `self.window`; windows are only touched on the main thread.
        let window = unsafe { &*self.window.ns_window().cast::<NSWindow>() };
        window.center();
        self.window.set_visible(true);
        self.window.set_focus();
    }

    /// Tick off the three steps with what each one found.
    pub fn finished(&self, outcome: &Outcome) {
        let status_line = match outcome.status_line {
            StatusLine::Installed => "added",
            StatusLine::AlreadyInstalled => "present",
            StatusLine::OtherCommand(_) => "kept",
        };
        let hooks = match outcome.hooks {
            Hooks::Installed => "added",
            Hooks::AlreadyInstalled => "present",
        };
        let alias = match outcome.alias {
            Alias::Installed => "added",
            Alias::AlreadyInstalled => "present",
            Alias::OtherAlias(_) => "kept",
        };
        let result = serde_json::json!({ "status_line": status_line, "hooks": hooks, "alias": alias });
        let _ = self.webview.evaluate_script(&format!("window.finished({result})"));
    }

    pub fn failed(&self, message: &str) {
        let message = serde_json::Value::String(message.to_owned());
        let _ = self.webview.evaluate_script(&format!("window.failed({message})"));
    }
}
