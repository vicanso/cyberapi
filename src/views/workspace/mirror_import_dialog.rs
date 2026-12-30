//! G9b: One-click import from the bridge's Git mirror repository into B12 diff preview.

use super::import_dir_preview::{self, DirImportTarget, LoadedDirImport};
use crate::states::WorkspaceState;
use crate::views::fixed_rem::fixed_rem;
use crate::views::name_dialog::ok_button;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, IntoElement, ParentElement as _, Render, Styled as _, Task, WeakEntity,
    Window, div, rems,
};
use rust_i18n::t;

/// Fetches the latest commit of this project's subdirectory from the configured
/// Git mirror repository and previews differences by ID before applying.
pub fn open_mirror_import_dialog(state: WeakEntity<WorkspaceState>, window: &mut Window, cx: &mut App) {
    let Some(ws) = state.upgrade() else { return };
    if !ws.read(cx).can_import_from_git_mirror() || window.has_active_dialog(cx) {
        return;
    }
    let target = {
        let read = ws.read(cx);
        DirImportTarget::Workspace {
            state: state.clone(),
            collection_id: read.collection().id.clone(),
            is_server_copy: true,
            local_item_count: read.local_members().len(),
        }
    };
    let view = cx.new(|cx| MirrorImportView::new(state.clone(), target, window, cx));
    let rem = cx.theme().font_size;
    window.open_dialog(cx, move |dialog, _, cx| {
        let submit = {
            let (view, state) = (view.clone(), state.clone());
            move |_: &ClickEvent, _window: &mut Window, cx: &mut App| {
                let Some(config) = view.read(cx).loaded.as_ref().map(|loaded| loaded.effective.clone()) else {
                    return false;
                };
                let _ = state.update(cx, |ws, cx| ws.apply_dir_import(config, cx));
                true
            }
        };
        let can_submit = view.read(cx).loaded.is_some();
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("import.mirror_dialog_title").to_string())
            .w(rems(51.4).to_pixels(rem))
            .child(crate::views::dialog_body(fixed_rem(rem, view.clone())))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                    .when(can_submit, |footer| {
                        footer.child(ok_button(
                            "mirror-import-ok",
                            t!("import.import").to_string(),
                            submit.clone(),
                        ))
                    }),
            )
            .on_ok(submit)
    });
}

struct MirrorImportView {
    state: WeakEntity<WorkspaceState>,
    target: DirImportTarget,
    loading: bool,
    loaded: Option<LoadedDirImport>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl MirrorImportView {
    fn new(
        state: WeakEntity<WorkspaceState>,
        target: DirImportTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            state,
            target,
            loading: false,
            loaded: None,
            error: None,
            _task: None,
        };
        view.reload(window, cx);
        view
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.state.upgrade() else {
            self.loading = false;
            self.error = Some(t!("errors.collection_not_found").to_string());
            cx.notify();
            return;
        };
        let fetch = ws.read(cx).fetch_git_mirror_dir(cx);
        let target = self.target.clone();
        self.loading = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let fetched = fetch.await;
            let parsed = fetched.and_then(|snapshot| {
                let files = snapshot.files;
                let dir = import_dir_preview::parse_dir_files(&files)?;
                let label = format!("{} ({} @ {})", snapshot.directory, snapshot.branch, snapshot.commit);
                Ok((label, dir))
            });
            let result = import_dir_preview::finish_dir_load(parsed, target, cx).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok(loaded) => {
                        this.error = None;
                        this.loaded = Some(loaded);
                    }
                    Err(reason) => {
                        this.error = Some(reason);
                    }
                }
                window.refresh();
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for MirrorImportView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        if let Some(loaded) = &self.loaded {
            let loading = self.loading;
            let actions = gpui_kit::IntoElement::into_any_element(
                Button::new("mirror-import-refresh")
                    .outline()
                    .small()
                    .loading(loading)
                    .disabled(loading)
                    .icon(Icons::RefreshCw)
                    .label(t!("import.mirror_refresh").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
            );
            return v_flex()
                .gap_2()
                .child(import_dir_preview::render_preview(loaded, actions, cx))
                .when_some(self.error.clone(), |col, reason| {
                    col.child(Alert::error("mirror-import-refresh-error", reason))
                });
        }

        if self.loading {
            return v_flex().py_6().items_center().justify_center().child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .text_color(muted)
                    .child(Spinner::new().small())
                    .child(t!("import.mirror_loading").to_string()),
            );
        }

