//! B12: YAML directory / zip loading, ID-alignment vs copy resolution,
//! and interactive `ProjectDiffView` preview inside [`super::import_dialog`].

use super::project_diff::ProjectDiffView;
use crate::states::WorkspaceState;
use cyberapi_core::CollectionId;
use cyberapi_core::dir_format::{self, DirFormatError, DirProject};
use cyberapi_core::sync::ProjectConfig;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncWindowContext, Entity, IntoElement as _, ParentElement as _, Styled as _,
    WeakEntity, div, px,
};
use rust_i18n::t;
use std::path::Path;

/// Where a picked directory / zip will be applied on submit.
#[derive(Clone)]
pub(crate) enum DirImportTarget {
    Workspace {
        state: WeakEntity<WorkspaceState>,
        collection_id: CollectionId,
        is_server_copy: bool,
        local_item_count: usize,
    },
    NewProject,
}

/// Parsed B12 project configuration ready for preview & confirmation.
pub(crate) struct LoadedDirImport {
    pub label: String,
    pub same_project: bool,
    pub is_new_project: bool,
    pub is_server_copy: bool,
    pub local_item_count: usize,
    pub effective: ProjectConfig,
    pub diff: Entity<ProjectDiffView>,
}

/// Whether `path` picked in the file picker should open as a B12 directory/zip.
pub(crate) fn is_dir_import_file(path: &Path) -> bool {
    let lower = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    lower == dir_format::ROOT_FILE || lower.ends_with(".zip")
}

/// Parses relative YAML `(path, text)` entries with user-facing B12 errors.
pub(crate) fn parse_dir_files(files: &[(String, String)]) -> Result<DirProject, String> {
    dir_format::parse_dir(files).map_err(|error| match error {
        DirFormatError::NewerVersion { found, supported } => {
            t!("import.dir_newer_version", found = found, supported = supported).to_string()
        }
        DirFormatError::MissingRoot => t!("import.dir_missing_root").to_string(),
        other => t!("import.dir_unreadable", why = other.to_string()).to_string(),
    })
}

pub(crate) fn load_directory_project(dir: &Path) -> Result<(String, DirProject), String> {
    let label = dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| dir.display().to_string());
    let files = crate::this_build::read_dir_yaml(dir)?;
    let parsed = parse_dir_files(&files)?;
    Ok((label, parsed))
}

pub(crate) fn load_file_project(path: &Path) -> Result<(String, DirProject), String> {
    let lower = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if lower == dir_format::ROOT_FILE {
        let dir = path.parent().unwrap_or(path);
        return load_directory_project(dir);
    }
    let label = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string());
    let bytes = crate::this_build::read_bytes(path)?;
    unpack_and_parse_zip(label, &bytes)
}

pub(crate) fn unpack_and_parse_zip(label: String, bytes: &[u8]) -> Result<(String, DirProject), String> {
    let files = cyberapi_service::dir_zip::unpack_dir_zip(bytes)?;
    let parsed = parse_dir_files(&files)?;
    Ok((label, parsed))
}

/// Resolves exact-ID vs remapped-ID config and starts `ProjectDiffView`.
pub(crate) fn build_loaded_dir_import(
    label: String,
    parsed: DirProject,
    target: &DirImportTarget,
    old: ProjectConfig,
    cx: &mut App,
) -> LoadedDirImport {
    let (same_project, is_new_project, is_server_copy, local_item_count, effective) = match target {
        DirImportTarget::Workspace {
            collection_id,
            is_server_copy,
            local_item_count,
            ..
        } => {
            let same = parsed.id == *collection_id;
            let effective = if same {
                parsed.config
            } else {
                dir_format::remap_ids(&parsed.config, cyberapi_store::new_ulid)
            };
            (same, false, *is_server_copy, *local_item_count, effective)
        }
        DirImportTarget::NewProject => (
            false,
            true,
            false,
            0,
            dir_format::remap_ids(&parsed.config, cyberapi_store::new_ulid),
        ),
    };
    let diff = cx.new(|cx| {
        ProjectDiffView::new(
            old,
            effective.clone(),
            t!("versions.unchanged").to_string(),
            px(280.),
            cx,
        )
    });
    LoadedDirImport {
        label,
        same_project,
        is_new_project,
        is_server_copy,
        local_item_count,
        effective,
        diff,
    }
}

