//! A5: helper functions wiring `cyberapi-script` pre-request and post-response
//! sandbox execution into L2 sending, runs, load tests, and MCP handlers.

use crate::send::{SendFailure, Sender, draw_seed, now};
use cyberapi_core::environments;
use cyberapi_core::inherit::Inherited;
use cyberapi_core::model::{Environment, HttpRequest, KvParam, Variable, VariableCategory};
use cyberapi_core::response::{HttpResponse, status_text};
use cyberapi_core::script::{
    RuntimeValues, ScriptError, ScriptInfo, ScriptLayer, ScriptLogEntry, ScriptPhase, ScriptPhaseInput,
    ScriptPhaseOutput, ScriptRequestDraft, ScriptResponseView, ScriptTestResult, ScriptVariableLayers,
    SharedTemplateOutcome, mask_phase_output,
};
use cyberapi_core::secrets;
use cyberapi_core::send;
use cyberapi_core::template::{Answers, Inputs};
use cyberapi_core::{CollectionId, ItemId};
use cyberapi_http::Watch;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// Script execution backend attached to [`Sender`].
#[derive(Clone)]
pub struct ScriptEngine(pub Arc<dyn cyberapi_script::ScriptRunner>);

impl ScriptEngine {
    pub fn new(runner: Arc<dyn cyberapi_script::ScriptRunner>) -> Self {
        Self(runner)
    }
}

impl Default for ScriptEngine {
    fn default() -> Self {
        Self(cyberapi_script::default_runner())
    }
}

/// Optional caller metadata passed into `pm.info`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SendMeta {
    pub api_name: String,
    pub iteration: u32,
    pub iteration_count: u32,
}

/// Rich answer from [`crate::send::send_detailed`], returning the saved
/// response, A2 extractions, and updated session [`RuntimeValues`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendOutcome {
    pub response: HttpResponse,
    pub extracted: cyberapi_core::run::Values,
    pub runtime: RuntimeValues,
    pub runtime_changed: bool,
}

/// Optional inputs to [`crate::send::send_detailed`].
#[derive(Default)]
pub struct SendOptions<'a> {
    pub answers: Answers,
    pub watch: Option<Watch>,
    pub values: &'a [(String, String)],
    pub meta: SendMeta,
    /// Optional preloaded raw project variables (env/custom/global headers) so
    /// batch runners reuse one store read across steps.
    pub raw_variables: Option<&'a [Variable]>,
}

/// Crate-internal execution flags threaded alongside [`SendOptions`] without
/// breaking exhaustive struct-literal construction in external crates.
#[derive(Default)]
pub(crate) struct SendInnerOptions<'a> {
    pub options: SendOptions<'a>,
    pub pooled: bool,
    pub prereq_visited: std::collections::HashSet<cyberapi_core::ItemId>,
    pub prereq_depth: u8,
}

/// Boxed details returned inside `SendFailure::PreScript`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreScriptFailure {
    pub error: ScriptError,
    pub logs: Vec<ScriptLogEntry>,
}

impl fmt::Display for PreScriptFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

pub(crate) struct PrePhaseApplied {
    pub draft: ScriptRequestDraft,
    pub runtime: RuntimeValues,
    pub logs: Vec<ScriptLogEntry>,
    pub tests: Vec<ScriptTestResult>,
}

/// Converts `(key, value)` pairs into a bounded [`RuntimeValues`].
pub(crate) fn runtime_from_pairs(pairs: &[(String, String)]) -> RuntimeValues {
    let mut out = RuntimeValues::default();
    for (k, v) in pairs {
        let _ = out.try_set(k, v.clone());
    }
    out
}

/// Loads raw project variables across all three categories before secret
/// resolution or active-environment selection.
pub(crate) async fn load_raw_variables(
    storage: &cyberapi_store::Storage,
    collection: &CollectionId,
) -> Result<Vec<Variable>, SendFailure> {
    let store = |source| SendFailure::Store { source };
    let mut variables: Vec<Variable> = Vec::new();
    for category in [
        VariableCategory::Environment,
        VariableCategory::Custom,
        VariableCategory::GlobalRequestHeader,
    ] {
        variables.extend(
            storage
                .variables()
                .list(collection.clone(), category)
                .await
                .map_err(store)?,
        );
    }
    Ok(variables)
}

