//! Ruby `Net::HTTP` stdlib request generator.

use super::{Field, Parts, sends_files, unanswered_digest};
use crate::model::HttpMethod;
use crate::send::PreparedRequest;

/// Escapes `text` into a Ruby double-quoted string, neutralizing `#` so
/// `#{...}`, `#@`, and `#$` never interpolate.
fn ruby_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str("\\\""),
            '#' => out.push_str(r"\#"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn request_ctor(method: &HttpMethod, has_body: bool) -> String {
    let class_name = match method {
        HttpMethod::Get => Some("Net::HTTP::Get"),
        HttpMethod::Post => Some("Net::HTTP::Post"),
        HttpMethod::Put => Some("Net::HTTP::Put"),
        HttpMethod::Patch => Some("Net::HTTP::Patch"),
        HttpMethod::Delete => Some("Net::HTTP::Delete"),
        HttpMethod::Head => Some("Net::HTTP::Head"),
        HttpMethod::Options => Some("Net::HTTP::Options"),
        _ => None,
    };
    match class_name {
        Some(class) => format!("{class}.new(uri)"),
        None => format!(
            "Net::HTTPGenericRequest.new({}, {has_body}, true, uri)",
            ruby_string(method.as_str())
        ),
    }
}

fn push_body_and_files(lines: &mut Vec<String>, parts: &Parts<'_>) {
    if let Some(fields) = &parts.fields {
        let mut pairs = Vec::with_capacity(fields.len());
        for (index, (name, field)) in fields.iter().enumerate() {
            match field {
                Field::Text(value) => pairs.push(format!("[{}, {}]", ruby_string(name), ruby_string(value))),
                Field::File(path) => {
                    lines.push(format!("file_{index} = File.open({}, \"rb\")", ruby_string(path)));
                    pairs.push(format!("[{}, file_{index}]", ruby_string(name)));
                }
            }
        }
        lines.push(format!(
            "request.set_form([{}], \"multipart/form-data\")",
            pairs.join(", ")
        ));
    } else if let Some(path) = &parts.binary_file {
        lines.push(format!("request.body = File.binread({})", ruby_string(path)));
    } else if let Some(body) = &parts.body {
        lines.push(format!("request.body = {}", ruby_string(body)));
    }
}

fn push_send(lines: &mut Vec<String>, accept_invalid_certs: bool, follow_redirects: bool) {
    lines.push("send_once = ->(target, req) do".into());
    lines.push("  http = Net::HTTP.new(target.hostname, target.port)".into());
    lines.push("  http.use_ssl = target.scheme == \"https\"".into());
    if accept_invalid_certs {
        lines.push("  http.verify_mode = OpenSSL::SSL::VERIFY_NONE if http.use_ssl?".into());
    }
    lines.push("  http.request(req)".into());
    lines.push("end".into());
    if !follow_redirects {
        lines.push("response = send_once.call(uri, request)".into());
        return;
    }
    lines.extend(
        [
            "response = nil",
            "10.times do",
            "  response = send_once.call(uri, request)",
            "  break unless response.is_a?(Net::HTTPRedirection) && response[\"location\"]",
            "  uri = URI.join(uri, response[\"location\"])",
            "  request = Net::HTTP::Get.new(uri)",
            "end",
        ]
        .map(str::to_string),
    );
}

pub(super) fn net_http(prepared: &PreparedRequest, parts: &Parts<'_>, follow_redirects: bool) -> String {
    let mut lines = vec!["require \"net/http\"".to_string(), "require \"uri\"".to_string()];
    if prepared.accept_invalid_certs || prepared.url.starts_with("https://") {
        lines.push("require \"openssl\"".into());
    }
    lines.push(String::new());
    if let Some(login) = &prepared.digest {
        lines.push(unanswered_digest("#", &login.username, "Net::HTTP"));
    }
    lines.push(format!("uri = URI.parse({})", ruby_string(&prepared.url)));
    let has_body = parts.fields.is_some() || parts.binary_file.is_some() || parts.body.is_some();
    lines.push(format!("request = {}", request_ctor(&prepared.method, has_body)));
    for (name, value) in &parts.headers {
        lines.push(format!("request[{}] = {}", ruby_string(name), ruby_string(value)));
    }
    let opens_files = sends_files(parts);
    push_body_and_files(&mut lines, parts);
    push_send(&mut lines, prepared.accept_invalid_certs, follow_redirects);
    if opens_files && let Some(fields) = &parts.fields {
        for (index, (_, field)) in fields.iter().enumerate() {
            if matches!(field, Field::File(_)) {
                lines.push(format!("file_{index}.close"));
            }
        }
    }
    lines.push("puts response.code".into());
    lines.push("puts response.body".into());
    lines.join("\n")
}