        let reason = self.error.clone().unwrap_or_default();
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("import.mirror_hint").to_string()),
            )
            .child(Alert::error(
                "mirror-import-error",
                t!("import.mirror_failed", why = reason).to_string(),
            ))
            .child(
                h_flex().justify_end().child(
                    Button::new("mirror-import-retry")
                        .outline()
                        .small()
                        .icon(Icons::RefreshCw)
                        .label(t!("common.retry").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::{AppStore, ServerCopy};
    use cyberapi_core::dir_format;
    use cyberapi_core::model::{ApiCategory, ApiSetting, HttpMethod, HttpRequest};
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_core::self_check::GitMirrorSnapshot;
    use cyberapi_core::sync::ProjectConfig;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use cyberapi_store_bridge::{GIT_MIRROR_IMPORT_PATH, Response as BridgeResponse, Transport};
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, px, size};
    use std::sync::Arc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct MockMirrorTransport(GitMirrorSnapshot);

    impl Transport for MockMirrorTransport {
        fn post(
            &self,
            path: &'static str,
            _body: Vec<u8>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<BridgeResponse, String>> + Send>> {
            let snap = self.0.clone();
            Box::pin(async move {
                if path == GIT_MIRROR_IMPORT_PATH {
                    Ok(BridgeResponse {
                        status: 200,
                        body: serde_json::to_vec(&snap).expect("json"),
                    })
                } else {
                    Ok(BridgeResponse {
                        status: 404,
                        body: Vec::new(),
                    })
                }
            })
        }
    }

    #[gpui_kit::test]
    async fn mirror_import_dialog_loads_preview_and_applies_replace(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let server = MemoryStore::new().storage();
        let col = server
            .collections()
            .create(NewCollection {
                name: "Mirrored".into(),
                description: "old".into(),
                ..Default::default()
            })
            .await
            .expect("create collection");
        let api_id: cyberapi_core::ItemId = "01JG9BMIRRORAPI00000000001".into();
        let incoming_cfg = ProjectConfig {
            name: "Mirrored".into(),
            description: "updated from mirror".into(),
            top_order: vec![api_id.clone()],
            apis: vec![ApiSetting {
                id: api_id.clone(),
                collection: col.id.clone(),
                name: "List Orders".into(),
                category: ApiCategory::Http,
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://example.com/v2/orders".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let files = dir_format::export_dir(&col.id, &incoming_cfg);
        let snap = GitMirrorSnapshot {
            branch: "main".into(),
            commit: "abc1234".into(),
            directory: "personal-ann/mirrored-01J".into(),
            files,
        };

        let workspace = cx.update(|cx| {
            AppStore::init(
                server.clone(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras {
                    ai_transport: Some(Arc::new(MockMirrorTransport(snap))),
                    ..Default::default()
                },
                cx,
            );
            let sender = AppStore::global(cx).sender(cx);
            let copy = ServerCopy::page(&col, "ann".into());
            cx.new(|cx| WorkspaceState::server_copy(sender, col.clone(), server.clone(), copy, cx))
        });
        cx.run_until_parked();
        workspace.update(cx, |ws, _| ws.set_git_mirror_enabled_for_test(true));

        let mut import_view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(640.)), |window, cx| {
                let target = {
                    let read = workspace.read(cx);
                    DirImportTarget::Workspace {
                        state: workspace.downgrade(),
                        collection_id: read.collection().id.clone(),
                        is_server_copy: true,
                        local_item_count: read.local_members().len(),
                    }
                };
                let mv = cx.new(|cx| MirrorImportView::new(workspace.downgrade(), target, window, cx));
                import_view = Some(mv.clone());
                Root::new(mv, window, cx)
            })
            .into();
        let import_view = import_view.expect("view");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .expect("window open");

        let effective = cx.read(|cx| {
            let view = import_view.read(cx);
            assert!(!view.loading);
            assert!(view.error.is_none());
            view.loaded.as_ref().expect("loaded preview").effective.clone()
        });
        assert_eq!(effective.description, "updated from mirror");

        // Verify dialog wrapper opens cleanly as well and applying updates workspace.
        cx.update_window(window, |_, window, cx| {
            open_mirror_import_dialog(workspace.downgrade(), window, cx);
            assert!(window.has_active_dialog(cx));
            window.render_frame(cx);
        })
        .expect("window open");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .expect("window open");

        workspace.update(cx, |ws, cx| ws.apply_dir_import(effective, cx));
        cx.run_until_parked();
        assert_eq!(
            workspace.read_with(cx, |ws, _| ws.collection().description.clone()),
            "updated from mirror"
        );
        assert_eq!(workspace.read_with(cx, |ws, _| ws.tree_data().apis.len()), 1);
    }
}