/// Fills decrypted secrets and resolves the active environment over raw project variables.
pub(crate) fn resolve_variables(raw: &[Variable], sender: &Sender) -> Vec<Variable> {
    let variables = secrets::fill(raw.to_vec(), &sender.secrets);
    environments::effective(&variables, sender.environment.as_ref().map(|found| &found.id))
}

/// Loads all project variables, fills decrypted secrets, and resolves the
/// active environment override once per send.
pub(crate) async fn load_variables(sender: &Sender, collection: &CollectionId) -> Result<Vec<Variable>, SendFailure> {
    let variables = load_raw_variables(&sender.storage, collection).await?;
    Ok(resolve_variables(&variables, sender))
}

/// Merges folder/API variables, runtime values, run row overrides, and any
/// inherited header removals onto `base_vars` for template & header preparation.
pub(crate) fn merge_variables(
    base_vars: &[Variable],
    inherited: &Inherited,
    own_vars: &[KvParam],
    runtime_pairs: &[(String, String)],
    row_vars: &[(String, String)],
    removed_headers: &[String],
) -> Vec<Variable> {
    let filtered: Vec<Variable> = if removed_headers.is_empty() {
        base_vars.to_vec()
    } else {
        base_vars
            .iter()
            .filter(|var| {
                if var.category != VariableCategory::GlobalRequestHeader {
                    return true;
                }
                let name = var.name.trim();
                !removed_headers.iter().any(|gone| gone.eq_ignore_ascii_case(name))
            })
            .cloned()
            .collect()
    };
    let mut given = runtime_pairs.to_vec();
    for (name, value) in row_vars {
        cyberapi_core::run::set(&mut given, name, value.clone());
    }
    let values = inherited.values_over(&filtered, own_vars, &given);
    if values.is_empty() {
        filtered
    } else {
        cyberapi_core::run::with_values(&filtered, &values)
    }
}

/// Enabled global request headers + folder headers visible to `pm.request`.
pub(crate) fn inherited_draft_headers(base_vars: &[Variable], inherited: &Inherited) -> Vec<KvParam> {
    let mut out: Vec<KvParam> = base_vars
        .iter()
        .filter(|var| {
            var.enabled
                && var.category == VariableCategory::GlobalRequestHeader
                && !var.name.trim().is_empty()
                && !var.value.trim().is_empty()
        })
        .map(|var| KvParam {
            key: var.name.trim().to_string(),
            value: var.value.clone(),
            enabled: true,
            ..Default::default()
        })
        .collect();
    out.extend(inherited.sent_headers().cloned());
    out
}

