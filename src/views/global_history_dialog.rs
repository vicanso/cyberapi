//! Cross-project global response history drawer with client-side filters.

use super::workspace::HistoryRow;
use crate::i18n;
use crate::states::{
    AppStore, GlobalHistoryEntry, GlobalHistoryFilter, GlobalHistoryState, LatencyFilter, Load, StatusFilter,
};
use crate::views::pick::pick;
use crate::views::{close_side_drawer, design, open_side_drawer};
use cyberapi_core::CollectionId;
use cyberapi_core::model::{Collection, HttpMethod};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use rust_i18n::t;

/// Opens the cross-project recent responses drawer and focuses its search box.
pub fn open_global_history_dialog(window: &mut Window, cx: &mut App) {
    let state = cx.new(GlobalHistoryState::new);
    let view = cx.new(|cx| GlobalHistoryView::new(state, window, cx));
    let search = view.read(cx).search.clone();
    open_side_drawer(window, cx, move |drawer, window, cx| {
        drawer
            .title(t!("global_history.title").to_string())
            .width(design::drawer_width(45.7, 560., 840., window, cx))
            .scrollable(false)
            .child(view.clone())
            .footer(
                Button::new("global-history-close")
                    .label(t!("common.close").to_string())
                    .on_click(|_, window, cx| close_side_drawer(window, cx)),
            )
    });
    search.focus_handle(cx).focus(window, cx);
}

fn status_label(status: StatusFilter) -> String {
    match status {
        StatusFilter::All => t!("global_history.all_statuses").to_string(),
        StatusFilter::S2xx => t!("global_history.status_2xx").to_string(),
        StatusFilter::S3xx => t!("global_history.status_3xx").to_string(),
        StatusFilter::S4xx => t!("global_history.status_4xx").to_string(),
        StatusFilter::S5xx => t!("global_history.status_5xx").to_string(),
        StatusFilter::Error => t!("global_history.status_error").to_string(),
    }
}

fn latency_label(latency: LatencyFilter) -> String {
    match latency {
        LatencyFilter::All => t!("global_history.any_latency").to_string(),
        LatencyFilter::Ms200 => t!("global_history.latency_200ms").to_string(),
        LatencyFilter::Ms500 => t!("global_history.latency_500ms").to_string(),
        LatencyFilter::Sec1 => t!("global_history.latency_1s").to_string(),
        LatencyFilter::Sec3 => t!("global_history.latency_3s").to_string(),
    }
}

fn method_filter_label(method: Option<HttpMethod>) -> String {
    match method {
        None => t!("global_history.all_methods").to_string(),
        Some(method) => method.as_str().to_string(),
    }
}

/// Display-width budget for the project filter trigger label (1 unit = ASCII, 2 units = wide/CJK).
const MAX_PROJECT_LABEL_UNITS: usize = 30;

fn clip_project_label(name: &str, max_units: usize) -> String {
    let mut total = 0usize;
    let mut cut_at = None;
    for (idx, ch) in name.char_indices() {
        let width = if ch.is_ascii() { 1 } else { 2 };
        if total + width > max_units.saturating_sub(2) && cut_at.is_none() {
            cut_at = Some(idx);
        }
        total += width;
        if total > max_units {
            let end = cut_at.unwrap_or(idx);
            return format!("{}…", &name[..end]);
        }
    }
    name.to_string()
}

fn project_filter_label(chosen: Option<&CollectionId>, collections: &[Collection]) -> String {
    let Some(id) = chosen else {
        return t!("global_history.all_projects").to_string();
    };
    let name = collections
        .iter()
        .find(|col| &col.id == id)
        .map(|col| col.name.as_str())
        .unwrap_or("");
    clip_project_label(name, MAX_PROJECT_LABEL_UNITS)
}

fn open_entry(entry: &GlobalHistoryEntry, window: &mut Window, cx: &mut App) {
    let collection = entry.collection.clone();
    let api = entry.response.api.clone();
    let response_id = entry.response.id.clone();
    let app = AppStore::global(cx).state().clone();
    app.update(cx, |app, cx| app.open_response_at(collection, api, response_id, cx));
    close_side_drawer(window, cx);
}

