mod panel;
mod versions;

use crate::{
    Cancellation, account,
    installer::{Installer, Progress},
    microsoft,
    minecraft::{MinecraftClient, game_running},
    release::{Downloads, Release, read_text, reject_links, write_atomic},
    settings::Settings,
};
use anyhow::{Context as _, Result};
use async_channel::Sender;
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, Icon, Theme, ThemeMode, TitleBar,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};
use mc_launcher_core::account::Account;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    borrow::Cow,
    env,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use versions::{Feed, Local, Versions};
#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND},
        System::Threading::CreateMutexW,
        UI::WindowsAndMessaging::{IsIconic, MB_ICONERROR, MB_OK, MessageBoxW},
    },
    core::{PCWSTR, w},
};

const HEADER: u32 = 0x17141e;
const PANEL: u32 = 0x1c1824;
const SURFACE: u32 = 0x352d40;
const DIVIDER: u32 = 0x44394e;
const INK: u32 = 0xfff6f1;
const SUB: u32 = 0xd5cde0;
const AMBER: u32 = 0xffb579;
const ACTION_INK: u32 = 0x321b23;
const SUCCESS: u32 = 0x9de6bb;
const DANGER: u32 = 0xffaca6;
const BAR_HEIGHT: f32 = 42.;
const SETTINGS_SIZE: Size<Pixels> = size(px(520.), px(264.));
const HERO: &str = "endling/dalia.png";
const WORDMARK: &str = "endling/wordmark.png";
const APP_ICON: &str = "endling/icon.png";

gpui_kit::actions!(endling, [CancelSettings]);

struct EndlingAssets;

impl AssetSource for EndlingAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        let bytes: &[u8] = match path {
            HERO => include_bytes!("../../assets/dalia.png"),
            WORDMARK => include_bytes!("../../assets/wordmark.png"),
            APP_ICON => include_bytes!("../../assets/icon-32.png"),
            _ => return gpui_kit::assets::Assets.load(path),
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

#[cfg(windows)]
struct Instance(HANDLE);

#[cfg(windows)]
impl Instance {
    fn acquire() -> Result<Option<Self>> {
        unsafe {
            let handle = CreateMutexW(None, false, w!("Local\\Endling4Launcher"))?;
            let existed = GetLastError() == ERROR_ALREADY_EXISTS;
            let instance = Self(handle);
            Ok(if existed { None } else { Some(instance) })
        }
    }
}

#[cfg(windows)]
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Busy,
    Settings,
    Retry,
    Play,
}

struct Status {
    title: String,
    detail: String,
    button: &'static str,
    action: Action,
    progress: Option<f32>,
    error: bool,
}

impl Status {
    fn new(
        title: impl Into<String>,
        detail: impl Into<String>,
        button: &'static str,
        action: Action,
    ) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            button,
            action,
            progress: None,
            error: false,
        }
    }

    fn checking() -> Self {
        Self::new("Checking for updates", "", "Checking…", Action::Busy)
    }

    fn failure(title: &str, detail: impl Into<String>, action: Action) -> Self {
        let button = if action == Action::Play {
            "Play"
        } else {
            "Retry update"
        };
        let mut status = Self::new(title, detail, button, action);
        status.error = true;
        status
    }

    fn update_error(error: &anyhow::Error, versions: &Versions) -> Self {
        let mut status = Self::failure("Update interrupted", format!("{error:#}"), Action::Retry);
        if versions.feed == Feed::Unavailable {
            status.button = "Retry";
            if versions.local == Local::Missing {
                status.title = "Can’t connect".into();
                status.detail = "Connect to the internet to install Endling 4.".into();
            } else if matches!(versions.local, Local::Installed(_)) {
                status.title = "Setup incomplete".into();
                status.detail = "Reconnect to finish preparing Minecraft.".into();
            }
        }
        if matches!(versions.local, Local::Incomplete(_)) {
            status.detail = format!("Finish the update before playing. {error:#}");
        }
        status
    }

    fn setup() -> Self {
        Self::new(
            "Set up Endling",
            "Add the release address from your pack administrator.",
            "Open settings",
            Action::Settings,
        )
    }

    fn playing() -> Self {
        Self::new(
            "Minecraft is running",
            "Open Endling after you play to check for updates.",
            "Playing",
            Action::Busy,
        )
    }

    fn ready(cached: bool) -> Self {
        Self::new(
            "Ready to play",
            if cached {
                "Using the installed version"
            } else {
                ""
            },
            "Play",
            Action::Play,
        )
    }
}

