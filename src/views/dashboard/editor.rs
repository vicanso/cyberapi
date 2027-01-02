//! Project creation/editing form body (`F2.2` / `F2.3` / `B7` / `B10`).

use super::super::workspace::ProjectImportSource;
use crate::i18n;
use crate::states::{AppStore, DashboardState, ProjectSourceEdit, ServerStatus};
use crate::views::design;
use crate::views::pick::pick;
use cyberapi_core::Timestamp;
use cyberapi_core::directory::Team;
use cyberapi_core::model::{Collection, ImportSource};
use cyberapi_core::prefs::{DEFAULT_SOURCE_SYNC_MINUTES, SOURCE_SYNC_INTERVALS, WorkspacePrefs};
use cyberapi_core::{CollectionId, TeamId};
use cyberapi_store::{CollectionEdit, NewCollection};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div,
};
use rust_i18n::t;
use std::cell::RefCell;
use std::rc::Rc;

/// A labelled form row, with the reason it was refused under it.
fn field(label: String, input: impl IntoElement, error: Option<String>, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_1p5()
        .child(div().text_sm().font_medium().child(label))
        .child(input)
        .when_some(error, |this, error| {
            this.child(div().text_xs().text_color(cx.theme().danger).child(error))
        })
}

/// The browser/desktop choice of team for a new project.
fn team_field(team: &Rc<RefCell<Option<TeamId>>>, cx: &App) -> Option<AnyElement> {
    let store = AppStore::global(cx);
    let (teams, here) = if store.signs_in() {
        (store.state().read(cx).me()?.teams.clone(), None)
    } else {
        let server = store.server()?.read(cx);
        server.account()?;
        let ServerStatus::SignedIn(me) = server.status() else {
            return None;
        };
        (me.teams.clone(), Some(t!("dashboard.this_computer").to_string()))
    };
    let chosen = match &here {
        Some(_) => team.borrow().clone(),
        None => team
            .borrow()
            .clone()
            .or_else(|| teams.first().map(|first| first.id.clone())),
    };
    let name = |team: &Team| match team.personal {
        true => format!("{} · {}", team.name, t!("teams.personal")),
        false => team.name.clone(),
    };
    let label = teams
        .iter()
        .find(|candidate| Some(&candidate.id) == chosen.as_ref())
        .map(name)
        .or_else(|| here.clone())
        .unwrap_or_default();
    let options: Vec<(Option<TeamId>, String)> = here
        .map(|here| (None, here))
        .into_iter()
        .chain(teams.iter().map(|team| (Some(team.id.clone()), name(team))))
        .collect();
    let team = team.clone();
    Some(
        v_flex()
            .gap_1p5()
            .child(div().text_sm().font_medium().child(t!("dashboard.team").to_string()))
            .child(
                pick(
                    "collection-team",
                    label,
                    options,
                    Some(chosen),
                    false,
                    move |id, window, _| {
                        *team.borrow_mut() = id;
                        window.refresh();
                    },
                )
                .full_width(),
            )
            .into_any_element(),
    )
}

/// F2.2 / F2.3 / B7 / B10: form body for creating or editing a project,
/// including its optional OpenAPI / source URL and periodic auto-sync schedule.
pub(crate) struct ProjectEditorView {
    state: Entity<DashboardState>,
    existing: Option<Collection>,
    import: Option<ProjectImportSource>,
    pub(crate) name: Entity<InputState>,
    pub(crate) description: Entity<InputState>,
    name_missing: bool,
    team: Rc<RefCell<Option<TeamId>>>,
    pub(crate) source: Entity<InputState>,
    pub(crate) source_error: Option<String>,
    source_touched: bool,
    setting_default_source: bool,
    existing_source: Option<ImportSource>,
    initial_dir_source: Option<ImportSource>,
    existing_prefs: WorkspacePrefs,
    source_loaded: bool,
    server_statuses: Vec<cyberapi_store_bridge::SourceSyncStatus>,
    pub(crate) want_auto_sync: Option<bool>,
    pub(crate) want_sync_interval: Option<u32>,
    existing_public_docs: bool,
    want_public_docs: Option<bool>,
    public_loaded: bool,
    _subscriptions: Vec<Subscription>,
}