/// Extracts structured variable scopes (`shared`, `env`, `folder`, `api`,
/// `runtime`, `run_row`) for the script sandbox.
pub(crate) fn script_variable_layers(
    base_vars: &[Variable],
    inherited: &Inherited,
    request: &HttpRequest,
    environment: Option<&Environment>,
    runtime: &RuntimeValues,
    row_vars: &[(String, String)],
) -> ScriptVariableLayers {
    let mut shared_vars = Vec::new();
    let mut shared_env_vars = Vec::new();
    let mut active_env_vars = Vec::new();
    for var in base_vars.iter().filter(|var| var.enabled) {
        if !matches!(var.category, VariableCategory::Environment | VariableCategory::Custom) {
            continue;
        }
        if var.environment.is_some() {
            active_env_vars.push((var.name.clone(), var.value.clone()));
        } else {
            shared_vars.push((var.name.clone(), var.value.clone()));
            if var.category == VariableCategory::Environment {
                shared_env_vars.push((var.name.clone(), var.value.clone()));
            }
        }
    }
    shared_env_vars.extend(active_env_vars);
    fn lookup_pairs<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
        pairs
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, val)| val.as_str())
    }
    let mut folder_vars: Vec<(String, String)> = Vec::new();
    for kv in inherited.variables.iter().filter(|kv| kv.enabled) {
        let name = kv.key.trim();
        if name.is_empty() || cyberapi_core::inherit::is_self_reference(name, &kv.value) {
            continue;
        }
        let val = if kv.value.contains("{{")
            && let Some(lower) = lookup_pairs(&folder_vars, name)
                .or_else(|| lookup_pairs(&shared_env_vars, name))
                .or_else(|| lookup_pairs(&shared_vars, name))
        {
            cyberapi_core::inherit::expand_self_reference(name, &kv.value, lower)
        } else {
            kv.value.clone()
        };
        folder_vars.push((name.to_string(), val));
    }
    let mut api_vars: Vec<(String, String)> = Vec::new();
    for kv in request.variables.iter().filter(|kv| kv.enabled && !kv.value.is_empty()) {
        let name = kv.key.trim();
        if name.is_empty() || cyberapi_core::inherit::is_self_reference(name, &kv.value) {
            continue;
        }
        let val = if kv.value.contains("{{")
            && let Some(lower) = lookup_pairs(&api_vars, name)
                .or_else(|| lookup_pairs(&folder_vars, name))
                .or_else(|| lookup_pairs(&shared_env_vars, name))
                .or_else(|| lookup_pairs(&shared_vars, name))
        {
            cyberapi_core::inherit::expand_self_reference(name, &kv.value, lower)
        } else {
            kv.value.clone()
        };
        api_vars.push((name.to_string(), val));
    }
    ScriptVariableLayers {
        shared_vars,
        env_name: environment.map(|env| env.name.clone()).unwrap_or_default(),
        env_vars: shared_env_vars,
        folder_vars,
        api_vars,
        run_row_vars: row_vars.to_vec(),
        runtime: runtime.clone(),
        dynamic_vars_seed: draw_seed(),
    }
}

pub(crate) fn cookies_from_jar(jar: &[cyberapi_core::cookie::Cookie], raw_url: &str) -> BTreeMap<String, String> {
    let with_scheme = if raw_url.contains("://") {
        raw_url.to_string()
    } else {
        format!("http://{raw_url}")
    };
    let Ok(url) = url::Url::parse(&with_scheme) else {
        return BTreeMap::new();
    };
    let current = now();
    let mut out = BTreeMap::new();
    for cookie in jar {
        if cookie.matches(&url, current) {
            out.insert(cookie.name.clone(), cookie.value.clone());
        }
    }
    out
}

pub(crate) async fn cookies_for_url(
    sender: &Sender,
    raw_url: &str,
    preloaded: Option<&[cyberapi_core::cookie::Cookie]>,
) -> BTreeMap<String, String> {
    if let Some(jar) = preloaded {
        return cookies_from_jar(jar, raw_url);
    }
    let Ok(jar) = sender.storage.cookies().list(sender.cookie_scope.clone()).await else {
        return BTreeMap::new();
    };
    cookies_from_jar(&jar, raw_url)
}

pub(crate) async fn cookies_for_pre_request(
    sender: &Sender,
    base_vars: &[Variable],
    request: &HttpRequest,
    runtime: &RuntimeValues,
    row_vars: &[(String, String)],
    preloaded: Option<&[cyberapi_core::cookie::Cookie]>,
) -> BTreeMap<String, String> {
    let merged = merge_variables(
        base_vars,
        &sender.inherited,
        &request.variables,
        &runtime.to_pairs(),
        row_vars,
        &[],
    );
    let preview = send::preview_uri(request, &merged, &sender.inherited);
    cookies_for_url(sender, &preview, preloaded).await
}

pub(crate) struct PrePhaseArgs<'a> {
    pub sender: &'a Sender,
    pub api: &'a ItemId,
    pub meta: &'a SendMeta,
    pub request: &'a HttpRequest,
    pub layers: Vec<ScriptLayer>,
    pub base_vars: &'a [Variable],
    pub runtime: RuntimeValues,
    pub row_vars: &'a [(String, String)],
    pub preloaded_cookies: Option<&'a [cyberapi_core::cookie::Cookie]>,
}