struct GlobalHistoryView {
    state: Entity<GlobalHistoryState>,
    search: Entity<InputState>,
    filter: GlobalHistoryFilter,
    _subscriptions: Vec<Subscription>,
}

impl GlobalHistoryView {
    fn new(state: Entity<GlobalHistoryState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("global_history.search_placeholder").to_string()));
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&search, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            search,
            filter: GlobalHistoryFilter::default(),
            _subscriptions: subscriptions,
        }
    }

    fn effective_filter(&self, cx: &App) -> GlobalHistoryFilter {
        GlobalHistoryFilter {
            query: self.search.read(cx).value().to_string(),
            ..self.filter.clone()
        }
    }

    fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter = GlobalHistoryFilter::default();
        self.search.update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn filter_pick<T: PartialEq + Clone + 'static>(
        view: &Entity<Self>,
        id: &'static str,
        label: String,
        options: Vec<(T, String)>,
        chosen: T,
        disabled: bool,
        apply: fn(&mut GlobalHistoryFilter, T),
    ) -> AnyElement {
        let view = view.clone();
        pick(id, label, options, Some(chosen), disabled, move |picked, _, cx| {
            view.update(cx, |this, cx| {
                apply(&mut this.filter, picked);
                cx.notify();
            });
        })
        .into_any_element()
    }

    fn render_filter_pickers(
        &self,
        loading: bool,
        collections: &[Collection],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let view = cx.entity();
        let mut project_options = vec![(None, t!("global_history.all_projects").to_string())];
        project_options.extend(collections.iter().map(|col| (Some(col.id.clone()), col.name.clone())));

        let mut method_options = vec![(None, t!("global_history.all_methods").to_string())];
        method_options.extend(
            HttpMethod::EDITABLE
                .into_iter()
                .map(|m| (Some(m), m.as_str().to_string())),
        );

        let status_options: Vec<(StatusFilter, String)> =
            StatusFilter::ALL.into_iter().map(|s| (s, status_label(s))).collect();
        let latency_options: Vec<(LatencyFilter, String)> =
            LatencyFilter::ALL.into_iter().map(|l| (l, latency_label(l))).collect();

        vec![
            Self::filter_pick(
                &view,
                "global-history-project",
                project_filter_label(self.filter.collection.as_ref(), collections),
                project_options,
                self.filter.collection.clone(),
                loading || collections.is_empty(),
                |f, picked| f.collection = picked,
            ),
            Self::filter_pick(
                &view,
                "global-history-method",
                method_filter_label(self.filter.method),
                method_options,
                self.filter.method,
                loading,
                |f, picked| f.method = picked,
            ),
            Self::filter_pick(
                &view,
                "global-history-status",
                status_label(self.filter.status),
                status_options,
                self.filter.status,
                loading,
                |f, picked| f.status = picked,
            ),
            Self::filter_pick(
                &view,
                "global-history-latency",
                latency_label(self.filter.latency),
                latency_options,
                self.filter.latency,
                loading,
                |f, picked| f.latency = picked,
            ),
        ]
    }

    fn render_filter_actions(
        &self,
        loading: bool,
        shown: usize,
        total: usize,
        is_default: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let mut items = Vec::new();
        if total > 0 {
            items.push(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .font_features(design::tabular_nums())
                    .child(t!("global_history.count", shown = shown, total = total).to_string())
                    .into_any_element(),
            );
        }
        if !is_default {
            items.push(
                Button::new("global-history-reset")
                    .ghost()
                    .h(design::FORM_CONTROL_HEIGHT)
                    .min_h(design::FORM_CONTROL_HEIGHT)
                    .flex_none()
                    .label(t!("global_history.reset").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.reset_filters(window, cx)))
                    .into_any_element(),
            );
        }
        items.push(
            Button::new("global-history-refresh")
                .ghost()
                .w(design::FORM_CONTROL_HEIGHT)
                .h(design::FORM_CONTROL_HEIGHT)
                .min_w(design::FORM_CONTROL_HEIGHT)
                .min_h(design::FORM_CONTROL_HEIGHT)
                .flex_none()
                .icon(Icons::RotateCw)
                .tooltip(t!("global_history.refresh").to_string())
                .disabled(loading)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.reload(cx));
                }))
                .into_any_element(),
        );
        items
    }

    fn render_filters(
        &self,
        loading: bool,
        shown: usize,
        total: usize,
        is_default: bool,
        collections: &[Collection],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;

        v_flex()
            .flex_none()
            .gap_2()
            .px_0p5()
            .pt_0p5()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("global_history.hint").to_string()),
            )
            .child(
                design::form_input(Input::new(&self.search))
                    .w_full()
                    .cleanable(true)
                    .prefix(Icon::new(IconName::Search).text_color(muted)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .items_center()
                    .children(self.render_filter_pickers(loading, collections, cx))
                    .child(div().flex_1().min_w_0())
                    .children(self.render_filter_actions(loading, shown, total, is_default, cx)),
            )
    }

    fn render_row(index: usize, entry: &GlobalHistoryEntry, today: jiff::civil::Date, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.accent);
        let wash = design::active_wash(cx);
        let hairline = design::subtle_hairline(cx);
        let row = HistoryRow::of(&entry.response, today, cx);
        let clicked = entry.clone();

        v_flex()
            .id(("global-history-row", index))
            .gap_1()
            .px_2p5()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(hairline)
            .text_sm()
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(wash))
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .text_xs()
                    .text_color(muted)
                    .child(Icon::new(IconName::Folder).xsmall())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(crate::views::ellipsis_text(entry.collection.name.clone())),
                    ),
            )
            .child(row.render(entry.api_name.as_deref(), None, cx))
            .on_click(move |_, window, cx| open_entry(&clicked, window, cx))
    }
}

