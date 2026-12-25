//! Kotlin OkHttp 4+ request generator.

use super::{Field, Parts, file_name, sends_files, unanswered_digest};
use crate::model::HttpMethod;
use crate::send::PreparedRequest;

fn requires_body(method: HttpMethod) -> bool {
    matches!(method, HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch)
}

/// Escapes `text` into a Kotlin double-quoted string, neutralizing `$` so
/// template variables and tokens do not interpolate.
fn kotlin_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str(r"\$"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn collect_imports(prepared: &PreparedRequest, parts: &Parts<'_>) -> Vec<&'static str> {
    let mut imports = vec!["okhttp3.OkHttpClient", "okhttp3.Request"];
    let has_ct = parts
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"));
    if parts.fields.is_some() {
        imports.push("okhttp3.MultipartBody");
    }
    if sends_files(parts) {
        imports.extend([
            "java.io.File",
            "okhttp3.MediaType.Companion.toMediaTypeOrNull",
            "okhttp3.RequestBody.Companion.asRequestBody",
        ]);
    } else if parts.binary_file.is_some() {
        imports.extend(["java.io.File", "okhttp3.RequestBody.Companion.asRequestBody"]);
        if has_ct {
            imports.push("okhttp3.MediaType.Companion.toMediaTypeOrNull");
        }
    } else if parts.body.is_some() || (parts.fields.is_none() && requires_body(prepared.method)) {
        imports.push("okhttp3.RequestBody.Companion.toRequestBody");
        if parts.body.is_some() && has_ct {
            imports.push("okhttp3.MediaType.Companion.toMediaTypeOrNull");
        }
    }
    if prepared.accept_invalid_certs {
        imports.extend([
            "java.security.SecureRandom",
            "java.security.cert.X509Certificate",
            "javax.net.ssl.SSLContext",
            "javax.net.ssl.TrustManager",
            "javax.net.ssl.X509TrustManager",
        ]);
    }
    imports.sort_unstable();
    imports.dedup();
    imports
}

fn push_client_setup(lines: &mut Vec<String>, prepared: &PreparedRequest, follow_redirects: bool) {
    if prepared.accept_invalid_certs {
        lines.extend(
            [
                "    val trustAll = object : X509TrustManager {",
                "        override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) {}",
                "        override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {}",
                "        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()",
                "    }",
                "    val sslContext = SSLContext.getInstance(\"TLS\").apply {",
                "        init(null, arrayOf<TrustManager>(trustAll), SecureRandom())",
                "    }",
            ]
            .map(str::to_string),
        );
    }
    if follow_redirects && !prepared.accept_invalid_certs {
        lines.push("    val client = OkHttpClient()".into());
        return;
    }
    lines.push("    val client = OkHttpClient.Builder()".into());
    if !follow_redirects {
        lines.push("        .followRedirects(false)".into());
        lines.push("        .followSslRedirects(false)".into());
    }
    if prepared.accept_invalid_certs {
        lines.push("        .sslSocketFactory(sslContext.socketFactory, trustAll)".into());
        lines.push("        .hostnameVerifier { _, _ -> true }".into());
    }
    lines.push("        .build()".into());
}

fn build_body(lines: &mut Vec<String>, prepared: &PreparedRequest, parts: &Parts<'_>) -> String {
    let media_type = parts
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| format!("{}.toMediaTypeOrNull()", kotlin_string(value)))
        .unwrap_or_else(|| "null".to_string());
    if let Some(fields) = &parts.fields {
        lines.push("    val body = MultipartBody.Builder()".into());
        lines.push("        .setType(MultipartBody.FORM)".into());
        for (name, field) in fields {
            match field {
                Field::Text(value) => lines.push(format!(
                    "        .addFormDataPart({}, {})",
                    kotlin_string(name),
                    kotlin_string(value)
                )),
                Field::File(path) => lines.push(format!(
                    "        .addFormDataPart({}, {}, File({}).asRequestBody(\"application/octet-stream\".toMediaTypeOrNull()))",
                    kotlin_string(name),
                    kotlin_string(file_name(path)),
                    kotlin_string(path)
                )),
            }
        }
        lines.push("        .build()".into());
        "body".to_string()
    } else if let Some(path) = &parts.binary_file {
        format!("File({}).asRequestBody({media_type})", kotlin_string(path))
    } else if let Some(body) = &parts.body {
        format!("{}.toRequestBody({media_type})", kotlin_string(body))
    } else if requires_body(prepared.method) {
        "\"\".toRequestBody(null)".to_string()
    } else {
        "null".to_string()
    }
}

pub(super) fn okhttp(prepared: &PreparedRequest, parts: &Parts<'_>, follow_redirects: bool) -> String {
    let mut lines: Vec<String> = collect_imports(prepared, parts)
        .into_iter()
        .map(|imp| format!("import {imp}"))
        .collect();
    lines.extend(["", "fun main() {"].map(str::to_string));
    if let Some(login) = &prepared.digest {
        lines.push(unanswered_digest("    //", &login.username, "OkHttp"));
    }
    push_client_setup(&mut lines, prepared, follow_redirects);
    let body_expr = build_body(&mut lines, prepared, parts);
    if prepared.method == HttpMethod::Get
        && (parts.fields.is_some() || parts.binary_file.is_some() || parts.body.is_some())
    {
        lines.push("    // Note: OkHttp's Request.Builder rejects a non-null body on GET at runtime.".into());
    }
    lines.push("    val request = Request.Builder()".into());
    lines.push(format!("        .url({})", kotlin_string(&prepared.url)));
    lines.push(format!(
        "        .method({}, {body_expr})",
        kotlin_string(prepared.method.as_str())
    ));
    for (name, value) in &parts.headers {
        lines.push(format!(
            "        .addHeader({}, {})",
            kotlin_string(name),
            kotlin_string(value)
        ));
    }
    lines.extend(
        [
            "        .build()",
            "    client.newCall(request).execute().use { response ->",
            "        println(response.code)",
            "        println(response.body?.string().orEmpty())",
            "    }",
            "}",
        ]
        .map(str::to_string),
    );
    lines.join("\n")
}
