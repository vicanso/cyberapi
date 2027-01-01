//! G10: Post-deployment bridge self-check dialog for system administrators.

use crate::states::{AppStore, SelfCheckState};
use crate::views::fixed_rem::fixed_rem;
use cyberapi_core::self_check::{CheckSection, SelfCheckItem, SelfCheckStatus};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, ColorName, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, px,
};
use rust_i18n::t;

/// Repository homepage used when constructing `docs/DEPLOY*.md` section links.
const REPO: &str = env!("CARGO_PKG_REPOSITORY");

/// Opens the live deployment self-check dialog (system administrators only).
pub fn open_self_check_dialog(window: &mut Window, cx: &mut App) {
    let store = AppStore::global(cx);
    let is_admin = store.has_account(cx) && store.state().read(cx).me().is_some_and(|me| me.account.admin);
    if !is_admin || store.bridge_transport(cx).is_none() || window.has_active_dialog(cx) {
        return;
    }
    let state = cx.new(SelfCheckState::new);
    let view = cx.new(|cx| SelfCheckView::new(state, cx));
    let rem = cx.theme().font_size;
    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("self_check.title").to_string())
            .w(px(640.))
            .child(crate::views::dialog_body(fixed_rem(rem, view.clone())))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label(t!("common.close").to_string()))),
            )
            .on_ok(|_, _, _| false)
    });
}

struct SelfCheckView {
    state: Entity<SelfCheckState>,
    _subscription: Subscription,
}

impl SelfCheckView {
    fn new(state: Entity<SelfCheckState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            _subscription: subscription,
        }
    }
}

impl Render for SelfCheckView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let state = self.state.read(cx);
        let loading = state.loading();
        let outcome = state.outcome().cloned();
        let zh = rust_i18n::locale().starts_with("zh");

        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("self_check.description").to_string()),
                    )
                    .child(
                        Button::new("self-check-rerun")
                            .outline()
                            .small()
                            .loading(loading)
                            .disabled(loading)
                            .icon(Icons::RefreshCw)
                            .label(t!("self_check.rerun").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |state, cx| state.reload(cx));
                            })),
                    ),
            )
            .child(match (loading, outcome.as_ref()) {
                (true, None) => h_flex()
                    .py_6()
                    .justify_center()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(muted)
                    .child(Spinner::new().small())
                    .child(t!("self_check.checking").to_string())
                    .into_any_element(),
                (_, Some(Err(reason))) => Alert::error(
                    "self-check-error",
                    t!("self_check.request_failed", reason = reason).to_string(),
                )
                .into_any_element(),
                (_, Some(Ok(report))) => div()
                    .max_h(px(460.))
                    .overflow_y_scrollbar()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .child(
                        v_flex().children(
                            report
                                .items
                                .iter()
                                .enumerate()
                                .map(|(idx, item)| render_row(idx, item, idx > 0, zh, cx)),
                        ),
                    )
                    .into_any_element(),
                (false, None) => div().into_any_element(),
            })
    }
}

