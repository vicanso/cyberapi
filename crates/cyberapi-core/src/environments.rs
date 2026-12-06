//! Named environments (#61, `docs/batch4-design.md` §5): a project's
//! variables of every category come in layers — the ones every environment
//! shares, and each named environment's. Sending in an environment takes,
//! for each name of each category, the environment's enabled variables if
//! it has one, and the shared ones otherwise; in none, the shared ones
//! alone, as before there were environments.

use crate::graphql::GraphQlBody;
use crate::model::{ContentType, Environment, HttpMethod, HttpRequest, Variable, VariableCategory};
use crate::{EnvironmentId, VariableId};
use serde::{Deserialize, Serialize};

/// R4: an explicit palette hue assigned to a named environment for visual
/// distinction in the workspace switcher, detached window, and variables dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Gray,
}

impl EnvironmentColor {
    pub const ALL: [Self; 7] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
        Self::Gray,
    ];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Gray => "gray",
        }
    }

    /// Maps an external color string (palette key, CSS name, `#rgb`/`#rrggbb`,
    /// or `rgb(...)`) into the nearest CyberAPI palette color.
    pub fn from_external(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.is_empty() || matches!(lower.as_str(), "none" | "transparent" | "default") {
            return None;
        }
        let named = match lower.as_str() {
            "red" | "crimson" | "rose" | "pink" => Some(Self::Red),
            "orange" | "coral" => Some(Self::Orange),
            "yellow" | "amber" | "gold" => Some(Self::Yellow),
            "green" | "emerald" | "teal" | "lime" | "mint" => Some(Self::Green),
            "blue" | "cyan" | "sky" | "indigo" => Some(Self::Blue),
            "purple" | "violet" | "magenta" | "plum" => Some(Self::Purple),
            "gray" | "grey" | "slate" | "zinc" | "neutral" => Some(Self::Gray),
            _ => None,
        };
        if named.is_some() {
            return named;
        }
        let (r, g, b) = parse_hex_rgb(&lower).or_else(|| parse_rgb_fn(&lower))?;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        if delta < 24 || (max > 0 && (delta as f32 / max as f32) < 0.14) {
            return Some(Self::Gray);
        }
        let (rf, gf, bf, df) = (r as f32, g as f32, b as f32, delta as f32);
        let mut hue = 60.0
            * if max == r {
                ((gf - bf) / df).rem_euclid(6.0)
            } else if max == g {
                (bf - rf) / df + 2.0
            } else {
                (rf - gf) / df + 4.0
            };
        if hue < 0.0 {
            hue += 360.0;
        }
        Some(if !(18.0..335.0).contains(&hue) {
            Self::Red
        } else if hue < 42.0 {
            Self::Orange
        } else if hue < 72.0 {
            Self::Yellow
        } else if hue < 168.0 {
            Self::Green
        } else if hue < 255.0 {
            Self::Blue
        } else {
            Self::Purple
        })
    }
}

fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let hex = raw.strip_prefix('#')?;
    match hex.len() {
        3 | 4 => {
            let nibble = |i| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|v| v * 17);
            if hex.len() == 4 && nibble(3)? == 0 {
                return None;
            }
            Some((nibble(0)?, nibble(1)?, nibble(2)?))
        }
        6 | 8 => {
            let byte = |i| u8::from_str_radix(&hex[i..i + 2], 16).ok();
            if hex.len() == 8 && byte(6)? == 0 {
                return None;
            }
            Some((byte(0)?, byte(2)?, byte(4)?))
        }
        _ => None,
    }
}

