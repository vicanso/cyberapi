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
        let mut values = crate::run::Values::new();
        for kv in &self.variables {
            let name = kv.key.trim();
            if kv.enabled && !name.is_empty() {
                crate::run::set(&mut values, name, kv.value.clone());
            }
        }
        for kv in own {
            let name = kv.key.trim();
            if kv.enabled && !name.is_empty() && !kv.value.is_empty() {
                crate::run::set(&mut values, name, kv.value.clone());
            }
        }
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
}
