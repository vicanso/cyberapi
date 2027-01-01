//! What an API takes from the folders it is in and from its project (#66,
//! `docs/batch4-design.md` §4). An API that inherits its auth signs in as
//! the nearest folder above it that does not inherit, or else as the
//! project. The folders' headers all go, the outermost folder's first, so
//! an inner folder's replaces an outer one's of the same name; the global
//! headers go before them and the API's own after (#3).
//!
//! D5: the folders' variables likewise, the outermost folder's first; with
//! the API's own after them and a run's values after those, the last of a
//! name is the one read ([`Inherited::values`]). They stand for the
//! environment's variables and the project's custom ones of the same name,
//! as a run's values do (`crate::run::with_values`).

use crate::ItemId;
use crate::auth::Auth;
use crate::model::{Folder, HttpRequest, KvParam};
use crate::script::{ScriptLayer, ScriptScope};
use crate::tree::TreeData;

/// Where the auth an API inherits comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AuthSource {
    /// The project's, which no folder above stood in for; inheriting there
    /// too is none.
    #[default]
    Project,
    Folder {
        id: ItemId,
        name: String,
    },
}

/// Whether `value` is solely a self-reference to `name` (`{{name}}` or
/// `{{value(name)}}`), which should pass through to the lower layer instead of
/// shadowing it.
pub fn is_self_reference(name: &str, value: &str) -> bool {
    let name = name.trim();
    let trimmed = value.trim();
    if name.is_empty() || trimmed.len() <= 4 || !trimmed.starts_with("{{") || !trimmed.ends_with("}}") {
        return false;
    }
    if trimmed[2..].find("}}") != Some(trimmed.len() - 4) {
        return false;
    }
    let inner = &trimmed[2..trimmed.len() - 2];
    if inner.trim() == name {
        return true;
    }
    crate::template::parse_inner(trimmed, inner).is_some_and(|expr| {
        expr.chain.as_slice() == ["value"] && expr.params.len() == 1 && expr.params[0].trim() == name
    })
}

/// Expands self-references to `name` inside `value` (`{{name}}`, `{{value(name)}}`,
/// or `{{fn.value(name)}}`) using `lower` from the underlying variable layer.
pub fn expand_self_reference(name: &str, value: &str, lower: &str) -> String {
    let name = name.trim();
    if name.is_empty() || !value.contains("{{") {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.get(1..).and_then(|tail| tail.find("}}")).map(|at| at + 1) else {
            break;
        };
        out.push_str(&rest[..start]);
        let inner = &after[..end];
        let whole = &rest[start..start + 2 + end + 2];
        if inner.trim() == name {
            out.push_str(lower);
        } else if let Some(expr) = crate::template::parse_inner(whole, inner)
            && expr.chain.last().map(String::as_str) == Some("value")
            && expr.params.len() == 1
            && expr.params[0].trim() == name
        {
            if expr.chain.len() == 1 {
                out.push_str(lower);
            } else if !lower.contains([',', ')', '\n', '\r']) && !lower.contains("{{") && !lower.contains("}}") {
                out.push_str(&format!(
                    "{{{{{}({lower})}}}}",
                    expr.chain[..expr.chain.len() - 1].join(".")
                ));
            } else {
                out.push_str(whole);
            }
        } else {
            out.push_str(whole);
        }
        rest = &rest[start + 2 + end + 2..];
    }
    out.push_str(rest);
    out
}

/// What an API, or a folder, takes from above it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inherited {
    /// The folders' headers, the outermost folder's first.
    pub headers: Vec<KvParam>,
    /// What an `Auth::Inherit` of its own signs in with.
    pub auth: Auth,
    /// Where `auth` comes from.
    pub from: AuthSource,
    /// D5: the folders' variables, the outermost folder's first.
    pub variables: Vec<KvParam>,
    /// A5: inherited pre-request scripts (`Project -> outermost -> ... -> nearest folder`).
    pub pre_scripts: Vec<ScriptLayer>,
    /// A5: inherited post-response scripts (`Project -> outermost -> ... -> nearest folder`).
    pub post_scripts: Vec<ScriptLayer>,
    /// A13: inherited shared ES module scripts (`Project -> outermost -> ... -> nearest folder`).
    pub shared_scripts: Vec<ScriptLayer>,
    /// Project-level custom host mappings inherited by every API in the project.
    pub host_mappings: Vec<crate::host_map::HostMapping>,
    /// Project-level shared JSON Schema components (MODEL 36).
    pub schemas: std::collections::BTreeMap<String, crate::schemas::SharedSchema>,
}

