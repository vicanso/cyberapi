//! Dart `package:http` request generator.

use super::{Field, Parts, unanswered_digest};
use crate::send::PreparedRequest;

/// Escapes `text` into a Dart double-quoted string, neutralizing `$` so
/// template placeholders and secrets never interpolate.
fn dart_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str(r"\$"),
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

fn push_client(lines: &mut Vec<String>, prepared: &PreparedRequest) {
    if prepared.accept_invalid_certs {
        lines.extend(
            [
                "  final ioClient = HttpClient()",
                "    ..badCertificateCallback = (X509Certificate cert, String host, int port) => true;",
                "  final client = IOClient(ioClient);",
            ]
            .map(str::to_string),
        );
    } else {
        lines.push("  final client = http.Client();".into());
    }
}

fn push_request(lines: &mut Vec<String>, prepared: &PreparedRequest, parts: &Parts<'_>, follow_redirects: bool) {
    let method = dart_string(prepared.method.as_str());
    let url = dart_string(&prepared.url);
    if let Some(fields) = &parts.fields {
        lines.push(format!(
            "  final request = http.MultipartRequest({method}, Uri.parse({url}));"
        ));
        for (name, field) in fields {
            match field {
                Field::Text(value) => lines.push(format!(
                    "  request.fields[{}] = {};",
                    dart_string(name),
                    dart_string(value)
                )),
                Field::File(path) => lines.push(format!(
                    "  request.files.add(await http.MultipartFile.fromPath({}, {}));",
                    dart_string(name),
                    dart_string(path)
                )),
            }
        }
    } else {
        lines.push(format!("  final request = http.Request({method}, Uri.parse({url}));"));
        if let Some(path) = &parts.binary_file {
            lines.push(format!(
                "  request.bodyBytes = await File({}).readAsBytes();",
                dart_string(path)
            ));
        } else if let Some(body) = &parts.body {
            lines.push(format!("  request.body = {};", dart_string(body)));
        }
    }
    for (name, value) in &parts.headers {
        lines.push(format!(
            "  request.headers[{}] = {};",
            dart_string(name),
            dart_string(value)
        ));
    }
    if !follow_redirects {
        lines.push("  request.followRedirects = false;".into());
    }
}

pub(super) fn http_client(prepared: &PreparedRequest, parts: &Parts<'_>, follow_redirects: bool) -> String {
    let mut lines = Vec::new();
    if prepared.accept_invalid_certs || parts.binary_file.is_some() {
        lines.push("import 'dart:io';".to_string());
    }
    lines.push("import 'package:http/http.dart' as http;".to_string());
    if prepared.accept_invalid_certs {
        lines.push("import 'package:http/io_client.dart';".to_string());
    }
    lines.extend([String::new(), "Future<void> main() async {".to_string()]);
    if let Some(login) = &prepared.digest {
        lines.push(unanswered_digest("  //", &login.username, "package:http"));
    }
    push_client(&mut lines, prepared);
    push_request(&mut lines, prepared, parts, follow_redirects);
    lines.extend(
        [
            "  try {",
            "    final streamed = await client.send(request);",
            "    final response = await http.Response.fromStream(streamed);",
            "    print(response.statusCode);",
            "    print(response.body);",
            "  } finally {",
            "    client.close();",
            "  }",
            "}",
        ]
        .map(str::to_string),
    );
    lines.join("\n")
}