fn render_row(idx: usize, item: &SelfCheckItem, with_divider: bool, zh: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let border = theme.foreground.opacity(0.10);
    let icon = section_icon(item);
    let (status_color, status_label) = status_badge(item.status);
    let doc_url = item.section.deploy_doc_url(REPO, zh);
    let detail = detail_text(item);
    let detail_color = match item.status {
        SelfCheckStatus::Error => theme.danger,
        SelfCheckStatus::Unconfigured => muted,
        SelfCheckStatus::Ok => muted,
    };
    let intranet_warn =
        item.section == CheckSection::AllowTarget && item.status == SelfCheckStatus::Ok && item.note.is_some();

    h_flex()
        .px_3()
        .py_2p5()
        .gap_3()
        .items_start()
        .justify_between()
        .when(with_divider, |row| row.border_t_1().border_color(border))
        .child(
            div()
                .pt_0p5()
                .flex_none()
                .child(Icon::new(icon).small().text_color(muted)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .child(section_title(item.section).to_string()),
                        )
                        .child(Tag::color(status_color).small().rounded_full().child(status_label)),
                )
                .when_some(
                    item.note.as_ref().filter(|_| item.status == SelfCheckStatus::Error),
                    |col, note| {
                        col.child(
                            div()
                                .text_xs()
                                .font_family(theme.mono_font_family.clone())
                                .text_color(muted)
                                .child(note.clone()),
                        )
                    },
                )
                .child(div().text_xs().text_color(detail_color).child(detail))
                .when(intranet_warn, |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(theme.warning)
                            .child(t!("self_check.allow_target_warning").to_string()),
                    )
                }),
        )
        .child(
            div().flex_none().child(
                Button::new(("self-check-doc", idx))
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::ExternalLink))
                    .label(t!("self_check.open_docs").to_string())
                    .on_click(move |_, _, cx| cx.open_url(&doc_url)),
            ),
        )
        .into_any_element()
}

fn section_icon(item: &SelfCheckItem) -> Icons {
    match item.section {
        CheckSection::Database => Icons::DatabaseBackup,
        CheckSection::AllowTarget => {
            if item.note.is_some() {
                Icons::LockOpen
            } else {
                Icons::Lock
            }
        }
        CheckSection::Oidc => Icons::KeyRound,
        CheckSection::GitMirror => Icons::CloudUpload,
        CheckSection::Ai => Icons::WandSparkles,
        CheckSection::MonitorScheduler => Icons::Monitor,
    }
}

fn status_badge(status: SelfCheckStatus) -> (ColorName, String) {
    match status {
        SelfCheckStatus::Ok => (ColorName::Green, t!("self_check.status_ok").to_string()),
        SelfCheckStatus::Unconfigured => (ColorName::Gray, t!("self_check.status_unconfigured").to_string()),
        SelfCheckStatus::Error => (ColorName::Red, t!("self_check.status_error").to_string()),
    }
}

fn section_title(section: CheckSection) -> String {
    match section {
        CheckSection::Database => t!("self_check.section_database"),
        CheckSection::AllowTarget => t!("self_check.section_allow_target"),
        CheckSection::Oidc => t!("self_check.section_oidc"),
        CheckSection::GitMirror => t!("self_check.section_git_mirror"),
        CheckSection::Ai => t!("self_check.section_ai"),
        CheckSection::MonitorScheduler => t!("self_check.section_monitor"),
    }
    .to_string()
}

