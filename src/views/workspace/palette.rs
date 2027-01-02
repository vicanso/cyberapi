//! F2 / F8: the command palette, ⌘/Ctrl-K — one field to find an API in
//! any project (by name, path, folder or method, pinyin too), open a
//! project, switch the environment or run a command. ↑ and ↓ move, Enter
//! picks, Esc closes.

use super::recent_dialog::open_recent_dialog;
use super::run_dialog::open_run_dialog;
use super::{method_color, method_label, new_item, open_import_dialog};
use crate::states::{AppStore, FoundApi, PaletteState, WorkspaceState, found_in};
use crate::views::{open_cookies_dialog, open_settings, open_shortcuts_dialog, open_variables_dialog};
use cyberapi_core::EnvironmentId;
use cyberapi_core::model::{Collection, VariableCategory};
use cyberapi_core::search::matches_text_or_pinyin;
use cyberapi_core::tree::ItemKind;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::base::{InteractiveElementExt as _, ScrollBounce};
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    WeakEntity, Window, div, px, rems,
};
use rust_i18n::t;
use std::rc::Rc;

/// The most a search shows.
const SHOWN: usize = 60;

gpui_kit::actions!(palette, [OpenPalette]);

/// The main window's root, where the palette's key is heard on every page.
pub const ROOT_CONTEXT: &str = "CyberApi";

/// ⌘/Ctrl-K, on every page of the main window.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([crate::views::secondary_binding(
        cx,
        "secondary-k",
        OpenPalette,
        Some(ROOT_CONTEXT),
    )]);
}

/// The same with Cmd, for a page in a Mac's browser.
pub fn bind_mac_page_keys(cx: &mut App) {
    cx.bind_keys([gpui_kit::KeyBinding::new("cmd-k", OpenPalette, Some(ROOT_CONTEXT))]);
}

/// What a command does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    NewApi,
    NewFolder,
    NewScratch,
    Import,
    ImportFromGitMirror,
    SyncSource,
    CopyApiMarkdown,
    CopyProjectMarkdown,
    Run,
    RunRecords,
    Monitors,
    NotificationChannels,
    Reviews,
    SubmitReview,
    LoadTest,
    Recent,
    GlobalHistory,
    Variables,
    Schemas,
    ToggleSidebar,
    ToggleSplitDirection,
    Projects,
    Settings,
    Cookies,
    Shortcuts,
}

impl Command {
    fn label(self) -> String {
        match self {
            Self::NewApi => t!("workspace.new_api"),
            Self::NewFolder => t!("workspace.new_folder"),
            Self::NewScratch => t!("workspace.new_scratch"),
            Self::Import => t!("import.title"),
            Self::ImportFromGitMirror => t!("import.from_mirror"),
            Self::SyncSource => t!("source.open"),
            Self::CopyApiMarkdown => t!("docs.copy_markdown"),
            Self::CopyProjectMarkdown => t!("docs.copy_project_markdown"),
            Self::Run => t!("run.project"),
            Self::RunRecords => t!("run_records.open"),
            Self::Monitors => t!("monitors.open"),
            Self::NotificationChannels => t!("palette.notification_channels"),
            Self::Reviews => t!("reviews.menu"),
            Self::SubmitReview => t!("reviews.submit_menu"),
            Self::LoadTest => t!("load.menu"),
            Self::Recent => t!("recent.open"),
            Self::GlobalHistory => t!("global_history.open"),
            Self::Variables => t!("palette.variables"),
            Self::Schemas => t!("schemas.menu"),
            Self::ToggleSidebar => t!("palette.toggle_sidebar"),
            Self::ToggleSplitDirection => t!("palette.toggle_split"),
            Self::Projects => t!("palette.projects"),
            Self::Settings => t!("palette.settings"),
            Self::Cookies => t!("palette.cookies"),
            Self::Shortcuts => t!("palette.shortcuts"),
        }
        .to_string()
    }

