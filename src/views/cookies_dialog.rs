//! The reader's cookie jar, in a dialog (M9).

use crate::i18n;
use crate::states::{AppStore, CookieKey, CookiesEvent, CookiesState, Load, WorkspaceState, cookie_key};
use crate::views::design;
use crate::views::inline_confirm::inline_confirm;
use cyberapi_core::Timestamp;
use cyberapi_core::cookie::{Cookie, CookieScope};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Rems, Render, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;
use std::collections::HashMap;

const NAME_W: Rems = rems(9.0);
const DOMAIN_W: Rems = rems(10.0);
const PATH_W: Rems = rems(4.75);
const EXPIRES_W: Rems = rems(12.25);
const ACTIONS_W: Rems = rems(4.25);

/// "Never expires" (F9.6), as the old app wrote it.
const NEVER: &str = "3000-01-01 00:00:00";
const FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// An expiry in local time; empty for a session cookie.
fn show_expires(expires: Option<Timestamp>) -> String {
    expires
        .map(|at| at.in_zone(&jiff::tz::TimeZone::system()).strftime(FORMAT).to_string())
        .unwrap_or_default()
}

/// What the reader typed: a local time, a date, or nothing for a session
/// cookie. `Err` when it is none of those.
fn read_expires(text: &str) -> Result<Option<Timestamp>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let local = jiff::civil::DateTime::strptime(FORMAT, text)
        .or_else(|_| jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M", text))
        .or_else(|_| jiff::civil::Date::strptime("%Y-%m-%d", text).map(|date| date.at(0, 0, 0, 0)))
        .map_err(|_| ())?;
    let at = local.to_zoned_datetime(jiff::tz::TimeZone::system()).map_err(|_| ())?;
    Ok(Some(Timestamp::from_zoned(&at)))
}

pub fn open_cookies_dialog(workspace: Option<Entity<WorkspaceState>>, window: &mut Window, cx: &mut App) {
    let storage = workspace
        .as_ref()
        .map(|ws| ws.read(cx).storage().clone())
        .unwrap_or_else(|| AppStore::global(cx).storage().clone());
    let scope = workspace
        .as_ref()
        .map(|ws| ws.read(cx).cookie_scope())
        .unwrap_or(CookieScope::Shared);
    let state = cx.new(|cx| CookiesState::new(storage, scope, cx));
    let editor = cx.new(|cx| CookiesEditor::new(state, workspace, window, cx));
    let rem = cx.theme().font_size;
    let viewport = window.bounds().size;
    let dialog_width = rems(56.)
        .to_pixels(rem)
        .max(px(860.))
        .min((viewport.width - px(32.)).max(px(560.)));
    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("cookies.title").to_string())
            .w(dialog_width)
            .child(crate::views::dialog_body(editor.clone()))
    });
}