impl Inherited {
    /// What `own` signs in with: itself, or what it inherits.
    pub fn auth<'a>(&'a self, own: &'a Auth) -> &'a Auth {
        if own.is_inherit() { &self.auth } else { own }
    }

    /// The folders' headers that go: enabled, and named.
    pub fn sent_headers(&self) -> impl Iterator<Item = &KvParam> {
        self.headers.iter().filter(|kv| kv.enabled && !kv.key.trim().is_empty())
    }

    /// D5: the values a request reads of variables: the folders' (an inner
    /// one's in place of an outer one's), then the request's non-empty `own`
    /// path parameters, then a run's `given`, each in place of what came
    /// before of its name.
    pub fn values(&self, own: &[KvParam], given: &[(String, String)]) -> crate::run::Values {
        self.values_over(&[], own, given)
    }

    /// Resolves folder, API `own`, and `given` overrides over `base_vars`, passing
    /// through pure self-references (`{{name}}` / `{{value(name)}}`) and expanding
    /// composite self-references (`sub-{{name}}`, `{{b64.value(name)}}`) against the
    /// lower layer before overwriting it.
    pub fn values_over(
        &self,
        base_vars: &[crate::model::Variable],
        own: &[KvParam],
        given: &[(String, String)],
    ) -> crate::run::Values {
        let mut values = crate::run::Values::new();
        let lookup = |name: &str, values: &crate::run::Values| -> Option<String> {
            if let Some((_, val)) = values.iter().rfind(|(k, _)| k == name) {
                return Some(val.clone());
            }
            for cat in [
                crate::model::VariableCategory::Custom,
                crate::model::VariableCategory::Environment,
            ] {
                if let Some(var) = base_vars
                    .iter()
                    .find(|v| v.enabled && v.category == cat && v.name == name)
                {
                    return Some(var.value.clone());
                }
            }
            None
        };
        let apply_layer = |values: &mut crate::run::Values, list: &[KvParam], skip_empty: bool| {
            for kv in list {
                let name = kv.key.trim();
                if !kv.enabled || name.is_empty() || (skip_empty && kv.value.is_empty()) {
                    continue;
                }
                if is_self_reference(name, &kv.value) {
                    continue;
                }
                let next = if kv.value.contains("{{")
                    && let Some(lower) = lookup(name, values)
                {
                    expand_self_reference(name, &kv.value, &lower)
                } else {
                    kv.value.clone()
                };
                crate::run::set(values, name, next);
            }
        };
        apply_layer(&mut values, &self.variables, false);
        apply_layer(&mut values, own, true);
        for (name, value) in given {
            crate::run::set(&mut values, name, value.clone());
        }
        values
    }

    /// A5: ordered pre-request script layers (`Project -> folders -> API`).
    pub fn pre_layers(&self, api_id: &ItemId, api_name: &str, request: &HttpRequest) -> Vec<ScriptLayer> {
        let mut layers = self.pre_scripts.clone();
        if !request.pre_request_script.trim().is_empty() {
            layers.push(ScriptLayer {
                scope: ScriptScope::Api {
                    id: api_id.clone(),
                    name: api_name.to_string(),
                },
                source: request.pre_request_script.clone(),
            });
        }
        layers
    }

    /// A5: ordered post-response script layers (`Project -> folders -> API`).
    pub fn post_layers(&self, api_id: &ItemId, api_name: &str, request: &HttpRequest) -> Vec<ScriptLayer> {
        let mut layers = self.post_scripts.clone();
        if !request.post_response_script.trim().is_empty() {
            layers.push(ScriptLayer {
                scope: ScriptScope::Api {
                    id: api_id.clone(),
                    name: api_name.to_string(),
                },
                source: request.post_response_script.clone(),
            });
        }
        layers
    }

    /// Names of parent scopes contributing at least one inherited script (`pre` or `post`).
    pub fn script_sources(&self) -> Vec<ScriptScope> {
        let mut seen = Vec::new();
        for layer in self.pre_scripts.iter().chain(&self.post_scripts) {
            if !seen.contains(&layer.scope) {
                seen.push(layer.scope.clone());
            }
        }
        seen
    }

    /// A13: all parent scopes contributing pre, post, or shared scripts (used by MCP `get_api`).
    pub fn all_script_sources(&self) -> Vec<ScriptScope> {
        let mut seen = Vec::new();
        for layer in self
            .pre_scripts
            .iter()
            .chain(&self.post_scripts)
            .chain(&self.shared_scripts)
        {
            if !seen.contains(&layer.scope) {
                seen.push(layer.scope.clone());
            }
        }
        seen
    }

