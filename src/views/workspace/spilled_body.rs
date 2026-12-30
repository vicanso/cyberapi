//! Desktop streamed-to-disk response card for bodies exceeding `RESPONSE_LIMIT`.

use super::response_panel::ResponsePanel;
use crate::states::ApiState;
use crate::views::design;
use cyberapi_core::response::{HttpResponse, RESPONSE_LIMIT, format_size};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{AnyElement, Context, Entity, IntoElement, ParentElement as _, Styled as _, div, rems};
use rust_i18n::t;

/// Renders a card describing a response body streamed directly to disk with
/// Save, Open, and Reveal actions.
pub(super) fn render_spilled_body(
    response: &HttpResponse,
    size_text: String,
    api: &Entity<ApiState>,
    cx: &mut Context<ResponsePanel>,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);
    let surface = design::card_surface(cx);
    let file_name = response.file_name();
    let disk_name = response
        .body_file
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let desc = t!(
        "response.spilled_desc",
        size = size_text,
        limit = format_size(RESPONSE_LIMIT as u64)
    )
    .to_string();

    let (for_save, for_open, for_reveal) = (api.clone(), api.clone(), api.clone());

    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            v_flex()
                .max_w(rems(33.))
                .w_full()
                .gap_3()
                .p_5()
                .rounded_lg()
                .border_1()
                .border_color(border)
                .bg(surface)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Icon::new(Icons::Download).small().text_color(theme.primary))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_sm()
                                .font_semibold()
                                .child(crate::views::ellipsis_text(t!("response.spilled_title").to_string())),
                        ),
                )
                .child(div().text_sm().text_color(muted).child(desc))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_xs()
                        .text_color(muted)
                        .font_features(design::tabular_nums())
                        .child(crate::views::ellipsis_text(format!("{file_name} ({disk_name})"))),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .pt_1()
                        .child(
                            Button::new("response-spilled-save")
                                .primary()
                                .small()
                                .icon(Icons::Download)
                                .label(t!("response.save_body").to_string())
                                .on_click(move |_, _, cx| {
                                    for_save.update(cx, |api, cx| api.save_body(cx));
                                }),
                        )
                        .child(
                            Button::new("response-spilled-open")
                                .outline()
                                .small()
                                .icon(IconName::ExternalLink)
                                .label(t!("response.view_outside").to_string())
                                .on_click(move |_, _, cx| {
                                    for_open.update(cx, |api, cx| api.view_body(cx));
                                }),
                        )
                        .child(
                            Button::new("response-spilled-reveal")
                                .outline()
                                .small()
                                .icon(IconName::FolderOpen)
                                .label(t!("response.reveal_body").to_string())
                                .on_click(move |_, _, cx| {
                                    for_reveal.update(cx, |api, cx| api.reveal_body(cx));
                                }),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::{AppStore, WorkspaceState};
    use cyberapi_core::model::{HttpMethod, HttpRequest};
    use cyberapi_core::prefs::{AppPrefs, SendPrefs, Timeouts};
    use cyberapi_core::template::{NoEnv, NoFiles, NoOp};
    use cyberapi_http::{Exchange, HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_service::Sender;
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::{Root, Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext, px, size};
    use std::path::PathBuf;
    use std::sync::Arc;

    struct SpilledEngine(PathBuf);

    impl HttpEngine for SpilledEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            let path = self.0.clone();
            Box::pin(async move {
                Ok(Exchange {
                    status: 200,
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: Vec::new(),
                    body_size: 20 * 1024 * 1024,
                    body_file: Some(path),
                    body_file_size: Some(80 * 1024 * 1024),
                    ..Default::default()
                })
            })
        }
    }

    #[gpui_kit::test]
    async fn spilled_body_card_renders_in_light_dark_and_narrow_widths(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().expect("temp dir");
        let spill_file = dir.path().join("resp-test-0.bin");
        std::fs::write(&spill_file, b"{}").expect("write spill");

        let store = MemoryStore::new();
        let storage = store.storage();
        let engine: Arc<dyn HttpEngine> = Arc::new(SpilledEngine(spill_file.clone()));
        cx.update(|cx| {
            AppStore::init(
                storage.clone(),
                engine.clone(),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
        });
        let collection = pollster::block_on(storage.collections().create(NewCollection {
            name: "Large".into(),
            ..Default::default()
        }))
        .expect("create collection");
        let api_item = pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "Dump".into()))
            .expect("create api")
            .item;
        pollster::block_on(storage.tree().save_request(
            collection.id.clone(),
            api_item.id.clone(),
            HttpRequest {
                method: HttpMethod::Get,
                uri: "https://large.test/dump".into(),
                ..Default::default()
            },
        ))
        .expect("save request");

        let sender = Sender {
            storage: storage.clone(),
            engine,
            files: Arc::new(NoFiles("none")),
            env: Arc::new(NoEnv("none")),
            op: Arc::new(NoOp("none")),
            user_agent: "CyberAPI/test".into(),
            timeouts: Timeouts::default(),
            sending: SendPrefs::default(),
            inherited: Default::default(),
            environment: None,
            tokens: Default::default(),
            secrets: Default::default(),
            runtime: Vec::new(),
            cookie_scope: Default::default(),
            scripts: Default::default(),
        };
        let workspace = cx.new(|cx| WorkspaceState::new(sender, collection.clone(), cx));
        cx.run_until_parked();
        workspace.update(cx, |ws, cx| ws.select(&api_item.id, cx));
        cx.run_until_parked();

        let api = workspace.read_with(cx, |ws, _| ws.api().expect("api").clone());
        let mut panel_ref = None;
        let window: gpui_kit::AnyWindowHandle = cx
            .open_window(size(px(520.), px(600.)), |window, cx| {
                let panel = cx.new(|cx| ResponsePanel::new(workspace.clone(), api.clone(), window, cx));
                panel_ref = Some(panel.clone());
                Root::new(panel, window, cx)
            })
            .into();
        let panel = panel_ref.expect("panel");
        cx.run_until_parked();

        api.update(cx, |api, cx| api.send_or_cancel(Default::default(), cx));
        cx.run_until_parked();

        // Live response retains spill file while persisted history records omitted size only.
        api.read_with(cx, |api, _| {
            let shown = api.shown_response().expect("shown response");
            assert_eq!(shown.body_file.as_deref(), Some(spill_file.as_path()));
            assert_eq!(shown.body_file_size, Some(80 * 1024 * 1024));
            assert!(shown.body.is_empty());
        });
        let history = pollster::block_on(storage.history().list(collection.id, api_item.id)).expect("history");
        assert_eq!(history.len(), 1);
        assert!(history[0].body_file.is_none());
        assert_eq!(history[0].body_omitted, Some(80 * 1024 * 1024));

        cx.update_window(window, |_, window, cx| {
            assert!(!panel.read(cx).shown_json(cx));
            assert!(panel.read(cx).searchable_editor(cx).is_none());
            assert!(crate::this_build::open_spilled_file(&dir.path().join("missing.bin"), cx).is_err());
            assert!(crate::this_build::reveal_spilled_file(&dir.path().join("missing.bin"), cx).is_err());
            Theme::change(ThemeMode::Light, Some(window), cx);
            window.render_frame(cx);
            Theme::change(ThemeMode::Dark, Some(window), cx);
            window.render_frame(cx);
        })
        .expect("render spilled body card");

        let narrow: gpui_kit::AnyWindowHandle = cx
            .open_window(size(px(340.), px(460.)), |window, cx| {
                let panel = cx.new(|cx| ResponsePanel::new(workspace.clone(), api.clone(), window, cx));
                Root::new(panel, window, cx)
            })
            .into();
        cx.update_window(narrow, |_, window, cx| {
            window.render_frame(cx);
        })
        .expect("narrow render");
    }
}
