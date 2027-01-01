//! The project's name in the title bar, as the workspace has it — a server
//! project's draft may name it otherwise than the server — and its sync
//! (`docs/server-sync.md` §3.2, §3.3): while the reader has changes the
//! server has not, it says so, and that the server moved on too when it
//! did, beside the button that syncs them. No sync for a project of this
//! machine's, or for a viewer, who is told instead that changes are not
//! kept. While the server cannot be reached, that is said where the button
//! is, whether or not there are changes to sync.
//!
//! Beside it, the reader's environment (#61), to switch.

use crate::states::WorkspaceState;
use crate::views::env_color::{env_dot, env_menu_row, style_env_button};
use crate::views::{open_project_auth, open_variables_dialog};
use cyberapi_core::environments::EnvironmentColor;
use cyberapi_core::model::VariableCategory;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable as _, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use rust_i18n::t;

pub struct ProjectTitle {
    state: Entity<WorkspaceState>,
    _subscription: Subscription,
}

impl ProjectTitle {
    pub fn new(state: Entity<WorkspaceState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            _subscription: subscription,
        }
    }
}

impl Render for ProjectTitle {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(self.title(cx))
            .child(crate::views::stop_titlebar_drag(
                "project-env-container",
                self.environment_switch(cx),
            ))
    }
}