    /// A13: effective exported helper/template functions across `Project -> outer -> inner folder`.
    pub fn shared_exports(&self) -> Vec<crate::shared_script::ExportedFunction> {
        crate::shared_script::effective_exports(&self.shared_scripts)
    }
}

/// A13: ordered shared script layers visible inside `folder_id` (`Project -> outer folders -> this folder`).
pub fn shared_layers_for_folder(tree: &TreeData, folder_id: &ItemId) -> Vec<ScriptLayer> {
    let mut layers = inherited(tree, folder_id).shared_scripts;
    if let Some(folder) = tree.folders.iter().find(|f| &f.id == folder_id)
        && !folder.settings.shared_script.trim().is_empty()
    {
        layers.push(ScriptLayer {
            scope: ScriptScope::Folder {
                id: folder.id.clone(),
                name: folder.name.clone(),
            },
            source: folder.settings.shared_script.clone(),
        });
    }
    layers
}

/// The folders `item` — an API or a folder — is in, the nearest first.
pub fn folders_above<'a>(tree: &'a TreeData, item: &ItemId) -> Vec<&'a Folder> {
    let mut above: Vec<&Folder> = Vec::new();
    let mut current = item;
    while let Some(parent) = tree.folders.iter().find(|folder| folder.children.contains(current)) {
        // A folder that lists one above it: the store's rules prevent it,
        // but a damaged tree must not hang a send.
        if above.iter().any(|seen| seen.id == parent.id) {
            break;
        }
        above.push(parent);
        current = &parent.id;
    }
    above
}

