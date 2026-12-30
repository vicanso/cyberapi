//! F7: an open tab in a window of its own (desktop): its request and its
//! response side by side, while the main window's tab says where it went.
//! The window's editor is the tab's only one — two editors of one request
//! would each write back what they hold — so the main window shows none
//! while it is open. Closing the window puts the tab back; closing the tab,
//! or leaving the project, closes the window.

use super::request_editor::{RequestEditor, RequestEditorEvent};
use super::response_panel::ResponsePanel;
use super::{FocusUrl, KEY_CONTEXT, Send};
use crate::states::{ApiState, AppStore, Route, WorkspaceState};
use crate::views::env_color::{env_dot, env_menu_row, style_env_button};
use crate::views::open_variables_dialog;
use crate::{APP_NAME, CloseWindow};
use cyberapi_core::environments::EnvironmentColor;
use cyberapi_core::model::VariableCategory;
use cyberapi_core::{EnvironmentId, ItemId};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, DisplayId, Entity, FocusHandle, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use rust_i18n::t;
use std::collections::HashMap;
use tracing::error;

/// The tabs' own windows while they are open.
#[derive(Default)]
struct Open {
    handles: HashMap<ItemId, AnyWindowHandle>,
    opening: HashMap<ItemId, Task<()>>,
}

impl Global for Open {}

/// Whether `window` is a tab's own: like the settings', it is not the app.
#[cfg(not(target_os = "macos"))]
pub fn is_apart_window(window: AnyWindowHandle, cx: &App) -> bool {
    cx.try_global::<Open>()
        .is_some_and(|open| open.handles.values().any(|handle| *handle == window))
}

/// Opens `id`'s tab of `workspace` in a window of its own, on `display`
/// (the main window's), or brings that window forward. The display is the
/// caller's to say: the main window is the one being updated then, and
/// could not be asked from here (BUG-18).
pub fn open_apart(workspace: Entity<WorkspaceState>, id: ItemId, display: Option<DisplayId>, cx: &mut App) {
    let (handle, opening) = cx.try_global::<Open>().map_or((None, false), |open| {
        (open.handles.get(&id).copied(), open.opening.contains_key(&id))
    });
    if let Some(handle) = handle
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    if opening {
        return;
    }
    let Some(api) = workspace.read(cx).kept_api(&id).cloned() else {
        workspace.update(cx, |workspace, cx| workspace.join(&id, cx));
        return;
    };
    let mut titlebar = TitleBar::title_bar_options();
    titlebar.title = Some(APP_NAME.into());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            display,
            size(px(1100.), px(720.)),
            cx,
        ))),
        window_min_size: Some(size(px(640.), px(420.))),
        titlebar: Some(titlebar),
        window_background: crate::views::design::window_background_appearance(cx),
        ..TitleBar::window_options()
    };
    let (built, kept, build_id) = (workspace.clone(), id.clone(), id.clone());
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.default_global::<Open>()
            .handles
            .insert(build_id, window.window_handle());
        cx.new(|cx| ApartView::new(built, kept, api, window, cx))
    });
    let open_id = id.clone();
    let task = cx.spawn(async move |cx| {
        let result = opened.await;
        cx.update(|cx| {
            cx.default_global::<Open>().opening.remove(&open_id);
            if let Err(e) = result {
                error!(error = %e, "a tab's window could not be opened");
                workspace.update(cx, |workspace, cx| workspace.join(&open_id, cx));
            }
        });
    });
    cx.default_global::<Open>().opening.insert(id, task);
}

/// Closes `id`'s own window, which puts its tab back.
pub fn close_apart(id: &ItemId, cx: &mut App) {
    if let Some(open) = cx.try_global::<Open>() {
        let had_opening = open.opening.contains_key(id);
        let handle = open.handles.get(id).copied();
        if had_opening {
            cx.global_mut::<Open>().opening.remove(id);
        }
        if let Some(open) = handle {
            let _ = open.update(cx, |_, window, _| window.remove_window());
        }
    }
}

