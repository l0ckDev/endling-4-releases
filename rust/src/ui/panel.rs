use super::*;
use gpui_kit::component::{
    menu::{DropdownMenu, PopupMenuItem},
    tooltip::Tooltip,
};

const BOX: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="m12 2 9 5v10l-9 5-9-5V7zM3 7l9 5 9-5m-9 5v10M7.5 4.5l9 5"/></svg>"#;
const CLOUD: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6 17a4.75 4.75 0 0 1-1-9.3A7.15 7.15 0 0 1 18.8 9a4 4 0 0 1 .2 8M12 12v10m-3.5-3.5L12 22l3.5-3.5"/></svg>"#;
const DISCONNECTED: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="m3 3 18 18M2 8q1-1 3-2m4.5-1.6Q16 3 22 8M5 12q2-2 4.5-2.5m5-.2q2.5.7 4.5 2.7M8 16q4-3 8 0M12 20h.1"/></svg>"#;
const SPARK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M7 0h2v4h2v2h2v1h3v2h-3v1h-2v2H9v4H7v-4H5v-2H3V9H0V7h3V6h2V4h2z"/></svg>"#;
const PLAY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path d="M3 2h3v2h4v2h3v2h4v4h-4v2h-3v2H6v2H3z"/></svg>"#;

fn glyph(data: &'static [u8], size: f32, color: u32) -> Icon {
    Icon::default()
        .data(data)
        .size(px(size))
        .text_color(rgb(color))
}

struct Layout {
    width: f32,
    inset: f32,
    compact: bool,
}

impl Layout {
    fn new(size: Size<Pixels>) -> Self {
        let width = (f32::from(size.width) * 0.37).clamp(253., 438.);
        let compact = size.height < px(572.) || width < 285.;
        let inset = if compact {
            20.
        } else {
            (width * 0.09).min(38.)
        };
        Self {
            width,
            inset,
            compact,
        }
    }

    fn artwork(&self, size: Size<Pixels>) -> Div {
        let width = f32::from(size.width) - self.width;
        let height = f32::from(size.height) - BAR_HEIGHT;
        let scale = (width / 1672.).max(height / 941.);
        let (w, h) = (1672. * scale, 941. * scale);
        // Keep the fisher and the market in frame as the window changes shape.
        div()
            .relative()
            .flex_1()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(HEADER))
            .child(
                img(HERO)
                    .absolute()
                    .left(px((width - w) * 0.91))
                    .top(px((height - h) * 0.52))
                    .w(px(w))
                    .h(px(h))
                    .object_fit(ObjectFit::Fill),
            )
    }

    fn branding(&self, minecraft: &str) -> Div {
        let (max_width, margin) = if self.compact {
            (206., 9.)
        } else {
            (318., 27.)
        };
        let width = (self.width - self.inset * 2.).min(max_width);
        let rule = |angle| {
            div().flex_1().h(px(1.)).bg(linear_gradient(
                angle,
                linear_color_stop(rgb(0x9c7685).alpha(0.), 0.),
                linear_color_stop(rgb(0x9c7685).alpha(0.65), 1.),
            ))
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .child(img(WORDMARK).w(px(width)).h(px(width * 240. / 768.)))
            .child(
                div()
                    .id("minecraft-version")
                    .role(Role::Label)
                    .aria_value(format!("Minecraft {minecraft} · NeoForge"))
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .mt(px(if self.compact { 6. } else { 10. }))
                    .text_size(px(if self.compact { 12. } else { 14. }))
                    .line_height(px(18.))
                    .text_color(rgb(SUB))
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("Minecraft {minecraft}"))
                    .child(glyph(SPARK, 9., AMBER))
                    .child("NeoForge"),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .my(px(margin))
                    .child(rule(90.))
                    .child(glyph(SPARK, 11., AMBER))
                    .child(rule(270.)),
            )
    }

    fn version(&self, label: &'static str, number: &str, installed: bool) -> impl IntoElement {
        let (id, icon, color) = if installed {
            ("installed-version", BOX, INK)
        } else {
            ("available-version", CLOUD, AMBER)
        };
        let (text, font_size) = version_text(number, self.width - self.inset * 2., self.compact);
        div()
            .id(id)
            .role(Role::Label)
            .aria_label(label)
            .aria_value(number.to_owned())
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_color(rgb(SUB))
                    .text_size(px(if self.compact { 13. } else { 15. }))
                    .line_height(px(if self.compact { 17. } else { 20. }))
                    .font_weight(FontWeight::MEDIUM)
                    .child(glyph(icon, 16., if installed { SUB } else { AMBER }))
                    .child(label),
            )
            .child(
                div()
                    .text_size(px(font_size))
                    .line_height(px(font_size + 5.))
                    .text_color(rgb(color))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(number.len() > 15, |line| {
                        line.font_family(if cfg!(windows) { "Consolas" } else { "Menlo" })
                    })
                    .child(text),
            )
    }
}