/// Loads `old` (when updating an existing workspace) and finalizes the preview.
pub(crate) async fn finish_dir_load(
    loaded: Result<(String, DirProject), String>,
    target: DirImportTarget,
    cx: &mut AsyncWindowContext,
) -> Result<LoadedDirImport, String> {
    let missing = || {
        crate::i18n::store_error(&cyberapi_store::StoreError::NotFound {
            what: cyberapi_store::Entity::Collection,
            id: String::new(),
        })
    };
    let (label, parsed) = loaded?;
    let old = match &target {
        DirImportTarget::Workspace { state, .. } => {
            let config_task = cx
                .update(|_, cx| state.upgrade().map(|ws| ws.read(cx).full_syncable_config(cx)))
                .ok()
                .flatten()
                .ok_or_else(missing)?;
            config_task.await.map_err(|error| crate::i18n::store_error(&error))?
        }
        DirImportTarget::NewProject => ProjectConfig::default(),
    };
    cx.update(|_, cx| build_loaded_dir_import(label, parsed, &target, old, cx))
        .map_err(|_| missing())
}

/// Renders the directory summary bar, ID-alignment banner, and diff viewer.
pub(crate) fn render_preview(loaded: &LoadedDirImport, actions: AnyElement, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let project_title = if loaded.effective.name.trim().is_empty() {
        loaded.label.clone()
    } else {
        loaded.effective.name.clone()
    };
    let summary = t!(
        "import.dir_summary",
        label = loaded.label,
        apis = crate::i18n::counted("workspace.api", loaded.effective.apis.len()),
        folders = crate::i18n::counted("import.folder", loaded.effective.folders.len()),
        environments = crate::i18n::counted("import.environment", loaded.effective.environments.len()),
    )
    .to_string();

    let (banner_bg, banner_border, banner_fg, hint) = if loaded.same_project {
        let msg = if loaded.is_server_copy {
            t!("import.dir_same_server_hint").to_string()
        } else {
            t!("import.dir_same_project_hint").to_string()
        };
        (theme.secondary, theme.border, theme.foreground, msg)
    } else if loaded.is_new_project {
        (
            theme.secondary,
            theme.border,
            theme.foreground,
            t!("import.dir_new_project_hint").to_string(),
        )
    } else {
        (
            theme.warning.opacity(0.12),
            theme.warning.opacity(0.45),
            theme.warning,
            t!("import.dir_different_project_hint").to_string(),
        )
    };

    let local_note = (loaded.same_project && loaded.is_server_copy && loaded.local_item_count > 0)
        .then(|| t!("import.dir_local_items_kept", count = loaded.local_item_count).to_string());

    v_flex()
        .gap_2p5()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .justify_between()
                .child(
                    v_flex()
                        .gap_0p5()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_sm()
                                .font_semibold()
                                .child(crate::views::ellipsis_text(project_title)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_xs()
                                .text_color(muted)
                                .child(crate::views::ellipsis_text(summary)),
                        ),
                )
                .child(actions),
        )
        .child(
            v_flex()
                .gap_1()
                .px_2p5()
                .py_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(banner_border)
                .bg(banner_bg)
                .child(div().text_xs().text_color(banner_fg).child(hint))
                .when_some(local_note, |this, note| {
                    this.child(div().text_xs().text_color(muted).child(note))
                }),
        )
        .child(
            div()
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius)
                .p_2()
                .child(loaded.diff.clone()),
        )
        .into_any_element()
}
