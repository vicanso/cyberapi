//! Filename slugs and per-directory collision avoidance for the YAML directory format (`B12`).

use std::collections::HashSet;

const MAX_SLUG_CHARS: usize = 80;

const RESERVED_WINDOWS: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Converts an item/project/folder name into a filesystem-safe, human-readable slug.
pub fn slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(MAX_SLUG_CHARS));
    let mut prev_dash = true;
    for ch in name.trim().chars() {
        let keep = ch.is_alphanumeric() || ch == '-' || ch == '_';
        if keep {
            for lower in ch.to_lowercase() {
                if out.chars().count() >= MAX_SLUG_CHARS {
                    break;
                }
                out.push(lower);
            }
            prev_dash = ch == '-';
        } else if !prev_dash && out.chars().count() < MAX_SLUG_CHARS {
            out.push('-');
            prev_dash = true;
        }
        if out.chars().count() >= MAX_SLUG_CHARS {
            break;
        }
    }
    let cleaned = out.trim_matches(['-', '.']).to_string();
    let lower = cleaned.to_ascii_lowercase();
    if cleaned.is_empty() || RESERVED_WINDOWS.contains(&lower.as_str()) {
        "item".to_string()
    } else {
        cleaned
    }
}

/// Returns up to the first 8 characters of `id` for disambiguation suffixes.
pub fn short_id(id: &str) -> &str {
    match id.char_indices().nth(8) {
        Some((idx, _)) => &id[..idx],
        None => id,
    }
}

/// Allocates a unique case-insensitive stem inside a directory, appending `-<id8>`
/// whenever the base slug collides with a reserved stem or an earlier sibling.
pub(crate) fn alloc_stem(used_lower: &mut HashSet<String>, reserved: &[&str], name: &str, id: &str) -> String {
    let base = slug(name);
    let base_lower = base.to_ascii_lowercase();
    let clashes_reserved = reserved.iter().any(|res| res.eq_ignore_ascii_case(&base_lower));
    if !clashes_reserved && used_lower.insert(base_lower) {
        return base;
    }
    let candidate = format!("{base}-{}", short_id(id));
    let candidate_lower = candidate.to_ascii_lowercase();
    if used_lower.insert(candidate_lower) {
        return candidate;
    }
    let fallback = format!("{base}-{id}");
    used_lower.insert(fallback.to_ascii_lowercase());
    fallback
}

/// Sanitizes an owner (team or personal account) name into a safe single directory
/// segment for git mirrors without erasing spaces or non-ASCII team names.
pub(crate) fn safe_owner_segment(name: &str, personal: bool) -> String {
    let fallback = if personal { "user" } else { "team" };
    let all_unsafe = name.trim().split(['/', '\\']).all(|part| {
        let p = part.trim();
        p.is_empty() || p == "." || p == ".." || p.eq_ignore_ascii_case(".git")
    });
    if all_unsafe {
        return fallback.to_string();
    }
    let mut cleaned = String::with_capacity(name.len());
    let mut prev_space = false;
    for ch in name.trim().chars() {
        if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control() {
            cleaned.push('-');
            prev_space = false;
        } else if ch.is_whitespace() {
            if !prev_space {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }
    let trimmed = cleaned.trim_matches(['.', '-', ' ']);
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty() || lower == ".git" || RESERVED_WINDOWS.contains(&lower.as_str()) {
        fallback.to_string()
    } else {
        let mut out: String = trimmed.chars().take(MAX_SLUG_CHARS).collect();
        while out.ends_with(['.', ' ']) {
            out.pop();
        }
        if out.is_empty() { fallback.to_string() } else { out }
    }
}

/// G9: repository-relative project directory for the one-way git mirror:
/// `<team_name or personal-username>/<project-slug>-<id8>`.
pub fn mirror_dir(owner_name: &str, personal: bool, project_name: &str, project_id: &str) -> String {
    let segment = safe_owner_segment(owner_name, personal);
    let owner_dir = if personal {
        format!("personal-{segment}")
    } else {
        segment
    };
    format!("{owner_dir}/{}-{}", slug(project_name), short_id(project_id))
}