    fn icon(self) -> Icons {
        match self {
            Self::NewApi => Icons::FilePlus,
            Self::NewFolder => Icons::FolderPlus,
            Self::NewScratch => Icons::FilePlus,
            Self::Import => Icons::Import,
            Self::ImportFromGitMirror => Icons::Import,
            Self::SyncSource => Icons::RefreshCw,
            Self::CopyApiMarkdown | Self::CopyProjectMarkdown => Icons::BookOpen,
            Self::Run => Icons::Play,
            Self::RunRecords => Icons::ListTree,
            Self::Monitors => Icons::Monitor,
            Self::NotificationChannels => Icons::Send,
            Self::Reviews => Icons::GitPullRequest,
            Self::SubmitReview => Icons::GitPullRequestCreate,
            Self::LoadTest => Icons::Gauge,
            Self::Recent => Icons::Clock,
            Self::GlobalHistory => Icons::Clock,
            Self::Variables => Icons::Globe,
            Self::Schemas => Icons::FileCode,
            Self::ToggleSidebar => Icons::PanelLeft,
            Self::ToggleSplitDirection => Icons::Columns2,
            Self::Projects => Icons::FolderOpen,
            Self::Settings => Icons::Settings,
            Self::Cookies => Icons::Cookie,
            Self::Shortcuts => Icons::Keyboard,
        }
    }
}

/// A line the palette offers.
#[derive(Clone)]
enum Item {
    Api(FoundApi),
    Environment(Option<EnvironmentId>, String),
    Command(Command),
    Project(Collection),
}

/// Opens the palette over the page; `workspace` is the open project's.
pub fn open_palette(workspace: Option<Entity<WorkspaceState>>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| PaletteView::new(workspace, window, cx));
    let input = view.read(cx).input.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        crate::views::design::instant_dialog(dialog, cx)
            .w(crate::views::design::modal_width(45.5, 520., 820., window, cx))
            .close_button(false)
            .on_ok(|_, _, _| false)
            .child(crate::views::dialog_body(view.clone()))
    });
    input.focus_handle(cx).focus(window, cx);
}

struct PaletteView {
    workspace: Option<WeakEntity<WorkspaceState>>,
    /// The open project's id, to tell its APIs from the others'.
    open: Option<Collection>,
    index: Entity<PaletteState>,
    input: Entity<InputState>,
    /// What the search finds, in the order shown: worked out when the
    /// search or what it searches changes, not in every frame (PERF-11).
    items: Rc<[Item]>,
    chosen: usize,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl PaletteView {
    fn new(workspace: Option<Entity<WorkspaceState>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Read where the tree is, not copied.
        let open = workspace.as_ref().map(|workspace| {
            let workspace = workspace.read(cx);
            let collection = workspace.collection().clone();
            let apis = found_in(&collection, workspace.tree_data());
            (collection, apis)
        });
        let collection = open.as_ref().map(|(collection, _)| collection.clone());
        let index = cx.new(|cx| PaletteState::new(open, cx));
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("palette.placeholder").to_string()));
        let subscriptions = vec![
            cx.observe(&index, |this, _, cx| {
                this.find(cx);
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    // The other projects' APIs show only for a search.
                    if !this.input.read(cx).value().trim().is_empty() {
                        this.index.update(cx, |index, cx| index.read_others(cx));
                    }
                    this.find(cx);
                    this.chosen = 0;
                    this.scroll.scroll_to_item(0);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.pick(this.chosen, window, cx),
                _ => {}
            }),
        ];
        let mut view = Self {
            workspace: workspace.map(|workspace| workspace.downgrade()),
            open: collection,
            index,
            input,
            items: Rc::from([]),
            chosen: 0,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        view.find(cx);
        view
    }

    fn find(&mut self, cx: &App) {
        self.items = self.items(cx).into();
    }

