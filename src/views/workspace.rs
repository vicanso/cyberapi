//! A project's workspace: the tree, the selected API's request editor and
//! its response side by side in resizable columns (F14.5), and the pins and
//! the selected request the title bar shows.

mod ai_actions;
mod ai_stream_view;
#[cfg(not(target_family = "wasm"))]
mod apart_window;
mod assertions_editor;
mod auth_editor;
mod column_slot;
mod comments_card;
mod comments_panel;
#[cfg(test)]
mod comments_panel_tests;
mod compare_dialog;
mod console_panel;
mod docs_editor;
mod docs_fields;
mod event_stream;
mod find_replace_dialog;
mod import_dialog;
mod import_dir_preview;
mod import_report_dialog;
mod layout;
mod load_charts;
mod load_dialog;
mod load_dialog_parts;
mod merge_conflict_dialog;
mod mirror_import_dialog;
mod mock_dialog;
mod monitors;
mod move_dialog;
mod palette;
mod pins;
mod presence_pills;
mod production_confirm;
mod project_diff;
mod project_title;
mod prompt_dialog;
mod recent_dialog;
mod request_editor;
mod request_settings;
mod response_panel;
mod reviews_dialog;
mod reviews_dialog_parts;
mod run_dialog;
mod run_dialog_parts;
mod run_plan_editor;
mod run_records_compare;
mod run_records_dialog;
mod schema_browser;
mod schemas_dialog;
mod schemas_dialog_parts;
mod scripts_editor;
mod settings_dialogs;
mod shared_script_editor;
mod source_dialog;
mod spilled_body;
mod status_badges;
mod status_tags_bar;
mod tabs;
mod transfer_dialog;
mod tree_filter;
mod tree_panel;
mod versions_dialog;

#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
pub use apart_window::is_apart_window;
#[cfg(not(target_family = "wasm"))]
pub use apart_window::{close_apart, open_apart};

pub(crate) use import_dialog::address;
pub use merge_conflict_dialog::open_merge_conflict_dialog;
pub(crate) use response_panel::HistoryRow;

use crate::APP_NAME;
use crate::i18n;
use crate::states::{ApiState, AppStore, ServerCopy, WorkspaceEvent, WorkspaceState};
use crate::views::name_dialog::open_name_dialog;
use cyberapi_core::import::{ImportBundle, ImportItem};
use cyberapi_core::model::{Collection, HttpMethod};
use cyberapi_core::send::unsent_body;
use cyberapi_core::tree::ItemKind;
use cyberapi_core::{CollectionId, ItemId};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::input::Search;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EntityId, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, Styled as _, Subscription,
    WeakEntity, Window, div, px,
};

/// F6: how long a delete can be undone from its notice.
const UNDO_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// Maximum frequency for non-readiness browser URL `replaceState` updates
/// while walking the tree with held arrow keys.
const URL_SYNC_GAP: std::time::Duration = std::time::Duration::from_millis(100);

/// F6: the notices that undo a delete, one for each.
struct UndoDelete;
pub use pins::PinsBar;
pub use project_title::ProjectTitle;
// For the shortcuts' list.
use request_editor::{RequestEditor, RequestEditorEvent};
use response_panel::ResponsePanel;
use rust_i18n::t;
use tabs::TabsBar;
use tree_panel::TreePanel;
pub(crate) use tree_panel::{
    Close as TreeClose, Duplicate as TreeDuplicate, KEY_CONTEXT as TREE_CONTEXT, Next as TreeNext, Open as TreeOpen,
    Previous as TreePrevious, Remove as TreeRemove, Rename as TreeRename, Toggle as TreeToggle,
};

gpui_kit::actions!(
    workspace,
    [
        NewApi,
        NewFolder,
        Send,
        PasteCurl,
        FindApi,
        FocusUrl,
        ToggleComment,
        ToggleSidebar,
        ToggleSplitDirection
    ]
);

// F1: the open tabs from the keyboard.
gpui_kit::actions!(workspace, [CloseTab, NextTab, PreviousTab]);

// F12.2 from the keyboard: Cmd/Ctrl and a pin's number selects it.
gpui_kit::actions!(workspace, [Pin1, Pin2, Pin3, Pin4, Pin5, Pin6, Pin7, Pin8, Pin9]);

/// The action of the pin at `index` (counting from 0), for the first nine.
pub fn pin_action(index: usize) -> Option<Box<dyn gpui_kit::Action>> {
    let actions: [Box<dyn gpui_kit::Action>; 9] = [
        Box::new(Pin1),
        Box::new(Pin2),
        Box::new(Pin3),
        Box::new(Pin4),
        Box::new(Pin5),
        Box::new(Pin6),
        Box::new(Pin7),
        Box::new(Pin8),
        Box::new(Pin9),
    ];
    actions.into_iter().nth(index)
}

pub(crate) const KEY_CONTEXT: &str = "Workspace";

/// F3.12, for both platforms: `secondary` is Cmd on macOS and Ctrl elsewhere
/// (#22 — the old app listened for Cmd alone). `secondary_binding` resolves
/// that alias; `KeyBinding::new` no longer does.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        super::secondary_binding(cx, "secondary-n", NewApi, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-shift-n", NewFolder, Some(KEY_CONTEXT)),
        // F10.5: pasting where no field takes it. A field binds the same keys
        // closer in, and keeps its own paste.
        super::secondary_binding(cx, "secondary-v", PasteCurl, Some(KEY_CONTEXT)),
        // F5.1 from the keyboard, wherever focus is in the workspace — in
        // a field too, ahead of the field's own Cmd/Ctrl-Enter (bound later,
        // so it wins over the kit's).
        super::secondary_binding(cx, "secondary-enter", Send, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-enter", Send, Some("Workspace > Input")),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-/", ToggleComment, Some("Workspace > Input")),
        super::secondary_binding(cx, "secondary-/", ToggleComment, Some("Workspace > Input")),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-/", ToggleComment, Some("KvEditor > Input")),
        super::secondary_binding(cx, "secondary-/", ToggleComment, Some("KvEditor > Input")),
        // #64: to the API search, Enter there opening the first found; a
        // field that cannot search hands the same keys on as its `Search`.
        super::secondary_binding(cx, "secondary-f", FindApi, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-l", FocusUrl, Some(KEY_CONTEXT)),
        // F1: as a browser's. On a Mac the menu's Close Window takes Cmd-W
        // first, and the workspace answers its action instead.
        super::secondary_binding(cx, "secondary-w", CloseTab, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-\\", ToggleSplitDirection, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-tab", NextTab, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-1", Pin1, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-2", Pin2, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-3", Pin3, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-4", Pin4, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-5", Pin5, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-6", Pin6, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-7", Pin7, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-8", Pin8, Some(KEY_CONTEXT)),
        super::secondary_binding(cx, "secondary-9", Pin9, Some(KEY_CONTEXT)),
    ]);
    if crate::this_build::takes_browser_keys() {
        cx.bind_keys([super::secondary_binding(
            cx,
            "secondary-b",
            ToggleSidebar,
            Some(KEY_CONTEXT),
        )]);
    }
    tree_panel::bind_keys(cx);
}

