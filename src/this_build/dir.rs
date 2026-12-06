//! B12: platform-gated directory YAML and web zip I/O.

#[cfg(not(target_family = "wasm"))]
pub fn picks_directories() -> bool {
    true
}
#[cfg(target_family = "wasm")]
pub fn picks_directories() -> bool {
    false
}

#[cfg(not(target_family = "wasm"))]
pub fn read_dir_yaml(dir: &std::path::Path) -> Result<Vec<(String, String)>, String> {
    desktop::read_dir_yaml(dir)
}
#[cfg(target_family = "wasm")]
pub fn read_dir_yaml(_: &std::path::Path) -> Result<Vec<(String, String)>, String> {
    Err("a page cannot read folders".into())
}

#[cfg(not(target_family = "wasm"))]
pub fn write_dir_export(
    chosen_dir: &std::path::Path,
    slug: &str,
    files: &[(String, String)],
) -> Result<String, String> {
    desktop::write_dir_export(chosen_dir, slug, files)
}
#[cfg(target_family = "wasm")]
pub fn write_dir_export(_: &std::path::Path, _: &str, _: &[(String, String)]) -> Result<String, String> {
    Err("a page writes a zip archive instead".into())
}

#[cfg(not(target_family = "wasm"))]
pub fn pick_zip_bytes() -> futures::channel::oneshot::Receiver<Option<Result<Vec<u8>, String>>> {
    let (sender, receiver) = futures::channel::oneshot::channel();
    let _ = sender.send(None);
    receiver
}
#[cfg(target_family = "wasm")]
pub fn pick_zip_bytes() -> futures::channel::oneshot::Receiver<Option<Result<Vec<u8>, String>>> {
    web::pick_zip()
}

#[cfg(not(target_family = "wasm"))]
mod desktop {
    use cyberapi_service::dir_zip::{MAX_ZIP_ENTRIES, MAX_ZIP_TOTAL_BYTES};
    use std::path::{Path, PathBuf};

    pub(super) fn read_dir_yaml(root: &Path) -> Result<Vec<(String, String)>, String> {
        let mut stack = vec![root.to_path_buf()];
        let mut files = Vec::new();
        let mut total_bytes = 0usize;

        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
            for entry in entries {
                let entry = entry.map_err(|error| format!("{}: {error}", dir.display()))?;
                let file_name = entry.file_name();
                let name = file_name.to_string_lossy();
                if name.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                let kind = entry
                    .file_type()
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                if kind.is_dir() {
                    stack.push(path);
                    continue;
                }
                if !kind.is_file() {
                    continue;
                }
                let lower = name.to_ascii_lowercase();
                if !lower.ends_with(".yaml") && !lower.ends_with(".yml") {
                    continue;
                }
                if files.len() >= MAX_ZIP_ENTRIES {
                    return Err(format!(
                        "too many YAML files under {} (max {MAX_ZIP_ENTRIES})",
                        root.display()
                    ));
                }
                let text = std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
                total_bytes = total_bytes.saturating_add(text.len());
                if total_bytes > MAX_ZIP_TOTAL_BYTES {
                    return Err(format!("YAML files under {} exceed size limit", root.display()));
                }
                let rel = path
                    .strip_prefix(root)
                    .map_err(|error| format!("{}: {error}", path.display()))?
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push((rel, text));
            }
        }
        Ok(files)
    }

    pub(super) fn write_dir_export(
        chosen_dir: &Path,
        slug: &str,
        files: &[(String, String)],
    ) -> Result<String, String> {
        let target = pick_export_target(chosen_dir, slug)?;
        prune_stale_yaml(&target, files);
        for (rel, content) in files {
            let full = target.join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
            }
            std::fs::write(&full, content.as_bytes()).map_err(|error| format!("{}: {error}", full.display()))?;
        }
        Ok(target.display().to_string())
    }

    fn pick_export_target(chosen_dir: &Path, slug: &str) -> Result<PathBuf, String> {
        let has_root = chosen_dir.join(cyberapi_core::dir_format::ROOT_FILE).is_file();
        let is_empty = std::fs::read_dir(chosen_dir)
            .map_err(|error| format!("{}: {error}", chosen_dir.display()))?
            .next()
            .is_none();
        if has_root || is_empty {
            return Ok(chosen_dir.to_path_buf());
        }
        let base = if slug.trim().is_empty() { "project" } else { slug.trim() };
        for attempt in 0..10 {
            let candidate = if attempt == 0 {
                chosen_dir.join(base)
            } else {
                chosen_dir.join(format!("{base}-{attempt}"))
            };
            if !candidate.exists() {
                std::fs::create_dir_all(&candidate).map_err(|error| format!("{}: {error}", candidate.display()))?;
                return Ok(candidate);
            }
        }
        Err(format!("{base} and nine more folders like it exist already"))
    }

    fn prune_stale_yaml(target: &Path, files: &[(String, String)]) {
        let expected: std::collections::HashSet<&str> = files.iter().map(|(rel, _)| rel.as_str()).collect();
        let mut dirs_with_removed = std::collections::HashSet::new();
        let mut scan = vec![target.to_path_buf()];
        while let Some(dir) = scan.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    scan.push(path);
                    continue;
                }
                if !entry.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                let lower = name_str.to_ascii_lowercase();
                if (lower.ends_with(".yaml") || lower.ends_with(".yml"))
                    && let Ok(rel) = path.strip_prefix(target)
                {
                    let rel_norm = rel.to_string_lossy().replace('\\', "/");
                    if !expected.contains(rel_norm.as_str()) {
                        let _ = std::fs::remove_file(&path);
                        if let Some(parent) = path.parent() {
                            dirs_with_removed.insert(parent.to_path_buf());
                        }
                    }
                }
            }
        }
        let mut prune: Vec<PathBuf> = dirs_with_removed.into_iter().collect();
        prune.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for dir in prune {
            if dir != target && std::fs::read_dir(&dir).is_ok_and(|mut it| it.next().is_none()) {
                let _ = std::fs::remove_dir(&dir);
            }
        }
    }
}