struct Row {
    value: Entity<InputState>,
    expires: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

/// The fields of a cookie to add (F9.5).
struct NewCookie {
    name: Entity<InputState>,
    value: Entity<InputState>,
    domain: Entity<InputState>,
    path: Entity<InputState>,
    expires: Entity<InputState>,
}

struct CookiesEditor {
    state: Entity<CookiesState>,
    workspace: Option<Entity<WorkspaceState>>,
    last_scope: CookieScope,
    /// Narrows the jar to the cookies whose name, domain or value has it.
    search: Entity<InputState>,
    /// Asking whether to clear the jar.
    confirming_clear: bool,
    rows: HashMap<CookieKey, Row>,
    new: NewCookie,
    _subscriptions: Vec<Subscription>,
}

impl CookiesEditor {
    fn new(
        state: Entity<CookiesState>,
        workspace: Option<Entity<WorkspaceState>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |placeholder: String, value: &str, window: &mut Window, cx: &mut Context<Self>| {
            let value = value.to_string();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        let new = NewCookie {
            name: input(t!("cookies.name").to_string(), "", window, cx),
            value: input(t!("cookies.value").to_string(), "", window, cx),
            domain: input(t!("cookies.domain").to_string(), "", window, cx),
            path: input(t!("cookies.path").to_string(), "/", window, cx),
            expires: input(t!("cookies.expires_placeholder").to_string(), "", window, cx),
        };
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("cookies.search").to_string())
                .clean_on_escape()
        });
        let last_scope = state.read(cx).scope().clone();
        let mut subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.sync_rows(window, cx)),
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&state, window, |_, _, event, window, cx| match event {
                CookiesEvent::Failed(error) => {
                    window.push_notification(Notification::error(i18n::store_error(error)), cx);
                }
            }),
        ];
        if let Some(ws) = &workspace {
            subscriptions.push(cx.observe(ws, |this, ws, cx| {
                let next_scope = ws.read(cx).cookie_scope();
                if this.state.read(cx).scope() != &next_scope {
                    this.confirming_clear = false;
                    this.state.update(cx, |state, cx| state.set_scope(next_scope, cx));
                }
                cx.notify();
            }));
        }
        Self {
            state,
            workspace,
            last_scope,
            search,
            confirming_clear: false,
            rows: HashMap::new(),
            new,
            _subscriptions: subscriptions,
        }
    }

    fn sync_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current_scope = self.state.read(cx).scope().clone();
        if current_scope != self.last_scope {
            self.rows.clear();
            self.last_scope = current_scope;
        }
        let cookies = self.state.read(cx).cookies().to_vec();
        self.rows
            .retain(|key, _| cookies.iter().any(|cookie| cookie_key(cookie) == *key));
        for cookie in cookies {
            let key = cookie_key(&cookie);
            if self.rows.contains_key(&key) {
                continue;
            }
            let value = cx.new(|cx| InputState::new(window, cx).default_value(cookie.value.clone()));
            let expires = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(t!("cookies.session").to_string())
                    .default_value(show_expires(cookie.expires))
            });
            let (for_value, for_expires) = (key.clone(), key.clone());
            let subscriptions = [
                cx.subscribe(&value, move |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        this.state.update(cx, |state, cx| state.set_value(&for_value, text, cx));
                    }
                }),
                cx.subscribe_in(&expires, window, move |this, input, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let text = input.read(cx).value().to_string();
                        match read_expires(&text) {
                            Ok(at) => this
                                .state
                                .update(cx, |state, cx| state.set_expires(&for_expires, at, cx)),
                            Err(()) => window
                                .push_notification(Notification::warning(t!("cookies.bad_expires").to_string()), cx),
                        }
                    }
                }),
            ];
            self.rows.insert(
                key,
                Row {
                    value,
                    expires,
                    _subscriptions: subscriptions,
                },
            );
        }
        cx.notify();
    }

    /// F9.6: a cookie kept until the year 3000.
    fn never_expires(&mut self, key: &CookieKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(key) else {
            return;
        };
        row.expires.update(cx, |input, cx| input.set_value(NEVER, window, cx));
        let at = read_expires(NEVER).ok().flatten();
        self.state.update(cx, |state, cx| state.set_expires(key, at, cx));
    }

    /// F9.5: a name and a domain at least; the path defaults to `/`.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_string();
        let (name, value, domain, path, expires) = (
            read(&self.new.name, cx),
            read(&self.new.value, cx),
            read(&self.new.domain, cx),
            read(&self.new.path, cx),
            read(&self.new.expires, cx),
        );
        if name.is_empty() || domain.is_empty() {
            window.push_notification(Notification::warning(t!("cookies.missing").to_string()), cx);
            return;
        }
        let Ok(expires) = read_expires(&expires) else {
            window.push_notification(Notification::warning(t!("cookies.bad_expires").to_string()), cx);
            return;
        };
        let cookie = Cookie {
            name,
            value,
            domain: domain.trim_start_matches('.').to_ascii_lowercase(),
            path: if path.starts_with('/') { path } else { "/".into() },
            expires,
            ..Default::default()
        };
        self.state.update(cx, |state, cx| state.add(cookie, cx));
        for input in [&self.new.name, &self.new.value, &self.new.expires] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// F9.7, asked inside the dialog: the browser build draws no dialog
    /// stacked on this one.
    fn render_clear(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.confirming_clear {
            return None;
        }
        let (cancelled, confirmed) = (cx.entity().downgrade(), cx.entity().downgrade());
        let project_scope = !self.state.read(cx).scope().is_shared();
        let description = if project_scope {
            t!("cookies.clear_project_description").to_string()
        } else {
            t!("cookies.clear_description").to_string()
        };
        Some(
            inline_confirm(
                t!("cookies.clear_title").to_string(),
                description,
                None,
                t!("cookies.clear").to_string(),
                move |_, cx| {
                    let _ = cancelled.update(cx, |this, cx| {
                        this.confirming_clear = false;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = confirmed.update(cx, |this, cx| {
                        this.confirming_clear = false;
                        this.state.update(cx, |state, cx| state.clear(cx));
                    });
                },
                cx,
            )
            .into_any_element(),
        )
    }
}

impl Render for CookiesEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let header = h_flex()
            .gap_2()
            .text_xs()
            .text_color(muted)
            .child(div().w(NAME_W).child(t!("cookies.name").to_string()))
            .child(div().flex_1().child(t!("cookies.value").to_string()))
            .child(div().w(DOMAIN_W).child(t!("cookies.domain").to_string()))
            .child(div().w(PATH_W).child(t!("cookies.path").to_string()))
            .child(div().w(EXPIRES_W).child(t!("cookies.expires").to_string()))
            .child(actions());
        let keyword = self.search.read(cx).value().trim().to_lowercase();
        let shown = |cookie: &&Cookie| {
            keyword.is_empty()
                || [&cookie.name, &cookie.domain, &cookie.value]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&keyword))
        };
        let found = state.cookies().iter().filter(shown).count();
        let body: gpui_kit::AnyElement = match state.load() {
            Load::Loading => h_flex().child(Spinner::new().small()).into_any_element(),
            _ if state.cookies().is_empty() => div()
                .py_3()
                .text_sm()
                .text_color(muted)
                .child(t!("cookies.empty").to_string())
                .into_any_element(),
            _ if found == 0 => div()
                .py_3()
                .text_sm()
                .text_color(muted)
                .child(t!("cookies.no_match", keyword = keyword).to_string())
                .into_any_element(),
            _ => v_flex()
                .gap_1()
                .children(
                    state
                        .cookies()
                        .iter()
                        .enumerate()
                        .filter(|(_, cookie)| shown(cookie))
                        .filter_map(|(index, cookie)| {
                            let key = cookie_key(cookie);
                            let row = self.rows.get(&key)?;
                            let never_key = key.clone();
                            Some(
                                h_flex()
                                    .id(("cookie", index))
                                    .gap_2()
                                    .items_center()
                                    .text_sm()
                                    .child(
                                        div()
                                            .w(NAME_W)
                                            .overflow_hidden()
                                            .child(crate::views::ellipsis_text(cookie.name.clone())),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(design::compact_input(Input::new(&row.value))),
                                    )
                                    .child(
                                        div()
                                            .w(DOMAIN_W)
                                            .overflow_hidden()
                                            .text_color(muted)
                                            .child(crate::views::ellipsis_text(cookie.domain.clone())),
                                    )
                                    .child(
                                        div()
                                            .w(PATH_W)
                                            .overflow_hidden()
                                            .text_color(muted)
                                            .child(crate::views::ellipsis_text(cookie.path.clone())),
                                    )
                                    .child(
                                        div()
                                            .w(EXPIRES_W)
                                            .child(design::compact_input(Input::new(&row.expires))),
                                    )
                                    .child(
                                        actions()
                                            .child(never_button(("cookie-never", index)).on_click(cx.listener(
                                                move |this, _, window, cx| this.never_expires(&never_key, window, cx),
                                            )))
                                            .child(
                                                design::compact_icon_button(
                                                    Button::new(("cookie-delete", index)).ghost(),
                                                )
                                                .icon(IconName::Close)
                                                .tooltip(t!("common.delete").to_string())
                                                .on_click(cx.listener(
                                                    move |this, _, _, cx| {
                                                        this.state.update(cx, |state, cx| state.delete(&key, cx));
                                                    },
                                                )),
                                            ),
                                    ),
                            )
                        }),
                )
                .into_any_element(),
        };
        let new = &self.new;
        let add_form = h_flex()
            .gap_2()
            .items_center()
            .pt_2()
            .border_t_1()
            .border_color(theme.border)
            .child(div().w(NAME_W).child(design::compact_input(Input::new(&new.name))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(design::compact_input(Input::new(&new.value))),
            )
            .child(div().w(DOMAIN_W).child(design::compact_input(Input::new(&new.domain))))
            .child(div().w(PATH_W).child(design::compact_input(Input::new(&new.path))))
            .child(
                div()
                    .w(EXPIRES_W)
                    .child(design::compact_input(Input::new(&new.expires))),
            )
            .child(
                actions()
                    .child(
                        never_button("cookie-never").on_click(cx.listener(|this, _, window, cx| {
                            this.new
                                .expires
                                .update(cx, |input, cx| input.set_value(NEVER, window, cx));
                        })),
                    )
                    .child(
                        design::compact_icon_button(Button::new("cookie-add").primary())
                            .icon(IconName::Plus)
                            .tooltip(t!("cookies.add").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            );
        let isolated_bar = self.workspace.as_ref().map(|ws| {
            let isolated = ws.read(cx).isolated_cookies();
            let ws = ws.clone();
            h_flex().pb_1().child(
                Checkbox::new("cookie-isolate-project")
                    .checked(isolated)
                    .label(t!("cookies.isolate_project").to_string())
                    .on_click(move |checked: &bool, _, cx| {
                        let on = *checked;
                        ws.update(cx, |ws, cx| ws.set_isolated_cookies(on, cx));
                    }),
            )
        });
        let project_scope = !self.state.read(cx).scope().is_shared();
        let hint = if project_scope {
            t!("cookies.hint_project").to_string()
        } else {
            t!("cookies.hint").to_string()
        };
        v_flex()
            .gap_2()
            .children(isolated_bar)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(div().flex_1().min_w_0().text_sm().text_color(muted).child(hint))
                    .child(
                        design::compact_input(Input::new(&self.search))
                            .w(rems(15.5))
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).text_color(muted)),
                    ),
            )
            .child(header)
            .child(div().id("cookies").max_h(px(360.)).overflow_y_scrollbar().child(body))
            .child(add_form)
            .child(
                h_flex().justify_end().child(
                    Button::new("cookie-clear")
                        .outline()
                        .label(t!("cookies.clear").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirming_clear = true;
                            cx.notify();
                        })),
                ),
            )
            .children(self.render_clear(cx))
    }
}

/// The buttons at the end of a row, as wide in every row as the header
/// leaves for them, so the columns before them line up.
fn actions() -> Div {
    h_flex().flex_none().w(ACTIONS_W).gap_1().justify_end()
}

/// F9.6: sets the expiry beside it to "never".
fn never_button(id: impl Into<ElementId>) -> Button {
    design::compact_icon_button(Button::new(id).ghost())
        .icon(gpui_kit::assets::IconName::Infinity)
        .tooltip(t!("cookies.never").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiries_read_as_local_times() {
        assert_eq!(read_expires(""), Ok(None));
        let at = read_expires("2030-05-06 07:08:09")
            .expect("a time")
            .expect("not a session");
        assert_eq!(show_expires(Some(at)), "2030-05-06 07:08:09");
        assert!(read_expires("2030-05-06").expect("a date").is_some());
        assert!(read_expires(NEVER).expect("never").is_some());
        assert_eq!(read_expires("soon"), Err(()));
    }
}