impl ProjectTitle {
    /// #61: the reader's environment, and the others to switch to; the
    /// variables' dialog, where they are made, from the same menu.
    fn environment_switch(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let current = state.current_environment().map(|environment| environment.id.clone());
        // D6: production stands out, and says so in the menu.
        let production = state.in_production();
        let explicit = current.as_ref().and_then(|id| state.explicit_environment_color(id));
        let named: Vec<(cyberapi_core::model::Environment, bool, Option<EnvironmentColor>)> = state
            .named_environments()
            .iter()
            .map(|environment| {
                (
                    environment.clone(),
                    state.protects(&environment.id),
                    state.environment_color(Some(&environment.id)),
                )
            })
            .collect();
        let mut label = state
            .current_environment()
            .map(|environment| environment.name.clone())
            .unwrap_or_else(|| t!("environments.none").to_string());
        if production {
            label += &t!("environments.production_mark");
        }
        let workspace = self.state.downgrade();
        let button = Button::new("environment-switch");
        style_env_button(button, explicit, production, cx)
            .small()
            .min_h(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
            .px_2()
            .dropdown_caret(true)
            .when_some(explicit, |button, color| button.child(env_dot(color, false, cx)))
            .when(explicit.is_none(), |button| button.icon(Icons::Globe))
            .label(label)
            .tooltip(if production {
                t!("environments.production_tooltip").to_string()
            } else {
                t!("environments.switch_tooltip").to_string()
            })
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                let pick = |id| {
                    let workspace = workspace.clone();
                    move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                        let _ = workspace.update(cx, |state, cx| state.set_environment(Option::clone(&id), cx));
                    }
                };
                let menu = menu.item(
                    PopupMenuItem::new(t!("environments.none").to_string())
                        .checked(current.is_none())
                        .on_click(pick(None)),
                );
                let menu = if named.is_empty() {
                    menu
                } else {
                    named
                        .iter()
                        .fold(menu.separator(), |menu, (environment, production, color)| {
                            let mut name = environment.name.clone();
                            if *production {
                                name += &t!("environments.production_mark");
                            }
                            let color = *color;
                            let a11y_label = name.clone();
                            menu.item(
                                PopupMenuItem::element(move |_, cx| env_menu_row(name.clone(), color, cx))
                                    .accessibility_label(a11y_label)
                                    .checked(current.as_ref() == Some(&environment.id))
                                    .on_click(pick(Some(environment.id.clone()))),
                            )
                        })
                };
                // UI-4: project-wide variables, global headers and auth right
                // beside the environments they work with.
                let menu = [
                    (VariableCategory::Environment, t!("environments.manage"), Icons::Globe),
                    (VariableCategory::Custom, t!("variables.custom_title"), Icons::Braces),
                    (
                        VariableCategory::GlobalRequestHeader,
                        t!("variables.headers_title"),
                        Icons::Heading,
                    ),
                ]
                .into_iter()
                .fold(menu.separator(), |menu, (category, label, icon)| {
                    let workspace = workspace.clone();
                    menu.item(
                        PopupMenuItem::new(label.to_string())
                            .icon(icon)
                            .on_click(move |_, window, cx| {
                                if let Some(workspace) = workspace.upgrade() {
                                    open_variables_dialog(&workspace, category, window, cx);
                                }
                            }),
                    )
                });
                let auth = workspace.clone();
                let schemas_ws = workspace.clone();
                menu.item(
                    PopupMenuItem::new(t!("project_auth.menu").to_string())
                        .icon(Icons::KeyRound)
                        .on_click(move |_, window, cx| {
                            if let Some(workspace) = auth.upgrade() {
                                open_project_auth(&workspace, window, cx);
                            }
                        }),
                )
                .item(
                    PopupMenuItem::new(t!("schemas.menu").to_string())
                        .icon(Icons::FileCode)
                        .on_click(move |_, window, cx| {
                            if let Some(workspace) = schemas_ws.upgrade() {
                                super::schemas_dialog::open_schemas_dialog(workspace, window, cx);
                            }
                        }),
                )
            })
            .into_any_element()
    }

    fn review_pill(&self, cx: &App) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let open_reviews = state.open_review_count();
        (state.supports_reviews(cx) && open_reviews > 0).then(|| {
            let ws = self.state.clone();
            let tip = t!("reviews.open_pill_tooltip", count = open_reviews).to_string();
            crate::views::stop_titlebar_drag(
                "reviews-open-pill-container",
                Button::new("reviews-open-pill")
                    .outline()
                    .small()
                    .min_h(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
                    .px_2()
                    .icon(Icons::GitPullRequest)
                    .label(open_reviews.to_string())
                    .tooltip(tip)
                    .on_click(move |_, window, cx| {
                        super::reviews_dialog::open_reviews_dialog(ws.clone(), false, window, cx);
                    }),
            )
        })
    }

    fn render_viewer_title(
        name: gpui_kit::Div,
        review_pill: Option<AnyElement>,
        unreachable: Option<AnyElement>,
    ) -> AnyElement {
        let hint = t!("workspace.viewer_hint").to_string();
        h_flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(name.mr_1())
            .child(crate::views::stop_titlebar_drag(
                "viewer-status-container",
                div()
                    .id("viewer-status")
                    .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                    .child(
                        Tag::secondary()
                            .small()
                            .rounded_full()
                            .child(t!("roles.viewer").to_string()),
                    ),
            ))
            .children(review_pill)
            .children(
                unreachable.map(|note| {
                    crate::views::stop_titlebar_drag("sync-unreachable-container", div().ml_1().child(note))
                }),
            )
            .into_any_element()
    }

    fn sync_action(&self, syncing: bool, review_required: bool) -> AnyElement {
        let state = self.state.clone();
        crate::views::stop_titlebar_drag(
            "sync-push-container",
            if review_required {
                let review_hint = t!("reviews.required_sync_hint").to_string();
                Button::new("sync-push")
                    .outline()
                    .small()
                    .min_h(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
                    .px_2()
                    .icon(Icons::GitPullRequestCreate)
                    .label(t!("reviews.submit_action").to_string())
                    .tooltip(review_hint)
                    .on_click(move |_, window, cx| {
                        state.update(cx, |state, cx| state.flush_editors(cx));
                        super::reviews_dialog::open_reviews_dialog(state.clone(), true, window, cx);
                    })
            } else {
                Button::new("sync-push")
                    .outline()
                    .small()
                    .min_h(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
                    .px_2()
                    .icon(Icons::CloudUpload)
                    .label(t!("sync.sync").to_string())
                    .loading(syncing)
                    .on_click(move |_, _, cx| {
                        state.update(cx, |state, cx| state.flush_editors(cx));
                        state.update(cx, |state, cx| state.sync(false, cx));
                    })
            },
        )
    }

    fn title(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let unreachable = state
            .unreachable()
            .map(|reason| crate::views::unreachable_note("sync-unreachable".into(), reason, cx));
        let review_pill = self.review_pill(cx);
        let name = div()
            .flex_none()
            .max_w(px(240.))
            .overflow_hidden()
            .text_sm()
            .font_medium()
            .child(crate::views::ellipsis_text(state.collection().name.clone()));
        if !state.editable() {
            return Self::render_viewer_title(name, review_pill, unreachable);
        }
        if !state.unsynced() {
            if review_pill.is_none() && unreachable.is_none() {
                return name.into_any_element();
            }
            return h_flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(name)
                .children(review_pill)
                .children(unreachable.map(|note| crate::views::stop_titlebar_drag("sync-unreachable-container", note)))
                .into_any_element();
        }
        let (label, hint) = if state.server_moved() {
            (t!("sync.unsynced_behind"), t!("sync.unsynced_behind_hint"))
        } else {
            (t!("sync.unsynced"), t!("sync.unsynced_hint"))
        };
        let hint = hint.to_string();
        let action = match unreachable {
            Some(note) => crate::views::stop_titlebar_drag("sync-unreachable-container", div().ml_1().child(note)),
            None => self.sync_action(state.syncing(), state.requires_review_for_sync()),
        };
        h_flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(name.mr_1())
            .children(review_pill)
            .child(crate::views::stop_titlebar_drag(
                "sync-status-container",
                div()
                    .id("sync-status")
                    .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                    .child(crate::views::unsynced_tag().child(label.to_string())),
            ))
            .child(action)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::states::{AppStore, ServerCopy, WorkspaceEvent};
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::{Root, TitleBar};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, size};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct Host {
        title: Entity<ProjectTitle>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(TitleBar::new().w_full().child(self.title.clone()))
        }
    }

    #[gpui_kit::test]
    async fn sync_button_in_titlebar_occludes_drag_and_triggers_sync(cx: &mut TestAppContext) {
        let server = MemoryStore::new().storage();
        let collection = server
            .collections()
            .create(NewCollection {
                name: "demo".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let engine: Arc<dyn HttpEngine> = Arc::new(NoEngine);
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::for_test(server.clone(), engine, cx);
        });

        let workspace = cx.new(|cx| {
            let mut sender = AppStore::global(cx).sender(cx);
            let copy = ServerCopy::page(&collection, "alice".into());
            sender.storage = copy.0.storage(&server);
            WorkspaceState::server_copy(sender, collection, server.clone(), copy, cx)
        });
        cx.run_until_parked();

        let events: Rc<RefCell<Vec<String>>> = Rc::default();
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
                seen.borrow_mut().push(format!("{event:?}"));
            })
            .detach();
        });

        workspace.update(cx, |state, cx| {
            state.create_api(None, "article".into(), cx);
        });
        cx.run_until_parked();
        assert!(workspace.read_with(cx, |state, _| state.unsynced()));

        let window: AnyWindowHandle = cx
            .open_window(size(px(900.), px(600.)), |window, cx| {
                let title = cx.new(|cx| ProjectTitle::new(workspace.clone(), cx));
                let host = cx.new(|_| Host { title });
                Root::new(host, window, cx)
            })
            .into();

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let env_path = format!("{:?}", window.find("environment-switch").path());
            assert!(
                env_path.contains("project-env-container"),
                "environment switch must be wrapped by stop_titlebar_drag: {env_path}"
            );
            let sync_path = format!("{:?}", window.find("sync-push").path());
            assert!(
                sync_path.contains("sync-push-container"),
                "sync button must be wrapped by stop_titlebar_drag: {sync_path}"
            );
            window.click("sync-push", cx);
        })
        .expect("window is open");
        cx.run_until_parked();

        let heard = events.borrow();
        assert!(
            heard.iter().any(|e| e == "FlushEditors"),
            "expected FlushEditors before sync: {heard:?}"
        );
        assert!(
            heard.iter().any(|e| e == "Synced"),
            "expected Synced when clicking sync-push in TitleBar: {heard:?}"
        );
        drop(heard);
        assert!(!workspace.read_with(cx, |state, _| state.unsynced()));
    }
}