impl ProjectEditorView {
    pub(crate) fn new(
        state: Entity<DashboardState>,
        existing: Option<Collection>,
        import: Option<ProjectImportSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_name = match (&existing, &import) {
            (Some(collection), _) => collection.name.clone(),
            (None, Some(ProjectImportSource::Bundle(bundle))) => bundle.name.clone().unwrap_or_default(),
            (None, Some(ProjectImportSource::Dir(config))) => config.name.clone(),
            (None, None) => String::new(),
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("dashboard.name_placeholder").to_string())
                .default_value(default_name)
        });
        let default_description = match (&existing, &import) {
            (Some(collection), _) => collection.description.clone(),
            (None, Some(ProjectImportSource::Dir(config))) => config.description.clone(),
            _ => String::new(),
        };
        let description = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("common.optional").to_string())
                .default_value(default_description)
        });
        let initial_dir_source = import.as_ref().and_then(|source| match source {
            ProjectImportSource::Dir(config) => config.settings.source.clone(),
            ProjectImportSource::Bundle(_) => None,
        });
        let initial_source = import
            .as_ref()
            .and_then(|source| match source {
                ProjectImportSource::Bundle(bundle) => bundle.source.clone(),
                ProjectImportSource::Dir(config) => config.settings.source.as_ref().map(|source| source.url.clone()),
            })
            .unwrap_or_default();
        let existing_public_docs = match &import {
            Some(ProjectImportSource::Dir(config)) => config.settings.public_docs,
            _ => false,
        };
        let source = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.example.com/openapi.json")
                .default_value(initial_source)
        });

        let subscriptions = vec![
            cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && this.name_missing {
                    this.name_missing = false;
                    cx.notify();
                }
            }),
            cx.subscribe(&source, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && !this.setting_default_source {
                    this.source_touched = true;
                    this.source_error = None;
                    let typed = this.source.read(cx).value().trim().to_string();
                    let matches_existing = this.existing_source.as_ref().is_some_and(|s| s.url == typed);
                    if !matches_existing {
                        this.want_auto_sync = None;
                    }
                    cx.notify();
                }
            }),
        ];

        if let Some(collection) = &existing {
            Self::load_existing_source(&state, &collection.id, window, cx);
        }

        let source_loaded = existing.is_none();
        let public_loaded = existing.is_none();
        Self {
            state,
            existing,
            import,
            name,
            description,
            name_missing: false,
            team: Rc::default(),
            source,
            source_error: None,
            source_touched: false,
            setting_default_source: false,
            existing_source: None,
            initial_dir_source,
            existing_prefs: WorkspacePrefs::default(),
            source_loaded,
            server_statuses: Vec::new(),
            want_auto_sync: None,
            want_sync_interval: None,
            existing_public_docs,
            want_public_docs: None,
            public_loaded,
            _subscriptions: subscriptions,
        }
    }

    fn load_existing_source(
        state: &Entity<DashboardState>,
        collection_id: &CollectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fut = state.read(cx).load_project_source(collection_id);
        let status_task = state.read(cx).fetch_server_source_status(collection_id, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok((loaded_source, prefs, public_docs)) = cx.background_spawn(fut).await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.existing_source = loaded_source.clone();
                    this.existing_prefs = prefs;
                    this.existing_public_docs = public_docs;
                    this.public_loaded = true;
                    this.source_loaded = true;
                    if !this.source_touched
                        && let Some(url) = loaded_source.map(|s| s.url)
                    {
                        this.setting_default_source = true;
                        this.source.update(cx, |input, cx| input.set_value(url, window, cx));
                        this.setting_default_source = false;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let statuses = status_task.await;
            if !statuses.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    this.server_statuses = statuses;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn offers_public_docs(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        if let Some(collection) = &self.existing {
            return state.serves_docs(Some(&collection.id));
        }
        state.serves_docs(None) || self.team.borrow().is_some()
    }

    pub(crate) fn effective_sync(&self, url: &str, is_server: bool) -> (bool, u32) {
        let trimmed = url.trim();
        let (saved_sync, saved_interval) = if is_server {
            let source = self.existing_source.as_ref().or(self.initial_dir_source.as_ref());
            let matched = source.filter(|s| !trimmed.is_empty() && s.url.trim() == trimmed);
            let mins = matched.and_then(|s| s.auto_sync_minutes);
            (
                mins.is_some(),
                mins.map(cyberapi_core::prefs::clamp_source_sync_minutes)
                    .unwrap_or(DEFAULT_SOURCE_SYNC_MINUTES),
            )
        } else {
            let saved_sync = !trimmed.is_empty() && self.existing_prefs.auto_sync_sources.contains_key(trimmed);
            let saved_interval = self
                .existing_prefs
                .auto_sync_sources
                .get(trimmed)
                .copied()
                .map(cyberapi_core::prefs::clamp_source_sync_minutes)
                .unwrap_or(DEFAULT_SOURCE_SYNC_MINUTES);
            (saved_sync, saved_interval)
        };
        (
            self.want_auto_sync.unwrap_or(saved_sync),
            self.want_sync_interval.unwrap_or(saved_interval),
        )
    }

    pub(crate) fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let name_value = self.name.read(cx).value().trim().to_string();
        if name_value.is_empty() {
            self.name_missing = true;
            cx.notify();
            return false;
        }
        let description_value = self.description.read(cx).value().trim().to_string();
        let is_server = self.offers_public_docs(cx);
        let source_ready = self.source_loaded
            || self.source_touched
            || self.want_auto_sync.is_some()
            || self.want_sync_interval.is_some();
        if let Some(collection) = &self.existing
            && !source_ready
        {
            let id = collection.id.clone();
            self.state.update(cx, |state, cx| {
                state.update(
                    id,
                    CollectionEdit {
                        name: name_value,
                        description: description_value,
                    },
                    cx,
                );
            });
            return true;
        }
        let typed_source = self.source.read(cx).value().trim().to_string();
        let source_url = if typed_source.is_empty() {
            None
        } else {
            match super::super::workspace::address(&typed_source) {
                Some(url) => Some(url.to_string()),
                None => {
                    self.source_error = Some(t!("source.not_address").to_string());
                    cx.notify();
                    return false;
                }
            }
        };
        let (auto_sync, interval_minutes) = source_url
            .as_deref()
            .map(|url| self.effective_sync(url, is_server))
            .unwrap_or((false, DEFAULT_SOURCE_SYNC_MINUTES));
        let public_docs = if is_server && (self.public_loaded || self.want_public_docs.is_some()) {
            Some(self.want_public_docs.unwrap_or(self.existing_public_docs))
        } else {
            None
        };
        let source_edit = ProjectSourceEdit {
            url: source_url,
            auto_sync,
            interval_minutes,
            public_docs,
        };
        let existing = self.existing.clone();
        let import = self.import.clone();
        let owner = self.team.borrow().clone();
        self.state.update(cx, |state, cx| match existing {
            Some(collection) => state.update_with_source(
                collection.id,
                CollectionEdit {
                    name: name_value,
                    description: description_value,
                },
                Some(source_edit),
                cx,
            ),
            None => {
                let input = NewCollection {
                    name: name_value,
                    description: description_value,
                    owner,
                    id: None,
                };
                match import {
                    Some(ProjectImportSource::Bundle(bundle)) => {
                        state.create_with_source(input, Some(*bundle), Some(source_edit), cx);
                    }
                    Some(ProjectImportSource::Dir(config)) => {
                        state.create_from_dir(input, *config, Some(source_edit), cx);
                    }
                    None => state.create_with_source(input, None, Some(source_edit), cx),
                }
            }
        });
        true
    }

    fn render_auto_sync(
        &self,
        typed: &str,
        is_server: bool,
        auto_sync: bool,
        sync_interval: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let sync_label = if is_server {
            t!("source.server_auto_sync").to_string()
        } else {
            t!("source.auto_sync").to_string()
        };
        let status_el = if is_server && auto_sync {
            let now = Timestamp::from_zoned(&jiff::ZonedDateTime::now());
            self.server_statuses
                .iter()
                .find(|s| s.folder.is_none() && s.url.trim() == typed)
                .and_then(|s| {
                    crate::views::source_status::render_server_sync_status(
                        "project-editor-server-sync-status".into(),
                        s,
                        now,
                        cx,
                    )
                })
        } else {
            None
        };
        v_flex()
            .gap_1p5()
            .child(
                Checkbox::new("project-source-auto-sync")
                    .checked(auto_sync)
                    .label(sync_label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.want_auto_sync = Some(!auto_sync);
                        if this.want_sync_interval.is_none() {
                            this.want_sync_interval = Some(sync_interval);
                        }
                        cx.notify();
                    })),
            )
            .when(auto_sync, |col| {
                col.child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .pl_6()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t!("source.sync_interval").to_string()),
                        )
                        .children(SOURCE_SYNC_INTERVALS.into_iter().map(|mins| {
                            let chosen = sync_interval == mins;
                            let label = t!("source.interval_minutes", minutes = mins).to_string();
                            Button::new(("project-source-interval", mins as usize))
                                .when(chosen, |b| b.primary())
                                .when(!chosen, |b| b.outline())
                                .label(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.want_auto_sync = Some(true);
                                    this.want_sync_interval = Some(mins);
                                    cx.notify();
                                }))
                        })),
                )
                .when(is_server, |col| {
                    col.child(
                        div()
                            .pl_6()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("source.server_auto_sync_hint").to_string()),
                    )
                })
                .when_some(status_el, |col, el| col.child(div().pl_6().child(el)))
            })
            .into_any_element()
    }

    fn render_source_section(&self, is_server: bool, cx: &mut Context<Self>) -> AnyElement {
        let (warning, muted) = (cx.theme().warning, cx.theme().muted_foreground);
        let source_pending = self.existing.is_some() && !self.source_loaded;
        let typed = self.source.read(cx).value().trim().to_string();
        let valid_url = super::super::workspace::address(&typed);
        let local = valid_url.is_some_and(cyberapi_core::import::local_address);
        let (auto_sync, sync_interval) = valid_url
            .map(|url| self.effective_sync(url, is_server))
            .unwrap_or((false, DEFAULT_SOURCE_SYNC_MINUTES));
        v_flex()
            .gap_2()
            .child(field(
                t!("folder_settings.source_title").to_string(),
                design::form_input(Input::new(&self.source)).disabled(source_pending),
                self.source_error.clone(),
                cx,
            ))
            .when(source_pending, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("source.loading").to_string()),
                )
            })
            .when(local, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(warning)
                        .child(t!("source.local").to_string()),
                )
            })
            .when(valid_url.is_some() && !source_pending, |this| {
                this.child(self.render_auto_sync(&typed, is_server, auto_sync, sync_interval, cx))
            })
            .into_any_element()
    }
}

