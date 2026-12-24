//! Importing into a project (M10): paste or pick the text, see what it is,
//! import it under a folder or on the top level — or, from the projects
//! page, as a new project (#65).

use super::import_dir_preview::{self, DirImportTarget, LoadedDirImport};
use crate::states::WorkspaceState;
use crate::this_build;
use crate::views::name_dialog::ok_button;
use cyberapi_core::ItemId;
use cyberapi_core::import::{self, Format, ImportBundle};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::tree::TreeData;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Paste};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Render, SharedString, Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};
use rust_i18n::t;
use std::rc::Rc;
use std::sync::Arc;

/// A text longer than this is not put in the editor whole. The editor lays
/// out and colours everything it holds at once, on the main thread: a few
/// megabytes kept the dialog blank for seconds. Such a text is held beside
/// the editor and imported as it is; the editor shows its start.
const HELD_ABOVE: usize = 256 * 1024;
/// How much of a held text the editor shows.
const HELD_SHOWN: usize = 64 * 1024;

/// B3: the text, when it is an address to fetch what to import from: one
/// http or https URL, nothing around it.
pub(crate) fn address(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    let scheme = |prefix: &str| {
        trimmed
            .get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    };
    ((scheme("http://") || scheme("https://")) && !trimmed.contains(char::is_whitespace)).then_some(trimmed)
}

/// F10.1: what the clipboard holds, when it looks like something to import
/// — JSON, formatted, a cURL command, an OpenAPI or Swagger document in
/// YAML (#59), a Bruno file or an OpenCollection document (B5), or an
/// address to fetch one from (B3), as it is; nothing otherwise.
fn importable(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(address) = address(trimmed) {
        return address.to_string();
    }
    // `get`, not a slice: four bytes may end inside a character.
    if trimmed.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("curl")) {
        return trimmed.to_string();
    }
    let looks_json =
        (trimmed.starts_with('{') && trimmed.ends_with('}')) || (trimmed.starts_with('[') && trimmed.ends_with(']'));
    if !looks_json {
        return match import::detect(trimmed) {
            Ok((
                Format::Swagger | Format::OpenApi | Format::Bruno | Format::OpenCollection | Format::GraphQlSdl,
                _,
            )) => trimmed.to_string(),
            _ => String::new(),
        };
    }
    // Too big to show whole, so not worth indenting either: it would only
    // grow, and stays as it came.
    if trimmed.len() > HELD_ABOVE {
        return match serde_json::from_str::<serde::de::IgnoredAny>(trimmed) {
            Ok(_) => trimmed.to_string(),
            Err(_) => String::new(),
        };
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(json) => cyberapi_core::format::json(&json),
        Err(_) => String::new(),
    }
}

/// The start of a held text, for the editor.
fn shown_start(text: &str) -> &str {
    &text[..text.floor_char_boundary(HELD_SHOWN)]
}

fn format_name(format: Format) -> &'static str {
    match format {
        Format::Curl => "cURL",
        Format::Postman => "Postman",
        Format::PostmanEnvironment => "Postman environment",
        Format::Insomnia => "Insomnia",
        Format::Swagger => "Swagger 2.0",
        Format::OpenApi => "OpenAPI 3",
        Format::Har => "HAR",
        Format::Hoppscotch => "Hoppscotch",
        Format::HoppscotchEnvironment => "Hoppscotch environment",
        Format::ThunderClient => "Thunder Client",
        Format::ThunderClientEnvironment => "Thunder Client environment",
        Format::Yaak => "Yaak",
        Format::Apidog => "Apidog",
        Format::Bruno => "Bruno",
        Format::OpenCollection => "OpenCollection",
        Format::Paw => "Paw / RapidAPI",
        Format::GraphQlSdl => "GraphQL SDL",
        Format::Http => ".http",
        Format::HttpEnvironment => "HTTP Client environment",
        Format::CyberApi => "CyberAPI",
    }
}