// The manifest accepts up to 48 ASCII characters. Keep even the build suffix visible.
fn version_text(number: &str, width: f32, compact: bool) -> (String, f32) {
    if number.len() <= 15 {
        let max = if compact { 19. } else { 23. };
        return (number.to_owned(), max);
    }
    let columns = if number.len() > 24 {
        number.len().div_ceil(2)
    } else {
        number.len()
    };
    let font_size = (width / (columns as f32 * 0.62)).min(18.).floor();
    let text = if number.len() > columns {
        format!("{}\n{}", &number[..columns], &number[columns..])
    } else {
        number.to_owned()
    };
    (text, font_size)
}

impl Launcher {
    fn title_bar(&self, enabled: bool, cx: &mut Context<Self>) -> TitleBar {
        let account =
            self.signed_in.as_ref().map(|login| {
                let (name, provider) = match login {
                    SignIn::Offline(name) => (name.as_str(), "Offline account"),
                    SignIn::Microsoft(name) => {
                        (name.as_deref().unwrap_or("Microsoft"), "Microsoft account")
                    }
                };
                let owner = cx.weak_entity();
                styled_button("account", HEADER, SUB, cx)
                    .icon(IconName::User)
                    .label(name.to_owned())
                    .accessibility_label(format!("{name} · {provider}"))
                    .dropdown_caret(true)
                    .disabled(!enabled)
                    .h(px(30.))
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        let owner = owner.clone();
                        menu.label(provider).separator().item(
                            PopupMenuItem::new("Log out").on_click(move |_, window, cx| {
                                let _ = owner.update(cx, |view, cx| view.logout(window, cx));
                            }),
                        )
                    })
            });
        TitleBar::new()
            .h(px(BAR_HEIGHT))
            .pl(px(if cfg!(target_os = "macos") { 80. } else { 16. }))
            .bg(rgb(HEADER))
            .border_color(rgb(HEADER))
            .child(title_bar_label("Endling 4"))
            .child(
                div()
                    .occlude()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .border_r_1()
                    .border_color(rgb(DIVIDER))
                    .pr(px(10.))
                    .children(account)
                    .child(
                        button("settings", "Settings", HEADER, SUB, cx)
                            .icon(IconName::Settings)
                            .h(px(30.))
                            .disabled(!enabled)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.edit_settings(window, cx)),
                            ),
                    ),
            )
    }

    fn version_panel(&self, layout: &Layout) -> Div {
        let versions = &self.versions;
        let target = versions.target(self.status.error);
        let unavailable = versions.feed == Feed::Unavailable && versions.local != Local::Missing;
        let confirmed = versions.up_to_date() && self.status.action == Action::Play;
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(if layout.compact { 12. } else { 19. }))
            .when_some(
                match &versions.local {
                    Local::Installed(v) => Some(&v.pack),
                    _ => None,
                },
                |panel, number| panel.child(layout.version("Installed", number, true)),
            )
            .when_some(target, |panel, (label, number)| {
                panel.child(layout.version(label, number, false))
            })
            .when(confirmed, |panel| {
                panel.child(
                    div()
                        .id("up-to-date")
                        .role(Role::Label)
                        .aria_value("Up to date")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(rgb(SUCCESS))
                        .text_size(px(if layout.compact { 14. } else { 16. }))
                        .font_weight(FontWeight::MEDIUM)
                        .child(
                            Icon::new(IconName::CircleCheck)
                                .size(px(19.))
                                .text_color(rgb(SUCCESS)),
                        )
                        .child("Up to date"),
                )
            })
            .when(unavailable, |panel| {
                let message = "Can’t connect to check for updates.";
                panel.child(
                    div()
                        .id("connection-warning")
                        .role(Role::Label)
                        .aria_value(message)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_color(rgb(AMBER))
                        .text_size(px(if layout.compact { 13. } else { 15. }))
                        .line_height(px(19.))
                        .child(glyph(DISCONNECTED, 18., AMBER))
                        .child(div().flex_1().min_w_0().child(message)),
                )
            })
    }

    fn progress(&self, progress: f32) -> impl IntoElement {
        let percent = format!("{:.0}%", progress * 100.);
        let detail = self.status.detail.clone();
        let title = if progress == 1. {
            "Applying files"
        } else {
            &self.status.title
        };
        div()
            .id("update-progress")
            .role(Role::ProgressIndicator)
            .aria_label(title.to_owned())
            .aria_value(format!("{percent} · {detail}"))
            .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(16.))
                    .line_height(px(21.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned())
                    .child(div().text_color(rgb(AMBER)).child(percent)),
            )
            .child(
                div()
                    .w_full()
                    .h(px(7.))
                    .rounded(px(2.))
                    .overflow_hidden()
                    .bg(rgb(0x403946))
                    .child(div().h_full().w(relative(progress)).bg(linear_gradient(
                        90.,
                        linear_color_stop(rgb(0xf28d5e), 0.),
                        linear_color_stop(rgb(AMBER), 1.),
                    ))),
            )
    }

    fn status_text(&self, compact: bool) -> Div {
        let status = &self.status;
        let color = if status.error { DANGER } else { INK };
        let server = self
            .current
            .as_ref()
            .and_then(|r| r.server.as_deref())
            .filter(|s| !s.is_empty() && status.action == Action::Play && status.detail.is_empty());
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .id("status-title")
                    .role(Role::Label)
                    .aria_value(status.title.clone())
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_color(rgb(color))
                    .text_size(px(if compact { 15. } else { 18. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(px(if compact { 19. } else { 22. }))
                    .when(status.error, |line| {
                        line.child(
                            Icon::new(IconName::CircleAlert)
                                .size(px(17.))
                                .text_color(rgb(DANGER)),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .line_clamp(2)
                            .child(status.title.clone()),
                    ),
            )
            .when(!status.detail.is_empty(), |row| {
                let detail = status.detail.clone();
                row.child(
                    div()
                        .id("status-detail")
                        .role(Role::Label)
                        .aria_value(detail.clone())
                        .w_full()
                        .text_size(px(13.))
                        .line_height(px(17.))
                        .text_color(rgb(SUB))
                        .line_clamp(if compact { 2 } else { 3 })
                        .child(detail.clone())
                        .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx)),
                )
            })
            .when_some(server, |row, server| {
                let label = format!("Server · {server}");
                row.child(
                    div()
                        .id("server-address")
                        .role(Role::Label)
                        .aria_value(label.clone())
                        .w_full()
                        .truncate()
                        .text_size(px(13.))
                        .line_height(px(17.))
                        .text_color(rgb(SUB))
                        .child(label.clone())
                        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx)),
                )
            })
    }

    fn login_form(&self, enabled: bool, cx: &mut Context<Self>) -> Div {
        let column = div().w_full().flex().flex_col().gap(px(8.));
        if self.entering_username {
            return column
                .when(!self.status.error, |form| {
                    form.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .child("Offline username"),
                    )
                })
                .child(
                    Input::new(&self.username)
                        .aria_label("Offline username")
                        .disabled(!enabled)
                        .w_full()
                        .h(px(38.))
                        .rounded(px(6.))
                        .bg(rgb(HEADER))
                        .text_color(rgb(INK)),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            button("back-to-accounts", "Back", SURFACE, INK, cx)
                                .disabled(!enabled)
                                .flex_1()
                                .h(px(37.))
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.entering_username = false;
                                    view.status = Status::ready(view.retry_feed_at.is_some());
                                    cx.notify();
                                })),
                        )
                        .child(
                            button("confirm-offline", "Log in", AMBER, ACTION_INK, cx)
                                .disabled(!enabled)
                                .flex_1()
                                .h(px(37.))
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.log_in_offline(window, cx)
                                })),
                        ),
                );
        }
        let microsoft_mark = div().flex().flex_col().gap(px(2.)).children(
            [[0xf25022, 0x7fba00], [0x00a4ef, 0xffb900]].map(|row| {
                div()
                    .flex()
                    .gap(px(2.))
                    .children(row.map(|color| div().size(px(7.)).bg(rgb(color))))
            }),
        );
        column
            .when(!self.status.error, |c| {
                c.child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Log in"),
                )
            })
            .child(
                login_choice(
                    "choose-offline",
                    "Offline account",
                    Icon::new(IconName::User).size(px(16.)),
                    cx,
                )
                .disabled(!enabled)
                .on_click(cx.listener(|view, _, window, cx| {
                    view.entering_username = true;
                    view.status = Status::ready(view.retry_feed_at.is_some());
                    cx.focus_view(&view.username, window);
                    cx.notify();
                })),
            )
            .child(
                login_choice("choose-microsoft", "Microsoft account", microsoft_mark, cx)
                    .disabled(!enabled)
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.log_in(SignIn::Microsoft(None), window, cx)
                    })),
            )
    }

    fn actions(&self, layout: &Layout, enabled: bool, cx: &mut Context<Self>) -> Div {
        let column =
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(if layout.compact { 10. } else { 16. }));
        if let Some(progress) = self.status.progress {
            return column.child(self.progress(progress));
        }
        let play = self.status.action == Action::Play;
        if play && self.signed_in.is_none() {
            return column
                .when(self.status.error, |c| c.child(self.status_text(true)))
                .child(self.login_form(enabled, cx));
        }
        column.child(self.status_text(layout.compact)).when(
            self.status.action != Action::Busy,
            |c| {
                let primary = styled_button("primary-action", AMBER, ACTION_INK, cx)
                    .w_full()
                    .h(px(if layout.compact { 46. } else { 56. }))
                    .accessibility_label(self.status.button)
                    .disabled(!enabled)
                    .on_click(cx.listener(|view, _, window, cx| view.action(window, cx)));
                c.child(if play {
                    primary.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(11.))
                            .text_size(px(21.))
                            .font_weight(FontWeight::BOLD)
                            .child(glyph(PLAY, 20., ACTION_INK))
                            .child("Play"),
                    )
                } else {
                    primary.label(self.status.button).text_size(px(17.))
                })
            },
        )
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        let layout = Layout::new(size);
        let enabled = self.running.is_none() && !self.settings_open;
        let panel = div()
            .w(px(layout.width))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .justify_between()
            .px(px(layout.inset))
            .py(px(if layout.compact { 16. } else { layout.inset }))
            .border_r_1()
            .border_color(rgb(DIVIDER))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgb(0x342739), 0.),
                linear_color_stop(rgb(PANEL), 0.72),
            ))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(layout.branding(self.versions.minecraft()))
                    .child(self.version_panel(&layout)),
            )
            .child(self.actions(&layout, enabled, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .text_color(rgb(INK))
            .font_family("Segoe UI")
            .bg(rgb(PANEL))
            .child(self.title_bar(enabled, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .child(panel)
                    .child(layout.artwork(size)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, px, size, version_text};

    #[test]
    fn long_versions_keep_the_complete_suffix_at_minimum_width() {
        let layout = Layout::new(size(px(680.), px(460.)));
        let width = layout.width - 2. * layout.inset;
        for n in 16..=48 {
            let version = format!("{}-42", "w".repeat(n - 3));
            let (display, font) = version_text(&version, width, layout.compact);
            assert_eq!(display.replace('\n', ""), version);
            assert!(display.lines().count() <= 2);
            assert!(
                display
                    .lines()
                    .all(|l| l.len() as f32 * font * 0.62 <= width)
            );
        }
    }
}
