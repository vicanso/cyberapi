//! Zip packing and unpacking for CyberAPI YAML directory exports (`B12`),
//! shared between the web build (`wasm32`) and `cyberapi-cli`.

use cyberapi_core::dir_format::DirFormatError;
use std::io::{Cursor, Read as _, Write as _};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Safety limits for unpacking user-supplied directory archives.
pub const MAX_ZIP_ENTRIES: usize = 4_096;
pub const MAX_ZIP_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const MAX_SINGLE_FILE_BYTES: usize = 16 * 1024 * 1024;

/// Packs `(relative_path, yaml_content)` pairs into a deterministic deflated zip archive.
pub fn pack_dir_zip(files: &[(String, String)]) -> Result<Vec<u8>, String> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    for (path, content) in files {
        zip.start_file(path, options).map_err(|e| e.to_string())?;
        zip.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}

/// Extracts `(relative_path, yaml_content)` entries from a directory-format zip archive
/// while skipping hidden files/dirs (`.git`, `__MACOSX`) and rejecting path traversal.
pub fn unpack_dir_zip(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!("zip archive has too many entries (max {MAX_ZIP_ENTRIES})"));
    }
    let mut files = Vec::new();
    let mut total_bytes: usize = 0;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry.name().map_err(|e| e.to_string())?.replace('\\', "/");
        let trimmed = raw_name.trim_start_matches("./").trim_start_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let segments: Vec<&str> = trimmed.split('/').collect();
        if segments.contains(&"..") {
            return Err(DirFormatError::UnsafePath { path: raw_name }.to_string());
        }
        if segments.iter().any(|seg| seg.starts_with('.') || *seg == "__MACOSX") {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if !lower.ends_with(".yaml") && !lower.ends_with(".yml") {
            continue;
        }
        let mut buf = Vec::new();
        let mut limited = (&mut entry).take((MAX_SINGLE_FILE_BYTES + 1) as u64);
        limited.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        if buf.len() > MAX_SINGLE_FILE_BYTES {
            return Err(format!("{trimmed} exceeds maximum file size"));
        }
        total_bytes = total_bytes.saturating_add(buf.len());
        if total_bytes > MAX_ZIP_TOTAL_BYTES {
            return Err(format!(
                "zip archive YAML contents exceed maximum size ({} MiB)",
                MAX_ZIP_TOTAL_BYTES / (1024 * 1024)
            ));
        }
        let text = String::from_utf8(buf).map_err(|_| format!("{trimmed} is not valid UTF-8"))?;
        files.push((trimmed.to_string(), text));
    }

    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::CollectionId;
    use cyberapi_core::ItemId;
    use cyberapi_core::dir_format::{export_dir, parse_dir};
    use cyberapi_core::model::{ApiSetting, HttpMethod, HttpRequest};
    use cyberapi_core::sync::ProjectConfig;

    #[test]
    fn dir_zip_round_trips_and_skips_macos_and_git_noise() {
        let cid = CollectionId::new("01JZIPCOL00000000000000001");
        let api_id = ItemId::new("01JZIPAPI00000000000000001");
        let config = ProjectConfig {
            name: "Zip Test".into(),
            apis: vec![ApiSetting {
                id: api_id.clone(),
                collection: cid.clone(),
                name: "Ping".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://example.com/ping".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec![api_id.clone()],
            ..Default::default()
        };

        let exported = export_dir(&cid, &config);
        let zip_bytes = pack_dir_zip(&exported).expect("pack");
        let unpacked = unpack_dir_zip(&zip_bytes).expect("unpack");
        let parsed = parse_dir(&unpacked).expect("parse");
        assert_eq!(parsed.id, cid);
        assert_eq!(parsed.config, config);

        // Also test archive wrapped in a top-level directory alongside `.git/` and `__MACOSX/`.
        let mut noisy: Vec<(String, String)> = exported.into_iter().map(|(p, c)| (format!("bundle/{p}"), c)).collect();
        noisy.push(("__MACOSX/bundle/._cyberapi.yaml".into(), "noise".into()));
        noisy.push(("bundle/.git/HEAD".into(), "ref: refs/heads/main\n".into()));
        let noisy_zip = pack_dir_zip(&noisy).expect("pack noisy");
        let parsed_noisy = parse_dir(&unpack_dir_zip(&noisy_zip).expect("unpack noisy")).expect("parse noisy");
        assert_eq!(parsed_noisy.id, cid);
        assert_eq!(parsed_noisy.config, config);
    }
}