/// What `item` takes from the folders above it and the project.
pub fn inherited(tree: &TreeData, item: &ItemId) -> Inherited {
    let above = folders_above(tree, item);
    let headers = above
        .iter()
        .rev()
        .flat_map(|folder| folder.settings.headers.iter().cloned())
        .collect();
    let variables = above
        .iter()
        .rev()
        .flat_map(|folder| folder.settings.variables.iter().cloned())
        .collect();
    let (auth, from) = above
        .iter()
        .find(|folder| !folder.settings.auth.is_inherit())
        .map(|folder| {
            (
                folder.settings.auth.clone(),
                AuthSource::Folder {
                    id: folder.id.clone(),
                    name: folder.name.clone(),
                },
            )
        })
        .unwrap_or_else(|| (tree.settings.auth.clone(), AuthSource::Project));
    let mut pre_scripts = Vec::new();
    let mut post_scripts = Vec::new();
    let mut shared_scripts = Vec::new();
    if !tree.settings.pre_request_script.trim().is_empty() {
        pre_scripts.push(ScriptLayer {
            scope: ScriptScope::Project,
            source: tree.settings.pre_request_script.clone(),
        });
    }
    if !tree.settings.post_response_script.trim().is_empty() {
        post_scripts.push(ScriptLayer {
            scope: ScriptScope::Project,
            source: tree.settings.post_response_script.clone(),
        });
    }
    if !tree.settings.shared_script.trim().is_empty() {
        shared_scripts.push(ScriptLayer {
            scope: ScriptScope::Project,
            source: tree.settings.shared_script.clone(),
        });
    }
    for folder in above.iter().rev() {
        if !folder.settings.pre_request_script.trim().is_empty() {
            pre_scripts.push(ScriptLayer {
                scope: ScriptScope::Folder {
                    id: folder.id.clone(),
                    name: folder.name.clone(),
                },
                source: folder.settings.pre_request_script.clone(),
            });
        }
        if !folder.settings.post_response_script.trim().is_empty() {
            post_scripts.push(ScriptLayer {
                scope: ScriptScope::Folder {
                    id: folder.id.clone(),
                    name: folder.name.clone(),
                },
                source: folder.settings.post_response_script.clone(),
            });
        }
        if !folder.settings.shared_script.trim().is_empty() {
            shared_scripts.push(ScriptLayer {
                scope: ScriptScope::Folder {
                    id: folder.id.clone(),
                    name: folder.name.clone(),
                },
                source: folder.settings.shared_script.clone(),
            });
        }
    }
    Inherited {
        headers,
        auth,
        from,
        variables,
        pre_scripts,
        post_scripts,
        shared_scripts,
        host_mappings: tree.settings.host_mappings.clone(),
        schemas: tree.settings.schemas.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FolderSettings, ProjectSettings};
    use crate::tree::fixture::{folder, sample};
    use pretty_assertions::assert_eq;

    fn kv(key: &str, value: &str, enabled: bool) -> KvParam {
        KvParam {
            key: key.into(),
            value: value.into(),
            enabled,
            ..Default::default()
        }
    }

    fn bearer(token: &str) -> Auth {
        Auth::Bearer { token: token.into() }
    }

    /// `sample()`: users ⊃ login, profile ⊃ me; orders ⊃ list; health on
    /// top.
    fn tree() -> TreeData {
        let mut tree = sample();
        let set = |tree: &mut TreeData, id: &str, settings: FolderSettings| {
            tree.folders
                .iter_mut()
                .find(|folder| folder.id.as_str() == id)
                .expect("a folder")
                .settings = settings;
        };
        set(
            &mut tree,
            "users",
            FolderSettings {
                auth: bearer("users"),
                headers: vec![kv("X-Team", "users", true), kv("X-Off", "1", false)],
                description: String::new(),
                variables: vec![kv("team", "users", true), kv("page", "1", true), kv("off", "1", false)],
                ..Default::default()
            },
        );
        set(
            &mut tree,
            "profile",
            FolderSettings {
                auth: Auth::Inherit,
                headers: vec![kv("X-Team", "profile", true)],
                description: String::new(),
                variables: vec![kv("team", "profile", true)],
                ..Default::default()
            },
        );
        set(
            &mut tree,
            "orders",
            FolderSettings {
                auth: Auth::None,
                ..Default::default()
            },
        );
        tree.settings = ProjectSettings {
            auth: bearer("project"),
            ..Default::default()
        };
        tree
    }

    #[test]
    fn the_nearest_folder_that_says_signs_in() {
        let tree = tree();
        let me = inherited(&tree, &"me".into());
        assert_eq!(me.auth, bearer("users"), "profile inherits, users says");
        assert_eq!(
            me.from,
            AuthSource::Folder {
                id: "users".into(),
                name: "用户".into()
            }
        );
        // None stops it: the project's is not reached.
        assert_eq!(inherited(&tree, &"list".into()).auth, Auth::None);
        let health = inherited(&tree, &"health".into());
        assert_eq!((health.auth, health.from), (bearer("project"), AuthSource::Project));
        // An API's own comes first; inheriting is what is above.
        let own = bearer("own");
        assert_eq!(me.auth(&own), &own);
        assert_eq!(me.auth(&Auth::Inherit), &bearer("users"));
        // Nothing anywhere: the project's inherit, which is none.
        let plain = inherited(&sample(), &"me".into());
        assert_eq!((plain.auth, plain.from), (Auth::Inherit, AuthSource::Project));
    }

    #[test]
    fn the_folders_headers_go_outermost_first() {
        let tree = tree();
        let me = inherited(&tree, &"me".into());
        assert_eq!(
            me.headers,
            [
                kv("X-Team", "users", true),
                kv("X-Off", "1", false),
                kv("X-Team", "profile", true)
            ]
        );
        assert_eq!(
            me.sent_headers().map(|kv| kv.value.as_str()).collect::<Vec<_>>(),
            ["users", "profile"]
        );
        // A folder takes what is above it, not its own.
        let profile = inherited(&tree, &"profile".into());
        assert_eq!(profile.headers.len(), 2);
        assert!(inherited(&tree, &"users".into()).headers.is_empty());
    }

    /// D5: the nearest wins — a run's values, the API's own, an inner
    /// folder's, an outer one's; switched off and nameless ones are not
    /// read.
    #[test]
    fn the_nearest_variable_of_a_name_is_read() {
        let tree = tree();
        let me = inherited(&tree, &"me".into());
        let values = |own: &[KvParam], given: &[(String, String)]| {
            let mut values = me.values(own, given);
            values.sort();
            values
        };
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(values(&[], &[]), [pair("page", "1"), pair("team", "profile")]);
        assert_eq!(
            values(
                &[kv("page", "2", true), kv("team", "me", false), kv(" ", "x", true)],
                &[]
            ),
            [pair("page", "2"), pair("team", "profile")]
        );
        assert_eq!(
            values(&[kv("page", "2", true)], &[pair("page", "3")]),
            [pair("page", "3"), pair("team", "profile")]
        );
        assert!(inherited(&tree, &"health".into()).values(&[], &[]).is_empty());
    }

    #[test]
    fn a_folder_that_lists_itself_does_not_hang() {
        let mut tree = sample();
        tree.folders.push(folder("loop", "loop", &["loop", "x"]));
        assert_eq!(folders_above(&tree, &"x".into()).len(), 1);
    }

    #[test]
    fn shared_scripts_inherit_outermost_first_and_nearest_folder_overrides() {
        let mut tree = tree();
        tree.settings.shared_script =
            "export function sign(v) { return 'proj:' + v; }\nexport function rootHelper() { return 'r'; }".into();
        tree.folders
            .iter_mut()
            .find(|f| f.id.as_str() == "users")
            .expect("users")
            .settings
            .shared_script = "export function sign(v) { return 'users:' + v; }".into();
        tree.folders
            .iter_mut()
            .find(|f| f.id.as_str() == "profile")
            .expect("profile")
            .settings
            .shared_script = "export function sign(v, k) { return 'profile:' + v + k; }".into();

        let me = inherited(&tree, &"me".into());
        assert_eq!(me.shared_scripts.len(), 3);
        assert_eq!(me.shared_scripts[0].scope, ScriptScope::Project);
        let exports = me.shared_exports();
        let sign = exports.iter().find(|e| e.name == "sign").expect("sign");
        assert_eq!(
            sign.scope,
            ScriptScope::Folder {
                id: "profile".into(),
                name: "profile".into(),
            }
        );
        assert_eq!(sign.params, vec!["v", "k"]);
        assert!(
            exports
                .iter()
                .any(|e| e.name == "rootHelper" && e.scope == ScriptScope::Project)
        );
        assert_eq!(shared_layers_for_folder(&tree, &"profile".into()).len(), 3);
        assert_eq!(shared_layers_for_folder(&tree, &"users".into()).len(), 2);
    }

    #[test]
    fn self_reference_helpers_detect_and_expand_safely() {
        assert!(is_self_reference("realm", "{{realm}}"));
        assert!(is_self_reference("realm", " {{ realm }} "));
        assert!(is_self_reference("realm", "{{value(realm)}}"));
        assert!(is_self_reference("realm", "{{value('realm')}}"));
        assert!(!is_self_reference("realm", "{{b64.value(realm)}}"));
        assert!(!is_self_reference("realm", "sub-{{realm}}"));
        assert!(!is_self_reference("realm", "{{other}}"));
        assert!(!is_self_reference("", "{{realm}}"));

        assert_eq!(expand_self_reference("realm", "sub-{{realm}}", "prod"), "sub-prod");
        assert_eq!(
            expand_self_reference("realm", "{{value('realm')}}-{{other}}", "prod"),
            "prod-{{other}}"
        );
        assert_eq!(
            expand_self_reference("realm", "{{b64.value(realm)}}", "prod"),
            "{{b64(prod)}}"
        );
        assert_eq!(
            expand_self_reference("realm", "{{b64.value(realm)}}", "a,b"),
            "{{b64.value(realm)}}"
        );
    }

    #[test]
    fn values_over_passes_through_pure_self_refs_and_expands_composites() {
        use crate::model::{Variable, VariableCategory};
        let env_var = |cat, name: &str, value: &str| Variable {
            id: crate::VariableId::new(name),
            collection: crate::CollectionId::new("col"),
            category: cat,
            name: name.into(),
            value: value.into(),
            enabled: true,
            environment: None,
            created_at: crate::Timestamp::default(),
            updated_at: crate::Timestamp::default(),
        };
        let base = vec![
            env_var(VariableCategory::Environment, "realm", "master"),
            env_var(VariableCategory::Custom, "prefix", "pre"),
        ];
        let mut tree = tree();
        tree.folders
            .iter_mut()
            .find(|f| f.id.as_str() == "users")
            .expect("users")
            .settings
            .variables = vec![
            kv("realm", "{{realm}}", true),
            kv("prefix", "{{prefix}}-users", true),
            kv("chain", "v1", true),
        ];
        tree.folders
            .iter_mut()
            .find(|f| f.id.as_str() == "profile")
            .expect("profile")
            .settings
            .variables = vec![kv("chain", "{{chain}}-profile", true)];

        let me = inherited(&tree, &"me".into());
        let mut resolved = me.values_over(
            &base,
            &[
                kv("realm", "{{realm}}", true),
                kv("prefix", "{{b64.value(prefix)}}", true),
            ],
            &[("given_only".into(), "g".into())],
        );
        resolved.sort();
        assert_eq!(
            resolved,
            vec![
                ("chain".into(), "v1-profile".into()),
                ("given_only".into(), "g".into()),
                ("prefix".into(), "{{b64(pre-users)}}".into()),
            ]
        );
        // `given` overrides lower values as the highest layer.
        let mut with_given = me.values_over(
            &base,
            &[kv("realm", "{{realm}}", true)],
            &[("realm".into(), "forced".into())],
        );
        with_given.sort();
        assert!(with_given.contains(&("realm".into(), "forced".into())));
    }
}