struct Backend {
    root: PathBuf,
    installer: Installer,
    minecraft: MinecraftClient,
    microsoft_client_id: String,
}

enum Work {
    Check(String),
    LogIn(SignIn),
    Play(Release, SignIn),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SignIn {
    Microsoft(Option<String>),
    Offline(String),
}

impl SignIn {
    fn saved(root: &Path) -> Result<Option<Self>> {
        if microsoft::has_saved_account(root) {
            // Keep Log out available if the saved credentials become inaccessible.
            return Ok(Some(Self::Microsoft(
                microsoft::saved_username(root).ok().flatten(),
            )));
        }
        Ok(read_text(&root.join("offline-name.txt"))?
            .and_then(|name| account::offline(&name).ok())
            .map(|player| Self::Offline(player.username().to_owned())))
    }

    fn forget(root: &Path) -> Result<()> {
        let path = root.join("offline-name.txt");
        reject_links(&path)?;
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Could not remove the saved offline login."),
        }
        microsoft::forget(root)
    }
}

enum Finished {
    Ready(Release, bool),
    LoggedIn,
    Playing,
    Opened,
    Recheck,
}

enum Event {
    Versions(Versions),
    Status(Status),
    OpenBrowser(String),
    Finished(Result<Finished>),
}

impl Backend {
    fn account(
        &self,
        login: SignIn,
        send: &Sender<Event>,
        cancel: &Cancellation,
    ) -> Result<Account> {
        match login {
            SignIn::Offline(name) => account::offline(&name),
            SignIn::Microsoft(_) => {
                let _ = send.send_blocking(Event::Status(Status::new(
                    "Checking Microsoft account",
                    "",
                    "Checking…",
                    Action::Busy,
                )));
                microsoft::authorize(
                    &self.root,
                    &self.microsoft_client_id,
                    |url| {
                        let _ = send.send_blocking(Event::Status(Status::new(
                            "Waiting for Microsoft",
                            "Finish signing in in your browser.",
                            "Signing in…",
                            Action::Busy,
                        )));
                        send.send_blocking(Event::OpenBrowser(url))
                            .map_err(|_| anyhow::anyhow!("The sign-in window closed."))
                    },
                    cancel,
                )
            }
        }
    }

    fn run(&self, work: Work, send: &Sender<Event>, cancel: &Cancellation) -> Result<Finished> {
        cancel.check()?;
        match work {
            Work::Check(feed) => self.check(&feed, send, cancel),
            _ if game_running(&self.installer.game) => Ok(Finished::Playing),
            Work::LogIn(login) => {
                if let Account::Offline { username, .. } = self.account(login, send, cancel)? {
                    write_atomic(&self.root.join("offline-name.txt"), |file| {
                        Ok(file.write_all(username.as_bytes())?)
                    })?;
                }
                Ok(Finished::LoggedIn)
            }
            Work::Play(release, sign_in) => {
                if self.installer.has_pending()
                    || self.installer.installed()?.as_ref() != Some(&release)
                {
                    return Ok(Finished::Recheck);
                }
                let player = self.account(sign_in, send, cancel)?;
                let _ = send.send_blocking(Event::Status(Status::new(
                    "Starting Minecraft",
                    "",
                    "Starting…",
                    Action::Busy,
                )));
                self.minecraft.launch(&release, player, cancel)?;
                Ok(Finished::Opened)
            }
        }
    }