fn detail_text(item: &SelfCheckItem) -> String {
    match item.status {
        SelfCheckStatus::Error => {
            let reason = item.error.as_deref().unwrap_or("-");
            t!("self_check.error_reason", reason = reason).to_string()
        }
        SelfCheckStatus::Unconfigured => match item.section {
            CheckSection::Oidc => t!("self_check.unconfigured_oidc").to_string(),
            CheckSection::GitMirror => t!("self_check.unconfigured_git_mirror").to_string(),
            CheckSection::Ai => t!("self_check.unconfigured_ai").to_string(),
            _ => String::new(),
        },
        SelfCheckStatus::Ok => {
            let note = item.note.as_deref().unwrap_or("");
            match item.section {
                CheckSection::Database => t!("self_check.detail_database", db = note).to_string(),
                CheckSection::AllowTarget => {
                    if note.is_empty() {
                        t!("self_check.detail_allow_target_public").to_string()
                    } else {
                        t!("self_check.detail_allow_target_open", ranges = note).to_string()
                    }
                }
                CheckSection::Oidc => t!("self_check.detail_oidc", issuer = note).to_string(),
                CheckSection::GitMirror => t!("self_check.detail_git_mirror", repo = note).to_string(),
                CheckSection::Ai => t!("self_check.detail_ai", info = note).to_string(),
                CheckSection::MonitorScheduler => {
                    if note == "key" {
                        t!("self_check.detail_monitor_key").to_string()
                    } else {
                        t!("self_check.detail_monitor_no_key").to_string()
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_core::self_check::SelfCheckReport;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::MemoryStore;
    use cyberapi_store_bridge::{Response as BridgeResponse, SELF_CHECK_PATH, Transport};
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct AdminDir;

    impl cyberapi_store::DirectoryStore for AdminDir {
        fn me(&self) -> cyberapi_store::StoreFuture<cyberapi_core::directory::Me> {
            Box::pin(async {
                Ok(cyberapi_core::directory::Me {
                    account: cyberapi_core::directory::AccountInfo {
                        id: cyberapi_core::AccountId::new("a1"),
                        name: "ann".into(),
                        display_name: "Ann Admin".into(),
                        admin: true,
                        disabled: false,
                        demo: false,
                        active_sessions: 0,
                    },
                    teams: Vec::new(),
                })
            })
        }
        fn accounts(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::AccountInfo>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn create_team(&self, _: String) -> cyberapi_store::StoreFuture<cyberapi_core::directory::Team> {
            Box::pin(async {
                Err(cyberapi_store::StoreError::Forbidden {
                    needed: cyberapi_core::access::CollectionRole::Viewer,
                })
            })
        }
        fn rename_team(&self, _: cyberapi_core::TeamId, _: String) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn delete_team(&self, _: cyberapi_core::TeamId) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn members(
            &self,
            _: cyberapi_core::TeamId,
        ) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::Member>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn set_member(
            &self,
            _: cyberapi_core::TeamId,
            _: cyberapi_core::AccountId,
            _: Option<cyberapi_core::access::TeamRole>,
        ) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn grants(
            &self,
            _: cyberapi_core::CollectionId,
        ) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::Grant>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn set_grant(
            &self,
            _: cyberapi_core::CollectionId,
            _: cyberapi_core::access::Grantee,
            _: Option<cyberapi_core::access::CollectionRole>,
        ) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn transfer(
            &self,
            _: cyberapi_core::CollectionId,
            _: cyberapi_core::TeamId,
        ) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn invites(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::Invite>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn create_invite(
            &self,
            _: Option<cyberapi_core::directory::TeamPlace>,
        ) -> cyberapi_store::StoreFuture<cyberapi_core::directory::NewInvite> {
            Box::pin(async {
                Err(cyberapi_store::StoreError::Forbidden {
                    needed: cyberapi_core::access::CollectionRole::Viewer,
                })
            })
        }
        fn revoke_invite(&self, _: cyberapi_core::InviteId) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn update_account(
            &self,
            _: cyberapi_core::AccountId,
            _: cyberapi_store::AccountEdit,
        ) -> cyberapi_store::StoreFuture<cyberapi_core::directory::AccountInfo> {
            Box::pin(async {
                Err(cyberapi_store::StoreError::Forbidden {
                    needed: cyberapi_core::access::CollectionRole::Viewer,
                })
            })
        }
        fn reset_password(&self, _: cyberapi_core::AccountId, _: String) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn change_password(&self, _: String, _: String) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn mcp_tokens(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::McpToken>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn issue_mcp_token(
            &self,
            _: cyberapi_core::directory::NewMcpToken,
        ) -> cyberapi_store::StoreFuture<cyberapi_core::directory::IssuedMcpToken> {
            Box::pin(async {
                Err(cyberapi_store::StoreError::Forbidden {
                    needed: cyberapi_core::access::CollectionRole::Viewer,
                })
            })
        }
        fn revoke_mcp_token(&self, _: cyberapi_core::McpTokenId) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn sessions(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::SessionInfo>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn revoke_session(&self, _: String) -> cyberapi_store::StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn revoke_other_sessions(&self) -> cyberapi_store::StoreFuture<u32> {
            Box::pin(async { Ok(0) })
        }
        fn revoke_account_sessions(&self, _: cyberapi_core::AccountId) -> cyberapi_store::StoreFuture<u32> {
            Box::pin(async { Ok(0) })
        }
    }

    struct MockSelfCheckTransport {
        hits: AtomicUsize,
    }

    impl Transport for MockSelfCheckTransport {
        fn post(
            &self,
            path: &'static str,
            _body: Vec<u8>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<BridgeResponse, String>> + Send>> {
            let count = if path == SELF_CHECK_PATH {
                self.hits.fetch_add(1, Ordering::Relaxed) + 1
            } else {
                0
            };
            Box::pin(async move {
                if count > 0 {
                    let report = SelfCheckReport {
                        items: vec![
                            SelfCheckItem {
                                section: CheckSection::Database,
                                status: SelfCheckStatus::Ok,
                                note: Some("postgres".into()),
                                error: None,
                            },
                            SelfCheckItem {
                                section: CheckSection::AllowTarget,
                                status: SelfCheckStatus::Ok,
                                note: Some("10.1.0.0/16".into()),
                                error: None,
                            },
                            SelfCheckItem {
                                section: CheckSection::Oidc,
                                status: SelfCheckStatus::Unconfigured,
                                note: None,
                                error: None,
                            },
                            SelfCheckItem {
                                section: CheckSection::GitMirror,
                                status: SelfCheckStatus::Ok,
                                note: Some("https://git.example.com/repo.git (main)".into()),
                                error: None,
                            },
                            SelfCheckItem {
                                section: CheckSection::Ai,
                                status: SelfCheckStatus::Error,
                                note: Some("https://ai.local/v1".into()),
                                error: Some("connection refused".into()),
                            },
                            SelfCheckItem {
                                section: CheckSection::MonitorScheduler,
                                status: SelfCheckStatus::Ok,
                                note: Some("key".into()),
                                error: None,
                            },
                        ],
                    };
                    Ok(BridgeResponse {
                        status: 200,
                        body: serde_json::to_vec(&report).expect("json"),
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
    async fn self_check_dialog_renders_statuses_and_reruns(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let transport = Arc::new(MockSelfCheckTransport {
            hits: AtomicUsize::new(0),
        });
        let storage = MemoryStore::new().storage();
        cx.update(|cx| {
            AppStore::init(
                storage,
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras {
                    directory: Some(Arc::new(AdminDir)),
                    ai_transport: Some(transport.clone()),
                    sign_out: Some(Arc::new(|| Box::pin(async {}))),
                    ..Default::default()
                },
                cx,
            );
        });
        cx.run_until_parked();

        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(760.), px(640.)), |window, cx| {
                let state = cx.new(SelfCheckState::new);
                let sc = cx.new(|cx| SelfCheckView::new(state, cx));
                view = Some(sc.clone());
                Root::new(sc, window, cx)
            })
            .into();
        let view = view.expect("view");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .expect("window open");

        cx.read(|cx| {
            let state = view.read(cx).state.read(cx);
            assert!(!state.loading());
            let report = state.outcome().expect("outcome").as_ref().expect("self check report");
            assert_eq!(report.items.len(), 6);
            assert_eq!(report.items[1].section, CheckSection::AllowTarget);
            assert_eq!(report.items[2].status, SelfCheckStatus::Unconfigured);
            assert_eq!(report.items[4].status, SelfCheckStatus::Error);
        });

        // Rerun increments transport invocations and opens modal dialog cleanly.
        view.update(cx, |sc, cx| sc.state.update(cx, |state, cx| state.reload(cx)));
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            open_self_check_dialog(window, cx);
            assert!(window.has_active_dialog(cx));
            window.render_frame(cx);
        })
        .expect("window open");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .expect("window open");
        assert!(transport.hits.load(Ordering::Relaxed) >= 3);
    }
}
