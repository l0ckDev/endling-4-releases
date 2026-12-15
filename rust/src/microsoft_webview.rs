use reqwest::Url;
use std::io::{self, Read, Write};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use theseus::minecraft_auth::desktop::LEGACY_REDIRECT;
use wry::WebViewBuilder;

pub const SWITCH: &str = "--endling-microsoft-window";

enum Signal {
    Redirect(String),
    ParentExited,
}

pub(super) fn callback_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    let expected = Url::parse(LEGACY_REDIRECT).ok()?;
    (url.origin() == expected.origin()
        && url.path() == expected.path()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn microsoft_page(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            [
                "live.com",
                "microsoft.com",
                "microsoftonline.com",
                "xboxlive.com",
            ]
            .iter()
            .any(|domain| {
                host == *domain
                    || host
                        .strip_suffix(domain)
                        .is_some_and(|sub| sub.ends_with('.'))
            })
        })
}

pub fn microsoft_window_if_requested() -> Option<i32> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(SWITCH) {
        return None;
    }
    let Some(url) = args.next().and_then(|value| Url::parse(&value).ok()) else {
        return Some(2);
    };
    if !microsoft_page(&url) || callback_url(url.as_str()).is_some() {
        return Some(2);
    }
    Some(run_window(url))
}

fn run_window(url: Url) -> i32 {
    let event_loop = EventLoopBuilder::<Signal>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let close_proxy = proxy.clone();
    std::thread::spawn(move || {
        let _ = io::stdin().read(&mut [0; 1]);
        let _ = close_proxy.send_event(Signal::ParentExited);
    });

    let Ok(window) = WindowBuilder::new()
        .with_title("Sign in to Endling with Microsoft")
        .with_inner_size(LogicalSize::new(500.0, 640.0))
        .with_min_inner_size(LogicalSize::new(400.0, 520.0))
        .build(&event_loop)
    else {
        return 2;
    };
    let Ok(webview) = WebViewBuilder::new()
        .with_url(url.as_str())
        .with_incognito(true)
        .with_navigation_handler(move |next: String| {
            if callback_url(&next).is_some() {
                let _ = proxy.send_event(Signal::Redirect(next));
                return false;
            }
            Url::parse(&next).is_ok_and(|url| microsoft_page(&url))
        })
        .build(&window)
    else {
        return 2;
    };

    event_loop.run(move |event, _, flow| {
        let _keep_open = (&window, &webview);
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Signal::Redirect(url)) => {
                let mut pipe = io::stdout().lock();
                let written = writeln!(pipe, "{url}").and_then(|()| pipe.flush()).is_ok();
                *flow = ControlFlow::ExitWithCode(if written { 0 } else { 2 });
            }
            Event::UserEvent(Signal::ParentExited)
            | Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *flow = ControlFlow::ExitWithCode(1);
            }
            _ => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_requires_the_exact_microsoft_destination() {
        assert!(callback_url(&format!("{LEGACY_REDIRECT}?code=test")).is_some());
        assert!(
            callback_url("https://login.live.com/oauth20_desktop.srf.other?code=test").is_none()
        );
        assert!(
            callback_url("https://login.live.com.example/oauth20_desktop.srf?code=test").is_none()
        );
    }
}