    fn commands(&self, cx: &App) -> Vec<Command> {
        let mut commands = Vec::new();
        if let Some(workspace) = self.workspace.as_ref().and_then(WeakEntity::upgrade) {
            commands.extend([
                Command::NewApi,
                Command::NewFolder,
                Command::NewScratch,
                Command::Import,
            ]);
            if workspace.read(cx).can_import_from_git_mirror() {
                commands.push(Command::ImportFromGitMirror);
            }
            // B7: an editor's, as importing is.
            if workspace.read(cx).editable() {
                commands.push(Command::SyncSource);
            }
            if crate::this_build::load_tests() && workspace.read(cx).opened().is_some() {
                commands.push(Command::LoadTest);
            }
            if workspace.read(cx).opened().is_some() {
                commands.push(Command::CopyApiMarkdown);
            }
            commands.push(Command::CopyProjectMarkdown);
            commands.extend([Command::Run, Command::RunRecords]);
            if workspace.read(cx).keeps_monitors(cx) {
                commands.extend([Command::Monitors, Command::NotificationChannels]);
            }
            if workspace.read(cx).supports_reviews(cx) {
                commands.push(Command::Reviews);
                if workspace.read(cx).editable() && workspace.read(cx).unsynced() {
                    commands.push(Command::SubmitReview);
                }
            }
            commands.extend([
                Command::Recent,
                Command::Variables,
                Command::Schemas,
                Command::ToggleSidebar,
                Command::ToggleSplitDirection,
                Command::Projects,
            ]);
        }
        commands.extend([
            Command::GlobalHistory,
            Command::Settings,
            Command::Cookies,
            Command::Shortcuts,
        ]);
        commands
    }

    /// What the search finds, in the order shown.
    fn items(&self, cx: &App) -> Vec<Item> {
        let query = self.input.read(cx).value().trim().to_string();
        let found = |text: &str| query.is_empty() || matches_text_or_pinyin(text, &query);
        let index = self.index.read(cx);
        let open_id = self.open.as_ref().map(|collection| &collection.id);
        let (own, others): (Vec<&FoundApi>, Vec<&FoundApi>) =
            index.apis().iter().partition(|api| Some(&api.collection.id) == open_id);
        let mut items: Vec<Item> = Vec::new();
        let own_shown = if query.is_empty() { 12 } else { SHOWN };
        items.extend(
            own.into_iter()
                .filter(|api| api.matches(&query, false))
                .take(own_shown)
                .cloned()
                .map(Item::Api),
        );
        if let Some(workspace) = self.workspace.as_ref().and_then(WeakEntity::upgrade) {
            let workspace = workspace.read(cx);
            let none = t!("environments.none").to_string();
            let mut environments = vec![(None, none)];
            environments.extend(
                workspace
                    .named_environments()
                    .iter()
                    .map(|environment| (Some(environment.id.clone()), environment.name.clone())),
            );
            if environments.len() > 1 {
                items.extend(
                    environments
                        .into_iter()
                        .filter(|(_, name)| found(&format!("{} {name}", t!("palette.environment"))))
                        .map(|(id, name)| Item::Environment(id, name)),
                );
            }
        }
        items.extend(
            self.commands(cx)
                .into_iter()
                .filter(|command| found(&command.label()))
                .map(Item::Command),
        );
        items.extend(
            index
                .projects()
                .iter()
                .filter(|project| Some(&project.id) != open_id && found(&project.name))
                .cloned()
                .map(Item::Project),
        );
        if !query.is_empty() {
            items.extend(
                others
                    .into_iter()
                    .filter(|api| api.matches(&query, true))
                    .cloned()
                    .map(Item::Api),
            );
        }
        items.truncate(SHOWN);
        items
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.items.len();
        if count == 0 {
            return;
        }
        self.chosen = (self.chosen as isize + by).rem_euclid(count as isize) as usize;
        self.scroll.scroll_to_item(self.chosen);
        cx.notify();
    }

