//! D3: secret variables. A project marks which of its variables are secret
//! (`ProjectSettings::secret_variables`); their values are each reader's
//! own ([`SecretValues`], kept beside the reader's settings) and never in
//! the project, its sync, an export or a backup — the variable's own value
//! stays empty. Teammates each fill in theirs. Sending fills them in
//! ([`fill`]); the request the history keeps has them masked
//! ([`mask_sent`]).

use crate::VariableId;
#[cfg(feature = "full")]
use crate::model::Variable;
#[cfg(feature = "full")]
use crate::response::SentRequest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a secret value shows as where it is not to be read.
pub const MASK: &str = "••••";

/// A value this short is not masked inside other text: it would mask too
/// much that is not it.
const SHORTEST: usize = 3;

/// A reader's values of a project's secret variables, by variable.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretValues(pub BTreeMap<VariableId, String>);

impl SecretValues {
    /// Those of the variables in `secret` alone: one no longer secret
    /// takes its own value again.
    pub fn of(&self, secret: &[VariableId]) -> Self {
        Self(
            self.0
                .iter()
                .filter(|(id, _)| secret.contains(id))
                .map(|(id, value)| (id.clone(), value.clone()))
                .collect(),
        )
    }

    pub fn get(&self, id: &VariableId) -> Option<&str> {
        self.0.get(id).map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns a copy containing these variable secrets plus transient secret
    /// values (e.g. resolved `op()` values) for masking without persisting them
    /// or colliding with existing variable IDs.
    pub fn with_transient<'a>(&self, values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut merged = self.clone();
        let mut seq = 0usize;
        for value in values {
            if value.is_empty() {
                continue;
            }
            loop {
                let key = VariableId::new(format!("__transient_{seq}"));
                seq += 1;
                if let std::collections::btree_map::Entry::Vacant(entry) = merged.0.entry(key) {
                    entry.insert(value.to_string());
                    break;
                }
            }
        }
        merged
    }

    /// Merges resolved `op()` secrets from [`crate::template::Op`] for masking.
    pub fn mask_op(&self, op: &crate::template::Op) -> Self {
        self.with_transient(op.resolved_values())
    }
}

/// `variables` with the reader's values in place of the secret ones'.
#[cfg(feature = "full")]
pub fn fill(variables: Vec<Variable>, values: &SecretValues) -> Vec<Variable> {
    if values.is_empty() {
        return variables;
    }
    variables
        .into_iter()
        .map(|variable| match values.get(&variable.id) {
            Some(value) => Variable {
                value: value.to_string(),
                ..variable
            },
            None => variable,
        })
        .collect()
}

/// `text` with every secret value in it masked, the longest first so a
/// value inside another is not left half shown.
pub fn mask(text: &str, values: &SecretValues) -> String {
    if values.is_empty() || text.len() < SHORTEST {
        return text.to_string();
    }
    let mut secrets: Vec<&str> = values
        .0
        .values()
        .map(String::as_str)
        .filter(|value| value.chars().count() >= SHORTEST && (text.contains(*value) || value.contains(MASK)))
        .collect();
    if secrets.is_empty() {
        return text.to_string();
    }
    secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
    let mut out = text.to_string();
    for secret in secrets {
        if out.contains(secret) {
            out = out.replace(secret, MASK);
        }
    }
    out
}

/// The request as sent, its secret values masked: its address, header
/// values and body.
#[cfg(feature = "full")]
pub fn mask_sent(sent: SentRequest, values: &SecretValues) -> SentRequest {
    if !values.0.values().any(|value| value.chars().count() >= SHORTEST) {
        return sent;
    }
    SentRequest {
        url: mask(&sent.url, values),
        headers: sent
            .headers
            .into_iter()
            .map(|header| crate::response::SentHeader {
                value: mask(&header.value, values),
                ..header
            })
            .collect(),
        body: sent.body.map(|body| mask(&body, values)),
        host_override: sent.host_override.map(|ip| mask(&ip, values)),
        ..sent
    }
}

/// Masks secret values inside any [`crate::template::TemplateError`] fields.
pub fn mask_template_error(
    error: crate::template::TemplateError,
    values: &SecretValues,
) -> crate::template::TemplateError {
    use crate::template::TemplateError;
    if values.is_empty() {
        return error;
    }
    match error {
        TemplateError::GetParams { text } => TemplateError::GetParams {
            text: mask(&text, values),
        },
        TemplateError::Unknown { name } => TemplateError::Unknown {
            name: mask(&name, values),
        },
        TemplateError::ReadFile { file, message } => TemplateError::ReadFile {
            file: mask(&file, values),
            message: mask(&message, values),
        },
        TemplateError::Params { name, text, expected } => TemplateError::Params {
            name: mask(&name, values),
            text: mask(&text, values),
            expected,
        },
        TemplateError::EnvUnset { name } => TemplateError::EnvUnset {
            name: mask(&name, values),
        },
        TemplateError::EnvUnread { name, message } => TemplateError::EnvUnread {
            name: mask(&name, values),
            message: mask(&message, values),
        },
        TemplateError::OpUnset { reference } => TemplateError::OpUnset {
            reference: mask(&reference, values),
        },
        TemplateError::OpUnread { reference, message } => TemplateError::OpUnread {
            reference: mask(&reference, values),
            message: mask(&message, values),
        },
        TemplateError::SharedScript { name, message } => TemplateError::SharedScript {
            name: mask(&name, values),
            message: mask(&message, values),
        },
    }
}

