//! Variable source, tooltip summary, and multi-layer hover Markdown formatters.

use cyberapi_core::template_hints::{ResolvedVar, VarLayer, VarSource};
use rust_i18n::t;

/// UI-9 / M2: human-readable source layer label (e.g. `From: Login`, `Staging`,
/// `Shared`, `Folder: Auth`, `API`).
fn format_source(source: &VarSource, secret: bool) -> String {
    let base = match source {
        VarSource::Extracted(api) => t!("hints.source_extracted", name = api).to_string(),
        VarSource::Runtime => t!("hints.source_runtime").to_string(),
        VarSource::ApiOwn => t!("hints.source_api").to_string(),
        VarSource::Folder(name) => t!("hints.source_folder", name = name).to_string(),
        VarSource::NamedEnv(name) => name.clone(),
        VarSource::Shared => t!("hints.source_shared").to_string(),
        VarSource::Undefined => t!("hints.source_undefined").to_string(),
    };
    if secret
        && !matches!(
            source,
            VarSource::Undefined | VarSource::Extracted(_) | VarSource::Runtime
        )
    {
        format!("{base} · {}", t!("hints.source_secret"))
    } else {
        base
    }
}

fn truncate_preview_value(value: &str) -> String {
    const LIMIT: usize = 48;
    let mut chars = value.chars();
    let head: String = chars.by_ref().take(LIMIT).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn format_preview_value(value: &str) -> String {
    if value.is_empty() {
        t!("hints.value_empty").to_string()
    } else {
        truncate_preview_value(value)
    }
}

fn shadowed_value_layers(resolved: &ResolvedVar) -> Vec<&VarLayer> {
    let Some(active_idx) = resolved.chain.iter().position(|layer| !layer.passed_through) else {
        return Vec::new();
    };
    resolved.chain[active_idx + 1..]
        .iter()
        .filter(|layer| !layer.passed_through)
        .collect()
}

fn format_preview_with_label(label: &str, resolved: &ResolvedVar) -> String {
    let source = format_source(&resolved.source, resolved.secret);
    let Some(value) = &resolved.value else {
        return format!("{label} — {source}");
    };
    let val_text = if value.is_empty() {
        t!("hints.value_empty").to_string()
    } else {
        value.clone()
    };
    let shadowed = shadowed_value_layers(resolved);
    if shadowed.is_empty() {
        format!("{label} = {val_text} ({source})")
    } else {
        let layers = shadowed
            .into_iter()
            .map(|layer| {
                let src = format_source(&layer.source, layer.secret);
                let layer_val = format_preview_value(&layer.value);
                t!("hints.chain_row", label = src, value = layer_val).to_string()
            })
            .collect::<Vec<_>>()
            .join(", ");
        let overrides = t!("hints.chain_overrides", layers = layers).to_string();
        format!("{label} = {val_text} ({source}; {overrides})")
    }
}

/// UI-9: single-line summary for tooltips: `NAME = value (source)` or `NAME — Undefined`,
/// appending shadowed layers when multiple definitions exist.
pub fn format_preview_line(resolved: &ResolvedVar) -> String {
    format_preview_with_label(&resolved.name, resolved)
}

/// UI-9: single-line summary for the URL bar's leading `{{ENV}}` button tooltip.
pub fn format_env_tooltip(resolved: &ResolvedVar) -> String {
    let label = format!("{{{{{}}}}}", resolved.name);
    format_preview_with_label(&label, resolved)
}

fn format_markdown_value(value: &str) -> String {
    if value.is_empty() {
        format!("*{}*", t!("hints.value_empty"))
    } else {
        format!("`{}`", value.replace('`', "\\`"))
    }
}

fn format_chain_line(layer: &VarLayer, is_active: bool) -> String {
    let src = format_source(&layer.source, layer.secret);
    let label = if is_active {
        format!("**{}** · *{src}*", t!("hints.chain_active"))
    } else {
        format!("*{src}*")
    };
    let val = format_markdown_value(&layer.value);
    let row = t!("hints.chain_row", label = label, value = val).to_string();
    let note = if layer.passed_through {
        Some(t!("hints.chain_passed_through").to_string())
    } else if is_active {
        layer.expanded.then(|| t!("hints.chain_expanded").to_string())
    } else if layer.expanded {
        Some(t!("hints.chain_expanded_overridden").to_string())
    } else {
        Some(t!("hints.chain_overridden").to_string())
    };
    match note {
        Some(note) => format!("- {row} {}", t!("hints.chain_note", note = note)),
        None => format!("- {row}"),
    }
}

/// UI-9: Markdown content for `HoverProvider` popovers in code editors,
/// including the multi-layer resolution chain when shadowed or passed-through
/// layers exist.
pub(super) fn format_hover_markdown(resolved: &ResolvedVar) -> String {
    let source = format_source(&resolved.source, resolved.secret);
    let head = match &resolved.value {
        Some(value) => format!(
            "**`{}`** · *{source}*\n\n{}",
            resolved.name,
            format_markdown_value(value)
        ),
        None => format!("**`{}`** · *{source}*", resolved.name),
    };
    let show_chain = resolved.chain.len() > 1 || (resolved.value.is_none() && !resolved.chain.is_empty());
    if !show_chain {
        return head;
    }
    let active_idx = resolved.chain.iter().position(|layer| !layer.passed_through);
    let rows = resolved
        .chain
        .iter()
        .enumerate()
        .map(|(idx, layer)| format_chain_line(layer, Some(idx) == active_idx))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{head}\n\n---\n\n**{}**\n{rows}", t!("hints.chain_title"))
}