impl Render for GlobalHistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().py_6().text_sm().text_color(muted).child(text).into_any_element();

        let filter = self.effective_filter(cx);
        let is_default = filter.is_default();
        let state = self.state.read(cx);
        let loading = matches!(state.load(), Load::Loading);
        let total = state.entries().len();
        let collections = state.collections().to_vec();
        let matches = state.filtered(&filter);
        let shown = matches.len();

        let body = match state.load() {
            Load::Loading if total == 0 => note(t!("global_history.loading").to_string()),
            Load::Failed(error) => note(i18n::store_error(error)),
            Load::Loaded | Load::Loading => {
                if total == 0 {
                    note(t!("global_history.none").to_string())
                } else if matches.is_empty() {
                    note(t!("global_history.no_matches").to_string())
                } else {
                    let today = jiff::ZonedDateTime::now().date();
                    let rows: Vec<_> = matches
                        .into_iter()
                        .enumerate()
                        .map(|(index, entry)| Self::render_row(index, entry, today, cx))
                        .collect();
                    v_flex().gap_1p5().children(rows).into_any_element()
                }
            }
        };

        v_flex()
            .size_full()
            .min_h(px(360.))
            .gap_3()
            .child(self.render_filters(loading, shown, total, is_default, &collections, cx))
            .child(
                div()
                    .id("global-history-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::{Route, WorkspaceState};
    use cyberapi_core::Timestamp;
    use cyberapi_core::model::HttpRequest;
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_core::response::HttpResponse;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::{Root, Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{TestAppContext, size};
    use std::sync::Arc;
    use std::time::Duration;

    struct NoEngine;
    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    fn seed_history(cx: &mut TestAppContext) -> (Collection, Collection, cyberapi_core::ItemId, String) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::views::register_shell_plugin(cx);
        });
        let store = MemoryStore::new();
        let storage = store.storage();
        let alpha = pollster::block_on(storage.collections().create(NewCollection {
            name: "Alpha Gateway".into(),
            ..Default::default()
        }))
        .expect("create alpha");
        let beta = pollster::block_on(storage.collections().create(NewCollection {
            name: "Beta Payments".into(),
            ..Default::default()
        }))
        .expect("create beta");
        let a_users = pollster::block_on(storage.tree().create_api(alpha.id.clone(), None, "List Users".into()))
            .expect("create users api")
            .item
            .id;
        let b_pay = pollster::block_on(
            storage
                .tree()
                .create_api(beta.id.clone(), None, "Charge Payment".into()),
        )
        .expect("create pay api")
        .item
        .id;

        let saved_ok = pollster::block_on(storage.history().add(
            HttpResponse {
                collection: alpha.id.clone(),
                api: a_users.clone(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://alpha.test/users".into(),
                    ..Default::default()
                },
                url: "https://alpha.test/users".into(),
                status: Some(200),
                latency: Duration::from_millis(85),
                created_at: Timestamp::from_unix(1),
                body: br#"{"users":[]}"#.to_vec(),
                ..Default::default()
            },
            10,
        ))
        .expect("add ok history");
        pollster::block_on(storage.history().add(
            HttpResponse {
                collection: beta.id.clone(),
                api: b_pay,
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "https://beta.test/charge".into(),
                    ..Default::default()
                },
                url: "https://beta.test/charge".into(),
                status: Some(422),
                latency: Duration::from_millis(1_250),
                created_at: Timestamp::from_unix(2),
                body: br#"{"error":"declined"}"#.to_vec(),
                ..Default::default()
            },
            10,
        ))
        .expect("add err history");

        cx.update(|cx| {
            AppStore::init(storage, Arc::new(NoEngine), AppPrefs::default(), Extras::default(), cx);
        });
        cx.run_until_parked();
        (alpha, beta, a_users, saved_ok.id)
    }

    #[gpui_kit::test]
    async fn filters_render_light_dark_narrow_and_open_entry(cx: &mut TestAppContext) {
        let (alpha, beta, a_users, ok_id) = seed_history(cx);
        let mut view_ref = None;
        let window: gpui_kit::AnyWindowHandle = cx
            .open_window(size(px(900.), px(640.)), |window, cx| {
                let state = cx.new(GlobalHistoryState::new);
                let view = cx.new(|cx| GlobalHistoryView::new(state, window, cx));
                view_ref = Some(view.clone());
                Root::new(view, window, cx)
            })
            .into();
        let view = view_ref.expect("global history view");
        cx.run_until_parked();

        // Render in Light theme, Dark theme, and narrow width while filtering.
        cx.update_window(window, |_, window, cx| {
            Theme::change(ThemeMode::Light, Some(window), cx);
            window.render_frame(cx);

            view.update(cx, |v, cx| {
                assert_eq!(v.state.read(cx).entries().len(), 2);
                v.filter.collection = Some(beta.id.clone());
                v.filter.method = Some(HttpMethod::Post);
                v.filter.status = StatusFilter::S4xx;
                v.filter.latency = LatencyFilter::Sec1;
                assert_eq!(v.state.read(cx).filtered(&v.filter).len(), 1);
                cx.notify();
            });
            Theme::change(ThemeMode::Dark, Some(window), cx);
            window.render_frame(cx);

            view.update(cx, |v, cx| v.reset_filters(window, cx));
            view.update(cx, |v, cx| {
                v.search.update(cx, |input, cx| input.set_value("users", window, cx));
            });
            window.render_frame(cx);

            let filtered = view.read_with(cx, |v, cx| {
                let filter = v.effective_filter(cx);
                v.state
                    .read(cx)
                    .filtered(&filter)
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>()
            });
            assert_eq!(filtered.len(), 1);
            assert_eq!(filtered[0].collection.id, alpha.id);
            open_entry(&filtered[0], window, cx);
        })
        .expect("window");
        cx.run_until_parked();

        // Verify navigation opened Alpha Gateway with the API and response id queued.
        let app = cx.update(|cx| AppStore::global(cx).state().clone());
        let opened_col = app.update(cx, |state, _| {
            let col = match state.route() {
                Route::Workspace(c) if c.id == alpha.id => c.clone(),
                other => panic!("expected Workspace({}), got {other:?}", alpha.id),
            };
            assert_eq!(
                state.take_opening_response(&alpha.id),
                Some((a_users.clone(), ok_id.clone()))
            );
            col
        });
        let ws = cx.update(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            cx.new(|cx| WorkspaceState::new(sender, opened_col, cx))
        });
        ws.update(cx, |ws, cx| {
            ws.open_response_when_loaded(a_users.clone(), ok_id.clone(), cx)
        });
        cx.run_until_parked();
        ws.read_with(cx, |ws, cx| {
            assert_eq!(ws.opened(), Some(&a_users));
            let api = ws.api().expect("api editor opened");
            assert_eq!(
                api.read(cx).shown_response().map(|r| r.id.as_str()),
                Some(ok_id.as_str())
            );
        });
    }

    struct BlankHost;
    impl Render for BlankHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    async fn drawer_opens_and_renders_at_narrow_width(cx: &mut TestAppContext) {
        let _ = seed_history(cx);
        let window: gpui_kit::AnyWindowHandle = cx
            .open_window(size(px(460.), px(540.)), |window, cx| {
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();
        cx.update_window(window, |_, window, cx| {
            open_global_history_dialog(window, cx);
            window.render_frame(cx);
        })
        .expect("drawer narrow window");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            Theme::change(ThemeMode::Dark, Some(window), cx);
            window.render_frame(cx);
            close_side_drawer(window, cx);
            window.render_frame(cx);
        })
        .expect("drawer close");
    }

    #[test]
    fn project_filter_label_respects_cjk_and_latin_display_width() {
        let short_cjk = Collection {
            id: "c1".into(),
            name: "订单与支付核心接口".into(),
            ..Default::default()
        };
        let long_cjk = Collection {
            id: "c2".into(),
            name: "这是一个非常非常非常长的中文接口项目集合名称".into(),
            ..Default::default()
        };
        let latin = Collection {
            id: "c3".into(),
            name: "Enterprise Payment Gateway v2".into(),
            ..Default::default()
        };
        let collections = vec![short_cjk.clone(), long_cjk.clone(), latin.clone()];
        assert_eq!(
            project_filter_label(Some(&short_cjk.id), &collections),
            "订单与支付核心接口"
        );
        assert_eq!(
            project_filter_label(Some(&long_cjk.id), &collections),
            "这是一个非常非常非常长的中文…"
        );
        assert_eq!(
            project_filter_label(Some(&latin.id), &collections),
            "Enterprise Payment Gateway v2"
        );
    }

    #[gpui_kit::test]
    async fn filter_actions_match_form_control_height_across_ui_sizes(cx: &mut TestAppContext) {
        let (_alpha, beta, _a_users, _ok_id) = seed_history(cx);
        let mut view_ref = None;
        let window: gpui_kit::AnyWindowHandle = cx
            .open_window(size(px(520.), px(640.)), |window, cx| {
                let state = cx.new(GlobalHistoryState::new);
                let view = cx.new(|cx| GlobalHistoryView::new(state, window, cx));
                view_ref = Some(view.clone());
                Root::new(view, window, cx)
            })
            .into();
        let view = view_ref.expect("global history view");
        cx.run_until_parked();

        view.update(cx, |v, cx| {
            v.filter.collection = Some(beta.id.clone());
            cx.notify();
        });

        for ui_px in [14.0_f32, 18.0] {
            cx.update_window(window, |_, window, cx| {
                Theme::global_mut(cx).font_size = px(ui_px);
                window.set_rem_size(px(ui_px));
                window.render_frame(cx);
                let expected = f32::from(design::FORM_CONTROL_HEIGHT.to_pixels(px(ui_px)));
                let project_h = f32::from(window.find("global-history-project").bounds().size.height);
                let reset_h = f32::from(window.find("global-history-reset").bounds().size.height);
                let refresh_b = window.find("global-history-refresh").bounds();
                let refresh_h = f32::from(refresh_b.size.height);
                let refresh_w = f32::from(refresh_b.size.width);
                assert!((project_h - expected).abs() <= 0.5, "ui={ui_px}: project_h={project_h}");
                assert!((reset_h - expected).abs() <= 0.5, "ui={ui_px}: reset_h={reset_h}");
                assert!((refresh_h - expected).abs() <= 0.5, "ui={ui_px}: refresh_h={refresh_h}");
                assert!((refresh_w - expected).abs() <= 0.5, "ui={ui_px}: refresh_w={refresh_w}");
            })
            .expect("verify global history filter bar heights");
        }
    }
}