/// What a text would import, said in a line; or why it would not.
type Found = Result<String, String>;

/// B3: the project an import goes into, as it was when the dialog opened,
/// where in it, and its active environment variables (#84).
struct MergeInto {
    tree: TreeData,
    parent: Option<ItemId>,
    environment: Vec<(String, String)>,
}

/// F10.2 before importing: what the text is and what it holds, or why it
/// is nothing to import (`None` for no text); and, going into a project,
/// how many of its APIs the project has already (B3), which ones (#84), and
/// how many items could not be imported as-is (M1).
fn describe(text: &str, into: Option<&MergeInto>) -> (Option<Found>, usize, Vec<String>, usize) {
    if text.trim().is_empty() {
        return (None, 0, Vec::new(), 0);
    }
    let format = match import::detect(text) {
        Ok((format, _)) => format_name(format),
        Err(failure) => {
            return (
                Some(Err(
                    t!("import.unreadable", why = crate::i18n::import_error(&failure)).to_string()
                )),
                0,
                Vec::new(),
                0,
            );
        }
    };
    let mut known = 0;
    let mut matched_uris = Vec::new();
    let mut lost = 0;
    let found = match import::parse(text) {
        Ok(bundle) => {
            lost = bundle.lost.len();
            if let Some(into) = into {
                let imported_vars = bundle.all_environment();
                known = import::merge::merge_with_vars(
                    &into.tree,
                    into.parent.as_ref(),
                    &bundle.items,
                    false,
                    false,
                    &into.environment,
                    &imported_vars,
                )
                .matched;
                if known > 0 {
                    matched_uris = import::merge::matched_summaries_with_vars(
                        &into.tree,
                        into.parent.as_ref(),
                        &bundle.items,
                        &into.environment,
                        &imported_vars,
                    );
                }
            }
            let (apis, folders) = bundle.counts();
            let mut found = t!(
                "import.found",
                format = format,
                apis = crate::i18n::counted("workspace.api", apis),
                folders = crate::i18n::counted("import.folder", folders)
            )
            .to_string();
            if !bundle.environment.is_empty() {
                let variables = crate::i18n::counted("import.variable", bundle.environment.len());
                found += &t!("import.found_variables", variables = variables);
            }
            // B4: named environments, and how the project signs in.
            if !bundle.environments.is_empty() {
                let environments = crate::i18n::counted("import.environment", bundle.environments.len());
                found += &t!("import.found_variables", variables = environments);
            }
            if bundle.auth.signs() {
                found += &t!("import.found_auth");
            }
            Ok(found)
        }
        Err(failure) => Err(t!("import.unreadable", why = crate::i18n::import_error(&failure)).to_string()),
    };
    (Some(found), known, matched_uris, lost)
}

pub fn open_import_dialog(
    state: WeakEntity<WorkspaceState>,
    parent: Option<ItemId>,
    window: &mut Window,
    cx: &mut App,
) {
    // B3: what the project has, to import again into.
    let into = state.upgrade().map(|state| {
        let state = state.read(cx);
        Arc::new(MergeInto {
            tree: state.tree_data().clone(),
            parent: parent.clone(),
            environment: state.environments().into_iter().map(|v| (v.name, v.value)).collect(),
        })
    });
    let dir_target = if parent.is_none() {
        state.upgrade().map(|ws| {
            let read = ws.read(cx);
            DirImportTarget::Workspace {
                state: state.clone(),
                collection_id: read.collection().id.clone(),
                is_server_copy: read.syncs(),
                local_item_count: read.local_members().len(),
            }
        })
    } else {
        None
    };
    let import = move |outcome: ImportOutcome, _: &mut Window, cx: &mut App| {
        let _ = state.update(cx, |state, cx| match outcome {
            ImportOutcome::Bundle {
                bundle,
                again: Some(update),
            } => state.import_again(parent.clone(), *bundle, update, cx),
            ImportOutcome::Bundle { bundle, again: None } => state.import(parent.clone(), *bundle, cx),
            ImportOutcome::Dir(config) => state.apply_dir_import(*config, cx),
        });
    };
    open(
        t!("import.dialog_title").to_string(),
        Rc::new(import),
        into,
        dir_target,
        window,
        cx,
    );
}