    fn pick(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.items.get(at).cloned() else {
            return;
        };
        window.close_dialog(cx);
        let workspace = self.workspace.clone();
        let state = workspace.as_ref().and_then(WeakEntity::upgrade);
        let app = AppStore::global(cx).state().clone();
        match item {
            Item::Api(found) => match &state {
                Some(state) if Some(&found.collection.id) == self.open.as_ref().map(|open| &open.id) => {
                    state.update(cx, |state, cx| state.select(&found.api, cx));
                }
                _ => app.update(cx, |app, cx| app.open_at(found.collection, found.api, cx)),
            },
            Item::Project(collection) => app.update(cx, |app, cx| app.open_collection(collection, cx)),
            Item::Environment(id, _) => {
                if let Some(state) = state {
                    state.update(cx, |state, cx| state.set_environment(id, cx));
                }
            }
            Item::Command(command) => match (command, workspace, state) {
                (Command::NewApi, Some(weak), _) => new_item(&weak, None, ItemKind::Api, window, cx),
                (Command::NewFolder, Some(weak), _) => new_item(&weak, None, ItemKind::Folder, window, cx),
                (Command::NewScratch, Some(weak), _) => {
                    let _ = weak.update(cx, |state, cx| {
                        state.new_scratch(t!("workspace.scratch_name").into(), cx)
                    });
                }
                (Command::Import, Some(weak), _) => open_import_dialog(weak, None, window, cx),
                (Command::ImportFromGitMirror, Some(weak), _) => {
                    super::mirror_import_dialog::open_mirror_import_dialog(weak, window, cx)
                }
                (Command::SyncSource, _, Some(state)) => super::source_dialog::open_source_dialog(state, window, cx),
                (Command::CopyApiMarkdown, _, Some(state)) => {
                    let opened = state.read(cx).opened().cloned();
                    if let Some(id) = opened {
                        state.update(cx, |state, cx| state.copy_api_markdown(id, cx));
                    }
                }
                (Command::CopyProjectMarkdown, _, Some(state)) => {
                    state.update(cx, |state, cx| state.copy_project_markdown(cx));
                }
                (Command::Run, _, Some(state)) => open_run_dialog(state, None, window, cx),
                (Command::RunRecords, _, Some(state)) => {
                    super::run_records_dialog::open_run_records_dialog(state, None, None, window, cx)
                }
                (Command::Monitors, _, Some(state)) => super::monitors::open_monitors_dialog(state, window, cx),
                (Command::NotificationChannels, _, Some(state)) => {
                    super::monitors::open_monitors_dialog_at(state, crate::states::MonitorsTab::Channels, window, cx)
                }
                (Command::Reviews, _, Some(state)) => {
                    super::reviews_dialog::open_reviews_dialog(state, false, window, cx)
                }
                (Command::SubmitReview, _, Some(state)) => {
                    super::reviews_dialog::open_reviews_dialog(state, true, window, cx)
                }
                (Command::LoadTest, _, Some(state)) => {
                    let target = {
                        let workspace = state.read(cx);
                        workspace.opened().cloned().map(|id| {
                            let name = workspace
                                .tree()
                                .get(&id)
                                .map(|node| node.name().to_string())
                                .or_else(|| {
                                    workspace
                                        .tabs()
                                        .into_iter()
                                        .find(|tab| tab.id == id)
                                        .map(|tab| tab.name)
                                })
                                .unwrap_or_default();
                            (id, name)
                        })
                    };
                    if let Some((id, name)) = target {
                        super::load_dialog::open_load_dialog(state, id, name, window, cx);
                    }
                }
                (Command::Recent, _, Some(state)) => open_recent_dialog(state, window, cx),
                (Command::GlobalHistory, ..) => crate::views::open_global_history_dialog(window, cx),
                (Command::Variables, _, Some(state)) => {
                    open_variables_dialog(&state, VariableCategory::Environment, window, cx)
                }
                (Command::Schemas, _, Some(state)) => super::schemas_dialog::open_schemas_dialog(state, window, cx),
                (Command::ToggleSidebar, _, Some(_)) => super::layout::toggle_sidebar(window, cx),
                (Command::ToggleSplitDirection, _, Some(_)) => super::layout::toggle_split_direction(window, cx),
                (Command::Projects, ..) => app.update(cx, |app, cx| app.go_home(cx)),
                (Command::Settings, ..) => open_settings(window, cx),
                (Command::Cookies, _, workspace) => open_cookies_dialog(workspace, window, cx),
                (Command::Shortcuts, ..) => open_shortcuts_dialog(window, cx),
                _ => {}
            },
        }
    }

