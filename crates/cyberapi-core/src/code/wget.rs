//! GNU `wget` command generator.

use super::{BOUNDARY, Field, Parts, part_head, shell};
use crate::send::PreparedRequest;

/// Quotes `text` with POSIX `'...'` when printable/single-line or bash/zsh
/// `$'...'` when control characters (`\r`, `\n`, `\t`, …) are present.
fn shell_ansi_or_single(text: &str) -> String {
    if !text.chars().any(char::is_control) {
        return shell(text);
    }
    let mut out = String::from("$'");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '\'' => out.push_str(r"\'"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

fn multipart_body_option(fields: &[(String, Field)]) -> String {
    if !fields.iter().any(|(_, f)| matches!(f, Field::File(_))) {
        let mut raw = String::new();
        for (name, field) in fields {
            if let Field::Text(value) = field {
                raw.push_str(&part_head(name, None));
                raw.push_str(value);
                raw.push_str("\r\n");
            }
        }
        raw.push_str(&format!("--{BOUNDARY}--\r\n"));
        return format!("--body-data={}", shell_ansi_or_single(&raw));
    }

    let mut commands = Vec::new();
    for (name, field) in fields {
        match field {
            Field::Text(value) => {
                let segment = format!("{}{value}\r\n", part_head(name, None));
                commands.push(format!("printf '%s' {}", shell_ansi_or_single(&segment)));
            }
            Field::File(path) => {
                commands.push(format!(
                    "printf '%s' {}",
                    shell_ansi_or_single(&part_head(name, Some(path)))
                ));
                commands.push(format!("cat {}", shell(path)));
                commands.push("printf '\\r\\n'".to_string());
            }
        }
    }
    commands.push(format!(
        "printf '%s' {}",
        shell_ansi_or_single(&format!("--{BOUNDARY}--\r\n"))
    ));
    format!("--body-file=<({})", commands.join("; "))
}

pub(super) fn wget(prepared: &PreparedRequest, parts: &Parts<'_>, follow_redirects: bool) -> String {
    let method = prepared.method.as_str();
    let method_arg = if method.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        format!("--method={method}")
    } else {
        format!("--method={}", shell(method))
    };
    let mut flags = vec![method_arg];
    if !follow_redirects {
        flags.push("--max-redirect=0".into());
    }
    if prepared.accept_invalid_certs {
        flags.push("--no-check-certificate".into());
    }
    if let Some(login) = &prepared.digest {
        flags.push(format!("--user={}", shell(&login.username)));
        flags.push(format!("--password={}", shell(&login.password)));
    }
    for (name, value) in &parts.headers {
        let item = if value.is_empty() {
            format!("{name};")
        } else {
            format!("{name}: {value}")
        };
        flags.push(format!("--header={}", shell(&item)));
    }
    if let Some(fields) = &parts.fields {
        flags.push(format!(
            "--header={}",
            shell(&format!("Content-Type: multipart/form-data; boundary={BOUNDARY}"))
        ));
        flags.push(multipart_body_option(fields));
    } else if let Some(path) = &parts.binary_file {
        flags.push(format!("--body-file={}", shell(path)));
    } else if let Some(body) = &parts.body {
        flags.push(format!("--body-data={}", shell_ansi_or_single(body)));
    }
    flags.push(shell(&prepared.url));
    format!("wget -qO- \\\n  {}", flags.join(" \\\n  "))
}