pub(crate) async fn run_pre_phase(args: PrePhaseArgs<'_>) -> Result<PrePhaseApplied, SendFailure> {
    let cookies = cookies_for_pre_request(
        args.sender,
        args.base_vars,
        args.request,
        &args.runtime,
        args.row_vars,
        args.preloaded_cookies,
    )
    .await;
    let draft = ScriptRequestDraft::from_request(
        args.request,
        inherited_draft_headers(args.base_vars, &args.sender.inherited),
    );
    let input = ScriptPhaseInput {
        phase: ScriptPhase::PreRequest,
        layers: args.layers,
        shared_layers: args.sender.inherited.shared_scripts.clone(),
        template_calls: Vec::new(),
        request: draft,
        response: None,
        cookies,
        variables: script_variable_layers(
            args.base_vars,
            &args.sender.inherited,
            args.request,
            args.sender.environment.as_ref(),
            &args.runtime,
            args.row_vars,
        ),
        info: ScriptInfo {
            event_name: ScriptPhase::PreRequest.event_name().to_string(),
            request_name: args.meta.api_name.clone(),
            request_id: args.api.as_str().to_string(),
            iteration: args.meta.iteration,
            iteration_count: args.meta.iteration_count,
        },
    };
    let mut out = args.sender.scripts.0.run_phase(input).await;
    mask_phase_output(&mut out, &args.sender.secrets);
    if let Some(error) = out.error {
        return Err(SendFailure::PreScript {
            failure: Box::new(PreScriptFailure { error, logs: out.logs }),
        });
    }
    Ok(PrePhaseApplied {
        draft: out.request,
        runtime: out.runtime,
        logs: out.logs,
        tests: out.tests,
    })
}

pub(crate) struct PostPhaseArgs<'a> {
    pub sender: &'a Sender,
    pub api: &'a ItemId,
    pub meta: &'a SendMeta,
    pub request: &'a HttpRequest,
    pub layers: Vec<ScriptLayer>,
    pub draft: ScriptRequestDraft,
    pub base_vars: &'a [Variable],
    pub runtime: RuntimeValues,
    pub row_vars: &'a [(String, String)],
    pub response: &'a HttpResponse,
    pub sent_url: &'a str,
    pub preloaded_cookies: Option<&'a [cyberapi_core::cookie::Cookie]>,
}

pub(crate) async fn run_post_phase(args: PostPhaseArgs<'_>) -> ScriptPhaseOutput {
    let cookies = cookies_for_url(args.sender, args.sent_url, args.preloaded_cookies).await;
    let status = args.response.status.unwrap_or_default();
    let omitted = args.response.body_file.is_some() || args.response.body_omitted.is_some();
    let view = ScriptResponseView {
        status,
        status_text: status_text(status).to_string(),
        latency_ms: u64::try_from(args.response.latency.as_millis()).unwrap_or(u64::MAX),
        body_size: args.response.body_size,
        headers: args.response.headers.clone(),
        body: if omitted {
            Vec::new()
        } else {
            args.response.body.clone()
        },
        body_omitted_for_script: omitted,
    };
    let input = ScriptPhaseInput {
        phase: ScriptPhase::PostResponse,
        layers: args.layers,
        shared_layers: args.sender.inherited.shared_scripts.clone(),
        template_calls: Vec::new(),
        request: args.draft,
        response: Some(view),
        cookies,
        variables: script_variable_layers(
            args.base_vars,
            &args.sender.inherited,
            args.request,
            args.sender.environment.as_ref(),
            &args.runtime,
            args.row_vars,
        ),
        info: ScriptInfo {
            event_name: ScriptPhase::PostResponse.event_name().to_string(),
            request_name: args.meta.api_name.clone(),
            request_id: args.api.as_str().to_string(),
            iteration: args.meta.iteration,
            iteration_count: args.meta.iteration_count,
        },
    };
    let mut out = args.sender.scripts.0.run_phase(input).await;
    mask_phase_output(&mut out, &args.sender.secrets);
    out
}

