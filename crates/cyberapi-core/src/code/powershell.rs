//! PowerShell `Invoke-WebRequest` generator.

use super::{Field, Parts};
use crate::send::PreparedRequest;

/// Quotes `text` safely for PowerShell: uses `'...'` (with `'` -> `''`)
/// when there are no control characters so `$` never expands, or `"..."`
/// with backtick escapes when control characters are present.
fn ps_string(text: &str) -> String {
    if !text.chars().any(char::is_control) {
        return format!("'{}'", text.replace('\'', "''"));
    }
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '`' => out.push_str("``"),
            '"' => out.push_str("`\""),
            '$' => out.push_str("`$"),
            '\n' => out.push_str("`n"),
            '\r' => out.push_str("`r"),
            '\t' => out.push_str("`t"),
            '\0' => out.push_str("`0"),
            c if c.is_control() => out.push_str(&format!("$([char]{})", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(super) fn invoke_web_request(prepared: &PreparedRequest, parts: &Parts<'_>, follow_redirects: bool) -> String {
    let mut lines = Vec::new();
    let mut content_type: Option<&str> = None;
    let mut headers = Vec::new();
    for &(name, value) in &parts.headers {
        if name.eq_ignore_ascii_case("content-type") {
            content_type = Some(value);
        } else {
            headers.push((name, value));
        }
    }
    let has_headers = !headers.is_empty();
    if has_headers {
        lines.push("$headers = @{".into());
        for (name, value) in headers {
            lines.push(format!("    {} = {}", ps_string(name), ps_string(value)));
        }
        lines.push("}".into());
    }
    if let Some(fields) = &parts.fields {
        lines.push("$form = @{".into());
        for (name, field) in fields {
            lines.push(match field {
                Field::Text(value) => format!("    {} = {}", ps_string(name), ps_string(value)),
                Field::File(path) => format!("    {} = Get-Item -LiteralPath {}", ps_string(name), ps_string(path)),
            });
        }
        lines.push("}".into());
    }
    if let Some(login) = &prepared.digest {
        lines.push(format!(
            "$password = ConvertTo-SecureString {} -AsPlainText -Force",
            ps_string(&login.password)
        ));
        lines.push(format!(
            "$credential = [PSCredential]::new({}, $password)",
            ps_string(&login.username)
        ));
    }

    let mut args = vec![
        format!("-Method {}", ps_string(prepared.method.as_str())),
        format!("-Uri {}", ps_string(&prepared.url)),
    ];
    if has_headers {
        args.push("-Headers $headers".into());
    }
    if let Some(ct) = content_type {
        args.push(format!("-ContentType {}", ps_string(ct)));
    }
    if parts.fields.is_some() {
        args.push("-Form $form".into());
    } else if let Some(path) = &parts.binary_file {
        args.push(format!("-InFile {}", ps_string(path)));
    } else if let Some(body) = &parts.body {
        args.push(format!("-Body {}", ps_string(body)));
    }
    if prepared.digest.is_some() {
        args.push("-Credential $credential".into());
    }
    if !follow_redirects {
        args.push("-MaximumRedirection 0".into());
    }
    if prepared.accept_invalid_certs {
        args.push("-SkipCertificateCheck".into());
    }

    let mut cmd = String::from("Invoke-WebRequest");
    for (idx, arg) in args.iter().enumerate() {
        if idx == 0 {
            cmd.push(' ');
            cmd.push_str(arg);
        } else {
            cmd.push_str(" `\n  ");
            cmd.push_str(arg);
        }
    }
    lines.push(cmd);
    lines.join("\n")
}
