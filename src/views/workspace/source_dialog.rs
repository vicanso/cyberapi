//! B7: syncing the project from the address it was imported from. What the
//! address holds is fetched again and what syncing would do is told first
//! — the APIs added, updated and left as they are, and the project's that
//! the source no longer has, which stay — then it is merged as importing
//! again does when it updates what the project has.
//!
//! Q-1: the address is project data, which any editor sets; it is fetched
//! when the reader asks, not as the dialog opens, and one on this machine
//! or a private network is pointed out first.

use super::import_dialog::address;
use crate::i18n;
use crate::states::{AppStore, WorkspaceState};
use crate::views::name_dialog::ok_button;
use cyberapi_core::import::merge::{self, Preview};
use cyberapi_core::import::{self, ImportBundle};
use cyberapi_core::prefs::{DEFAULT_SOURCE_SYNC_MINUTES, SOURCE_SYNC_INTERVALS};
use cyberapi_core::schema_docs::SchemaBreakingChange;
use cyberapi_core::{ItemId, Timestamp};
use cyberapi_store_bridge::SourceSyncStatus;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Task, WeakEntity, Window, div, rems,
};
use rust_i18n::t;

/// How many of the APIs the source no longer has are named.
const NAMED: usize = 8;

pub fn open_source_dialog(workspace: Entity<WorkspaceState>, window: &mut Window, cx: &mut App) {
    open_for(workspace, None, window, cx);
}

/// B9: syncing a single folder from its own bound source address.
pub fn open_folder_source_dialog(workspace: Entity<WorkspaceState>, folder: ItemId, window: &mut Window, cx: &mut App) {
    open_for(workspace, Some(folder), window, cx);
}

fn open_for(workspace: Entity<WorkspaceState>, folder: Option<ItemId>, window: &mut Window, cx: &mut App) {
    let title = match &folder {
        Some(id) => {
            let name = workspace
                .read(cx)
                .folder(id)
                .map(|found| found.name.clone())
                .unwrap_or_default();
            t!("source.folder_title", name = name).to_string()
        }
        None => t!("source.title").to_string(),
    };
    let view = cx.new(|cx| SourceView::new(workspace.downgrade(), folder, window, cx));
    let url = view.read(cx).url.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let sync = {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| view.update(cx, |view, cx| view.sync(window, cx))
        };
        crate::views::design::standard_dialog(dialog, cx)
            .title(title.clone())
            .w(rems(42.85).to_pixels(cx.theme().font_size))
            .child(crate::views::dialog_body(view.clone()))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                    .child(ok_button("source-sync", t!("source.sync").to_string(), sync)),
            )
            // Enter in the address fetches; it is not Sync.
            .on_ok(|_, _, _| false)
    });
    url.focus_handle(cx).focus(window, cx);
}

/// What the address held, and what syncing it would do.
struct Fetched {
    url: String,
    bundle: ImportBundle,
    preview: Preview,
    /// The first of the APIs the source no longer has, by name.
    missing: Vec<String>,
}