fn parse_rgb_fn(raw: &str) -> Option<(u8, u8, u8)> {
    let inner = raw
        .strip_prefix("rgba(")
        .or_else(|| raw.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let (channels, alpha) = match inner.split_once('/') {
        Some((ch, a)) => (ch, Some(a.trim())),
        None => (inner, None),
    };
    let parts: Vec<&str> = channels
        .split([',', ' ', '\t'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    if parts.len() == 4 && parts[3].parse::<f32>().ok().is_some_and(|a| a <= 0.0) {
        return None;
    }
    if alpha.and_then(|a| a.parse::<f32>().ok()).is_some_and(|a| a <= 0.0) {
        return None;
    }
    let ch = |s: &str| s.parse::<u8>().ok();
    Some((ch(parts[0])?, ch(parts[1])?, ch(parts[2])?))
}

/// D6: whether sending `request` in an environment marked as production is
/// asked about first: whatever may change something there — an HTTP method
/// other than GET, HEAD or OPTIONS, a GraphQL mutation, a gRPC call, a
/// WebSocket connection. A GraphQL query or subscription is not, whatever
/// its method.
pub fn asks_first(request: &HttpRequest) -> bool {
    if request.content_type == ContentType::GraphQl
        && !matches!(request.method, HttpMethod::Grpc | HttpMethod::WebSocket)
    {
        return GraphQlBody::read(&request.body).is_mutation();
    }
    !matches!(request.method, HttpMethod::Get | HttpMethod::Head | HttpMethod::Options)
}

/// The variables a send in `current` reads, as the old rules read a
/// project's: the shared ones not stood in for, then the environment's. A
/// global header's name is matched as headers are, without case; the
/// others as written.
pub fn effective(variables: &[Variable], current: Option<&EnvironmentId>) -> Vec<Variable> {
    let Some(current) = current else {
        return variables
            .iter()
            .filter(|variable| variable.environment.is_none())
            .cloned()
            .collect();
    };
    let same = |a: &Variable, b: &Variable| {
        a.category == b.category
            && if a.category == VariableCategory::GlobalRequestHeader {
                a.name.trim().eq_ignore_ascii_case(b.name.trim())
            } else {
                a.name == b.name
            }
    };
    let own: Vec<&Variable> = variables
        .iter()
        .filter(|variable| variable.environment.as_ref() == Some(current) && variable.enabled)
        .collect();
    variables
        .iter()
        .filter(|variable| variable.environment.is_none() && !own.iter().any(|mine| same(mine, variable)))
        .chain(own.iter().copied())
        .cloned()
        .collect()
}

/// Whether `name` is one of `environments`' already, `except` the one being
/// renamed: names are told apart without case or the blanks around them.
pub fn name_taken(environments: &[Environment], name: &str, except: Option<&EnvironmentId>) -> bool {
    let name = name.trim();
    environments
        .iter()
        .filter(|environment| Some(&environment.id) != except)
        .any(|environment| environment.name.trim().eq_ignore_ascii_case(name))
}

/// `environments` in `order`: those it names first, as it names them; the
/// rest after, as they were. An id that is none of them is passed over.
pub fn reordered(environments: &[Environment], order: &[EnvironmentId]) -> Vec<Environment> {
    let mut placed: Vec<Environment> = Vec::new();
    for id in order {
        if !placed.iter().any(|found| &found.id == id)
            && let Some(found) = environments.iter().find(|environment| &environment.id == id)
        {
            placed.push(found.clone());
        }
    }
    let rest: Vec<Environment> = environments
        .iter()
        .filter(|environment| !placed.iter().any(|found| found.id == environment.id))
        .cloned()
        .collect();
    placed.extend(rest);
    placed
}

fn same_variable_name(category: VariableCategory, a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if category == VariableCategory::GlobalRequestHeader {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// D8: distinct non-empty variable names across all layers of `category`,
/// in order of first appearance (shared layer first, then named environments).
pub fn matrix_names(variables: &[Variable], category: VariableCategory) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let shared = variables.iter().filter(|v| v.environment.is_none());
    let named = variables.iter().filter(|v| v.environment.is_some());
    for variable in shared.chain(named).filter(|v| v.category == category) {
        let name = variable.name.trim();
        if !name.is_empty() && !names.iter().any(|seen| same_variable_name(category, seen, name)) {
            names.push(name.to_string());
        }
    }
    names
}

/// D8: the variable representing `name` in `environment` (`None` for the
/// shared layer), preferring an enabled entry over a disabled one.
pub fn layer_variable<'a>(
    variables: &'a [Variable],
    category: VariableCategory,
    environment: Option<&EnvironmentId>,
    name: &str,
) -> Option<&'a Variable> {
    let mut matches = variables.iter().filter(|variable| {
        variable.category == category
            && variable.environment.as_ref() == environment
            && same_variable_name(category, &variable.name, name)
    });
    let first = matches.next()?;
    if first.enabled {
        return Some(first);
    }
    matches.find(|variable| variable.enabled).or(Some(first))
}

/// D8: redundant duplicate variable IDs within the same layer of `category`
/// (keeping the primary entry chosen by [`layer_variable`] for each name and
/// layer).
pub fn duplicate_ids(variables: &[Variable], category: VariableCategory) -> Vec<VariableId> {
    let mut kept: Vec<VariableId> = Vec::new();
    let mut duplicates: Vec<VariableId> = Vec::new();
    for variable in variables.iter().filter(|v| v.category == category) {
        let name = variable.name.trim();
        if name.is_empty() {
            continue;
        }
        if let Some(primary) = layer_variable(variables, category, variable.environment.as_ref(), name) {
            if primary.id == variable.id && !kept.contains(&variable.id) {
                kept.push(variable.id.clone());
            } else {
                duplicates.push(variable.id.clone());
            }
        }
    }
    duplicates
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn what_may_change_something_is_asked_about_first() {
        let request = |method: HttpMethod| HttpRequest {
            method,
            ..Default::default()
        };
        for method in [HttpMethod::Get, HttpMethod::Head, HttpMethod::Options] {
            assert!(!asks_first(&request(method)), "{method:?}");
        }
        for method in [
            HttpMethod::Post,
            HttpMethod::Put,
            HttpMethod::Patch,
            HttpMethod::Delete,
            HttpMethod::Grpc,
            HttpMethod::WebSocket,
        ] {
            assert!(asks_first(&request(method)), "{method:?}");
        }
        let graphql = |query: &str| HttpRequest {
            method: HttpMethod::Post,
            content_type: ContentType::GraphQl,
            body: GraphQlBody {
                query: query.into(),
                ..Default::default()
            }
            .to_body(),
            ..Default::default()
        };
        assert!(!asks_first(&graphql("{ me { id } }")), "a query, though POSTed");
        assert!(!asks_first(&graphql("subscription { tick }")));
        assert!(asks_first(&graphql("mutation { logout }")));
    }

    fn variable(category: VariableCategory, name: &str, value: &str, environment: Option<&str>) -> Variable {
        Variable {
            id: format!("{name}-{value}").into(),
            collection: "c".into(),
            category,
            name: name.into(),
            value: value.into(),
            enabled: true,
            environment: environment.map(EnvironmentId::from),
            created_at: Default::default(),
            updated_at: Default::default(),
        }
    }

    fn values(variables: &[Variable]) -> Vec<String> {
        variables
            .iter()
            .map(|variable| format!("{}={}", variable.name, variable.value))
            .collect()
    }

    fn sample() -> Vec<Variable> {
        use VariableCategory::*;
        let mut off = variable(Custom, "token", "dev-off", Some("dev"));
        off.enabled = false;
        vec![
            variable(Environment, "HOST", "shared", None),
            variable(Custom, "token", "shared", None),
            variable(Custom, "user", "shared", None),
            variable(GlobalRequestHeader, "X-Team", "shared", None),
            variable(GlobalRequestHeader, "X-Trace", "shared", None),
            variable(Environment, "HOST", "dev", Some("dev")),
            off,
            variable(GlobalRequestHeader, "x-team", "dev", Some("dev")),
            variable(Environment, "HOST", "prod", Some("prod")),
        ]
    }

    #[test]
    fn an_environment_stands_in_for_the_shared_names_it_has() {
        let dev = effective(&sample(), Some(&"dev".into()));
        assert_eq!(
            values(&dev),
            [
                "token=shared",
                "user=shared",
                "X-Trace=shared",
                "HOST=dev",
                "x-team=dev"
            ],
            "a header by its name without case; a turned-off one stands in for nothing"
        );
        let none = effective(&sample(), None);
        assert_eq!(
            values(&none),
            [
                "HOST=shared",
                "token=shared",
                "user=shared",
                "X-Team=shared",
                "X-Trace=shared"
            ],
            "no environment: the shared ones, as before"
        );
        let gone = effective(&sample(), Some(&"gone".into()));
        assert_eq!(
            values(&gone),
            values(&none),
            "an environment that is not there has nothing"
        );
    }

    #[test]
    fn names_are_one_each_and_orders_keep_the_rest() {
        let environment = |id: &str, name: &str| Environment {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        };
        let list = [
            environment("a", "dev"),
            environment("b", "Prod"),
            environment("c", "qa"),
        ];
        assert!(name_taken(&list, " prod ", None));
        assert!(!name_taken(&list, "prod", Some(&"b".into())), "its own name");
        assert!(!name_taken(&list, "staging", None));
        let ids = |list: Vec<Environment>| list.into_iter().map(|e| e.id.to_string()).collect::<Vec<_>>();
        assert_eq!(
            ids(reordered(&list, &["c".into(), "x".into(), "a".into()])),
            ["c", "a", "b"]
        );
        assert_eq!(ids(reordered(&list, &[])), ["a", "b", "c"]);
    }

    #[test]
    fn matrix_names_and_duplicates_group_by_layer_and_category_case_rules() {
        use VariableCategory::*;
        let mut vars = sample();
        vars.push(variable(Environment, "ONLY_PROD", "1", Some("prod")));
        vars.push(variable(Environment, "HOST", "dup-dev", Some("dev")));
        assert_eq!(matrix_names(&vars, Environment), ["HOST", "ONLY_PROD"]);
        assert_eq!(matrix_names(&vars, GlobalRequestHeader), ["X-Team", "X-Trace"]);
        assert_eq!(
            duplicate_ids(&vars, Environment),
            vec![VariableId::from("HOST-dup-dev")]
        );
    }

    #[test]
    fn external_colors_map_into_the_environment_palette() {
        assert_eq!(EnvironmentColor::from_external("#ef4444"), Some(EnvironmentColor::Red));
        assert_eq!(EnvironmentColor::from_external("#f00"), Some(EnvironmentColor::Red));
        assert_eq!(
            EnvironmentColor::from_external("rgb(249, 115, 22)"),
            Some(EnvironmentColor::Orange)
        );
        assert_eq!(
            EnvironmentColor::from_external("#eab308"),
            Some(EnvironmentColor::Yellow)
        );
        assert_eq!(
            EnvironmentColor::from_external("emerald"),
            Some(EnvironmentColor::Green)
        );
        assert_eq!(EnvironmentColor::from_external("#3b82f6"), Some(EnvironmentColor::Blue));
        assert_eq!(
            EnvironmentColor::from_external("purple"),
            Some(EnvironmentColor::Purple)
        );
        assert_eq!(EnvironmentColor::from_external("#6b7280"), Some(EnvironmentColor::Gray));
        assert_eq!(EnvironmentColor::from_external("#ffffff"), Some(EnvironmentColor::Gray));
        assert_eq!(EnvironmentColor::from_external("#00000000"), None);
        assert_eq!(EnvironmentColor::from_external("transparent"), None);
        assert_eq!(EnvironmentColor::from_external("not-a-color"), None);
    }
}