/// #65 / B12: what becomes a new project when imported from the dashboard.
#[derive(Clone)]
pub enum ProjectImportSource {
    Bundle(Box<ImportBundle>),
    Dir(Box<ProjectConfig>),
}

/// #65: what is imported becomes a new project; `import` names and makes it.
pub fn open_import_project_dialog(
    import: impl Fn(ProjectImportSource, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let import = move |outcome: ImportOutcome, window: &mut Window, cx: &mut App| {
        let source = match outcome {
            ImportOutcome::Bundle { bundle, .. } => ProjectImportSource::Bundle(bundle),
            ImportOutcome::Dir(config) => ProjectImportSource::Dir(config),
        };
        import(source, window, cx);
    };
    open(
        t!("import.project_title").to_string(),
        Rc::new(import),
        None,
        Some(DirImportTarget::NewProject),
        window,
        cx,
    );
}

enum ImportOutcome {
    Bundle {
        bundle: Box<ImportBundle>,
        again: Option<bool>,
    },
    Dir(Box<ProjectConfig>),
}

/// What the dialog does with the bundle or directory configuration, and
/// whether a bundle is imported again (B3).
type OnImport = Rc<dyn Fn(ImportOutcome, &mut Window, &mut App)>;

/// The dialog's text and what it would import.
struct ImportView {
    editor: Entity<EditorState>,
    /// The whole text, when it is too big for the editor ([`HELD_ABOVE`]):
    /// the editor shows its start, read-only.
    held: Option<SharedString>,
    /// What the text would import, worked out off the main thread whenever
    /// it changes.
    found: Option<Found>,
    /// A picked file that could not be read, or an address that gave
    /// nothing.
    error: Option<String>,
    /// B3: the text is an address, to fetch what to import from.
    address: Option<String>,
    /// B3: the project imported into; how many of the text's APIs it has
    /// already; which ones (#84); whether those are updated. Updating is
    /// the default, so a later import follows added and removed fields
    /// and descriptions the source now gives.
    into: Option<Arc<MergeInto>>,
    dir_target: Option<DirImportTarget>,
    dir_loaded: Option<LoadedDirImport>,
    dir_loading: Option<Task<()>>,
    known: usize,
    matched_uris: Vec<String>,
    lost: usize,
    update: bool,
    fetching: Option<Task<()>>,
    /// B7: the address the text was fetched from, and whether the project
    /// keeps it as its source.
    fetched_from: Option<String>,
    /// What the editor showed of it: the text changed from that is not
    /// the address's any more (BUG-14).
    fetched_shown: Option<SharedString>,
    remember: bool,
    highlighted: &'static str,
    /// The latest `describe`; a newer one drops it.
    describing: Task<()>,
    _changes: Subscription,
}

impl ImportView {
    fn new(
        into: Option<Arc<MergeInto>>,
        dir_target: Option<DirImportTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            crate::views::fix_editor_search(cx);
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .tab_size(crate::views::json_tab())
                // Wrapping measures every line of the text at once.
                .soft_wrap(false)
                .placeholder(t!("import.placeholder").to_string())
        });
        let changes = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = editor.read(cx).value();
                if this.fetched_from.is_some() && this.fetched_shown.as_ref() != Some(&text) {
                    this.fetched_from = None;
                    this.fetched_shown = None;
                }
                this.describe(text, cx);
            }
        });
        Self {
            editor,
            held: None,
            found: None,
            error: None,
            address: None,
            into,
            dir_target,
            dir_loaded: None,
            dir_loading: None,
            known: 0,
            matched_uris: Vec::new(),
            lost: 0,
            update: true,
            fetching: None,
            fetched_from: None,
            fetched_shown: None,
            remember: true,
            highlighted: "json",
            describing: Task::ready(()),
            _changes: changes,
        }
    }

    /// All the text, held or in the editor.
    fn text(&self, cx: &App) -> SharedString {
        self.held.clone().unwrap_or_else(|| self.editor.read(cx).value())
    }

    /// Puts `text` in place of what the dialog had: a big one is held, and
    /// the editor shows its start.
    fn fill(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.fetched_from = None;
        self.fetched_shown = None;
        let held = text.len() > HELD_ABOVE;
        let shown = if held {
            shown_start(&text).to_string()
        } else {
            text.clone()
        };
        self.held = held.then(|| text.into());
        self.editor.update(cx, |editor, cx| {
            editor.set_readonly(held, cx);
            editor.set_value(shown, window, cx);
        });
        // `set_value` says nothing of the change.
        let text = self.text(cx);
        self.describe(text, cx);
    }

    /// What `text` would import, worked out in the background: parsing a
    /// big collection twice takes long enough to be felt.
    fn describe(&mut self, text: SharedString, cx: &mut Context<Self>) {
        // A cURL command, or YAML, is no JSON to colour.
        let language = if text.trim_start().starts_with(['{', '[']) {
            "json"
        } else {
            "text"
        };
        if language != self.highlighted {
            self.highlighted = language;
            self.editor
                .update(cx, |editor, cx| editor.set_highlighter(language, cx));
        }
        if text.trim().is_empty() {
            self.found = None;
            self.known = 0;
            self.matched_uris.clear();
            self.lost = 0;
            self.address = None;
            self.describing = Task::ready(());
            cx.notify();
            return;
        }
        // An address imports nothing itself: what it holds does, fetched.
        self.address = address(&text).map(str::to_string);
        if self.address.is_some() {
            self.found = Some(Ok(t!("import.fetch_hint").to_string()));
            self.known = 0;
            self.matched_uris.clear();
            self.lost = 0;
            self.describing = Task::ready(());
            cx.notify();
            return;
        }
        let into = self.into.clone();
        let found = cx.background_spawn(async move { describe(&text, into.as_deref()) });
        self.describing = cx.spawn(async move |this, cx| {
            let (found, known, matched_uris, lost) = found.await;
            let _ = this.update(cx, |this, cx| {
                this.found = found;
                this.known = known;
                this.matched_uris = matched_uris;
                this.lost = lost;
                cx.notify();
            });
        });
    }

    /// A paste the editor could not take quickly is held instead: a big
    /// text, or anything while a text is held. A small one is the editor's
    /// own paste.
    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        // The desktop answers at once.
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            if self.held.is_some() || text.len() > HELD_ABOVE {
                cx.stop_propagation();
                self.fill(text, window, cx);
            }
            return;
        }
        // A page's synchronous read is always empty. Asked now, while the
        // paste still counts as the reader's, the editor's own paste could
        // not tell a big text in time, so this one does both.
        cx.stop_propagation();
        let read = cx.read_from_clipboard_async();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(item)) = read.await else { return };
            let Some(text) = item.text() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.held.is_some() || text.len() > HELD_ABOVE {
                    this.fill(text, window, cx);
                } else {
                    this.editor.update(cx, |editor, cx| editor.replace(text, window, cx));
                }
            });
        })
        .detach();
    }

    /// B3: what the address holds, in its place.
    fn fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = self.address.clone() else { return };
        if self.fetching.is_some() {
            return;
        }
        let fetched = crate::states::AppStore::global(cx).fetch_text(url.clone(), cx);
        self.error = None;
        self.fetching = Some(cx.spawn_in(window, async move |this, cx| {
            let fetched = fetched.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.fetching = None;
                match fetched {
                    Ok(text) => {
                        this.fill(text, window, cx);
                        this.fetched_from = Some(url);
                        this.fetched_shown = Some(this.editor.read(cx).value());
                    }
                    Err(why) => {
                        this.error = Some(t!("import.fetch_failed", why = why).to_string());
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    /// B7 / B9: what keeping the address fetched from as the project's or
    /// folder's source is called; nothing when nothing was fetched, or it
    /// keeps that address already.
    fn source_choice(&self) -> Option<String> {
        let fetched = self.fetched_from.as_ref()?;
        let for_folder = self.into.as_ref().and_then(|into| into.parent.as_ref());
        let kept = match (self.into.as_ref(), for_folder) {
            (Some(into), Some(folder)) => into
                .tree
                .folders
                .iter()
                .find(|found| &found.id == folder)
                .and_then(|found| found.settings.source.as_ref()),
            (Some(into), None) => into.tree.settings.source.as_ref().map(|source| &source.url),
            (None, _) => None,
        };
        match (kept, for_folder.is_some()) {
            (Some(kept), _) if kept == fetched => None,
            (Some(_), true) => Some(t!("source.replace_folder").to_string()),
            (None, true) => Some(t!("source.remember_folder").to_string()),
            (Some(_), false) => Some(t!("source.replace").to_string()),
            (None, false) => Some(t!("source.remember").to_string()),
        }
    }

    /// B7: the source the import gives the project, when it gives one.
    fn source(&self) -> Option<String> {
        self.fetched_from.clone().filter(|_| self.remember)
    }

    fn pick(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let wants_dir = this
                .read_with(cx, |this, _| {
                    this.dir_target.is_some() && import_dir_preview::is_dir_import_file(&path)
                })
                .unwrap_or(false);
            if wants_dir {
                let parsed = cx.background_spawn(async move { import_dir_preview::load_file_project(&path) });
                let _ = this.update_in(cx, |this, window, cx| this.start_dir_load(parsed, window, cx));
                return;
            }
            let read = cx.background_spawn(async move { this_build::read_text(&path) }).await;
            let _ = this.update_in(cx, |this, window, cx| match read {
                Ok(text) => {
                    this.error = None;
                    this.fill(text, window, cx);
                }
                Err(message) => {
                    this.error = Some(message);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pick_directory(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            let parsed = cx.background_spawn(async move { import_dir_preview::load_directory_project(&dir) });
            let _ = this.update_in(cx, |this, window, cx| this.start_dir_load(parsed, window, cx));
        })
        .detach();
    }

    fn pick_zip(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let picked = this_build::pick_zip_bytes();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(answer)) = picked.await else { return };
            match answer {
                Ok(bytes) => {
                    let parsed = cx.background_spawn(async move {
                        import_dir_preview::unpack_and_parse_zip("archive.cyberapi.zip".into(), &bytes)
                    });
                    let _ = this.update_in(cx, |this, window, cx| this.start_dir_load(parsed, window, cx));
                }
                Err(message) => {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some(message);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn start_dir_load(
        &mut self,
        parsed: Task<Result<(String, cyberapi_core::dir_format::DirProject), String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.dir_target.clone() else {
            return;
        };
        self.error = None;
        self.dir_loading = Some(cx.spawn_in(window, async move |this, cx| {
            let raw = parsed.await;
            let result = import_dir_preview::finish_dir_load(raw, target, cx).await;
            let _ = this.update(cx, |this, cx| {
                this.dir_loading = None;
                match result {
                    Ok(loaded) => {
                        this.error = None;
                        this.dir_loaded = Some(loaded);
                    }
                    Err(message) => {
                        this.dir_loaded = None;
                        this.error = Some(message);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_dir_picker_button(&self, id: &'static str, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        self.dir_target.as_ref()?;
        let loading = self.dir_loading.is_some();
        let button = if this_build::picks_directories() {
            Button::new(id)
                .outline()
                .small()
                .loading(loading)
                .label(t!("import.choose_directory").to_string())
                .on_click(cx.listener(Self::pick_directory))
        } else {
            Button::new(id)
                .outline()
                .small()
                .loading(loading)
                .label(t!("import.choose_zip").to_string())
                .on_click(cx.listener(Self::pick_zip))
        };
        Some(gpui_kit::IntoElement::into_any_element(button))
    }
}

impl Render for ImportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, warning) = (cx.theme().muted_foreground, cx.theme().danger, cx.theme().warning);
        if let Some(loaded) = &self.dir_loaded {
            let actions = gpui_kit::IntoElement::into_any_element(
                h_flex()
                    .gap_2()
                    .when_some(self.render_dir_picker_button("import-dir-again", cx), |row, btn| {
                        row.child(btn)
                    })
                    .child(
                        Button::new("import-dir-back")
                            .outline()
                            .small()
                            .label(t!("import.dir_back_to_text").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dir_loaded = None;
                                this.error = None;
                                cx.notify();
                            })),
                    ),
            );
            return v_flex()
                .gap_2()
                .child(import_dir_preview::render_preview(loaded, actions, cx))
                .when_some(self.error.clone(), |this, message| {
                    this.child(div().text_sm().text_color(danger).child(message))
                });
        }
        let dir_button = self.render_dir_picker_button("import-dir", cx);
        let dir_loading = self.dir_loading.is_some();
        let held = self.held.as_ref().map(|text| {
            t!(
                "import.held",
                size = cyberapi_core::response::format_size(text.len() as u64)
            )
            .to_string()
        });
        v_flex()
            .gap_2()
            .child(div().text_sm().text_color(muted).child(t!("import.hint").to_string()))
            .child(
                div()
                    .h(px(320.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .relative()
                    .capture_action(cx.listener(Self::paste))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(Editor::new(&self.editor).w_full().h_full().bordered(false)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .text_xs()
                            .when_some(held, |this, held| this.child(div().text_color(muted).child(held)))
                            .when(dir_loading && self.found.is_none(), |this| {
                                this.child(div().text_color(muted).child(t!("import.dir_loading").to_string()))
                            })
                            .map(|this| match &self.found {
                                Some(Ok(found)) => this.child(div().text_color(muted).child(found.clone())),
                                Some(Err(why)) => this.child(div().text_color(danger).child(why.clone())),
                                None => this,
                            })
                            .when(self.lost > 0, |this| {
                                this.child(
                                    div().text_color(warning).child(
                                        t!(
                                            "import.lost_preview",
                                            items = crate::i18n::counted("import.report_item", self.lost)
                                        )
                                        .to_string(),
                                    ),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .when(self.address.is_some(), |this| {
                                this.child(
                                    Button::new("import-fetch")
                                        .primary()
                                        .small()
                                        .loading(self.fetching.is_some())
                                        .label(t!("import.fetch").to_string())
                                        .on_click(cx.listener(|this, _, window, cx| this.fetch(window, cx))),
                                )
                            })
                            .when(self.held.is_some(), |this| {
                                this.child(
                                    Button::new("import-clear")
                                        .outline()
                                        .small()
                                        .label(t!("import.clear").to_string())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.fill(String::new(), window, cx);
                                        })),
                                )
                            })
                            .when_some(dir_button, |this, button| this.child(button))
                            .when(this_build::reads_files(), |this| {
                                this.child(
                                    Button::new("import-file")
                                        .outline()
                                        .small()
                                        .label(t!("import.choose_file").to_string())
                                        .on_click(cx.listener(Self::pick)),
                                )
                            }),
                    ),
            )
            // B3: the APIs the project has already, left or updated.
            .when(self.known > 0, |this| {
                let update = self.update;
                this.child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div().text_sm().child(
                                        t!("import.known", apis = crate::i18n::counted("workspace.api", self.known))
                                            .to_string(),
                                    ),
                                )
                                .child(
                                    [t!("import.add_new"), t!("import.update_known")]
                                        .into_iter()
                                        .enumerate()
                                        .fold(
                                            ButtonGroup::new("import-again").compact().small().outline(),
                                            |group, (index, label)| {
                                                group.child(
                                                    Button::new(("import-again", index))
                                                        .label(label.to_string())
                                                        .selected((index == 1) == update),
                                                )
                                            },
                                        )
                                        .on_click(cx.listener(|this, picks: &Vec<usize>, _, cx| {
                                            this.update = picks.first() == Some(&1);
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(!self.matched_uris.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_color(muted)
                                    .child(self.matched_uris.join(" · ")),
                            )
                        })
                        .when(update, |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t!("import.update_note").to_string()),
                            )
                        }),
                )
            })
            // B7: the address fetched from, kept for syncing again.
            .when_some(self.source_choice(), |this, label| {
                this.child(
                    Checkbox::new("import-remember")
                        .checked(self.remember)
                        .label(label)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.remember = *checked;
                            cx.notify();
                        })),
                )
            })
            .when_some(self.error.clone(), |this, message| {
                this.child(div().text_sm().text_color(danger).child(message))
            })
    }
}

fn open(
    title: String,
    import: OnImport,
    into: Option<Arc<MergeInto>>,
    dir_target: Option<DirImportTarget>,
    window: &mut Window,
    cx: &mut App,
) {
    // F10.1: the clipboard, read because the reader asked to import, and
    // asked for now, while that click still counts as theirs: a page may
    // read it only then, through the browser, which may ask the reader
    // first. A page's synchronous read is always empty.
    let clipboard = cx.read_from_clipboard_async();
    let view = cx.new(|cx| ImportView::new(into, dir_target, window, cx));
    let filling = view.downgrade();
    window
        .spawn(cx, async move |cx| {
            // Not readable, or turned down: the reader pastes or picks a file.
            let Ok(Some(item)) = clipboard.await else { return };
            let text = item.text().unwrap_or_default();
            let text = cx.background_spawn(async move { importable(&text) }).await;
            let _ = cx.update(|window, cx| {
                let _ = filling.update(cx, |view, cx| {
                    // What the reader typed, pasted or picked meanwhile stays.
                    if !text.is_empty() && view.text(cx).is_empty() {
                        view.fill(text, window, cx);
                    }
                });
            });
        })
        .detach();
    window.open_dialog(cx, move |dialog, _, cx| {
        let submit = {
            let (view, import) = (view.clone(), import.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let dir_config = view.read(cx).dir_loaded.as_ref().map(|loaded| loaded.effective.clone());
                if let Some(config) = dir_config {
                    import(ImportOutcome::Dir(Box::new(config)), window, cx);
                    return true;
                }
                let (text, again, source, into_folder) = {
                    let view = view.read(cx);
                    (
                        view.text(cx),
                        (view.known > 0).then_some(view.update),
                        view.source(),
                        view.into.as_ref().is_some_and(|into| into.parent.is_some()),
                    )
                };
                match import::parse(&text) {
                    Ok(mut bundle) => {
                        if into_folder {
                            bundle.folder_source = source;
                        } else {
                            bundle.source = source;
                        }
                        import(
                            ImportOutcome::Bundle {
                                bundle: Box::new(bundle),
                                again,
                            },
                            window,
                            cx,
                        );
                        true
                    }
                    // Why shows under the text already (`describe`).
                    Err(_) => false,
                }
            }
        };
        crate::views::design::standard_dialog(dialog, cx)
            .title(title.clone())
            .w(px(720.))
            .child(crate::views::dialog_body(view.clone()))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                    .child(ok_button("import-ok", t!("import.import").to_string(), submit.clone())),
            )
            .on_ok(submit)
    });
}

#[cfg(test)]
#[path = "import_dialog_tests.rs"]
mod tests;