/// A page in a Mac's browser: `secondary` is Ctrl in any page, and the
/// kit gives its fields their Cmd shortcuts only in the macOS build, so a
/// Mac reader's Cmd-A, Cmd-Z, Cmd-Enter… did nothing. These are the kit's
/// macOS bindings, and Send's, beside the Ctrl ones the page keeps.
pub fn bind_mac_page_keys(cx: &mut App) {
    use gpui_kit::component::input::{
        Copy, Cut, DeleteToBeginningOfLine, DeleteToEndOfLine, DeleteToNextWordEnd, DeleteToPreviousWordStart, MoveEnd,
        MoveHome, MoveToEnd, MoveToNextWord, MoveToPreviousWord, MoveToStart, Paste, Redo, SelectAll, SelectToEnd,
        SelectToEndOfLine, SelectToNextWordEnd, SelectToPreviousWordStart, SelectToStart, SelectToStartOfLine, Undo,
    };
    const INPUT: Option<&str> = Some("Input");
    cx.bind_keys([
        KeyBinding::new("cmd-a", SelectAll, INPUT),
        KeyBinding::new("cmd-c", Copy, INPUT),
        KeyBinding::new("cmd-x", Cut, INPUT),
        KeyBinding::new("cmd-v", Paste, INPUT),
        KeyBinding::new("cmd-z", Undo, INPUT),
        KeyBinding::new("cmd-shift-z", Redo, INPUT),
        KeyBinding::new("cmd-left", MoveHome, INPUT),
        KeyBinding::new("cmd-right", MoveEnd, INPUT),
        KeyBinding::new("cmd-up", MoveToStart, INPUT),
        KeyBinding::new("cmd-down", MoveToEnd, INPUT),
        KeyBinding::new("alt-left", MoveToPreviousWord, INPUT),
        KeyBinding::new("alt-right", MoveToNextWord, INPUT),
        KeyBinding::new("shift-cmd-left", SelectToStartOfLine, INPUT),
        KeyBinding::new("shift-cmd-right", SelectToEndOfLine, INPUT),
        KeyBinding::new("cmd-shift-up", SelectToStart, INPUT),
        KeyBinding::new("cmd-shift-down", SelectToEnd, INPUT),
        KeyBinding::new("alt-shift-left", SelectToPreviousWordStart, INPUT),
        KeyBinding::new("alt-shift-right", SelectToNextWordEnd, INPUT),
        KeyBinding::new("cmd-backspace", DeleteToBeginningOfLine, INPUT),
        KeyBinding::new("cmd-delete", DeleteToEndOfLine, INPUT),
        KeyBinding::new("alt-backspace", DeleteToPreviousWordStart, INPUT),
        KeyBinding::new("alt-delete", DeleteToNextWordEnd, INPUT),
        KeyBinding::new("cmd-enter", Send, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-enter", Send, Some("Workspace > Input")),
        KeyBinding::new("cmd-/", ToggleComment, Some("Workspace > Input")),
        KeyBinding::new("cmd-/", ToggleComment, Some("KvEditor > Input")),
        KeyBinding::new("cmd-v", PasteCurl, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-f", Search, INPUT),
        KeyBinding::new("cmd-f", FindApi, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-\\", ToggleSplitDirection, Some(KEY_CONTEXT)),
    ]);
}

/// How long a request has been out since `started`: to a tenth of a second
/// while it waits, in whole seconds while a stream is open — then the time
/// is redrawn only once a second (PERF-6).
pub(crate) fn waited(started: web_time::Instant, live: bool) -> String {
    let waited = started.elapsed();
    match live {
        true => format!("{}s", waited.as_secs()),
        false => format!("{:.1}s", waited.as_secs_f32()),
    }
}

/// How often the time a request has been out is redrawn.
pub(crate) fn waited_tick(live: bool) -> std::time::Duration {
    std::time::Duration::from_millis(if live { 1000 } else { 100 })
}

/// The color of a method's label (§6): DELETE red, the methods with a body
/// green, a gRPC call magenta, a WebSocket cyan (E1), the rest blue.
pub fn method_color(method: HttpMethod, cx: &App) -> Hsla {
    let theme = cx.theme();
    match method {
        HttpMethod::Delete => theme.danger,
        HttpMethod::Grpc => theme.magenta,
        HttpMethod::WebSocket => theme.cyan,
        HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch => theme.success,
        _ => theme.info,
    }
}

/// The method short enough for a list's narrow column: `DEL`, `OPT`.
pub fn method_label(method: HttpMethod) -> &'static str {
    match method {
        HttpMethod::Delete => "DEL",
        HttpMethod::Options => "OPT",
        HttpMethod::Connect => "CONN",
        method => method.as_str(),
    }
}

/// Asks for a name and creates the item in `parent` (F3.4).
fn new_item(
    state: &WeakEntity<WorkspaceState>,
    parent: Option<ItemId>,
    kind: ItemKind,
    window: &mut Window,
    cx: &mut App,
) {
    if !state.upgrade().is_some_and(|state| state.read(cx).editable()) {
        return;
    }
    let state = state.clone();
    let (title, placeholder) = match kind {
        ItemKind::Api => (t!("workspace.new_api"), t!("workspace.api_name_placeholder")),
        ItemKind::Folder => (t!("workspace.new_folder"), t!("workspace.folder_name_placeholder")),
    };
    open_name_dialog(
        window,
        cx,
        title.to_string().into(),
        placeholder.to_string().into(),
        t!("common.create").to_string().into(),
        move |name, cx| {
            let parent = parent.clone();
            let _ = state.update(cx, |state, cx| match kind {
                ItemKind::Api => state.create_api(parent, name, cx),
                ItemKind::Folder => state.create_folder(parent, name, cx),
            });
        },
    );
}

pub use import_dialog::{ProjectImportSource, open_import_dialog, open_import_project_dialog};
pub use import_report_dialog::open_import_report_dialog;
pub use palette::{
    OpenPalette, ROOT_CONTEXT, bind_keys as bind_palette_keys, bind_mac_page_keys as bind_palette_mac_page_keys,
    open_palette,
};
pub use settings_dialogs::open_project_auth;

/// F10.5: the cURL command on the clipboard as a new API in `parent`, opened.
/// The clipboard is read here, when the reader pastes or picks the menu
/// item, and never otherwise; a page's read goes through the browser, which
/// may ask the reader first.
fn paste_curl(state: &WeakEntity<WorkspaceState>, parent: Option<ItemId>, window: &mut Window, cx: &mut App) {
    if !state.upgrade().is_some_and(|state| state.read(cx).editable()) {
        return;
    }
    // Asked for now, while the paste or the click still counts as the
    // reader's: a page may read the clipboard only then.
    let read = cx.read_from_clipboard_async();
    let state = state.clone();
    window
        .spawn(cx, async move |cx| {
            let read = read.await;
            let _ = cx.update(|window, cx| {
                let text = match read {
                    Ok(item) => item.and_then(|item| item.text()).unwrap_or_default(),
                    Err(error) => {
                        let message = t!("import.clipboard_unreadable", reason = error.to_string());
                        return window.push_notification(Notification::warning(message.to_string()), cx);
                    }
                };
                match cyberapi_core::import::curl_command(&text) {
                    Some(bundle) => {
                        let unsent = bundle.items.iter().find_map(|item| match item {
                            ImportItem::Api { request, .. } => unsent_body(request).then_some(request.method),
                            _ => None,
                        });
                        let _ = state.update(cx, |state, cx| state.import(parent, bundle, cx));
                        if let Some(method) = unsent {
                            tell_unsent_body(method, window, cx);
                        }
                    }
                    None => window.push_notification(Notification::warning(t!("import.no_curl").to_string()), cx),
                }
            });
        })
        .detach();
}

/// A cURL command's body its method does not send (#62): kept, and said.
fn tell_unsent_body(method: HttpMethod, window: &mut Window, cx: &mut App) {
    let text = t!("editor.curl_body_unsent", method = method.as_str()).to_string();
    window.push_notification(Notification::warning(text), cx);
}

/// M11: the project or a folder as a file in the downloads folder — or, in
/// a page, on the clipboard.
fn export(
    state: &WeakEntity<WorkspaceState>,
    folder: Option<ItemId>,
    format: cyberapi_core::export::ExportFormat,
    _window: &mut Window,
    cx: &mut App,
) {
    let Some(state) = state.upgrade() else { return };
    state.update(cx, |state, cx| state.export_ready(folder, format, cx));
}

/// Writes an export the workspace finished reading.
fn deliver_export(name: String, text: String, window: &mut Window, cx: &mut App) {
    if !crate::this_build::saves_files() && !name.ends_with(".html") {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
        window.push_notification(Notification::success(t!("export.copied").to_string()), cx);
        return;
    }
    let saving = cx.background_spawn(async move { crate::this_build::save_to_downloads(&name, text.as_bytes()) });
    window
        .spawn(cx, async move |cx| {
            let saved = saving.await;
            let _ = cx.update(|window, cx| {
                let note = match saved {
                    Ok(path) => Notification::success(t!("export.saved", path = path).to_string()),
                    Err(message) => Notification::error(message),
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
}

/// F6 / B12: posts a 10-second undo notification, retiring any previous one.
fn push_undo_notice(
    state: &Entity<WorkspaceState>,
    count: u64,
    text: String,
    button_id: &'static str,
    undo: fn(&mut WorkspaceState, u64, &mut Context<WorkspaceState>),
    window: &mut Window,
    cx: &mut App,
) {
    let weak = state.downgrade();
    let note = Notification::info(text)
        .id1::<UndoDelete>(ElementId::Integer(count))
        .action(move |_, _, _| {
            let weak = weak.clone();
            Button::new(button_id)
                .small()
                .label(t!("undo.undo").to_string())
                .on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |state, cx| undo(state, count, cx));
                    window.remove_notification1::<UndoDelete>(ElementId::Integer(count), cx);
                })
        });
    // Only the last destructive change is undone: retire the previous notice (BUG-9).
    window.remove_notification1::<UndoDelete>(ElementId::Integer(count.saturating_sub(1)), cx);
    window.push_notification(note, cx);
    let weak = state.downgrade();
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = cx.update(|window, cx| {
                let _ = weak.update(cx, |state, _| state.forget_undo(count));
                window.remove_notification1::<UndoDelete>(ElementId::Integer(count), cx);
            });
        })
        .detach();
}

/// B12: writes a YAML directory export on desktop, or downloads a `.zip` archive on web.
fn deliver_dir_export(slug: String, files: std::sync::Arc<Vec<(String, String)>>, window: &mut Window, cx: &mut App) {
    if !crate::this_build::picks_directories() {
        let name = format!("{slug}.cyberapi.zip");
        let saving = cx.background_spawn(async move {
            let bytes = cyberapi_service::dir_zip::pack_dir_zip(&files)?;
            crate::this_build::save_to_downloads(&name, &bytes)
        });
        window
            .spawn(cx, async move |cx| {
                let saved = saving.await;
                let _ = cx.update(|window, cx| {
                    let note = match saved {
                        Ok(path) => Notification::success(t!("export.saved", path = path).to_string()),
                        Err(message) => Notification::error(message),
                    };
                    window.push_notification(note, cx);
                });
            })
            .detach();
        return;
    }
    let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    });
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            let saved = cx
                .background_spawn(async move { crate::this_build::write_dir_export(&dir, &slug, &files) })
                .await;
            let _ = cx.update(|window, cx| {
                let note = match saved {
                    Ok(path) => Notification::success(t!("export.saved", path = path).to_string()),
                    Err(message) => Notification::error(message),
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
}

/// F3.6: name the item, and what goes with a folder, before deleting.
fn confirm_delete(
    state: &WeakEntity<WorkspaceState>,
    id: ItemId,
    name: &str,
    kind: ItemKind,
    window: &mut Window,
    cx: &mut App,
) {
    // What goes with a folder, counted.
    let (apis, folders) = state
        .upgrade()
        .map(|state| {
            let tree = state.read(cx).tree();
            let inside = tree.descendants(&id);
            let folders = inside
                .iter()
                .filter(|item| tree.get(item).is_some_and(|node| node.is_folder()))
                .count();
            (inside.len() - folders, folders)
        })
        .unwrap_or_default();
    let state = state.clone();
    let (title, description) = match kind {
        ItemKind::Folder if apis + folders == 0 => (
            t!("workspace.delete_folder_title", name = name),
            t!("workspace.delete_empty_folder_description"),
        ),
        ItemKind::Folder => {
            // Only what there is: "3 APIs", "3 APIs, 1 folder".
            let what = [(apis, "workspace.api"), (folders, "workspace.folder")]
                .into_iter()
                .filter(|(count, _)| *count > 0)
                .map(|(count, key)| i18n::counted(key, count))
                .collect::<Vec<_>>()
                .join(&t!("workspace.list_separator"));
            (
                t!("workspace.delete_folder_title", name = name),
                t!("workspace.delete_folder_description", what = what),
            )
        }
        ItemKind::Api => (
            t!("workspace.delete_api_title", name = name),
            t!("workspace.delete_api_description"),
        ),
    };
    let (title, description) = (title.to_string(), description.to_string());
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (state, id) = (state.clone(), id.clone());
        crate::views::design::standard_alert(alert, cx)
            .title(title.clone())
            .description(description.clone())
            .confirm()
            .ok_text(t!("common.delete").to_string())
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(t!("common.cancel").to_string())
            .on_ok(move |_, _, cx| {
                let _ = state.update(cx, |state, cx| state.delete(id.clone(), cx));
                true
            })
    });
}

/// The selected API's two columns, made for its `ApiState`.
struct Selected {
    api: EntityId,
    editor: Entity<RequestEditor>,
    /// Around the editor, so a field's focus is known to be inside it.
    editor_focus: FocusHandle,
    response: Entity<ResponsePanel>,
    /// Around the response, for the same reason.
    response_focus: FocusHandle,
    _editor_events: Subscription,
}

/// The project's state: a server project's copy (`docs/server-sync.md`
/// §3–4, §6) — every project of a page, the signed-in account's copies on
/// the desktop — or a project of this machine's, written at once.
fn open_workspace(collection: Collection, cx: &mut Context<WorkspaceState>) -> WorkspaceState {
    let store = AppStore::global(cx);
    let sender = store.sender(cx);
    if let Some(scope) = store.draft_scope(cx) {
        let copy = ServerCopy::page(&collection, scope);
        let server = store.storage().clone();
        return WorkspaceState::server_copy(sender, collection, server, copy, cx);
    }
    let desktop = store.server().and_then(|server| {
        let server = server.read(cx);
        server.mine(&collection.id)?;
        Some((server.storage()?, server.copies()?.clone(), server.account()?))
    });
    match desktop {
        Some((server, copies, account)) => {
            let copy = ServerCopy::desktop(&collection, store.storage().clone(), copies, account);
            WorkspaceState::server_copy(sender, collection, server, copy, cx)
        }
        None => WorkspaceState::new(sender, collection, cx),
    }
}

pub struct WorkspaceView {
    id: CollectionId,
    state: Entity<WorkspaceState>,
    tree: Entity<TreePanel>,
    pins: Entity<PinsBar>,
    tabs: Entity<TabsBar>,
    title_name: Entity<ProjectTitle>,
    selected: Option<Selected>,
    /// The tree, and everything to its right.
    columns: Entity<ResizableState>,
    /// The request and the response, under the open-API bar (horizontal split).
    editor_columns: Entity<ResizableState>,
    /// The request and the response, stacked top / bottom (vertical split).
    v_editor_columns: Entity<ResizableState>,
    /// Last applied `ColumnWidths.tree_collapsed`.
    last_tree_collapsed: bool,
    /// Last applied `ColumnWidths.vertical_split`.
    last_vertical_split: bool,
    focus: FocusHandle,
    /// The window title last set.
    title: String,
    /// Whether the workspace had finished initial loading on the previous URL sync.
    url_was_ready: bool,
    /// When the browser URL was last synchronized, for trailing-edge throttling.
    last_url_sync: Option<web_time::Instant>,
    /// Pending trailing-edge browser URL sync task.
    url_sync_task: Option<gpui_kit::Task<()>>,
    /// F6: the delete whose undo notice is up; it goes with this view
    /// (BUG-24).
    undo_notice: Option<u64>,
    _subscriptions: Vec<Subscription>,
}

impl WorkspaceView {
    pub fn new(collection: Collection, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| open_workspace(collection, cx));
        Self::with_state(state, window, cx)
    }

    /// #65: what the project was made from, imported once it has loaded.
    pub fn import_when_loaded(&mut self, import: std::sync::Arc<ImportBundle>, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.import_when_loaded(import, cx));
    }

    /// The page drawn again around a project already open: what it holds
    /// (the answers too, those the history could not keep) stays, and only
    /// the views are made anew — in a new language, say.
    pub fn with_state(state: Entity<WorkspaceState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = state.read(cx).collection().id.clone();
        let tree = cx.new(|cx| TreePanel::new(state.clone(), window, cx));
        let pins = cx.new(|cx| PinsBar::new(state.clone(), cx));
        let tabs = cx.new(|cx| TabsBar::new(state.clone(), cx));
        let title_name = cx.new(|cx| ProjectTitle::new(state.clone(), cx));
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| {
                this.follow_selection(window, cx);
                this.follow_title(window, cx);
                this.follow_url(cx);
                cx.notify();
            }),
            cx.subscribe_in(&state, window, |this, this_state, event, window, cx| match event {
                WorkspaceEvent::Imported {
                    apis,
                    folders,
                    again,
                    lost,
                } => {
                    window.push_notification(
                        Notification::success(i18n::imported_notice(*apis, *folders, *again)),
                        cx,
                    );
                    if !lost.is_empty() {
                        let lost = lost.clone();
                        window.defer(cx, move |window, cx| {
                            open_import_report_dialog(lost, window, cx);
                        });
                    }
                }
                WorkspaceEvent::Failed(error) => {
                    window.push_notification(Notification::error(i18n::store_error(error)), cx);
                }
                WorkspaceEvent::ExportReady { name, text } => {
                    deliver_export(name.clone(), text.clone(), window, cx);
                }
                WorkspaceEvent::DirExportReady { slug, files } => {
                    deliver_dir_export(slug.clone(), files.clone(), window, cx);
                }
                WorkspaceEvent::DirectoryImported { apis, folders, undo } => {
                    let summary = i18n::imported_notice(*apis, *folders, None);
                    if let Some(count) = *undo {
                        let text = t!("undo.dir_imported", summary = summary).to_string();
                        this.undo_notice = Some(count);
                        push_undo_notice(
                            this_state,
                            count,
                            text,
                            "undo-dir-import",
                            WorkspaceState::undo_dir_import,
                            window,
                            cx,
                        );
                    } else {
                        window.push_notification(Notification::success(summary), cx);
                    }
                }
                WorkspaceEvent::ApiConfig(config) => {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(config.clone()));
                    window.push_notification(Notification::success(t!("workspace.config_copied").to_string()), cx);
                }
                WorkspaceEvent::Code(target, code) => {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(code.clone()));
                    window.push_notification(Notification::success(crate::views::copied_code(*target, code)), cx);
                }
                WorkspaceEvent::Markdown(scope, markdown) => {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(markdown.clone()));
                    let message = match scope {
                        crate::states::MarkdownScope::Api => t!("docs.markdown_copied"),
                        crate::states::MarkdownScope::Folder => t!("docs.folder_markdown_copied"),
                        crate::states::MarkdownScope::Project => t!("docs.project_markdown_copied"),
                    };
                    window.push_notification(Notification::success(message.to_string()), cx);
                }
                WorkspaceEvent::CurlFailed(message) => {
                    window.push_notification(Notification::error(message.clone()), cx);
                }
                WorkspaceEvent::FirstChange => {
                    window.push_notification(Notification::info(t!("sync.first_change").to_string()), cx);
                }
                WorkspaceEvent::NotKept => {
                    window.push_notification(Notification::warning(t!("sync.not_kept").to_string()), cx);
                }
                WorkspaceEvent::KeptUnsynced { behind } => {
                    let message = if *behind {
                        Notification::warning(t!("sync.kept_unsynced_behind").to_string())
                    } else {
                        Notification::info(t!("sync.kept_unsynced").to_string())
                    };
                    window.push_notification(message, cx);
                }
                WorkspaceEvent::NotPulled(error) => {
                    let reason = i18n::store_error(error);
                    window.push_notification(
                        Notification::warning(t!("sync.not_pulled", reason = reason).to_string()),
                        cx,
                    );
                }
                WorkspaceEvent::Synced => {
                    window.push_notification(Notification::success(t!("sync.synced").to_string()), cx);
                }
                WorkspaceEvent::TookServers => {
                    window.push_notification(Notification::success(t!("sync.took_servers").to_string()), cx);
                }
                WorkspaceEvent::NotIntoLocal => {
                    window.push_notification(Notification::warning(t!("sync.not_into_local").to_string()), cx);
                }
                // F7: what was typed here goes with it, then this editor
                // goes: the window's is the tab's only one.
                WorkspaceEvent::Parted(id) => {
                    let parted = this_state.read(cx).kept_api(id).map(|api| api.entity_id());
                    if let Some(selected) = &this.selected
                        && Some(selected.api) == parted
                    {
                        selected.editor.update(cx, |editor, cx| editor.flush(cx));
                    }
                    this.follow_selection(window, cx);
                    crate::this_build::open_apart(this_state.clone(), id.clone(), window, cx);
                }
                // F5: where it went, and what it reads that is not there.
                WorkspaceEvent::Transferred {
                    name,
                    project,
                    moved,
                    missing,
                } => {
                    let text = if *moved {
                        t!("transfer.moved", name = name, project = project)
                    } else {
                        t!("transfer.copied", name = name, project = project)
                    };
                    window.push_notification(Notification::success(text.to_string()), cx);
                    if !missing.is_empty() {
                        let names = missing.join(", ");
                        window.push_notification(
                            Notification::warning(t!("transfer.missing", project = project, names = names).to_string()),
                            cx,
                        );
                    }
                }
                // F6: undone from the notice, for a while.
                WorkspaceEvent::Deleted { name, apis, count } => {
                    let count = *count;
                    let text = if *apis > 0 {
                        t!("undo.deleted_history", name = name)
                    } else {
                        t!("undo.deleted", name = name)
                    }
                    .to_string();
                    this.undo_notice = Some(count);
                    push_undo_notice(
                        this_state,
                        count,
                        text,
                        "undo-delete",
                        WorkspaceState::undo_delete,
                        window,
                        cx,
                    );
                }
                // F15: undone from the notice, for a while.
                WorkspaceEvent::Replaced {
                    apis,
                    occurrences,
                    count,
                } => {
                    let count = *count;
                    let text = t!(
                        "find_replace.replaced",
                        occurrences = occurrences,
                        apis = i18n::counted("workspace.api", *apis)
                    );
                    let state = this_state.downgrade();
                    let note = Notification::info(text.to_string())
                        .id1::<UndoDelete>(ElementId::Integer(count))
                        .action(move |_, _, _| {
                            let state = state.clone();
                            Button::new("undo-replace")
                                .small()
                                .label(t!("undo.undo").to_string())
                                .on_click(move |_, window, cx| {
                                    let _ = state.update(cx, |state, cx| state.undo_replace(count, cx));
                                    window.remove_notification1::<UndoDelete>(ElementId::Integer(count), cx);
                                })
                        });
                    this.undo_notice = Some(count);
                    window.remove_notification1::<UndoDelete>(ElementId::Integer(count.saturating_sub(1)), cx);
                    window.push_notification(note, cx);
                    let state = this_state.downgrade();
                    cx.spawn_in(window, async move |_, cx| {
                        cx.background_executor().timer(UNDO_FOR).await;
                        let _ = state.update(cx, |state, _| state.forget_undo(count));
                        let _ = cx.update(|window, cx| {
                            window.remove_notification1::<UndoDelete>(ElementId::Integer(count), cx)
                        });
                    })
                    .detach();
                }
                WorkspaceEvent::AutoMerged(summary) => {
                    let message = if summary.total() > 0 {
                        t!(
                            "sync.auto_merged",
                            mine = summary.from_mine.total,
                            theirs = summary.from_theirs.total
                        )
                        .to_string()
                    } else {
                        t!("sync.auto_merged_zero").to_string()
                    };
                    window.push_notification(Notification::success(message), cx);
                }
                WorkspaceEvent::MergeConflict(prepared) => {
                    let state = this_state.clone();
                    let prepared = (**prepared).clone();
                    open_merge_conflict_dialog(
                        prepared,
                        window,
                        cx,
                        move |resolved, prev_theirs, rev, local_count, cx| {
                            state.update(cx, |state, cx| {
                                state.apply_merge(resolved, prev_theirs, rev, local_count, cx);
                            });
                        },
                    );
                }
                WorkspaceEvent::FlushEditors => {
                    if let Some(selected) = &this.selected {
                        selected.editor.update(cx, |editor, cx| editor.flush(cx));
                    }
                }
                WorkspaceEvent::SchemaRenamed { .. } => {}
            }),
            // BUG-24: leaving the project takes its undo notice away. The
            // view goes as a frame is drawn, the window taken: later.
            cx.on_release({
                let handle = window.window_handle();
                move |this, cx| {
                    if let Some(count) = this.undo_notice {
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, window, cx| {
                                window.remove_notification1::<UndoDelete>(ElementId::Integer(count), cx)
                            });
                        });
                    }
                }
            }),
        ];
        // The shortcuts reach the workspace from wherever focus is inside it.
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let columns = cx.new(|_| ResizableState::default());
        let editor_columns = cx.new(|_| ResizableState::default());
        let v_editor_columns = cx.new(|_| ResizableState::default());
        let initial_columns = AppStore::global(cx).state().read(cx).prefs().columns;
        let mut view = Self {
            id,
            state,
            tree,
            pins,
            tabs,
            title_name,
            selected: None,
            columns,
            editor_columns,
            v_editor_columns,
            last_tree_collapsed: initial_columns.tree_collapsed,
            last_vertical_split: initial_columns.vertical_split,
            focus,
            title: String::new(),
            url_was_ready: false,
            last_url_sync: None,
            url_sync_task: None,
            undo_notice: None,
            _subscriptions: subscriptions,
        };
        view.open_pending_deep_link(window, cx);
        view.follow_selection(window, cx);
        view.follow_title(window, cx);
        view.sync_url_now(cx);
        view
    }

    pub(crate) fn open_pending_deep_link(&self, window: &mut Window, cx: &mut App) {
        let app_state = AppStore::global(cx).state().clone();
        let Some(link) = app_state.update(cx, |app, _| app.take_deep_link(&self.id)) else {
            return;
        };
        let ws = self.state.clone();
        window.defer(cx, move |window, cx| match link {
            crate::this_build::DeepLink::Project { .. } => {}
            crate::this_build::DeepLink::RunRecord { monitor, run, .. } => {
                run_records_dialog::open_run_records_dialog(ws, run, monitor, window, cx);
            }
            crate::this_build::DeepLink::Version { version, .. } => {
                versions_dialog::open_versions_dialog_at(ws, version, window, cx);
            }
        });
    }

    pub(crate) fn sync_url_now(&mut self, cx: &mut Context<Self>) {
        self.url_sync_task = None;
        self.last_url_sync = Some(web_time::Instant::now());
        let (collection, api, pending_api, ready) = {
            let state = self.state.read(cx);
            (
                state.collection().id.clone(),
                state.opened_api().map(|api| api.id.clone()),
                state.waiting_select().cloned(),
                state.url_ready(),
            )
        };
        let app_state = cx.try_global::<AppStore>().map(|store| store.state().clone());
        let replace_only = app_state.is_some_and(|app| app.update(cx, |app, _| app.take_replace_next_url()));
        self.url_was_ready = ready;
        crate::this_build::sync_browser_url(
            Some(&collection),
            api.as_ref(),
            pending_api.as_ref(),
            ready,
            replace_only,
        );
    }

    fn follow_url(&mut self, cx: &mut Context<Self>) {
        let ready = self.state.read(cx).url_ready();
        let elapsed = self.last_url_sync.map(|last| last.elapsed());
        if (!self.url_was_ready && ready) || elapsed.is_none_or(|elapsed| elapsed >= URL_SYNC_GAP) {
            self.sync_url_now(cx);
            return;
        }
        if self.url_sync_task.is_none() {
            let wait = URL_SYNC_GAP.saturating_sub(elapsed.unwrap_or(URL_SYNC_GAP));
            self.url_sync_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| this.sync_url_now(cx));
            }));
        }
    }

    /// F1.5: the window is named after the opened API, or the project
    /// while none is.
    fn follow_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let name = state
            .opened()
            .and_then(|id| state.tree().get(id))
            .map(|node| node.name().to_string())
            .unwrap_or_else(|| state.collection().name.clone());
        let title = format!("{APP_NAME} - {name}");
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
    }

    /// Makes the editor and response columns of the selected API's state, or
    /// drops them when nothing is selected.
    fn follow_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // F7: one in a window of its own is edited there alone.
        let api: Option<Entity<ApiState>> = {
            let state = self.state.read(cx);
            state.api().filter(|api| !state.is_apart(api.read(cx).api())).cloned()
        };
        match api {
            Some(api) if self.selected.as_ref().map(|s| s.api) != Some(api.entity_id()) => {
                // The columns are replaced. A field in them that has the keys
                // is no longer drawn, but the input registry keeps its state,
                // so the focus handle stays and the next key is dispatched on
                // the window's root. A pin's shortcut is the workspace's, and
                // from there it no longer matches (F12.2).
                let focus_was_here = self.selected.as_ref().is_some_and(|selected| {
                    selected.editor_focus.contains_focused(window, cx)
                        || selected.response_focus.contains_focused(window, cx)
                });
                let state = self.state.clone();
                let editor = cx.new(|cx| RequestEditor::new(state.clone(), api.clone(), window, cx));
                // An API just made: its address is what comes next. Otherwise
                // the keys come back here, ahead of that field being dropped.
                let id = api.read(cx).api().clone();
                let created = self.state.update(cx, |state, _| state.take_created(&id));
                if created {
                    editor.update(cx, |editor, cx| editor.focus_uri(window, cx));
                } else if focus_was_here {
                    self.focus.focus(window, cx);
                }
                let response = cx.new(|cx| ResponsePanel::new(state.clone(), api.clone(), window, cx));
                let editor_events = cx.subscribe_in(&editor, window, |this, _, event, window, cx| match event {
                    RequestEditorEvent::EditorShare(share) => this.set_editor_share(*share, window, cx),
                });
                self.selected = Some(Selected {
                    api: api.entity_id(),
                    editor,
                    editor_focus: cx.focus_handle(),
                    response,
                    response_focus: cx.focus_handle(),
                    _editor_events: editor_events,
                });
                let columns = AppStore::global(cx).state().read(cx).prefs().columns;
                self.sync_selected_column_slots(columns, cx);
            }
            Some(_) => {}
            None => self.selected = None,
        }
    }

    /// ⌘/Ctrl-F: the tree's search, its text selected to type over.
    fn find_api(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        layout::set_tree_collapsed(false, window, cx);
        self.tree.update(cx, |tree, cx| tree.focus_search(window, cx));
    }

    /// F1: the open tab closed; with none open, the window's own close.
    fn close_tab(&mut self, cx: &mut Context<Self>) {
        let opened = self.state.read(cx).opened().cloned();
        match opened {
            Some(opened) => self.state.update(cx, |state, cx| state.close_tab(&opened, cx)),
            None => cx.propagate(),
        }
    }

    /// F12.2: the pin with this number (from 0), if there is one. The tree
    /// selects that API too (#92).
    fn select_pin(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = self.state.read(cx).pinned().get(index).map(|api| api.id.clone());
        if let Some(id) = id {
            self.state.update(cx, |state, cx| state.open_pin(&id, cx));
        }
    }

    pub fn collection_id(&self) -> &CollectionId {
        &self.id
    }

    /// F12.2: the pins, for the title bar.
    pub fn pins(&self) -> &Entity<PinsBar> {
        &self.pins
    }

    /// The project's name and its sync, for the title bar.
    pub fn title_name(&self) -> &Entity<ProjectTitle> {
        &self.title_name
    }

    /// The workspace's state, for the title bar's menu.
    pub fn state(&self) -> &Entity<WorkspaceState> {
        &self.state
    }

    /// F7: the opened tab, when it is in a window of its own.
    fn apart_opened(&self, cx: &App) -> Option<ItemId> {
        let state = self.state.read(cx);
        state.opened().filter(|id| state.is_apart(id)).cloned()
    }

    /// F7: where the opened tab went, and the way back.
    pub(super) fn render_apart(&self, show_expand: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = self.apart_opened(cx).unwrap_or_default();
        let (show_id, back_id) = (id.clone(), id);
        let state = self.state.clone();
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("apart.here").to_string()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("apart-show")
                            .outline()
                            .small()
                            .label(t!("apart.show").to_string())
                            .on_click(move |_, window, cx| {
                                crate::this_build::open_apart(state.clone(), show_id.clone(), window, cx)
                            }),
                    )
                    .child(
                        Button::new("apart-back")
                            .primary()
                            .small()
                            .label(t!("apart.back").to_string())
                            .on_click(move |_, _, cx| crate::this_build::close_apart(&back_id, cx)),
                    )
                    .when(show_expand, |row| row.child(layout::expand_sidebar_button())),
            )
            .into_any_element()
    }

    pub(super) fn render_nothing_selected(&self, tree_collapsed: bool, window: &Window, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let shortcuts: Vec<_> = [
            (&NewApi as &dyn gpui_kit::Action, t!("workspace.new_api"), true),
            (&NewFolder, t!("workspace.new_folder"), true),
            (&PasteCurl, t!("import.paste_curl"), false),
        ]
        .into_iter()
        .filter(|(_, _, new)| self.state.read(cx).editable() && (!new || crate::this_build::takes_new_keys()))
        .map(|(action, label, _)| (action, label))
        .filter_map(|(action, label)| {
            let shortcut = Kbd::binding_for_action(action, Some(KEY_CONTEXT), window)?;
            Some(
                h_flex()
                    .w(px(200.))
                    .justify_between()
                    .items_center()
                    .text_sm()
                    .text_color(muted)
                    .child(label.to_string())
                    .child(shortcut),
            )
        })
        .collect();
        let state = self.state.read(cx);
        let (title, hint) = if state.tree().is_empty() && state.editable() {
            (t!("workspace.start_title"), t!("workspace.start_hint"))
        } else {
            (t!("workspace.nothing_selected"), t!("workspace.select_hint"))
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .justify_center()
            .items_center()
            .child(
                v_flex().max_w(px(420.)).px_8().items_center().child(
                    Empty::new()
                        .header(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .with_variant(EmptyMediaVariant::Icon)
                                        .child(Icon::new(IconName::FileText)),
                                )
                                .title(EmptyTitle::new().child(title.to_string()))
                                .description(EmptyDescription::new().child(hint.to_string())),
                        )
                        .when(tree_collapsed || !shortcuts.is_empty(), |empty| {
                            empty.content(
                                EmptyContent::new().child(
                                    v_flex()
                                        .items_center()
                                        .gap_3()
                                        .when(tree_collapsed, |col| col.child(layout::expand_sidebar_button()))
                                        .when(!shortcuts.is_empty(), |col| {
                                            col.child(v_flex().gap_2().children(shortcuts))
                                        }),
                                ),
                            )
                        }),
                ),
            )
            .into_any_element()
    }
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Copy both out while the read guard lives: `prefs()` borrows it.
        let (columns, show_tabs) = {
            let prefs = AppStore::global(cx).state().read(cx).prefs();
            (prefs.columns, prefs.text.show_tabs)
        };
        self.sync_layout_state(columns, window, cx);
        // A closed dialog (or collapsed sidebar) leaves nothing focused; the
        // workspace takes it back, so its keys (F3.12) keep working.
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        let state = self.state.downgrade();
        let folder_state = state.clone();
        let paste_state = state.clone();
        let editor = self.selected.as_ref().map(|selected| selected.editor.downgrade());
        let url_editor = editor.clone();
        h_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &Pin1, _, cx| this.select_pin(0, cx)))
            .on_action(cx.listener(|this, _: &Pin2, _, cx| this.select_pin(1, cx)))
            .on_action(cx.listener(|this, _: &Pin3, _, cx| this.select_pin(2, cx)))
            .on_action(cx.listener(|this, _: &Pin4, _, cx| this.select_pin(3, cx)))
            .on_action(cx.listener(|this, _: &Pin5, _, cx| this.select_pin(4, cx)))
            .on_action(cx.listener(|this, _: &Pin6, _, cx| this.select_pin(5, cx)))
            .on_action(cx.listener(|this, _: &Pin7, _, cx| this.select_pin(6, cx)))
            .on_action(cx.listener(|this, _: &Pin8, _, cx| this.select_pin(7, cx)))
            .on_action(cx.listener(|this, _: &Pin9, _, cx| this.select_pin(8, cx)))
            .on_action(move |_: &NewApi, window, cx| new_item(&state, None, ItemKind::Api, window, cx))
            .on_action(move |_: &NewFolder, window, cx| new_item(&folder_state, None, ItemKind::Folder, window, cx))
            // Beside the open API; the tree, when it has the focus, answers
            // first with its cursor's folder.
            .on_action(move |_: &PasteCurl, window, cx| {
                let parent = paste_state.upgrade().and_then(|state| state.read(cx).selected_folder());
                paste_curl(&paste_state, parent, window, cx)
            })
            .on_action(move |_: &Send, window, cx| {
                if let Some(editor) = &editor {
                    let _ = editor.update(cx, |editor, cx| editor.send(window, cx));
                }
            })
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.close_tab(cx)))
            .on_action(cx.listener(|this, _: &crate::CloseWindow, _, cx| this.close_tab(cx)))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.state.update(cx, |state, cx| state.step_tab(1, cx))))
            .on_action(
                cx.listener(|this, _: &PreviousTab, _, cx| this.state.update(cx, |state, cx| state.step_tab(-1, cx))),
            )
            .on_action(cx.listener(|this, _: &FindApi, window, cx| this.find_api(window, cx)))
            .on_action(cx.listener(|this, _: &Search, window, cx| this.find_api(window, cx)))
            .on_action(cx.listener(|_, _: &ToggleSidebar, window, cx| layout::toggle_sidebar(window, cx)))
            .on_action(
                cx.listener(|_, _: &ToggleSplitDirection, window, cx| layout::toggle_split_direction(window, cx)),
            )
            .on_action(move |_: &FocusUrl, window, cx| {
                if let Some(editor) = &url_editor {
                    let _ = editor.update(cx, |editor, cx| editor.focus_uri_now(window, cx));
                }
            })
            .child(self.render_workspace_columns(columns, show_tabs, window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Extras, SignOut};
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_core::prefs::{SendPrefs, TextPrefs, Timeouts};
    use cyberapi_core::template::NoFiles;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_service::Sender;
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, ClipboardItem, InputEvent as _, TestAppContext, div, size};
    use std::sync::Arc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn workspace(cx: &mut TestAppContext) -> (Entity<WorkspaceState>, AnyWindowHandle) {
        cx.update(gpui_kit::init);
        let storage = MemoryStore::new().storage();
        let collection = pollster::block_on(storage.collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let sender = Sender {
            storage,
            engine: Arc::new(NoEngine),
            files: Arc::new(NoFiles("no files in tests")),
            env: Arc::new(cyberapi_core::template::NoEnv("no environment in tests")),
            op: Arc::new(cyberapi_core::template::NoOp("no 1Password in tests")),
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
        let state = cx.new(|cx| WorkspaceState::new(sender, collection, cx));
        let window = cx.open_window(size(px(800.), px(600.)), |window, cx| {
            Root::new(cx.new(|_| Blank), window, cx)
        });
        cx.run_until_parked();
        (state, window.into())
    }

    fn paste(cx: &mut TestAppContext, state: &Entity<WorkspaceState>, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, cx| paste_curl(&state.downgrade(), None, window, cx))
            .expect("the window is open");
        cx.run_until_parked();
    }

    /// A workspace with a field in it, counting the pastes it gets.
    struct Pasting {
        focus: FocusHandle,
        field: Entity<gpui_kit::component::input::InputState>,
        pasted: usize,
    }

    impl Render for Pasting {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &PasteCurl, _, _| this.pasted += 1))
                .child(gpui_kit::component::input::Input::new(&self.field))
        }
    }

    /// The paste key adds a command where no field has the focus, and is a
    /// field's own paste in one.
    #[gpui_kit::test]
    async fn a_field_keeps_its_paste(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
        });
        cx.write_to_clipboard(ClipboardItem::new_string("curl https://a.test".into()));
        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(400.), px(300.)), |window, cx| {
                let pasting = cx.new(|cx| Pasting {
                    focus: cx.focus_handle(),
                    field: cx.new(|cx| gpui_kit::component::input::InputState::new(window, cx)),
                    pasted: 0,
                });
                view = Some(pasting.clone());
                Root::new(pasting, window, cx)
            })
            .into();
        let view = view.expect("built");
        let press = |cx: &mut TestAppContext, field: bool| {
            cx.update_window(window, |_, window, cx| {
                let pasting = view.read(cx);
                let focus = if field {
                    pasting.field.read(cx).focus_handle(cx)
                } else {
                    pasting.focus.clone()
                };
                focus.focus(window, cx);
                window.render_frame(cx);
                // ⌘V on a Mac, Ctrl-V elsewhere, as the binding says.
                window.press("secondary-v", cx);
            })
            .expect("the window is open");
            cx.run_until_parked();
        };
        press(cx, false);
        assert_eq!(cx.read(|cx| view.read(cx).pasted), 1);
        press(cx, true);
        assert_eq!(cx.read(|cx| view.read(cx).pasted), 1, "not the workspace's");
        let field = cx.read(|cx| view.read(cx).field.read(cx).value().to_string());
        assert_eq!(field, "curl https://a.test", "the field's own paste");
    }

    /// F12.2: a pin's shortcut still selects the next one after the first
    /// moved the editor out from under a field that had the keys.
    #[gpui_kit::test]
    async fn a_pin_shortcut_keeps_working_after_the_editor_had_focus(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let collection = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        // No bridge session: the desktop's server state would read the real
        // `server.json` and ask that bridge who is signed in.
        let sign_out: SignOut = Arc::new(|| Box::pin(async {}));
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
            AppStore::init(
                store.storage(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras {
                    sign_out: Some(sign_out),
                    ..Extras::default()
                },
                cx,
            );
        });
        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1100.), px(700.)), |window, cx| {
                let collection = collection.clone();
                let state = cx.new(|cx| {
                    let sender = AppStore::global(cx).sender(cx);
                    WorkspaceState::new(sender, collection, cx)
                });
                let workspace = cx.new(|cx| WorkspaceView::with_state(state, window, cx));
                view = Some(workspace.clone());
                Root::new(workspace, window, cx)
            })
            .into();
        let view = view.expect("built");
        cx.run_until_parked();
        let state = cx.read(|cx| view.read(cx).state.clone());
        for name in ["login", "ping"] {
            state.update(cx, |state, cx| state.create_api(None, name.into(), cx));
            cx.run_until_parked();
        }
        let named = |cx: &mut TestAppContext, name: &str| {
            cx.read(|cx| {
                let state = view.read(cx).state.read(cx);
                state
                    .tree()
                    .roots()
                    .flat_map(|root| std::iter::once(root.id().clone()).chain(state.tree().descendants(root.id())))
                    .find(|id| state.tree().get(id).is_some_and(|node| node.name() == name))
                    .unwrap_or_else(|| panic!("no item named {name}"))
            })
        };
        let login = named(cx, "login");
        let ping = named(cx, "ping");
        state.update(cx, |state, cx| {
            state.set_pinned(&login, true, cx);
            state.set_pinned(&ping, true, cx);
        });
        cx.run_until_parked();

        let opened = |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).state.read(cx).opened().cloned());
        assert_eq!(opened(cx), Some(ping.clone()), "the tree's row is open");

        // The address field has the keys, as it does while a request is edited.
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let editor = view
                .read(cx)
                .selected
                .as_ref()
                .expect("the editor is open")
                .editor
                .clone();
            editor.update(cx, |editor, cx| editor.focus_uri_now(window, cx));
        })
        .expect("the window is open");
        cx.run_until_parked();

        let press = |cx: &mut TestAppContext, key: &str| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.press(key, cx);
            })
            .expect("the window is open");
            cx.run_until_parked();
        };
        press(cx, "secondary-1");
        assert_eq!(opened(cx), Some(login.clone()), "the first pin opens");
        press(cx, "secondary-2");
        assert_eq!(opened(cx), Some(ping), "the next pin still opens");
        cx.update_window(window, |_, window, cx| {
            assert!(
                view.read(cx).focus.is_focused(window),
                "the workspace took the keys back from the editor that closed"
            );
        })
        .expect("the window is open");
    }

    /// What a window shows: a workspace, until the project is left.
    struct Holder(Option<Entity<WorkspaceView>>);

    impl Render for Holder {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(self.0.clone())
        }
    }

    /// BUG-24: a delete's undo notice goes when the project is left, and
    /// holds the project's state no longer.
    #[gpui_kit::test]
    async fn an_undo_notice_goes_with_its_project(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let collection = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let sign_out: SignOut = Arc::new(|| Box::pin(async {}));
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            AppStore::init(
                store.storage(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras {
                    sign_out: Some(sign_out),
                    ..Extras::default()
                },
                cx,
            );
        });
        let mut holder = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1100.), px(700.)), |window, cx| {
                let collection = collection.clone();
                let state = cx.new(|cx| {
                    let sender = AppStore::global(cx).sender(cx);
                    WorkspaceState::new(sender, collection, cx)
                });
                let workspace = cx.new(|cx| WorkspaceView::with_state(state, window, cx));
                let held = cx.new(|_| Holder(Some(workspace)));
                holder = Some(held.clone());
                Root::new(held, window, cx)
            })
            .into();
        let holder = holder.expect("built");
        cx.run_until_parked();
        let state = cx.read(|cx| holder.read(cx).0.as_ref().expect("open").read(cx).state.clone());
        state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
        cx.run_until_parked();
        let ping = state.read_with(cx, |state, _| state.tree().roots().next().expect("ping").id().clone());
        state.update(cx, |state, cx| state.delete(ping, cx));
        cx.run_until_parked();
        let notice = |cx: &mut TestAppContext| {
            use gpui_kit::test::TestWindowExt as _;
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("notification").is_some()
            })
            .expect("the window is open")
        };
        assert!(notice(cx), "undo it");

        let weak = state.downgrade();
        drop(state);
        holder.update(cx, |holder, cx| {
            holder.0 = None;
            cx.notify();
        });
        // The frame drawn last holds the view till the next is.
        notice(cx);
        cx.run_until_parked();
        assert!(weak.upgrade().is_none(), "the project's state is let go");
        // Past its closing, well before its time is up.
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(!notice(cx), "gone with the project");
    }

    /// Answers every request with `200 ok`.
    struct Answering;

    impl HttpEngine for Answering {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                Ok(cyberapi_core::response::Exchange {
                    status: 200,
                    body: b"ok".to_vec(),
                    ..Default::default()
                })
            })
        }
    }

    /// A pin opened by its shortcut, then sent with Cmd/Ctrl-Enter: the first
    /// click on another API selects it and both panels follow. A second click
    /// is not required.
    #[gpui_kit::test]
    async fn a_click_after_a_pinned_send_opens_that_api(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let collection = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let sign_out: SignOut = Arc::new(|| Box::pin(async {}));
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
            AppStore::init(
                store.storage(),
                Arc::new(Answering),
                AppPrefs::default(),
                Extras {
                    sign_out: Some(sign_out),
                    ..Extras::default()
                },
                cx,
            );
        });
        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1100.), px(700.)), |window, cx| {
                let collection = collection.clone();
                let state = cx.new(|cx| {
                    let sender = AppStore::global(cx).sender(cx);
                    WorkspaceState::new(sender, collection, cx)
                });
                let workspace = cx.new(|cx| WorkspaceView::with_state(state, window, cx));
                view = Some(workspace.clone());
                Root::new(workspace, window, cx)
            })
            .into();
        let view = view.expect("built");
        cx.run_until_parked();
        let state = cx.read(|cx| view.read(cx).state.clone());
        for name in ["pin", "other", "rest"] {
            state.update(cx, |state, cx| state.create_api(None, name.into(), cx));
            cx.run_until_parked();
        }
        let named = |cx: &mut TestAppContext, name: &str| {
            cx.read(|cx| {
                let state = view.read(cx).state.read(cx);
                state
                    .tree()
                    .roots()
                    .flat_map(|root| std::iter::once(root.id().clone()).chain(state.tree().descendants(root.id())))
                    .find(|id| state.tree().get(id).is_some_and(|node| node.name() == name))
                    .unwrap_or_else(|| panic!("no item named {name}"))
            })
        };
        let pin = named(cx, "pin");
        let other = named(cx, "other");
        let rest = named(cx, "rest");
        let give_uri = |cx: &mut TestAppContext, id: &cyberapi_core::ItemId, uri: &str| {
            state.update(cx, |state, cx| {
                state.select(id, cx);
                let api = state.api().expect("the API is open").clone();
                api.update(cx, |api, cx| api.set_uri(uri.to_string(), cx));
            });
            cx.run_until_parked();
        };
        // Stored before the editors that show them are built, so a panel that
        // stays on the sent pin is visible as its address and its body.
        give_uri(cx, &pin, "http://pin.test");
        give_uri(cx, &other, "http://other.test");
        state.update(cx, |state, cx| {
            state.select(&rest, cx);
            state.set_pinned(&pin, true, cx);
        });
        cx.run_until_parked();

        // The address field has the keys, then the pin shortcut opens the pin.
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let editor = view
                .read(cx)
                .selected
                .as_ref()
                .expect("the editor is open")
                .editor
                .clone();
            editor.update(cx, |editor, cx| editor.focus_uri_now(window, cx));
        })
        .expect("the window is open");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("secondary-1", cx);
        })
        .expect("the window is open");
        cx.run_until_parked();
        let (opened, uri) = cx.read(|cx| {
            let view = view.read(cx);
            let opened = view.state.read(cx).opened().cloned();
            let uri = view
                .selected
                .as_ref()
                .expect("the pin's editor is open")
                .editor
                .read(cx)
                .shown_uri(cx);
            (opened, uri)
        });
        assert_eq!(opened.as_ref(), Some(&pin), "the pin shortcut opens the pin");
        assert_eq!(uri, "http://pin.test", "the request panel shows the pin");

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("secondary-enter", cx);
        })
        .expect("the window is open");
        cx.run_until_parked();
        let (answered, body) = cx.read(|cx| {
            let view = view.read(cx);
            let answered = view
                .state
                .read(cx)
                .api()
                .is_some_and(|api| !api.read(cx).responses().is_empty());
            let body = view
                .selected
                .as_ref()
                .expect("the panels are open")
                .response
                .read(cx)
                .shown_body(cx);
            (answered, body)
        });
        assert!(answered, "the answer is back before the other API is chosen");
        assert_eq!(body, "ok", "the response panel shows the pin's answer");

        // The row itself is not an observed control, so the click is aimed at
        // its name, just left of the pin that sits on that row.
        let click_row = |cx: &mut TestAppContext, id: &cyberapi_core::ItemId| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let pin = window.find(format!("tree-pin-{id}")).bounds();
                let position = gpui_kit::point(pin.origin.x - px(48.), pin.origin.y + pin.size.height / 2.);
                let modifiers = window.modifiers();
                window.dispatch_event(
                    gpui_kit::MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers,
                    }
                    .to_platform_input(),
                    cx,
                );
                window.dispatch_event(
                    gpui_kit::MouseDownEvent {
                        button: gpui_kit::MouseButton::Left,
                        position,
                        modifiers,
                        click_count: 1,
                        first_mouse: false,
                    }
                    .to_platform_input(),
                    cx,
                );
                window.dispatch_event(
                    gpui_kit::MouseUpEvent {
                        button: gpui_kit::MouseButton::Left,
                        position,
                        modifiers,
                        click_count: 1,
                    }
                    .to_platform_input(),
                    cx,
                );
            })
            .expect("the window is open");
            cx.run_until_parked();
        };
        let panels = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                let view = view.read(cx);
                let state = view.state.read(cx);
                let shown = view.selected.as_ref().expect("the panels are open");
                let open_id = state.api().map(|api| api.read(cx).api().clone());
                let panel_follows = state.api().map(|api| api.entity_id()) == Some(shown.api);
                (
                    state.selected().cloned(),
                    state.opened().cloned(),
                    open_id,
                    panel_follows,
                    shown.editor.read(cx).shown_uri(cx),
                    shown.response.read(cx).shown_body(cx),
                )
            })
        };
        click_row(cx, &other);
        let first = panels(cx);
        click_row(cx, &other);
        let second = panels(cx);
        assert_eq!(
            (
                first.0.as_ref(),
                first.1.as_ref(),
                first.2.as_ref(),
                first.3,
                first.4.as_str(),
                first.5.as_str()
            ),
            (Some(&other), Some(&other), Some(&other), true, "http://other.test", ""),
            "the first click selects the API and both panels follow it\nfirst {first:?}\nsecond {second:?}"
        );
    }

    /// Pins beside the project name, drawn with the open-API bar so a test
    /// can see both. The app itself draws the pins in the title bar.
    struct PinsAndTabs {
        pins: Entity<PinsBar>,
        workspace: Entity<WorkspaceView>,
    }

    impl Render for PinsAndTabs {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            v_flex()
                .size_full()
                .child(self.pins.clone())
                .child(div().flex_1().min_h_0().child(self.workspace.clone()))
        }
    }

    /// The bar above the editor follows the setting. Hiding it leaves the
    /// open APIs open, and the title bar's pins drawn.
    #[gpui_kit::test]
    async fn the_tab_bar_follows_the_setting(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let collection = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let sign_out: SignOut = Arc::new(|| Box::pin(async {}));
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::init(
                store.storage(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras {
                    sign_out: Some(sign_out),
                    ..Extras::default()
                },
                cx,
            );
        });
        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1100.), px(700.)), |window, cx| {
                let collection = collection.clone();
                let state = cx.new(|cx| {
                    let sender = AppStore::global(cx).sender(cx);
                    WorkspaceState::new(sender, collection, cx)
                });
                let workspace = cx.new(|cx| WorkspaceView::with_state(state, window, cx));
                let pins = workspace.read(cx).pins().clone();
                view = Some(workspace.clone());
                Root::new(cx.new(|_| PinsAndTabs { pins, workspace }), window, cx)
            })
            .into();
        let view = view.expect("built");
        cx.run_until_parked();
        let state = cx.read(|cx| view.read(cx).state.clone());
        state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
        cx.run_until_parked();
        let opened_id = cx
            .read(|cx| view.read(cx).state.read(cx).opened().cloned())
            .expect("the new API is open");
        state.update(cx, |state, cx| state.set_pinned(&opened_id, true, cx));
        cx.run_until_parked();

        // Neither bar's own id is a leaf, so the query is its close button.
        let painted = |cx: &mut TestAppContext, id: (&'static str, usize)| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id).is_some()
            })
            .expect("the window is open")
        };
        let opened = |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).state.read(cx).opened().cloned());
        assert!(opened(cx).is_some(), "the new API is open");
        assert!(
            !painted(cx, ("close-api-tab", 0)),
            "a pinned API is not repeated in the open-tabs bar"
        );
        assert!(painted(cx, ("unpin", 0)), "the pin shows in the title bar");

        state.update(cx, |state, cx| state.create_api(None, "pong".into(), cx));
        cx.run_until_parked();
        assert!(
            painted(cx, ("close-api-tab", 0)),
            "the open APIs show unless the setting says otherwise"
        );
        assert!(painted(cx, ("unpin", 0)), "the pin shows with them");

        cx.update(|cx| {
            let app = AppStore::global(cx).state().clone();
            app.update(cx, |app, cx| {
                app.set_text(
                    TextPrefs {
                        show_tabs: false,
                        ..app.prefs().text.clone()
                    },
                    cx,
                );
            });
        });
        assert!(!painted(cx, ("close-api-tab", 0)), "the setting hides the open APIs");
        assert!(painted(cx, ("unpin", 0)), "the pin stays");
        assert!(opened(cx).is_some(), "the API stays open");

        cx.update(|cx| {
            let app = AppStore::global(cx).state().clone();
            app.update(cx, |app, cx| {
                app.set_text(
                    TextPrefs {
                        show_tabs: true,
                        ..app.prefs().text.clone()
                    },
                    cx,
                );
            });
        });
        assert!(
            painted(cx, ("close-api-tab", 0)),
            "turning the setting back on draws the open APIs again"
        );
        assert!(painted(cx, ("unpin", 0)), "the pin is still there");
    }

    /// F10.5: what is on the clipboard is read when the reader pastes, and
    /// only a cURL command adds an API.
    #[gpui_kit::test]
    async fn a_pasted_curl_command_becomes_an_api(cx: &mut TestAppContext) {
        let (state, window) = workspace(cx);
        let count = |cx: &mut TestAppContext| state.read_with(cx, |state, _| state.rows().len());

        cx.write_to_clipboard(ClipboardItem::new_string("not a command".into()));
        paste(cx, &state, window);
        assert_eq!(count(cx), 0, "nothing but a cURL command is added");

        cx.write_to_clipboard(ClipboardItem::new_string(
            "curl 'https://a.test/v1/users/login' -H 'X-Trace: 1' --data-raw '{\"a\":1}'".into(),
        ));
        paste(cx, &state, window);
        state.read_with(cx, |state, _| {
            let api = state.opened_api().expect("the new API is opened");
            assert_eq!(api.name, "login");
            assert_eq!(api.request.method, HttpMethod::Post);
            assert_eq!(api.request.body, "{\"a\":1}");
        });

        cx.write_to_clipboard(ClipboardItem::new_string(
            "curl -X GET 'https://a.test/v1/search' -H 'Content-Type: application/json' -d '{\"q\":\"es\"}'".into(),
        ));
        paste(cx, &state, window);
        state.read_with(cx, |state, cx| {
            let api = state.opened_api().expect("the new GET API is opened");
            assert_eq!(api.name, "search");
            assert_eq!(api.request.method, HttpMethod::Get);
            assert_eq!(api.request.body, "{\"q\":\"es\"}");
            let entity = state.api().expect("opened api entity");
            assert_eq!(state.tab(entity, cx), cyberapi_core::prefs::RequestTab::Body);
        });
    }

    /// #63: the response bar shows a search button, and pressing Cmd/Ctrl-F
    /// in the response body then typing `host` letter by letter keeps every
    /// character (rather than overwriting `h` with `ost`).
    #[gpui_kit::test]
    async fn response_search_button_and_shortcut_keep_every_typed_character(cx: &mut TestAppContext) {
        struct HostAnswering;
        impl HttpEngine for HostAnswering {
            fn send(&self, _: PreparedRequest) -> SendFuture {
                Box::pin(async {
                    Ok(cyberapi_core::response::Exchange {
                        status: 200,
                        headers: vec![("content-type".into(), "application/json".into())],
                        body: br#"{"host":"a.test","backup_host":"b.test"}"#.to_vec(),
                        ..Default::default()
                    })
                })
            }
        }

        let store = MemoryStore::new();
        let collection = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let sign_out: SignOut = Arc::new(|| Box::pin(async {}));
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
            AppStore::init(
                store.storage(),
                Arc::new(HostAnswering),
                AppPrefs::default(),
                Extras {
                    sign_out: Some(sign_out),
                    ..Extras::default()
                },
                cx,
            );
        });
        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1100.), px(700.)), |window, cx| {
                let state = cx.new(|cx| {
                    let sender = AppStore::global(cx).sender(cx);
                    WorkspaceState::new(sender, collection, cx)
                });
                let workspace = cx.new(|cx| WorkspaceView::with_state(state, window, cx));
                view = Some(workspace.clone());
                Root::new(workspace, window, cx)
            })
            .into();
        let view = view.expect("built");
        cx.run_until_parked();
        let state = cx.read(|cx| view.read(cx).state.clone());
        state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
        cx.run_until_parked();
        let api = cx.read(|cx| state.read(cx).api().expect("the API is open").clone());
        api.update(cx, |api, cx| {
            api.set_uri("http://a.test/ping".into(), cx);
            api.send_or_cancel(Default::default(), cx);
        });
        cx.run_until_parked();

        let has_button = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let found = window.try_find("response-search").is_some();
                let response = view
                    .read(cx)
                    .selected
                    .as_ref()
                    .expect("the panels are open")
                    .response
                    .clone();
                response.update(cx, |response, cx| response.focus_body(window, cx));
                window.render_frame(cx);
                window.press("secondary-f", cx);
                found
            })
            .expect("the window is open");
        assert!(has_button, "the response bar renders the visible search button");

        for ch in ["h", "o", "s", "t"] {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.input(ch, cx);
                window.render_frame(cx);
            })
            .expect("the window is open");
        }

        let (query, matches) = cx.read(|cx| {
            let response = &view
                .read(cx)
                .selected
                .as_ref()
                .expect("the panels are open")
                .response
                .read(cx);
            (response.search_query(cx), response.search_matches(cx))
        });
        assert_eq!(query, "host", "typing host after Ctrl/Cmd-F keeps the first letter");
        assert_eq!(matches, 2, "both occurrences of host in the response body are matched");
    }

    #[gpui_kit::test]
    async fn json_body_comment_shortcut_toggles_and_filters_on_send(cx: &mut TestAppContext) {
        struct EchoBody;
        impl HttpEngine for EchoBody {
            fn send(&self, request: PreparedRequest) -> SendFuture {
                Box::pin(async move {
                    Ok(cyberapi_core::response::Exchange {
                        status: 200,
                        headers: vec![("content-type".into(), "application/json".into())],
                        body: request.body,
                        ..Default::default()
                    })
                })
            }
        }

        let store = MemoryStore::new();
        let collection = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let sign_out: SignOut = Arc::new(|| Box::pin(async {}));
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
            AppStore::init(
                store.storage(),
                Arc::new(EchoBody),
                AppPrefs::default(),
                Extras {
                    sign_out: Some(sign_out),
                    ..Extras::default()
                },
                cx,
            );
        });
        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1100.), px(700.)), |window, cx| {
                let state = cx.new(|cx| {
                    let sender = AppStore::global(cx).sender(cx);
                    WorkspaceState::new(sender, collection, cx)
                });
                let workspace = cx.new(|cx| WorkspaceView::with_state(state, window, cx));
                view = Some(workspace.clone());
                Root::new(workspace, window, cx)
            })
            .into();
        let view = view.expect("built");
        cx.run_until_parked();
        let state = cx.read(|cx| view.read(cx).state.clone());
        state.update(cx, |state, cx| state.create_api(None, "create".into(), cx));
        cx.run_until_parked();
        let api = cx.read(|cx| state.read(cx).api().expect("the API is open").clone());
        api.update(cx, |api, cx| {
            api.set_method(HttpMethod::Post, cx);
            api.set_uri("http://a.test/users".into(), cx);
            api.set_body("{\n  \"a\": 1,\n  \"b\": 2\n}".into(), cx);
        });
        cx.run_until_parked();

        // Focus line 3 (`  "b": 2`) and press Ctrl/Cmd-/ (`secondary-/`).
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let editor = view
                .read(cx)
                .selected
                .as_ref()
                .expect("the panels are open")
                .editor
                .clone();
            editor.update(cx, |editor, cx| {
                editor.type_uri("http://a.test/users", window, cx);
                editor.focus_body_at("{\n  \"a\": 1,\n  \"b\": 2\n}", 14, window, cx);
            });
            window.render_frame(cx);
            window.press("secondary-/", cx);
        })
        .expect("the window is open");
        cx.run_until_parked();

        let commented = cx.read(|cx| {
            view.read(cx)
                .selected
                .as_ref()
                .expect("the panels are open")
                .editor
                .read(cx)
                .shown_body(cx)
        });
        assert_eq!(commented, "{\n  \"a\": 1,\n  // \"b\": 2\n}");

        // Sending strips the commented line and the trailing comma before `}`.
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("secondary-enter", cx);
        })
        .expect("the window is open");
        cx.run_until_parked();

        let echoed = cx.read(|cx| {
            view.read(cx)
                .selected
                .as_ref()
                .expect("the panels are open")
                .response
                .read(cx)
                .shown_body(cx)
        });
        assert_eq!(echoed, "{\n    \"a\": 1\n}");

        // Pressing Ctrl/Cmd-/ (`secondary-/`) again uncomments the line.
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("secondary-/", cx);
        })
        .expect("the window is open");
        cx.run_until_parked();

        let uncommented = cx.read(|cx| {
            view.read(cx)
                .selected
                .as_ref()
                .expect("the panels are open")
                .editor
                .read(cx)
                .shown_body(cx)
        });
        assert_eq!(uncommented, "{\n  \"a\": 1,\n  \"b\": 2\n}");
    }

    #[gpui_kit::test]
    async fn collapsible_sidebar_and_vertical_split_preserve_focus_at_720px(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let collection = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let sign_out: SignOut = Arc::new(|| Box::pin(async {}));
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
            AppStore::init(
                store.storage(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras {
                    sign_out: Some(sign_out),
                    ..Extras::default()
                },
                cx,
            );
        });
        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(720.), px(600.)), |window, cx| {
                let state = cx.new(|cx| {
                    let sender = AppStore::global(cx).sender(cx);
                    WorkspaceState::new(sender, collection, cx)
                });
                let workspace = cx.new(|cx| WorkspaceView::with_state(state, window, cx));
                view = Some(workspace.clone());
                Root::new(workspace, window, cx)
            })
            .into();
        let view = view.expect("built");
        cx.run_until_parked();

        // Empty-selection view: collapsing the sidebar hides TreePanel and
        // surfaces the recovery button so users are never stranded.
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("tree-new").is_some());
            assert!(window.try_find("workspace-expand-sidebar").is_none());
            window.press("secondary-b", cx);
            window.render_frame(cx);
            assert!(window.try_find("tree-new").is_none());
            assert!(window.try_find("workspace-expand-sidebar").is_some());
            window.press("secondary-b", cx);
            window.render_frame(cx);
            assert!(window.try_find("tree-new").is_some());
        })
        .expect("empty selection sidebar toggle");

        // Create an API and check horizontal -> vertical split and sidebar toggle.
        let state = cx.read(|cx| view.read(cx).state.clone());
        state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
        cx.run_until_parked();

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("workspace-toggle-sidebar").is_some());
            assert!(window.try_find("workspace-toggle-split").is_some());
            let req = window.find("request-method").bounds();
            let resp = window.find("response-history").bounds();
            assert!(
                req.right() <= resp.left() + px(4.),
                "horizontal split places request left of response ({req:?} vs {resp:?})"
            );

            // Switch to vertical split (`secondary-\`) and verify v_resizable
            // stacks RequestEditor above ResponsePanel and preserves focus tracking.
            window.press("secondary-\\", cx);
            window.render_frame(cx);
            assert!(AppStore::global(cx).state().read(cx).prefs().columns.vertical_split);
            let req = window.find("request-method").bounds();
            let resp = window.find("response-history").bounds();
            assert!(
                req.bottom() <= resp.top() + px(4.),
                "vertical split places request above response ({req:?} vs {resp:?})"
            );

            let selected = view.read(cx).selected.as_ref().expect("selected");
            let editor = selected.editor.clone();
            let editor_focus = selected.editor_focus.clone();
            editor.update(cx, |editor, cx| editor.focus_uri_now(window, cx));
            window.render_frame(cx);
            assert!(
                editor_focus.contains_focused(window, cx),
                "v_resizable keeps editor focus tracking intact"
            );

            // Resize vertical split via preset share and verify persistence.
            view.update(cx, |view, cx| view.set_editor_share(0.3, window, cx));
            window.render_frame(cx);
            let ratio = AppStore::global(cx).state().read(cx).prefs().columns.editor_ratio;
            assert!((ratio - 0.3).abs() < 0.05, "expected ~0.3 vertical ratio, got {ratio}");

            // Collapse sidebar with editor open: Request + Response span full width,
            // and clicking the header split toggle returns to horizontal split.
            window.click("workspace-toggle-sidebar", cx);
            window.render_frame(cx);
            assert!(window.try_find("tree-new").is_none());
            assert!(AppStore::global(cx).state().read(cx).prefs().columns.tree_collapsed);
            window.click("workspace-toggle-split", cx);
            window.render_frame(cx);
            assert!(!AppStore::global(cx).state().read(cx).prefs().columns.vertical_split);
            let req = window.find("request-method").bounds();
            let resp = window.find("response-history").bounds();
            assert!(
                req.right() <= resp.left() + px(4.),
                "toggling back places request left of response ({req:?} vs {resp:?})"
            );
        })
        .expect("workspace split and collapse assertions");
    }
}