impl Render for ProjectEditorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let creating = self.existing.is_none();
        let holds = self.import.as_ref().map(|import| {
            let (apis, folders) = match import {
                ProjectImportSource::Bundle(bundle) => bundle.counts(),
                ProjectImportSource::Dir(config) => (config.apis.len(), config.folders.len()),
            };
            t!(
                "dashboard.import_holds",
                apis = i18n::counted("workspace.api", apis),
                folders = i18n::counted("import.folder", folders)
            )
            .to_string()
        });

        v_flex()
            .gap_4()
            .child(field(
                t!("common.name").to_string(),
                design::form_input(Input::new(&self.name)),
                self.name_missing.then(|| t!("errors.name_required").to_string()),
                cx,
            ))
            .child(field(
                t!("common.description").to_string(),
                design::form_input(Input::new(&self.description)),
                None,
                cx,
            ))
            .when_some(
                creating.then(|| team_field(&self.team, cx)).flatten(),
                |this, team_el| this.child(team_el),
            )
            .child(self.render_source_section(self.offers_public_docs(cx), cx))
            .when(self.offers_public_docs(cx), |this| {
                let public_docs = self.want_public_docs.unwrap_or(self.existing_public_docs);
                let editing = self.existing.is_some();
                let pending = editing && !self.public_loaded;
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(div().text_sm().font_medium().child(t!("docs.public_title").to_string()))
                        .child(
                            Checkbox::new("project-public-docs")
                                .checked(public_docs)
                                .disabled(pending)
                                .label(t!("docs.public_switch").to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.want_public_docs = Some(!public_docs);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t!("docs.public_hint").to_string()),
                        )
                        .when(pending, |column| {
                            column.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t!("docs.public_loading").to_string()),
                            )
                        })
                        .when(editing && !pending, |column| {
                            column.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t!("docs.public_after_sync").to_string()),
                            )
                        }),
                )
            })
            .when_some(holds, |this, holds| {
                this.child(div().text_sm().text_color(muted).child(holds))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::model::{ImportSource, ProjectSettings};
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::{AnyWindowHandle, TestAppContext, px, size};
    use std::sync::Arc;

    struct StaticSpecEngine(&'static [u8]);

    impl HttpEngine for StaticSpecEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            let body = self.0.to_vec();
            Box::pin(async move {
                Ok(cyberapi_core::response::Exchange {
                    status: 200,
                    body,
                    ..Default::default()
                })
            })
        }
    }

    struct ShowingEditor(Entity<ProjectEditorView>);

    impl Render for ShowingEditor {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    #[gpui_kit::test]
    async fn early_submit_before_source_loaded_keeps_existing_source(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let storage = store.storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Original".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let existing_source = ImportSource {
            url: "https://example.com/openapi.json".into(),
            folder: None,
            auto_sync_minutes: Some(15),
        };
        storage
            .tree()
            .set_project_settings(
                collection.id.clone(),
                ProjectSettings {
                    source: Some(existing_source.clone()),
                    ..Default::default()
                },
            )
            .await
            .expect("set settings");

        let engine: Arc<dyn HttpEngine> = Arc::new(StaticSpecEngine(br#"{"openapi":"3.0.3","paths":{}}"#));
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::for_test(storage.clone(), engine, cx);
        });
        let state = cx.new(|cx| DashboardState::new(storage.clone(), None, None, cx));
        cx.run_until_parked();

        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                let editor =
                    cx.new(|cx| ProjectEditorView::new(state.clone(), Some(collection.clone()), None, window, cx));
                view = Some(editor.clone());
                let showing = cx.new(|_| ShowingEditor(editor));
                Root::new(showing, window, cx)
            })
            .into();
        let editor = view.expect("built");

        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                assert!(!editor.source_loaded);
                editor.name.update(cx, |input, cx| {
                    input.set_value("Renamed", window, cx);
                });
                assert!(editor.submit(cx));
            });
        })
        .expect("window is open");
        cx.run_until_parked();

        let outline = storage.tree().outline(collection.id.clone()).await.expect("outline");
        assert_eq!(outline.outline.settings.source, Some(existing_source));
        let updated = storage.collections().get(collection.id).await.expect("get");
        assert_eq!(updated.name, "Renamed");
    }

    #[gpui_kit::test]
    async fn server_project_editor_submit_stores_auto_sync_in_import_source_not_prefs(cx: &mut TestAppContext) {
        let server = MemoryStore::new().storage();
        let engine: Arc<dyn HttpEngine> = Arc::new(StaticSpecEngine(br#"{"openapi":"3.0.3","paths":{}}"#));
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::for_test(server.clone(), engine, cx);
        });
        let state = cx.new(|cx| DashboardState::new(server.clone(), Some("alice".into()), None, cx));
        cx.run_until_parked();

        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                let editor = cx.new(|cx| ProjectEditorView::new(state.clone(), None, None, window, cx));
                view = Some(editor.clone());
                let showing = cx.new(|_| ShowingEditor(editor));
                Root::new(showing, window, cx)
            })
            .into();
        let editor = view.expect("built");
        cx.run_until_parked();

        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.name.update(cx, |input, cx| {
                    input.set_value("Server API", window, cx);
                });
                editor.source.update(cx, |input, cx| {
                    input.set_value("https://example.com/openapi.json", window, cx);
                });
                editor.want_auto_sync = Some(true);
                editor.want_sync_interval = Some(15);
                assert!(editor.submit(cx));
            });
        })
        .expect("window is open");
        cx.run_until_parked();

        let cols = state.read_with(cx, |s, _| s.collections().to_vec());
        assert_eq!(cols.len(), 1);
        let settings = server
            .tree()
            .outline(cols[0].id.clone())
            .await
            .expect("outline")
            .outline
            .settings;
        assert_eq!(
            settings.source,
            Some(ImportSource {
                url: "https://example.com/openapi.json".into(),
                folder: None,
                auto_sync_minutes: Some(15),
            })
        );
        let prefs = server.prefs().workspace(cols[0].id.clone()).await.unwrap_or_default();
        assert!(prefs.auto_sync_sources.is_empty());
    }
}