struct ApartView {
    workspace: Entity<WorkspaceState>,
    id: ItemId,
    api: Entity<ApiState>,
    editor: Entity<RequestEditor>,
    response: Entity<ResponsePanel>,
    columns: Entity<ResizableState>,
    focus: FocusHandle,
    /// What the system was last told the window is called.
    title: String,
    _subscriptions: Vec<Subscription>,
}

impl ApartView {
    fn new(
        workspace: Entity<WorkspaceState>,
        id: ItemId,
        api: Entity<ApiState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let columns = cx.new(|_| ResizableState::default());
        let editor = cx.new(|cx| RequestEditor::new(workspace.clone(), api.clone(), window, cx));
        let response = cx.new(|cx| ResponsePanel::new(workspace.clone(), api.clone(), window, cx));
        editor.update(cx, |editor, cx| {
            editor.set_column_slot(super::column_slot::ColumnSlot::apart(columns.clone(), 0), cx);
        });
        response.update(cx, |response, cx| {
            response.set_column_slot(super::column_slot::ColumnSlot::apart(columns.clone(), 1), cx);
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let collection = workspace.read(cx).collection().id.clone();
        let app = AppStore::global(cx).state().clone();
        let subscriptions = vec![
            cx.observe_in(&workspace, window, |this, _, window, cx| this.follow(window, cx)),
            cx.subscribe(&workspace, |this, _, event, cx| {
                if matches!(event, crate::states::WorkspaceEvent::FlushEditors) {
                    this.editor.update(cx, |editor, cx| editor.flush(cx));
                }
            }),
            cx.observe_in(&api, window, |this, _, window, cx| this.follow(window, cx)),
            // The editor's width presets are of this window's columns.
            cx.subscribe_in(&editor, window, |this, _, event, window, cx| match event {
                RequestEditorEvent::EditorShare(share) => this.set_editor_share(*share, window, cx),
            }),
            // Leaving the project ends it; layout/prefs changes redraw this window (BUG-13).
            cx.observe_in(&app, window, move |_, app, window, cx| {
                let here = matches!(app.read(cx).route(), Route::Workspace(open) if open.id == collection);
                if !here {
                    window.remove_window();
                } else {
                    cx.notify();
                }
            }),
            // What was typed last goes back with the tab — while the tab is
            // still this window's. One started again from the server's or
            // an import's request, or closed, is not written over (BUG-5).
            cx.on_release(|this, cx| {
                this.api.update(cx, |api, cx| api.set_environment_override(None, cx));
                let still = this
                    .workspace
                    .read(cx)
                    .kept_api(&this.id)
                    .is_some_and(|kept| kept.entity_id() == this.api.entity_id());
                if still {
                    this.editor.update(cx, |editor, cx| editor.flush(cx));
                }
                if cx
                    .try_global::<Open>()
                    .is_some_and(|open| open.handles.contains_key(&this.id))
                {
                    cx.global_mut::<Open>().handles.remove(&this.id);
                }
                let id = this.id.clone();
                this.workspace.update(cx, |workspace, cx| workspace.join(&id, cx));
            }),
        ];
        let mut view = Self {
            workspace,
            id,
            api,
            editor,
            response,
            columns,
            focus,
            title: String::new(),
            _subscriptions: subscriptions,
        };
        view.follow(window, cx);
        view
    }

    /// The editor's column at `share` of the window; for this window only,
    /// so not kept.
    fn set_editor_share(&mut self, share: f32, window: &mut Window, cx: &mut Context<Self>) {
        let sizes = self.columns.read(cx).sizes().clone();
        let [editor, response] = sizes[..] else {
            return;
        };
        let width = (f32::from(editor) + f32::from(response)) * share;
        self.columns
            .update(cx, |columns, cx| columns.resize_panel(0, px(width), window, cx));
    }

    /// Closes the window once its tab is closed, or edited from scratch;
    /// otherwise names it after the API.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.read(cx);
        let same = workspace
            .kept_api(&self.id)
            .is_some_and(|kept| kept.entity_id() == self.api.entity_id());
        if !workspace.is_apart(&self.id) || !same {
            window.remove_window();
            return;
        }
        let name = workspace
            .tabs()
            .into_iter()
            .find(|tab| tab.id == self.id)
            .map(|tab| tab.name)
            .or_else(|| {
                workspace
                    .tree_data()
                    .apis
                    .iter()
                    .find(|api| api.id == self.id)
                    .map(|api| api.name.clone())
            })
            .unwrap_or_default();
        let title = format!("{APP_NAME} - {name}");
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        cx.notify();
    }

    /// F7b: this window's environment switcher, allowing the reader to compare
    /// or send the request against another environment without changing the
    /// main window's environment.
    fn environment_switch(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.workspace.read(cx);
        let api = self.api.read(cx);
        let override_env: Option<Option<EnvironmentId>> = api.environment_override().map(|inner| inner.cloned());
        let effective = api.effective_environment(state);
        let production = effective.is_some_and(|env| state.protects(&env.id));
        let explicit = effective.and_then(|env| state.explicit_environment_color(&env.id));
        let workspace_env_color = state.environment_color(state.current_environment().map(|env| &env.id));
        let workspace_env_label = state
            .current_environment()
            .map(|environment| environment.name.clone())
            .unwrap_or_else(|| t!("environments.none").to_string());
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
        let mut label = effective
            .map(|environment| environment.name.clone())
            .unwrap_or_else(|| t!("environments.none").to_string());
        if production {
            label += &t!("environments.production_mark");
        }
        let api_handle = self.api.downgrade();
        let workspace = self.workspace.downgrade();
        style_env_button(Button::new("apart-environment-switch"), explicit, production, cx)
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
                t!("environments.window_tooltip").to_string()
            })
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                let pick = |choice: Option<Option<EnvironmentId>>| {
                    let api_handle = api_handle.clone();
                    move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = api_handle.update(cx, |api, cx| {
                            api.set_environment_override(choice.clone(), cx);
                        });
                    }
                };
                let follow_label = workspace_env_label.clone();
                let follow_text = t!("environments.follow_workspace", name = follow_label.clone()).to_string();
                let menu = menu
                    .item(
                        PopupMenuItem::element(move |_, cx| {
                            env_menu_row(
                                t!("environments.follow_workspace", name = follow_label.clone()).to_string(),
                                workspace_env_color,
                                cx,
                            )
                        })
                        .accessibility_label(follow_text)
                        .checked(override_env.is_none())
                        .on_click(pick(None)),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(t!("environments.none").to_string())
                            .checked(override_env == Some(None))
                            .on_click(pick(Some(None))),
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
                            let checked = override_env.as_ref() == Some(&Some(environment.id.clone()));
                            menu.item(
                                PopupMenuItem::element(move |_, cx| env_menu_row(name.clone(), color, cx))
                                    .accessibility_label(a11y_label)
                                    .checked(checked)
                                    .on_click(pick(Some(Some(environment.id.clone())))),
                            )
                        })
                };
                let manage = workspace.clone();
                menu.separator().item(
                    PopupMenuItem::new(t!("environments.manage").to_string())
                        .icon(Icons::Globe)
                        .on_click(move |_, window, cx| {
                            if let Some(workspace) = manage.upgrade() {
                                open_variables_dialog(&workspace, VariableCategory::Environment, window, cx);
                            }
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for ApartView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A closed dialog leaves nothing focused: the window takes it back,
        // or ⌘W would hide the app and ⌘↵ go nowhere (BUG-17).
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        let theme = cx.theme();
        let translucent = crate::views::design::translucent_active(cx);
        let bg = theme.background;
        let titlebar_bg = crate::views::design::titlebar_bg(cx);
        let hairline = crate::views::design::subtle_hairline(cx);
        let name = self
            .title
            .strip_prefix(&format!("{APP_NAME} - "))
            .unwrap_or_default()
            .to_string();
        let ratio = AppStore::global(cx)
            .state()
            .read(cx)
            .prefs()
            .columns
            .editor_ratio
            .clamp(0.2, 0.8);
        let width = (f32::from(window.viewport_size().width) * ratio).max(280.);
        let (send, focus_url) = (self.editor.downgrade(), self.editor.downgrade());
        let (find_response, search_response) = (self.response.downgrade(), self.response.downgrade());
        v_flex()
            .size_full()
            .when(!translucent, |this| this.bg(bg))
            .text_color(theme.foreground)
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_action(move |_: &Send, window, cx| {
                let _ = send.update(cx, |editor, cx| editor.send(window, cx));
            })
            .on_action(move |_: &FocusUrl, window, cx| {
                let _ = focus_url.update(cx, |editor, cx| editor.focus_uri_now(window, cx));
            })
            .on_action(move |_: &super::FindApi, window, cx| {
                let _ = find_response.update(cx, |response, cx| response.open_search(window, cx));
            })
            .on_action(move |_: &gpui_kit::component::input::Search, window, cx| {
                let _ = search_response.update(cx, |response, cx| response.open_search(window, cx));
            })
            // ⌘W closes this window, and only it: the tab goes back.
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .on_action(cx.listener(|_, _: &super::CloseTab, window, _| window.remove_window()))
            .child(
                TitleBar::new().bg(titlebar_bg).border_color(hairline).child(
                    h_flex()
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w_0()
                        .overflow_hidden()
                        .justify_center()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .child(crate::views::ellipsis_text(name)),
                        )
                        .child(div().flex_none().child(crate::views::stop_titlebar_drag(
                            "apart-env-container",
                            self.environment_switch(cx),
                        ))),
                ),
            )
            .child(
                div().flex_1().min_h_0().w_full().bg(bg).child(
                    h_resizable("apart-columns")
                        .with_state(&self.columns)
                        .child(
                            resizable_panel()
                                .size(px(width))
                                .size_range(px(280.)..px(4000.))
                                .child(self.editor.clone()),
                        )
                        .child(
                            resizable_panel()
                                .size_range(px(240.)..px(4000.))
                                .child(self.response.clone()),
                        ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::TestAppContext;
    use std::sync::Arc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    fn windows(cx: &mut TestAppContext) -> usize {
        cx.update(|cx| cx.windows().len())
    }

    /// The tab's window opens with it, once; closing the window puts the
    /// tab back, and closing the tab closes the window.
    #[gpui_kit::test]
    async fn a_tabs_window_comes_and_goes_with_it(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let storage = store.storage();
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::init(
                storage.clone(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
        });
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "p".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let workspace = cx.new(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            WorkspaceState::new(sender, collection, cx)
        });
        cx.run_until_parked();
        workspace.update(cx, |workspace, cx| workspace.create_api(None, "a".into(), cx));
        cx.run_until_parked();
        let a = workspace.read_with(cx, |workspace, _| workspace.tabs()[0].id.clone());
        let part = |cx: &mut TestAppContext| {
            workspace.update(cx, |workspace, cx| workspace.part(&a, cx));
            cx.update(|cx| open_apart(workspace.clone(), a.clone(), None, cx));
            cx.run_until_parked();
        };

        part(cx);
        assert_eq!(windows(cx), 1);
        part(cx);
        assert_eq!(windows(cx), 1, "brought forward, not opened again");

        cx.update(|cx| close_apart(&a, cx));
        cx.run_until_parked();
        assert_eq!(windows(cx), 0);
        assert!(!workspace.read_with(cx, |workspace, _| workspace.is_apart(&a)), "back");

        part(cx);
        assert_eq!(windows(cx), 1);
        workspace.update(cx, |workspace, cx| workspace.close_tab(&a, cx));
        cx.run_until_parked();
        assert_eq!(windows(cx), 0, "the tab closed, its window with it");
        assert!(cx.read(|cx| {
            cx.try_global::<Open>()
                .is_none_or(|open| open.handles.is_empty() && open.opening.is_empty())
        }));

        // A pinned API is not in `tabs()`, yet opens in its own window with its title.
        workspace.update(cx, |workspace, cx| {
            workspace.set_pinned(&a, true, cx);
            workspace.part(&a, cx);
        });
        cx.update(|cx| open_apart(workspace.clone(), a.clone(), None, cx));
        cx.run_until_parked();
        assert_eq!(windows(cx), 1);
        assert!(workspace.read_with(cx, |workspace, _| workspace.tabs().is_empty()));
        cx.update(|cx| close_apart(&a, cx));
        cx.run_until_parked();
        assert_eq!(windows(cx), 0);
    }

    /// What was typed in the window goes with it when it closes — unless
    /// the tab was started again from another request first (BUG-5): then
    /// it would write the old request back over the new one.
    #[gpui_kit::test]
    async fn closing_writes_back_only_the_tab_still_open(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let storage = store.storage();
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::init(
                storage.clone(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
        });
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "p".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let workspace = cx.new(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            WorkspaceState::new(sender, collection.clone(), cx)
        });
        cx.run_until_parked();
        workspace.update(cx, |workspace, cx| workspace.create_api(None, "list".into(), cx));
        cx.run_until_parked();
        let id = workspace.read_with(cx, |workspace, _| workspace.tabs()[0].id.clone());
        let api = workspace.read_with(cx, |workspace, _| workspace.kept_api(&id).cloned().expect("kept"));
        api.update(cx, |api, cx| api.set_uri("https://a.test/orders".into(), cx));
        cx.run_until_parked();
        let stored = || {
            let (storage, collection, id) = (storage.clone(), collection.id.clone(), id.clone());
            // The store is in memory: its calls finish as they are made.
            futures::executor::block_on(async move {
                let data = storage.tree().load(collection).await.expect("load");
                data.apis
                    .into_iter()
                    .find(|api| api.id == id)
                    .map(|api| api.request)
                    .expect("there")
            })
        };
        // Typed in the window, then the window closed.
        let apart = |cx: &mut TestAppContext| {
            workspace.update(cx, |workspace, cx| workspace.part(&id, cx));
            let api = workspace.read_with(cx, |workspace, _| workspace.kept_api(&id).cloned().expect("kept"));
            let (built, kept) = (workspace.clone(), id.clone());
            let task = cx.update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                    cx.new(|cx| ApartView::new(built, kept, api, window, cx))
                })
            });
            cx.run_until_parked();
            let (handle, view) = futures::executor::block_on(task).expect("open");
            (handle, view)
        };
        let type_uri = |handle: AnyWindowHandle, view: &Entity<ApartView>, text: &str, cx: &mut TestAppContext| {
            let editor = view.read_with(cx, |view, _| view.editor.clone());
            handle
                .update(cx, |_, window, cx| {
                    editor.update(cx, |editor, cx| editor.type_uri(text, window, cx))
                })
                .expect("open");
        };

        let (handle, view) = apart(cx);
        type_uri(handle, &view, "https://a.test/typed", cx);
        drop(view);
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        cx.run_until_parked();
        assert_eq!(stored().uri, "https://a.test/typed", "what was typed went with it");

        // Typed again; meanwhile an import updates the API, which starts
        // its tab again and so closes the window.
        api.update(cx, |api, cx| api.set_uri("https://a.test/orders".into(), cx));
        cx.run_until_parked();
        let (handle, view) = apart(cx);
        type_uri(handle, &view, "https://a.test/stale", cx);
        drop(view);
        let bundle = cyberapi_core::import::parse(
            r#"{"info": {"name": "Shop"}, "item": [
                {"name": "list", "request": {"method": "GET", "url": "https://a.test/orders",
                    "header": [{"key": "X-New", "value": "1"}]}}
            ]}"#,
        )
        .expect("a collection");
        workspace.update(cx, |workspace, cx| workspace.import_again(None, bundle, true, cx));
        cx.run_until_parked();
        assert_eq!(windows(cx), 0, "started again, the window closed");
        let request = stored();
        assert_eq!(request.uri, "https://a.test/orders", "not written back");
        assert!(
            request.headers.iter().any(|header| header.key == "X-New"),
            "the import's request stays: {:?}",
            request.headers
        );
    }
}