/// Masks secret values inside any [`crate::send::PrepareError`] fields.
#[cfg(feature = "full")]
pub fn mask_prepare_error(error: crate::send::PrepareError, values: &SecretValues) -> crate::send::PrepareError {
    use crate::send::PrepareError;
    if values.is_empty() {
        return error;
    }
    match error {
        PrepareError::Template { source } => PrepareError::Template {
            source: mask_template_error(source, values),
        },
        PrepareError::Url { uri, message } => PrepareError::Url {
            uri: mask(&uri, values),
            message: mask(&message, values),
        },
        PrepareError::Environment { name, within } => PrepareError::Environment { name, within },
        PrepareError::GraphQlVariables { message } => PrepareError::GraphQlVariables {
            message: mask(&message, values),
        },
        PrepareError::Grpc { message } => PrepareError::Grpc {
            message: mask(&message, values),
        },
        PrepareError::Jwt { message } => PrepareError::Jwt {
            message: mask(&message, values),
        },
        PrepareError::HostMapping { host, address } => PrepareError::HostMapping {
            host: mask(&host, values),
            address: mask(&address, values),
        },
    }
}

#[cfg(all(test, feature = "full"))]
mod tests {
    use super::*;
    use crate::response::SentHeader;
    use crate::{CollectionId, model::VariableCategory};
    use pretty_assertions::assert_eq;

    fn variable(id: &str, value: &str) -> Variable {
        Variable {
            id: VariableId::new(id),
            collection: CollectionId::new("c"),
            category: VariableCategory::Custom,
            name: id.into(),
            value: value.into(),
            enabled: true,
            environment: None,
            created_at: Default::default(),
            updated_at: Default::default(),
        }
    }

    fn values(pairs: &[(&str, &str)]) -> SecretValues {
        SecretValues(
            pairs
                .iter()
                .map(|(id, value)| (VariableId::new(*id), value.to_string()))
                .collect(),
        )
    }

    #[test]
    fn the_readers_values_fill_the_secret_ones() {
        let filled = fill(
            vec![variable("token", ""), variable("host", "h")],
            &values(&[("token", "s3cret")]),
        );
        assert_eq!(filled[0].value, "s3cret");
        assert_eq!(filled[1].value, "h");
        // A variable no longer secret takes none.
        let kept = values(&[("token", "s3cret"), ("gone", "x")]);
        assert_eq!(kept.of(&[VariableId::new("token")]), values(&[("token", "s3cret")]));
    }

    #[test]
    fn what_is_kept_of_the_request_has_them_masked() {
        let secrets = values(&[("key", "abc"), ("long", "abc-123"), ("short", "x")]);
        assert_eq!(mask("k=abc-123&j=abc&x=1", &secrets), "k=••••&j=••••&x=1");
        let sent = SentRequest {
            url: "https://a.test/?key=abc-123".into(),
            headers: vec![SentHeader {
                name: "X-Key".into(),
                value: "abc".into(),
                from: Default::default(),
            }],
            body: Some(r#"{"k":"abc"}"#.into()),
            ..Default::default()
        };
        let masked = mask_sent(sent, &secrets);
        assert_eq!(masked.url, "https://a.test/?key=••••");
        assert_eq!(masked.headers[0].value, "••••");
        assert_eq!(masked.body.as_deref(), Some(r#"{"k":"••••"}"#));
    }

    #[test]
    fn transient_op_secrets_mask_without_affecting_fill() {
        let base = values(&[("token", "var-secret")]);
        let op = crate::template::Op::Read(std::collections::HashMap::from([
            ("op://Vault/Item/key".into(), Some("op-secret-value".into())),
            ("op://Vault/Item/empty".into(), None),
        ]));
        let combined = base.mask_op(&op);
        assert_eq!(mask("a=var-secret&b=op-secret-value", &combined), "a=••••&b=••••");
        let vars = fill(vec![variable("token", ""), variable("plain", "p")], &combined);
        assert_eq!(vars[0].value, "var-secret");
        assert_eq!(vars[1].value, "p");
    }
}