    fn row(&self, at: usize, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, accent) = (theme.muted_foreground, theme.accent);
        let (status, tags): (Option<cyberapi_core::model::ApiStatus>, &[String]) = match item {
            Item::Api(found) => (Some(found.status), &found.tags),
            _ => (None, &[]),
        };
        let deprecated = status == Some(cyberapi_core::model::ApiStatus::Deprecated);
        let status_pill = status.and_then(|s| super::status_tags_bar::render_status_pill(s, cx));
        let tag_chips = super::status_tags_bar::render_tag_chips_inline(tags, 2, cx);
        let (lead, title, path, note): (AnyElement, String, Option<String>, String) = match item {
            Item::Api(found) => {
                let mut note = found.folders.clone();
                if Some(&found.collection.id) != self.open.as_ref().map(|open| &open.id) {
                    note = if note.is_empty() {
                        found.collection.name.clone()
                    } else {
                        format!("{} · {note}", found.collection.name)
                    };
                }
                let path = (!found.path.is_empty() && found.path != found.name).then(|| found.path.clone());
                (
                    div()
                        .w(rems(2.85))
                        .whitespace_nowrap()
                        .text_xs()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(method_color(found.method, cx))
                        .child(method_label(found.method))
                        .into_any_element(),
                    found.name.clone(),
                    path,
                    note,
                )
            }
            Item::Environment(_, name) => (
                Icon::new(Icons::Globe).small().text_color(muted).into_any_element(),
                name.clone(),
                None,
                t!("palette.environment").to_string(),
            ),
            Item::Command(command) => (
                Icon::new(command.icon()).small().text_color(muted).into_any_element(),
                command.label(),
                None,
                t!("palette.command").to_string(),
            ),
            Item::Project(collection) => (
                Icon::new(Icons::Folder).small().text_color(muted).into_any_element(),
                collection.name.clone(),
                None,
                t!("palette.project").to_string(),
            ),
        };
        let middle = match path {
            Some(path) => h_flex()
                .w(px(0.))
                .flex_1()
                .gap_2()
                .items_center()
                .overflow_hidden()
                .child(
                    div()
                        .flex_none()
                        .max_w(px(240.))
                        .overflow_hidden()
                        .when(deprecated, |el| el.line_through().text_color(muted))
                        .child(crate::views::ellipsis_text(title)),
                )
                .child(
                    div()
                        .w(px(0.))
                        .flex_1()
                        .overflow_hidden()
                        .text_xs()
                        .text_color(muted)
                        .child(crate::views::ellipsis_text(path)),
                )
                .into_any_element(),
            None => div()
                .w(px(0.))
                .flex_1()
                .overflow_hidden()
                .when(deprecated, |el| el.line_through().text_color(muted))
                .child(crate::views::ellipsis_text(title))
                .into_any_element(),
        };
        h_flex()
            .id(("palette-row", at))
            .flex_none()
            .px_2()
            .py_1p5()
            .gap_2()
            .items_center()
            .rounded_md()
            .text_sm()
            .when(at == self.chosen, |row| row.bg(accent))
            .hover(move |style| style.bg(accent))
            .active({
                let wash = crate::views::design::active_wash(cx);
                move |style| style.bg(wash)
            })
            .child(div().w(rems(2.85)).flex_none().flex().justify_center().child(lead))
            .child(middle)
            .when_some(status_pill, |row, pill| row.child(pill))
            .when_some(tag_chips, |row, chips| row.child(chips))
            .when(!note.is_empty(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .max_w(px(200.))
                        .overflow_hidden()
                        .text_xs()
                        .text_color(muted)
                        .child(crate::views::ellipsis_text(note)),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| this.pick(at, window, cx)))
            .into_any_element()
    }
}