pub(crate) struct ResolveSharedArgs<'a> {
    pub sender: &'a Sender,
    pub api: &'a ItemId,
    pub meta: &'a SendMeta,
    pub request: &'a HttpRequest,
    pub base_vars: &'a [Variable],
    pub variables: &'a [Variable],
    pub runtime: RuntimeValues,
    pub row_vars: &'a [(String, String)],
    pub inputs: &'a Inputs,
    pub secrets: &'a secrets::SecretValues,
    pub preloaded_cookies: Option<&'a [cyberapi_core::cookie::Cookie]>,
}

/// A13: resolves all pending `{{fn(...)}}` calls targeting exported shared-script
/// functions inside `args.request` across up to 8 dependency rounds (supports nested
/// chains like `{{b64.sign.value(k)}}`) and records outcomes into `args.inputs.shared`.
pub(crate) async fn resolve_shared_templates(args: ResolveSharedArgs<'_>) -> Result<Vec<ScriptLogEntry>, SendFailure> {
    const MAX_ROUNDS: usize = 8;
    if args.sender.inherited.shared_scripts.is_empty() {
        return Ok(Vec::new());
    }
    let mut logs = Vec::new();
    let mut cached_cookies: Option<BTreeMap<String, String>> = None;
    for _ in 0..MAX_ROUNDS {
        let (effective_inherited, global_host_mappings) = args.sender.effective_host_mappings();
        let pending = send::pending_shared_calls_with_host_mappings(
            args.request,
            args.variables,
            &effective_inherited,
            args.inputs,
            args.sender.files.as_ref(),
            global_host_mappings,
        );
        if pending.is_empty() {
            break;
        }
        let cookies = match &cached_cookies {
            Some(c) => c.clone(),
            None => {
                let c = cookies_for_pre_request(
                    args.sender,
                    args.base_vars,
                    args.request,
                    &args.runtime,
                    args.row_vars,
                    args.preloaded_cookies,
                )
                .await;
                cached_cookies = Some(c.clone());
                c
            }
        };
        let draft = ScriptRequestDraft::from_request(
            args.request,
            inherited_draft_headers(args.base_vars, &args.sender.inherited),
        );
        let input = ScriptPhaseInput {
            phase: ScriptPhase::PreRequest,
            layers: Vec::new(),
            shared_layers: args.sender.inherited.shared_scripts.clone(),
            template_calls: pending.clone(),
            request: draft,
            response: None,
            cookies,
            variables: script_variable_layers(
                args.base_vars,
                &args.sender.inherited,
                args.request,
                args.sender.environment.as_ref(),
                &args.runtime,
                args.row_vars,
            ),
            info: ScriptInfo {
                event_name: ScriptPhase::PreRequest.event_name().to_string(),
                request_name: args.meta.api_name.clone(),
                request_id: args.api.as_str().to_string(),
                iteration: args.meta.iteration,
                iteration_count: args.meta.iteration_count,
            },
        };
        let mut out = args.sender.scripts.0.run_phase(input).await;
        mask_phase_output(&mut out, args.secrets);
        logs.extend(out.logs);
        if let Some(error) = out.error {
            return Err(SendFailure::PreScript {
                failure: Box::new(PreScriptFailure { error, logs }),
            });
        }
        let mut unresolved = false;
        for (idx, call) in pending.into_iter().enumerate() {
            let outcome = out
                .template_results
                .get(idx)
                .cloned()
                .unwrap_or_else(|| SharedTemplateOutcome::Failed("missing shared script result".to_string()));
            if matches!(
                outcome,
                SharedTemplateOutcome::Unknown | SharedTemplateOutcome::Failed(_)
            ) {
                unresolved = true;
            }
            args.inputs.shared.record(call, outcome);
        }
        if unresolved {
            break;
        }
    }
    Ok(logs)
}