    fn check(&self, feed: &str, send: &Sender<Event>, cancel: &Cancellation) -> Result<Finished> {
        let mut versions = Versions::read_local(&self.installer)?;
        let _ = send.send_blocking(Event::Versions(versions.clone()));
        if game_running(&self.installer.game) {
            return Ok(Finished::Playing);
        }
        let downloads = Downloads::new()?;
        let next = match downloads.manifest(feed, cancel) {
            Ok(next) => next,
            Err(error) => {
                cancel.check()?;
                if crate::release::feed_unavailable(&error) {
                    versions.feed = Feed::Unavailable;
                    let _ = send.send_blocking(Event::Versions(versions));
                    if !self.installer.has_pending()
                        && let Some(release) = self.installer.installed()?
                        && self.minecraft.cached_ready(&release)?
                    {
                        return Ok(Finished::Ready(release, true));
                    }
                }
                return Err(error);
            }
        };
        versions.feed = Feed::Published((&next).into());
        let _ = send.send_blocking(Event::Versions(versions.clone()));
        let title = if versions.local != Local::Missing {
            "Updating modpack"
        } else {
            "Installing Endling 4"
        };
        let mut last_percent = None;
        let release = self
            .installer
            .apply(
                next,
                |file, target| downloads.file(file, target, cancel),
                || game_running(&self.installer.game),
                |progress| {
                    let (detail, percent) = match progress {
                        Progress::Checking { done, total } => (
                            format!("{done} of {total} files checked"),
                            done * 100 / total,
                        ),
                        Progress::Applying => ("Applying verified files".into(), 100),
                        Progress::Recovered => {
                            // The published version may have advanced since the interrupted update.
                            if let Local::Incomplete(v) = &versions.local {
                                versions.local = Local::Installed(v.clone());
                                let _ = send.send_blocking(Event::Versions(versions.clone()));
                            }
                            last_percent = None;
                            return;
                        }
                    };
                    if last_percent != Some(percent) {
                        last_percent = Some(percent);
                        let mut status = Status::new(title, detail, "Updating…", Action::Busy);
                        status.progress = Some(percent as f32 / 100.);
                        let _ = send.send_blocking(Event::Status(status));
                    }
                },
                cancel,
            )
            .inspect_err(|_| {
                // A failed copy can leave pending.json, even after a successful download.
                if let Ok(mut actual) = Versions::read_local(&self.installer) {
                    actual.feed = versions.feed.clone();
                    let _ = send.send_blocking(Event::Versions(actual));
                }
            })?;
        // Applying the pack and preparing Java/Minecraft are distinct milestones.
        let _ = send.send_blocking(Event::Versions(Versions::ready(&release, false)));
        self.minecraft.prepare(
            &release,
            &downloads,
            |message| {
                let _ = send.send_blocking(Event::Status(Status::new(
                    message,
                    "Preparing Endling 4 for direct launch.",
                    "Setting up…",
                    Action::Busy,
                )));
            },
            cancel,
        )?;
        Ok(Finished::Ready(release, false))
    }
}

struct Launcher {
    backend: Arc<Backend>,
    settings: Settings,
    username: Entity<InputState>,
    signed_in: Option<SignIn>,
    entering_username: bool,
    current: Option<Release>,
    versions: Versions,
    status: Status,
    running: Option<Cancellation>,
    settings_open: bool,
    closing: bool,
    retry_feed_at: Option<Instant>,
}