impl Render for PaletteView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let items = self.items.clone();
        if self.chosen >= items.len() {
            self.chosen = 0;
        }
        let rows: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(at, item)| self.row(at, item, cx))
            .collect();
        let reading = self.index.read(cx).reading();
        let list = v_flex()
            .id("palette-items")
            .w_full()
            .max_h(px(384.))
            .gap_0p5()
            .overflow_y_scroll()
            .lock_scroll_axis()
            .track_scroll(&self.scroll)
            .children(rows);
        v_flex()
            .gap_2()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.step(1, cx);
                cx.stop_propagation();
            }))
            .child(
                crate::views::design::form_input(Input::new(&self.input))
                    .prefix(Icon::new(Icons::Search).small().text_color(muted)),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .overflow_hidden()
                    .child(ScrollBounce::new("palette-items-bounce", &self.scroll, list))
                    .child(div().absolute().inset_0().child(Scrollbar::vertical(&self.scroll))),
            )
            .child(
                h_flex()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(muted)
                    .child(div().flex_1().child(SharedString::from(t!("palette.keys").to_string())))
                    .when(reading, |this| this.child(t!("palette.reading").to_string())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::WorkspaceState;
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::TestAppContext;
    use gpui_kit::component::Root;
    use gpui_kit::size;
    use gpui_kit::test::TestWindowExt as _;
    use std::sync::Arc;

    struct NoEngine;
    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    #[gpui_kit::test]
    async fn palette_overflows_with_scrollbar_and_scrolls_selection_into_view(cx: &mut TestAppContext) {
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
                name: "Many APIs".into(),
                ..Default::default()
            })
            .await
            .expect("create collection");
        let ws = cx.new(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            WorkspaceState::new(sender, collection, cx)
        });
        cx.run_until_parked();
        for i in 0..30 {
            ws.update(cx, |ws, cx| ws.create_api(None, format!("API {i:02}"), cx));
            cx.run_until_parked();
        }

        let mut palette = None;
        let handle = cx.open_window(size(px(800.), px(640.)), |window, cx| {
            let view = cx.new(|cx| PaletteView::new(Some(ws.clone()), window, cx));
            palette = Some(view.clone());
            Root::new(view, window, cx)
        });
        let handle: gpui_kit::AnyWindowHandle = handle.into();
        let palette = palette.expect("palette view");
        cx.run_until_parked();

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let scroll = palette.read(cx).scroll.clone();
            assert!(scroll.max_offset().y > px(0.), "expected overflowing palette list");
            assert_eq!(scroll.offset().y, px(0.));

            palette.update(cx, |this, cx| {
                for _ in 0..20 {
                    this.step(1, cx);
                }
            });
            window.render_frame(cx);
            assert!(
                scroll.offset().y < px(0.),
                "stepping past fold should scroll list ({:?})",
                scroll.offset()
            );
        })
        .expect("palette overflow scroll");
    }

    #[gpui_kit::test]
    async fn palette_offers_global_history_with_or_without_workspace(cx: &mut TestAppContext) {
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
        let mut dashboard_palette = None;
        let window: gpui_kit::AnyWindowHandle = cx
            .open_window(size(px(800.), px(640.)), |window, cx| {
                let view = cx.new(|cx| PaletteView::new(None, window, cx));
                dashboard_palette = Some(view.clone());
                Root::new(view, window, cx)
            })
            .into();
        let dashboard_palette = dashboard_palette.expect("palette view");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            dashboard_palette.read_with(cx, |view, cx| {
                assert!(view.commands(cx).contains(&Command::GlobalHistory));
            });
        })
        .expect("dashboard palette commands");
    }
}