struct SourceView {
    workspace: WeakEntity<WorkspaceState>,
    /// B9: `Some` when syncing a folder's own source; `None` for the project's.
    folder: Option<ItemId>,
    server_project: bool,
    server_statuses: Vec<SourceSyncStatus>,
    url: Entity<InputState>,
    /// The source address currently stored on the project or folder.
    kept_url: Option<String>,
    /// B10: pending auto-fetch choice for a newly typed address before Save / Sync.
    want_auto_fetch: Option<bool>,
    /// B10: pending periodic auto-sync choice and interval (minutes) for a newly typed address before Save / Sync.
    want_auto_sync: Option<bool>,
    want_sync_interval: Option<u32>,
    /// The address being fetched, and the fetch: dropped, it stops.
    fetching: Option<(String, Task<()>)>,
    fetched: Option<Fetched>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl SourceView {
    fn new(
        workspace: WeakEntity<WorkspaceState>,
        folder: Option<ItemId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (kept, server_project, status_task) = workspace
            .upgrade()
            .map(|workspace| {
                let ws = workspace.read(cx);
                let kept = match &folder {
                    Some(id) => ws.folder_source(id).map(str::to_string),
                    None => ws.source().map(|source| source.url.clone()),
                };
                let server = ws.is_server_project();
                let task = server.then(|| ws.fetch_server_source_statuses(cx));
                (kept, server, task)
            })
            .unwrap_or((None, false, None));
        if let Some(task) = status_task {
            cx.spawn_in(window, async move |this, cx| {
                let statuses = task.await;
                if !statuses.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        this.server_statuses = statuses;
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.example.com/openapi.json")
                .default_value(kept.clone().unwrap_or_default())
        });
        let mut subscriptions = vec![
            cx.subscribe_in(&url, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => this.fetch(window, cx),
                    // What was fetched is told for its own address only, and
                    // a fetch of another stops (BUG-13).
                    InputEvent::Change => {
                        let typed = this.typed(cx);
                        this.want_auto_fetch = None;
                        this.want_auto_sync = None;
                        this.want_sync_interval = None;
                        if this.fetched.as_ref().is_some_and(|fetched| fetched.url != typed) {
                            this.fetched = None;
                        }
                        if this.fetching.as_ref().is_some_and(|(url, _)| *url != typed) {
                            this.fetching = None;
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            }),
        ];
        if let Some(ws) = workspace.upgrade() {
            subscriptions.push(cx.observe(&ws, |_, _, cx| cx.notify()));
        }
        Self {
            workspace,
            folder,
            server_project,
            server_statuses: Vec::new(),
            url,
            kept_url: kept,
            want_auto_fetch: None,
            want_auto_sync: None,
            want_sync_interval: None,
            fetching: None,
            fetched: None,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.url.read(cx).value().trim().to_string()
    }

    /// What the address holds, and what syncing it would do, worked out
    /// off the main thread.
    fn fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        let Some(url) = address(&typed).map(str::to_string) else {
            self.error = Some(t!("source.not_address").to_string());
            self.fetched = None;
            cx.notify();
            return;
        };
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let (tree, own_folder, project_folder) = {
            let workspace = workspace.read(cx);
            (
                workspace.tree_data().clone(),
                self.folder.clone(),
                workspace.source_folder(),
            )
        };
        let fetched = AppStore::global(cx).fetch_text(url.clone(), cx);
        self.error = None;
        self.fetched = None;
        let (fetching, typed_url) = (url.clone(), url.clone());
        let task = cx.spawn_in(window, async move |this, cx| {
            let worked = match fetched.await {
                Ok(text) => {
                    cx.background_spawn(async move {
                        let bundle = import::parse(&text).map_err(|failure| {
                            t!("import.unreadable", why = i18n::import_error(&failure)).to_string()
                        })?;
                        let preview = match &own_folder {
                            Some(folder) => {
                                merge::preview_folder_with_schemas(&tree, folder, &bundle.items, &bundle.schemas)
                            }
                            None => merge::preview_with_schemas(
                                &tree,
                                project_folder.as_ref(),
                                &bundle.items,
                                &bundle.schemas,
                            ),
                        };
                        let missing = preview
                            .missing
                            .iter()
                            .take(NAMED)
                            .filter_map(|id| tree.apis.iter().find(|api| &api.id == id))
                            .map(|api| api.name.clone())
                            .collect();
                        Ok(Fetched {
                            url,
                            bundle,
                            preview,
                            missing,
                        })
                    })
                    .await
                }
                Err(why) => Err(t!("import.fetch_failed", why = why).to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.fetching = None;
                // Another address typed meanwhile: this one's is not its.
                if address(&this.typed(cx)) != Some(fetching.as_str()) {
                    return cx.notify();
                }
                match worked {
                    Ok(fetched) => {
                        if let Some(workspace) = this.workspace.upgrade() {
                            let (url, bundle) = (fetched.url.clone(), fetched.bundle.clone());
                            workspace.update(cx, |workspace, cx| workspace.cache_source(url, bundle, cx));
                        }
                        this.fetched = Some(fetched);
                    }
                    Err(why) => this.error = Some(why),
                }
                cx.notify();
            });
        });
        self.fetching = Some((typed_url, task));
        cx.notify();
    }

    /// Syncs what was fetched, and closes; fetches first when nothing for
    /// this address was.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(fetched) = self.fetched.take() else {
            if self.fetching.is_none() {
                self.fetch(window, cx);
            }
            return false;
        };
        self.kept_url = Some(fetched.url.clone());
        let auto_fetch = self.want_auto_fetch.take();
        let auto_sync = self.want_auto_sync.take();
        let want_interval = self.want_sync_interval.take();
        if let Some(workspace) = self.workspace.upgrade() {
            let folder = self.folder.clone();
            let synced_url = fetched.url.clone();
            let sync_interval =
                want_interval.unwrap_or_else(|| workspace.read(cx).source_auto_sync(folder.as_ref(), &synced_url).1);
            workspace.update(cx, |workspace, cx| {
                match &folder {
                    Some(folder) => workspace.sync_folder_source(folder.clone(), fetched.url, fetched.bundle, cx),
                    None => workspace.sync_from_source(fetched.url, fetched.bundle, cx),
                }
                if let Some(enabled) = auto_fetch {
                    workspace.set_auto_fetch_source(synced_url.clone(), enabled, cx);
                }
                if let Some(enabled) = auto_sync {
                    workspace.set_source_auto_sync(folder, synced_url, enabled, sync_interval, true, cx);
                }
            });
        }
        true
    }

    fn save_only(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        let Some(url) = address(&typed).map(str::to_string) else {
            self.error = Some(t!("source.not_address").to_string());
            cx.notify();
            return;
        };
        self.kept_url = Some(url.clone());
        let auto_fetch = self.want_auto_fetch.take();
        let auto_sync = self.want_auto_sync.take();
        let want_interval = self.want_sync_interval.take();
        if let Some(workspace) = self.workspace.upgrade() {
            let folder = self.folder.clone();
            let sync_interval =
                want_interval.unwrap_or_else(|| workspace.read(cx).source_auto_sync(folder.as_ref(), &url).1);
            workspace.update(cx, |workspace, cx| {
                match &folder {
                    Some(folder) => workspace.set_folder_source(folder.clone(), Some(url.clone()), cx),
                    None => workspace.set_source_url(url.clone(), cx),
                }
                if let Some(enabled) = auto_fetch {
                    workspace.set_auto_fetch_source(url.clone(), enabled, cx);
                }
                if let Some(enabled) = auto_sync {
                    workspace.set_source_auto_sync(folder, url, enabled, sync_interval, false, cx);
                }
            });
        }
        window.close_dialog(cx);
    }

    fn forget(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(workspace) = self.workspace.upgrade() {
            let folder = self.folder.clone();
            workspace.update(cx, |workspace, cx| match folder {
                Some(folder) => workspace.forget_folder_source(folder, cx),
                None => workspace.forget_source(cx),
            });
        }
        window.close_dialog(cx);
    }
}

/// What syncing would do, said in lines.
fn told(fetched: &Fetched) -> Vec<String> {
    let preview = &fetched.preview;
    let (apis, folders) = preview.added;
    let mut lines = Vec::new();
    if apis == 0 && folders == 0 && preview.updated == 0 {
        lines.push(t!("source.up_to_date").to_string());
    } else {
        lines.push(
            t!(
                "source.would",
                added = i18n::counted("workspace.api", apis),
                folders = i18n::counted("import.folder", folders),
                updated = i18n::counted("workspace.api", preview.updated)
            )
            .to_string(),
        );
    }
    if preview.same > 0 {
        lines.push(t!("source.same", apis = i18n::counted("workspace.api", preview.same)).to_string());
    }
    if !preview.missing.is_empty() {
        let mut names = fetched.missing.join(t!("source.name_separator").as_ref());
        if preview.missing.len() > fetched.missing.len() {
            names += &t!("source.and_more");
        }
        lines.push(
            t!(
                "source.missing",
                apis = i18n::counted("workspace.api", preview.missing.len()),
                names = names
            )
            .to_string(),
        );
    }
    lines
}

/// B11: breaking schema changes detected in the preview, formatted as lines.
fn breaking_lines(fetched: &Fetched) -> Vec<String> {
    let breaking = &fetched.preview.breaking;
    if breaking.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::with_capacity(breaking.len().min(NAMED) + 2);
    lines.push(t!("source.breaking_title", count = breaking.len()).to_string());
    for item in breaking.iter().take(NAMED) {
        let side = if item.is_request {
            t!("source.side_request")
        } else {
            t!("source.side_response")
        };
        let line = match &item.change {
            SchemaBreakingChange::RemovedField { path } => t!(
                "source.breaking_removed",
                method = item.method.as_str(),
                name = item.name,
                side = side,
                path = path
            )
            .to_string(),
            SchemaBreakingChange::TypeChanged { path, from, to } => t!(
                "source.breaking_type",
                method = item.method.as_str(),
                name = item.name,
                side = side,
                path = path,
                from = from,
                to = to
            )
            .to_string(),
            SchemaBreakingChange::AddedRequired { path } => t!(
                "source.breaking_required",
                method = item.method.as_str(),
                name = item.name,
                side = side,
                path = path
            )
            .to_string(),
        };
        lines.push(format!("• {line}"));
    }
    if breaking.len() > NAMED {
        lines.push(format!("… (+{})", breaking.len() - NAMED));
    }
    lines
}

impl Render for SourceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let (danger, warning) = (cx.theme().danger, cx.theme().warning);
        let typed = self.typed(cx);
        let valid_url = address(&typed);
        let local = valid_url.is_some_and(import::local_address);
        let idle = self.fetching.is_none() && self.fetched.is_none() && self.error.is_none();
        let can_save_only = valid_url.is_some_and(|url| Some(url) != self.kept_url.as_deref());
        let (editable, auto_sync_on, sync_interval, auto_fetch_on, cached_updates) = self
            .workspace
            .upgrade()
            .map(|workspace| {
                let workspace = workspace.read(cx);
                let editable = workspace.editable();
                let (sync_on, interval, fetch_on) = match valid_url {
                    Some(url) if Some(url) == self.kept_url.as_deref() => {
                        let (sync_on, interval) = workspace.source_auto_sync(self.folder.as_ref(), url);
                        (sync_on, interval, workspace.auto_fetches_source(url))
                    }
                    Some(url) => {
                        let (default_sync, default_interval) = if self.server_project {
                            (false, DEFAULT_SOURCE_SYNC_MINUTES)
                        } else {
                            workspace.source_auto_sync(self.folder.as_ref(), url)
                        };
                        (
                            self.want_auto_sync.unwrap_or(default_sync),
                            self.want_sync_interval.unwrap_or(default_interval),
                            self.want_auto_fetch
                                .unwrap_or_else(|| workspace.auto_fetches_source(url)),
                        )
                    }
                    None => (false, DEFAULT_SOURCE_SYNC_MINUTES, false),
                };
                let updates = (Some(typed.as_str()) == self.kept_url.as_deref())
                    .then(|| workspace.source_updates(self.folder.as_ref()))
                    .flatten();
                (editable, sync_on, interval, fetch_on, updates)
            })
            .unwrap_or((false, false, DEFAULT_SOURCE_SYNC_MINUTES, false, None));
        let about = if self.folder.is_some() {
            t!("source.folder_about").to_string()
        } else {
            t!("source.about").to_string()
        };
        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(muted).child(about))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.url).small()))
                    .child(
                        Button::new("source-fetch")
                            .outline()
                            .small()
                            .loading(self.fetching.is_some())
                            .label(t!("import.fetch").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.fetch(window, cx))),
                    ),
            )
            .when_some(valid_url.map(str::to_string), |this, url| {
                let url_for_sync = url.clone();
                let url_for_fetch = url.clone();
                let server_project = self.server_project;
                let sync_label = if server_project {
                    t!("source.server_auto_sync").to_string()
                } else {
                    t!("source.auto_sync").to_string()
                };
                let status_el = if server_project && auto_sync_on {
                    let now = Timestamp::from_zoned(&jiff::ZonedDateTime::now());
                    self.server_statuses
                        .iter()
                        .find(|s| s.folder == self.folder && s.url.trim() == url)
                        .and_then(|s| {
                            crate::views::source_status::render_server_sync_status(
                                "source-dialog-server-sync-status".into(),
                                s,
                                now,
                                cx,
                            )
                        })
                } else {
                    None
                };
                this.child(
                    v_flex()
                        .gap_1p5()
                        .when(editable, |col| {
                            col.child(
                                Checkbox::new("source-auto-sync")
                                    .checked(auto_sync_on)
                                    .label(sync_label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = !auto_sync_on;
                                        let preview_open = this.fetched.is_some();
                                        if Some(url_for_sync.as_str()) == this.kept_url.as_deref() {
                                            let folder = this.folder.clone();
                                            if let Some(workspace) = this.workspace.upgrade() {
                                                workspace.update(cx, |workspace, cx| {
                                                    workspace.set_source_auto_sync(
                                                        folder,
                                                        url_for_sync.clone(),
                                                        next,
                                                        sync_interval,
                                                        preview_open,
                                                        cx,
                                                    );
                                                });
                                            }
                                        } else {
                                            this.want_auto_sync = Some(next);
                                            if next {
                                                this.want_auto_fetch = Some(false);
                                            }
                                            if this.want_sync_interval.is_none() {
                                                this.want_sync_interval = Some(sync_interval);
                                            }
                                            cx.notify();
                                        }
                                    })),
                            )
                            .when(auto_sync_on, |col| {
                                col.child(
                                    h_flex()
                                        .flex_wrap()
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
                                            let url = url.clone();
                                            let chosen = sync_interval == mins;
                                            let label = t!("source.interval_minutes", minutes = mins).to_string();
                                            Button::new(("source-interval", mins as usize))
                                                .small()
                                                .when(chosen, |b| b.primary())
                                                .when(!chosen, |b| b.outline())
                                                .label(label)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let preview_open = this.fetched.is_some();
                                                    if Some(url.as_str()) == this.kept_url.as_deref() {
                                                        let folder = this.folder.clone();
                                                        if let Some(workspace) = this.workspace.upgrade() {
                                                            workspace.update(cx, |workspace, cx| {
                                                                workspace.set_source_auto_sync(
                                                                    folder,
                                                                    url.clone(),
                                                                    true,
                                                                    mins,
                                                                    preview_open,
                                                                    cx,
                                                                );
                                                            });
                                                        }
                                                    } else {
                                                        this.want_auto_sync = Some(true);
                                                        this.want_auto_fetch = Some(false);
                                                        this.want_sync_interval = Some(mins);
                                                        cx.notify();
                                                    }
                                                }))
                                        })),
                                )
                                .when(server_project, |col| {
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
                        })
                        .when(!auto_sync_on, |col| {
                            col.child(
                                Checkbox::new("source-auto-fetch")
                                    .checked(auto_fetch_on)
                                    .label(t!("source.auto_fetch").to_string())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = !auto_fetch_on;
                                        if Some(url_for_fetch.as_str()) == this.kept_url.as_deref() {
                                            if let Some(workspace) = this.workspace.upgrade() {
                                                workspace.update(cx, |workspace, cx| {
                                                    workspace.set_auto_fetch_source(url_for_fetch.clone(), next, cx);
                                                });
                                            }
                                        } else {
                                            this.want_auto_fetch = Some(next);
                                            if next {
                                                this.want_auto_sync = Some(false);
                                            }
                                            cx.notify();
                                        }
                                    })),
                            )
                        }),
                )
            })
            .when(local, |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(warning)
                        .child(t!("source.local").to_string()),
                )
            })
            .when_some(cached_updates.filter(|_| idle), |this, (added, updated)| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(warning)
                        .child(t!("source.cached_updates", added = added, updated = updated).to_string()),
                )
            })
            .when(idle && address(&typed).is_some() && cached_updates.is_none(), |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(t!("source.fetch_first").to_string()),
                )
            })
            .when_some(self.error.clone(), |this, why| {
                this.child(div().text_sm().text_color(danger).child(why))
            })
            .when_some(self.fetched.as_ref(), |this, fetched| {
                let breaking = breaking_lines(fetched);
                let lost = fetched.bundle.lost.len();
                this.child(
                    v_flex()
                        .gap_1()
                        .text_sm()
                        .children(told(fetched).into_iter().map(|line| div().child(line)))
                        .when(lost > 0, |col| {
                            col.child(
                                div().text_xs().text_color(warning).child(
                                    t!("import.lost_preview", items = i18n::counted("import.report_item", lost))
                                        .to_string(),
                                ),
                            )
                        })
                        .when(!breaking.is_empty(), |col| {
                            col.child(
                                v_flex()
                                    .pt_1()
                                    .gap_0p5()
                                    .text_color(warning)
                                    .children(breaking.into_iter().map(|line| div().child(line))),
                            )
                        }),
                )
            })
            .when(self.kept_url.is_some() || can_save_only, |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .when(can_save_only, |this| {
                            this.child(
                                Button::new("source-save-only")
                                    .ghost()
                                    .small()
                                    .label(t!("source.save_only").to_string())
                                    .on_click(cx.listener(|this, _, window, cx| this.save_only(window, cx))),
                            )
                        })
                        .when(self.kept_url.is_some(), |this| {
                            this.child(
                                Button::new("source-forget")
                                    .ghost()
                                    .small()
                                    .label(t!("source.forget").to_string())
                                    .on_click(cx.listener(|this, _, window, cx| this.forget(window, cx))),
                            )
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Extras, SignOut};
    use cyberapi_core::model::{ImportSource, ProjectSettings};
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::{AnyWindowHandle, TestAppContext, px, size};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts what it is asked to send, and answers nothing it can read.
    struct Counting(Arc<AtomicUsize>);

    impl HttpEngine for Counting {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            self.0.fetch_add(1, Ordering::Relaxed);
            Box::pin(async {
                Ok(cyberapi_core::response::Exchange {
                    status: 200,
                    body: b"{}".to_vec(),
                    ..Default::default()
                })
            })
        }
    }

    /// What the dialog shows.
    struct Showing(Entity<SourceView>);

    impl Render for Showing {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    /// Q-1: the source a project keeps is not fetched as the dialog opens,
    /// only once the reader asks; one on a private network is pointed out.
    #[gpui_kit::test]
    async fn the_source_is_fetched_when_asked(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let storage = store.storage();
        let collection = pollster::block_on(storage.collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let source = ImportSource {
            url: "http://10.0.0.5/openapi.json".into(),
            folder: None,
            auto_sync_minutes: None,
        };
        pollster::block_on(storage.tree().set_project_settings(
            collection.id.clone(),
            ProjectSettings {
                source: Some(source),
                ..Default::default()
            },
        ))
        .expect("a source");
        let sent = Arc::new(AtomicUsize::new(0));
        let sign_out: SignOut = Arc::new(|| Box::pin(async {}));
        let engine = Arc::new(Counting(sent.clone()));
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::init(
                storage,
                engine,
                AppPrefs::default(),
                Extras {
                    sign_out: Some(sign_out),
                    ..Extras::default()
                },
                cx,
            );
        });
        let workspace = cx.new(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            WorkspaceState::new(sender, collection, cx)
        });
        cx.run_until_parked();
        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                let source = cx.new(|cx| SourceView::new(workspace.downgrade(), None, window, cx));
                view = Some(source.clone());
                let showing = cx.new(|_| Showing(source));
                Root::new(showing, window, cx)
            })
            .into();
        let view = view.expect("built");
        cx.run_until_parked();
        assert_eq!(sent.load(Ordering::Relaxed), 0, "not fetched as it opens");
        let typed = cx.read(|cx| view.read(cx).typed(cx));
        assert_eq!(typed, "http://10.0.0.5/openapi.json", "its address, shown");
        assert!(import::local_address(&typed), "pointed out");

        cx.update_window(window, |_, window, cx| {
            view.update(cx, |view, cx| view.fetch(window, cx))
        })
        .expect("the window is open");
        cx.run_until_parked();
        assert_eq!(sent.load(Ordering::Relaxed), 1, "fetched once asked");

        // Typing a new URL, choosing periodic auto-sync + 30m interval, and
        // saving address only stores both the URL and the schedule.
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.url.update(cx, |url, cx| {
                    url.set_value("https://api.example.com/v2/openapi.json", window, cx);
                });
                view.want_auto_sync = Some(true);
                view.want_sync_interval = Some(30);
                view.save_only(window, cx);
            });
        })
        .expect("the window is open");
        cx.run_until_parked();
        workspace.read_with(cx, |ws, _| {
            assert_eq!(
                ws.source().map(|s| s.url.as_str()),
                Some("https://api.example.com/v2/openapi.json")
            );
            assert!(ws.auto_syncs_source("https://api.example.com/v2/openapi.json"));
            assert_eq!(ws.source_sync_interval("https://api.example.com/v2/openapi.json"), 30);
        });
    }
}