#[cfg(target_family = "wasm")]
mod web {
    use wasm_bindgen::JsCast as _;

    pub(super) fn pick_zip() -> futures::channel::oneshot::Receiver<Option<Result<Vec<u8>, String>>> {
        use std::sync::{Arc, Mutex};
        use wasm_bindgen::closure::Closure;

        let (sender, receiver) = futures::channel::oneshot::channel();
        let slot: Arc<Mutex<Option<futures::channel::oneshot::Sender<Option<Result<Vec<u8>, String>>>>>> =
            Arc::new(Mutex::new(Some(sender)));
        let answer_zip = |slot: &Mutex<Option<futures::channel::oneshot::Sender<Option<Result<Vec<u8>, String>>>>>,
                          value: Option<Result<Vec<u8>, String>>| {
            if let Ok(mut guard) = slot.lock()
                && let Some(sender) = guard.take()
            {
                let _ = sender.send(value);
            }
        };
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            answer_zip(&slot, None);
            return receiver;
        };
        let input = match document.create_element("input") {
            Ok(element) => match element.dyn_into::<web_sys::HtmlInputElement>() {
                Ok(input) => input,
                Err(_) => {
                    answer_zip(&slot, None);
                    return receiver;
                }
            },
            Err(_) => {
                answer_zip(&slot, None);
                return receiver;
            }
        };
        input.set_type("file");
        input.set_accept(".zip,application/zip");
        if let Some(body) = document.body() {
            let _ = body.append_child(&input);
        }

        let cancel_slot = Arc::clone(&slot);
        let input_for_cancel = input.clone();
        let on_cancel = Closure::once(move |_event: web_sys::Event| {
            let _ = input_for_cancel.remove();
            answer_zip(&cancel_slot, None);
        });
        let _ = input.add_event_listener_with_callback("cancel", on_cancel.as_ref().unchecked_ref());
        on_cancel.forget();

        let changed_slot = Arc::clone(&slot);
        let input_for_change = input.clone();
        let on_change = Closure::once(move |_event: web_sys::Event| {
            let _ = input_for_change.remove();
            let Some(file) = input_for_change.files().and_then(|list| list.get(0)) else {
                answer_zip(&changed_slot, None);
                return;
            };
            if file.size() as u64 > crate::this_build::PAGE_FILE_LIMIT {
                answer_zip(
                    &changed_slot,
                    Some(Err(format!(
                        "zip archive exceeds the {} MiB browser limit",
                        crate::this_build::PAGE_FILE_LIMIT / (1024 * 1024)
                    ))),
                );
                return;
            }
            let Ok(reader) = web_sys::FileReader::new() else {
                answer_zip(&changed_slot, None);
                return;
            };
            let loaded_slot = Arc::clone(&changed_slot);
            let reader_for_load = reader.clone();
            let on_load = Closure::once(move |_event: web_sys::Event| {
                let bytes = reader_for_load.result().ok().and_then(|value| {
                    if value.is_null() || value.is_undefined() {
                        None
                    } else {
                        Some(js_sys::Uint8Array::new(&value).to_vec())
                    }
                });
                match bytes {
                    Some(bytes) => answer_zip(&loaded_slot, Some(Ok(bytes))),
                    None => answer_zip(&loaded_slot, None),
                }
            });
            reader.set_onload(Some(on_load.as_ref().unchecked_ref()));
            on_load.forget();
            if reader.read_as_array_buffer(&file).is_err() {
                answer_zip(&changed_slot, None);
            }
        });
        input.set_onchange(Some(on_change.as_ref().unchecked_ref()));
        on_change.forget();
        input.click();
        receiver
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn dir_export_and_read_round_trip_and_prune_stale_yaml() {
        let parent = tempfile::tempdir().expect("tempdir");
        let existing_export = parent.path().join("my-proj");
        std::fs::create_dir_all(existing_export.join(".git")).expect("mkdir .git");
        std::fs::create_dir_all(existing_export.join("old-folder")).expect("mkdir old");
        std::fs::write(existing_export.join(".git/HEAD"), "ref: refs/heads/main\n").expect("git head");
        std::fs::write(existing_export.join("cyberapi.yaml"), "version: 27\n").expect("root");
        std::fs::write(existing_export.join("old-folder/_folder.yaml"), "stale").expect("stale");

        let new_files = vec![
            ("cyberapi.yaml".into(), "version: 27\nid: 01TEST\nname: Test\n".into()),
            ("users/get.yaml".into(), "id: 01API\nname: Get\n".into()),
        ];
        let written = write_dir_export(&existing_export, "my-proj", &new_files).expect("write");
        assert_eq!(written, existing_export.display().to_string());
        assert!(!existing_export.join("old-folder").exists(), "stale folder pruned");
        assert!(existing_export.join(".git/HEAD").exists(), ".git preserved");

        let mut read_back = read_dir_yaml(&existing_export).expect("read");
        read_back.sort();
        let mut expected = new_files.clone();
        expected.sort();
        assert_eq!(read_back, expected);

        let downloads = tempfile::tempdir().expect("downloads");
        std::fs::write(downloads.path().join("other.txt"), "hi").expect("other file");
        let nested = write_dir_export(downloads.path(), "orders-api", &new_files).expect("write nested");
        assert_eq!(PathBuf::from(nested), downloads.path().join("orders-api"));
    }
}