impl Launcher {
    fn new(
        backend: Arc<Backend>,
        settings: Settings,
        signed_in: Option<SignIn>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let username = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&username, window, |view, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                view.log_in_offline(window, cx);
            }
        })
        .detach();
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            weak.update(cx, |view, _| {
                if let Some(run) = &view.running {
                    view.closing = true;
                    run.cancel();
                    false
                } else {
                    !view.settings_open
                }
            })
            .unwrap_or(true)
        });
        cx.observe_window_activation(window, |view, window, _| {
            if minimized(window) {
                if let Some(run) = &view.running {
                    run.cancel();
                }
            }
        })
        .detach();
        cx.defer_in(window, |view, window, cx| view.check(window, cx));
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                executor.timer(Duration::from_secs(10)).await;
                if this
                    .update_in(cx, |view, window, cx| {
                        if view
                            .retry_feed_at
                            .is_none_or(|retry| Instant::now() >= retry)
                        {
                            view.check(window, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            backend,
            settings,
            username,
            signed_in,
            entering_username: false,
            current: None,
            versions: Versions::default(),
            status: Status::checking(),
            running: None,
            settings_open: false,
            closing: false,
            retry_feed_at: None,
        }
    }

    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() || self.settings_open || self.closing || minimized(window) {
            return;
        }
        let Some(feed) = self
            .settings
            .feed
            .as_ref()
            .filter(|feed| !feed.trim().is_empty())
        else {
            self.status = Status::setup();
            cx.notify();
            return;
        };
        if self.current.is_none() {
            self.status = Status::checking();
            self.versions.feed = Feed::Checking;
        }
        self.start(Work::Check(feed.clone()), window, cx);
    }

    fn start(&mut self, work: Work, window: &mut Window, cx: &mut Context<Self>) {
        let account_error = match &work {
            Work::LogIn(_) => Some("Couldn’t log in"),
            Work::Play(..) => Some("Couldn’t start Minecraft"),
            Work::Check(_) => None,
        };
        let (send, receive) = async_channel::unbounded();
        let backend = self.backend.clone();
        let cancel = Cancellation::default();
        self.running = Some(cancel.clone());
        thread::spawn(move || {
            let result = backend.run(work, &send, &cancel);
            let _ = send.send_blocking(Event::Finished(result));
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = receive.recv().await {
                let keep_listening = this
                    .update_in(cx, |view, window, cx| match event {
                        Event::Versions(versions) => {
                            // Keep an idle player’s panel stable during the periodic refresh.
                            if versions.feed == Feed::Checking
                                && view.current.is_some()
                                && view.versions.local == versions.local
                            {
                                return true;
                            }
                            view.versions = versions;
                            cx.notify();
                            true
                        }
                        Event::Status(status) => {
                            if !view.closing {
                                view.status = status;
                                cx.notify();
                            }
                            true
                        }
                        Event::OpenBrowser(url) => {
                            if !view.closing {
                                cx.open_url(&url);
                            }
                            true
                        }
                        Event::Finished(result) => {
                            let cancelled =
                                view.running.take().is_some_and(|run| run.is_cancelled());
                            if view.closing {
                                window.remove_window();
                                return false;
                            }
                            if account_error.is_some() {
                                view.reload_login(window, cx);
                            }
                            if cancelled && result.is_err() {
                                if account_error.is_some() {
                                    view.status = Status::ready(view.retry_feed_at.is_some());
                                }
                                cx.notify();
                                return false;
                            }
                            match result {
                                Ok(Finished::Ready(release, cached)) => {
                                    view.status = Status::ready(cached);
                                    view.versions = Versions::ready(&release, cached);
                                    view.current = Some(release);
                                    view.retry_feed_at =
                                        cached.then(|| Instant::now() + Duration::from_secs(60));
                                }
                                Ok(Finished::Playing) => view.status = Status::playing(),
                                Ok(Finished::LoggedIn) => {
                                    view.status = Status::ready(view.retry_feed_at.is_some());
                                }
                                Ok(Finished::Opened) => window.remove_window(),
                                Ok(Finished::Recheck) => view.check(window, cx),
                                Err(error) => {
                                    view.status = if let Some(title) = account_error {
                                        Status::failure(title, format!("{error:#}"), Action::Play)
                                    } else {
                                        view.current = None;
                                        view.retry_feed_at = None;
                                        Status::update_error(&error, &view.versions)
                                    };
                                }
                            }
                            cx.notify();
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep_listening {
                    return;
                }
            }
            let _ = this.update_in(cx, |view, window, cx| {
                view.running = None;
                if view.closing {
                    window.remove_window();
                } else {
                    view.current = None;
                    view.status = Status::failure(
                        "Update interrupted",
                        "The update stopped unexpectedly.",
                        Action::Retry,
                    );
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() || self.settings_open {
            return;
        }
        match self.status.action {
            Action::Settings => self.edit_settings(window, cx),
            Action::Retry => self.check(window, cx),
            Action::Play => {
                if let (Some(login), Some(release)) = (self.signed_in.clone(), self.current.clone())
                {
                    self.start(Work::Play(release, login), window, cx);
                }
            }
            Action::Busy => {}
        }
    }

    fn log_in_offline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.entering_username {
            self.log_in(
                SignIn::Offline(self.username.read(cx).value().to_string()),
                window,
                cx,
            );
        }
    }

    fn reload_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match SignIn::saved(&self.backend.root) {
            Ok(login) => {
                if login.is_some() || self.signed_in.is_some() {
                    self.entering_username = false;
                }
                if self.signed_in.is_some() && login.is_none() {
                    self.username
                        .update(cx, |input, cx| input.set_value("", window, cx));
                }
                self.signed_in = login;
            }
            Err(error) => alert("Launcher account", &format!("{error:#}")),
        }
    }

    fn logout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() || self.settings_open {
            return;
        }
        if let Err(error) = SignIn::forget(&self.backend.root) {
            alert("Couldn’t log out", &format!("{error:#}"));
        }
        self.reload_login(window, cx);
        if self.status.action == Action::Play {
            self.status = Status::ready(self.retry_feed_at.is_some());
        }
        cx.notify();
    }

    fn log_in(&mut self, sign_in: SignIn, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_none()
            && !self.settings_open
            && self.status.action == Action::Play
            && self.signed_in.is_none()
        {
            self.start(Work::LogIn(sign_in), window, cx);
        }
    }

    fn edit_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() || self.settings_open {
            return;
        }
        let (result, receive) = async_channel::bounded(1);
        let root = self.backend.root.clone();
        let feed = self.settings.feed.clone().unwrap_or_default();
        let mut options = window_options("Launcher settings", SETTINGS_SIZE, cx);
        options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered_at(
            window.bounds().center(),
            SETTINGS_SIZE,
        )));
        options.is_resizable = false;
        options.is_minimizable = false;
        if let Err(error) = open_window(options, cx, move |window, cx| {
            cx.new(|cx| SettingsView::new(root, feed, result, window, cx))
        }) {
            alert("Launcher settings", &error.to_string());
            return;
        }
        self.settings_open = true;
        cx.spawn_in(window, async move |this, cx| {
            let settings = receive.recv().await.ok().flatten();
            let _ = this.update_in(cx, |view, window, cx| {
                view.settings_open = false;
                if let Some(settings) = settings {
                    view.settings = settings;
                    view.current = None;
                    view.retry_feed_at = None;
                }
                view.reload_login(window, cx);
                view.check(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

struct SettingsView {
    root: PathBuf,
    input: Entity<InputState>,
    result: Sender<Option<Settings>>,
    error: Option<String>,
}

impl SettingsView {
    fn new(
        root: PathBuf,
        feed: String,
        result: Sender<Option<Settings>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(feed));
        cx.focus_view(&input, window);
        cx.subscribe_in(&input, window, |view, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => view.save(window, cx),
            InputEvent::Change if view.error.take().is_some() => cx.notify(),
            _ => {}
        })
        .detach();
        let closing = result.clone();
        window.on_window_should_close(cx, move |_, _| {
            let _ = closing.try_send(None);
            true
        });
        Self {
            root,
            input,
            result,
            error: None,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.input.read(cx).value();
        match Settings::save(&self.root, &value) {
            Ok(settings) => {
                let _ = self.result.try_send(Some(settings));
                window.remove_window();
            }
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                cx.focus_view(&self.input, window);
                cx.notify();
            }
        }
    }

    fn cancel(&self, window: &mut Window) {
        let _ = self.result.try_send(None);
        window.remove_window();
    }

    fn forget_microsoft(&mut self, cx: &mut Context<Self>) {
        self.error = SignIn::forget(&self.root)
            .err()
            .map(|error| error.to_string());
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let guidance = self.error.clone().unwrap_or_else(|| {
            "Use the HTTPS address supplied by your pack administrator.".to_owned()
        });
        div()
            .key_context("EndlingSettings")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .text_color(rgb(INK))
            .font_family("Segoe UI")
            .on_action(cx.listener(|view, _: &CancelSettings, window, _| view.cancel(window)))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .h(px(BAR_HEIGHT))
                    .bg(rgb(HEADER))
                    .border_b_1()
                    .border_color(rgb(DIVIDER))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                Icon::new(IconName::Settings)
                                    .size(px(17.))
                                    .text_color(rgb(AMBER)),
                            )
                            .child("Launcher settings")
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex_1()
                            .h_full()
                            .pl(px(if cfg!(target_os = "macos") { 80. } else { 18. }))
                            .window_control_area(WindowControlArea::Drag),
                    )
                    .child(
                        div()
                            .id("close-settings")
                            .role(Role::Button)
                            .aria_label("Close settings")
                            .h_full()
                            .w(px(42.))
                            .flex_shrink_0()
                            .flex()
                            .justify_center()
                            .items_center()
                            .window_control_area(WindowControlArea::Close)
                            .hover(|style| style.bg(rgb(0xab302f)))
                            .child(
                                Icon::new(IconName::WindowClose)
                                    .size(px(14.))
                                    .text_color(rgb(INK)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .px(px(24.))
                    .pt(px(21.))
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Release manifest URL"),
                    )
                    .child(
                        Input::new(&self.input)
                            .aria_label("Release manifest URL")
                            .w_full()
                            .h(px(40.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(if self.error.is_some() {
                                DANGER
                            } else {
                                DIVIDER
                            }))
                            .bg(rgb(HEADER))
                            .text_color(rgb(INK)),
                    )
                    .child(
                        div()
                            .id("release-url-guidance")
                            .role(Role::Label)
                            .aria_value(guidance.clone())
                            .text_color(rgb(if self.error.is_some() { DANGER } else { SUB }))
                            .h(px(34.))
                            .text_size(px(13.))
                            .line_height(px(17.))
                            .line_clamp(2)
                            .child(guidance),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_end()
                    .when(microsoft::has_saved_account(&self.root), |row| {
                        row.justify_between().child(
                            button(
                                "forget-microsoft",
                                "Forget Microsoft sign-in",
                                PANEL,
                                SUB,
                                cx,
                            )
                            .h(px(34.))
                            .on_click(cx.listener(|view, _, _, cx| view.forget_microsoft(cx))),
                        )
                    })
                    .border_t_1()
                    .border_color(rgb(DIVIDER))
                    .px(px(24.))
                    .h(px(68.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                button("cancel-settings", "Cancel", SURFACE, INK, cx)
                                    .w(px(82.))
                                    .h(px(36.))
                                    .on_click(
                                        cx.listener(|view, _, window, _| view.cancel(window)),
                                    ),
                            )
                            .child(
                                button("save-settings", "Save", AMBER, ACTION_INK, cx)
                                    .w(px(84.))
                                    .h(px(36.))
                                    .on_click(
                                        cx.listener(|view, _, window, cx| view.save(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}

fn title_bar_label(title: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .flex_shrink_0()
        .text_color(rgb(INK))
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(img(APP_ICON).size(px(19.)))
        .child(title)
}

fn button(
    id: &'static str,
    label: &'static str,
    background: u32,
    foreground: u32,
    cx: &App,
) -> Button {
    styled_button(id, background, foreground, cx).label(label)
}

fn login_choice(id: &'static str, label: &'static str, icon: impl IntoElement, cx: &App) -> Button {
    styled_button(id, SURFACE, INK, cx)
        .accessibility_label(label)
        .h(px(42.))
        .w_full()
        .border_1()
        .border_color(rgb(DIVIDER))
        .child(
            div()
                .w_full()
                .flex()
                .justify_center()
                .items_center()
                .gap(px(10.))
                .text_size(px(14.))
                .child(icon)
                .child(label),
        )
}

fn styled_button(id: &'static str, background: u32, foreground: u32, cx: &App) -> Button {
    let color = rgb(background).into();
    let ink = rgb(foreground).into();
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .color(color)
                .foreground(ink)
                .hover(
                    rgb(if background == AMBER {
                        0xffcf9a
                    } else {
                        0x42364d
                    })
                    .into(),
                )
                .active(color),
        )
        .bg(rgb(background))
        .text_color(rgb(foreground))
        .font_weight(FontWeight::SEMIBOLD)
        .rounded(px(6.))
        .border_0()
        .when(background == AMBER, |button| {
            button
                .border_b_3()
                .border_color(rgb(0xac583a))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(rgb(0xffcd94), 0.),
                    linear_color_stop(rgb(AMBER), 1.),
                ))
        })
}

fn window_options(title: &str, dimensions: Size<Pixels>, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None, dimensions, cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_owned().into()),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    }
}

#[cfg(windows)]
fn minimized(window: &Window) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return false;
    };
    unsafe { IsIconic(HWND(handle.hwnd.get() as _)).as_bool() }
}

#[cfg(target_os = "macos")]
fn minimized(window: &Window) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return false;
    };
    // GPUI owns the NSView and calls this on the AppKit thread.
    let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    view.window().is_some_and(|window| window.isMiniaturized())
}

#[cfg(windows)]
fn alert(title: &str, message: &str) {
    let caption: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let message: Vec<u16> = message.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            PCWSTR(caption.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(target_os = "macos")]
fn alert(title: &str, message: &str) {
    eprintln!("{title}: {message}");
    let _ = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "display alert (item 1 of argv) message (item 2 of argv) as critical",
            "-e",
            "end run",
            "--",
            title,
            message,
        ])
        .status();
}

#[cfg(test)]
mod tests {
    use super::{
        Action, Backend, Cancellation, Feed, Finished, Installer, Local, MinecraftClient, SignIn,
        Status, Versions, Work,
    };
    use anyhow::Result;

    #[test]
    fn a_failed_check_never_enables_play_on_an_incomplete_installation() {
        let error = anyhow::anyhow!("Connection lost");
        let mut versions = Versions {
            local: Local::Missing,
            feed: Feed::Unavailable,
        };
        let fresh = Status::update_error(&error, &versions);
        assert!(fresh.action == Action::Retry);
        assert_eq!(fresh.title, "Can’t connect");
        versions.local = Local::Incomplete(super::versions::Version {
            pack: "4.0-test".into(),
            minecraft: "1.21.1".into(),
        });
        let interrupted = Status::update_error(&error, &versions);
        assert!(interrupted.action == Action::Retry);
        assert!(interrupted.error);
        assert_eq!(interrupted.title, "Update interrupted");
        assert!(interrupted.detail.contains("Finish the update"));
    }

    #[test]
    fn offline_login_saves_a_valid_account_before_play() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let installer = Installer::new(root.to_owned());
        let backend = Backend {
            minecraft: MinecraftClient::new(root, root.join("home"), installer.game.clone()),
            installer,
            root: root.to_owned(),
            microsoft_client_id: String::new(),
        };
        let (send, _events) = async_channel::unbounded();
        let login = |name: &str| {
            backend.run(
                Work::LogIn(SignIn::Offline(name.into())),
                &send,
                &Cancellation::default(),
            )
        };
        assert!(login("invalid name").is_err());
        assert_eq!(SignIn::saved(root)?, None);
        assert!(matches!(login(" Endling_7 ")?, Finished::LoggedIn));
        assert_eq!(
            SignIn::saved(root)?,
            Some(SignIn::Offline("Endling_7".into()))
        );
        assert!(!backend.installer.game.exists());
        Ok(())
    }

    #[test]
    fn restores_existing_login_and_stays_logged_out_after_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let name = root.join("offline-name.txt");
        assert_eq!(SignIn::saved(root)?, None);
        std::fs::write(&name, "bad name")?;
        assert_eq!(SignIn::saved(root)?, None);
        std::fs::write(&name, "Endling_7")?;
        assert_eq!(
            SignIn::saved(root)?,
            Some(SignIn::Offline("Endling_7".into()))
        );
        #[cfg(windows)]
        {
            std::fs::write(root.join("microsoft-account.bin"), b"unreadable cache")?;
            assert_eq!(SignIn::saved(root)?, Some(SignIn::Microsoft(None)));
        }
        SignIn::forget(root)?;
        assert_eq!(SignIn::saved(root)?, None);
        SignIn::forget(root)?;
        std::fs::write(name, "SecondPlayer")?;
        assert_eq!(
            SignIn::saved(root)?,
            Some(SignIn::Offline("SecondPlayer".into()))
        );
        Ok(())
    }
}

pub fn run() {
    if let Err(error) = launch() {
        alert("Endling 4", &format!("{error:#}"));
    }
}

fn launch() -> Result<()> {
    #[cfg(windows)]
    let (root, home, _instance) = {
        let Some(instance) = Instance::acquire()? else {
            return Ok(());
        };
        let root = PathBuf::from(
            env::var_os("LOCALAPPDATA").context("Could not locate local application data.")?,
        )
        .join("Endling Launcher");
        let home = PathBuf::from(
            env::var_os("APPDATA").context("Could not locate Minecraft application data.")?,
        )
        .join(".minecraft");
        (root, home, instance)
    };
    #[cfg(target_os = "macos")]
    let (root, home, _instance) = {
        let support =
            PathBuf::from(env::var_os("HOME").context("Could not locate your home folder.")?)
                .join("Library/Application Support");
        let root = support.join("Endling Launcher");
        let lock = root.join("launcher.lock");
        reject_links(&lock)?;
        std::fs::create_dir_all(&root)?;
        let instance = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)?;
        match instance.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        (root, support.join("minecraft"), instance)
    };
    let executable = env::current_exe()?;
    let executable_directory = executable
        .parent()
        .context("Could not locate the launcher executable.")?;
    let settings = Settings::load(&root, executable_directory)?;
    let signed_in = SignIn::saved(&root)?;
    let microsoft_client_id = read_text(&executable_directory.join("microsoft-client-id.txt"))?
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .or_else(|| option_env!("ENDLING_MICROSOFT_CLIENT_ID").map(str::to_owned))
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| theseus::minecraft_auth::desktop::LEGACY_CLIENT_ID.to_owned());
    let installer = Installer::new(root.clone());
    let minecraft = MinecraftClient::new(&root, home, installer.game.clone());
    let backend = Arc::new(Backend {
        root,
        installer,
        minecraft,
        microsoft_client_id,
    });
    application().with_assets(EndlingAssets).run(move |cx| {
        init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        cx.bind_keys([KeyBinding::new(
            "escape",
            CancelSettings,
            Some("EndlingSettings"),
        )]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let mut options = window_options("Endling 4", size(px(970.), px(580.)), cx);
        options.window_min_size = Some(size(px(680.), px(460.)));
        match open_window(options, cx, move |window, cx| {
            cx.new(|cx| Launcher::new(backend, settings, signed_in, window, cx))
        }) {
            Ok(_) => cx.activate(true),
            Err(error) => {
                alert("Endling 4", &error.to_string());
                cx.quit();
            }
        }
    });
    Ok(())
}
