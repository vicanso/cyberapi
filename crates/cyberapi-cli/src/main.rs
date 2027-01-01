//! A4: `cyberapi-cli run FILE`: a project's APIs, or one folder's, sent one
//! after another in the tree's order as the app's Run… sends them, for a
//! terminal or CI. FILE is whatever the app imports — CyberAPI's own export
//! (kept in git, its ids kept for `get`), a Postman collection, Insomnia,
//! OpenAPI, Bruno, Hoppscotch… — held in memory: no database, no server.
//! `--env` picks one of its named environments, `--env-file` adds another
//! file's, `--var` and `--data` give values read as `{{value(name)}}`.
//! `env(NAME)` reads this process's environment, CI's secrets. Each send is
//! printed as it ends; `--junit` writes the run as JUnit XML. The exit code
//! is 0 when every send held, 1 when one did not, 2 when nothing could run.

mod remote;
mod report;

use clap::{Parser, Subcommand};
use cyberapi_core::dir_format::{ROOT_FILE, parse_dir};
use cyberapi_core::import::{self, ImportBundle};
use cyberapi_core::inherit;
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::run::{self as rules, Values};
use cyberapi_core::run_plan::{RunPlan, find_plan};
use cyberapi_core::secrets::{self, SecretValues};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::template::{Answers, BaseDir, Env, EnvReader, FileReader, Op, OpReader, is_valid_op_ref};
use cyberapi_core::tree::{ItemKind, Tree};
use cyberapi_core::{ItemId, version};
use cyberapi_http::{NativeEngine, TargetPolicy};
use cyberapi_service::dir_zip::{MAX_ZIP_ENTRIES, MAX_ZIP_TOTAL_BYTES, unpack_dir_zip};
use cyberapi_service::{PlannedStep, RunPlanExecution, RunStep, Sender, StepResult};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What `--version` says: the release's version or a nightly's, and the
/// commit.
fn described() -> &'static str {
    static DESCRIBED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DESCRIBED.get_or_init(version::describe)
}

#[derive(Parser)]
#[command(name = "cyberapi-cli", version = described(), about = "CyberAPI without its window")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Runs a project file's APIs, one folder's in tree order, or a saved RunPlan.
    Run(RunArgs),
}

#[derive(clap::Args)]
struct RunArgs {
    /// The project: a CyberAPI YAML directory (or zip), CyberAPI's JSON
    /// export, a Postman collection, an Insomnia export, an OpenAPI document,
    /// a Bruno or Hoppscotch file… (omit when using --server, --token, and --project)
    file: Option<PathBuf>,
    /// CyberAPI bridge URL (`http://…` or `https://…`) to run a server project directly.
    #[arg(long, env = "CYBERAPI_SERVER", value_name = "URL")]
    server: Option<String>,
    /// Account MCP token (`cat_…`) used to authenticate with `--server`.
    #[arg(long, env = "CYBERAPI_TOKEN", hide_env_values = true, value_name = "TOKEN")]
    token: Option<String>,
    /// Server project ULID id or case-insensitive name on `--server`.
    #[arg(long, value_name = "ID_OR_NAME")]
    project: Option<String>,
    /// Secret variable value (`NAME=VALUE`, repeatable). Also resolved from `CYBERAPI_SECRET_<NAME>`.
    #[arg(long = "secret", value_name = "NAME=VALUE", value_parser = pair)]
    secrets: Vec<(String, String)>,
    /// Runs only the folder of this path (`users/admin`) or id.
    #[arg(long, conflicts_with = "plan")]
    folder: Option<String>,
    /// Runs a saved RunPlan by ULID id or case-insensitive name.
    #[arg(long, conflicts_with = "folder", value_name = "NAME_OR_ID")]
    plan: Option<String>,
    /// The named environment to run in, by its name in any case.
    #[arg(long)]
    env: Option<String>,
    /// A file whose variables and named environments are added: a Postman
    /// or Hoppscotch environment, a Bruno environment… Later ones stand
    /// for earlier ones; with no --env, the last one's environment, when it
    /// has one, is the run's.
    #[arg(long = "env-file", value_name = "FILE")]
    env_files: Vec<PathBuf>,
    /// A value for every request, read as {{value(NAME)}} and as an
    /// address's {{NAME}}, over the project's of that name.
    #[arg(long = "var", value_name = "NAME=VALUE", value_parser = pair)]
    vars: Vec<(String, String)>,
    /// A data file — CSV with a header row, or a JSON array of objects —
    /// run once for each row, its values read as --var's are.
    #[arg(long, value_name = "FILE")]
    data: Option<PathBuf>,
    /// What a prompt(LABEL) is answered with.
    #[arg(long = "prompt", value_name = "LABEL=VALUE", value_parser = pair)]
    prompts: Vec<(String, String)>,
    /// Writes the run as JUnit XML to this file.
    #[arg(long, value_name = "FILE")]
    junit: Option<PathBuf>,
    /// Writes the run as an HTML report to this file.
    #[arg(long, value_name = "FILE")]
    html: Option<PathBuf>,
    /// Pause between sends, in milliseconds (up to 60000).
    #[arg(long = "delay-ms", value_name = "MS")]
    delay_ms: Option<u32>,
    /// Retries a failed send up to this many times (up to 10).
    #[arg(long, value_name = "COUNT")]
    retries: Option<u32>,
    /// Stops the run as soon as a send fails (pass `--bail=false` to override a plan's bail).
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true, value_name = "BOOL")]
    bail: Option<bool>,
    /// Follows redirects, as the app's setting does.
    #[arg(long)]
    follow_redirects: bool,
    /// Accepts any certificate: self-signed, expired, another name's.
    #[arg(long)]
    insecure: bool,
    /// Maps HOST:PORT directly to IP without DNS, like `curl --resolve`.
    #[arg(long = "resolve", value_name = "HOST:PORT:IP", value_parser = cyberapi_core::host_map::parse_resolve)]
    resolves: Vec<cyberapi_core::host_map::HostMapping>,
}

/// `NAME=VALUE`.
fn pair(text: &str) -> Result<(String, String), String> {
    match text.split_once('=') {
        Some((name, value)) if !name.trim().is_empty() => Ok((name.trim().to_string(), value.to_string())),
        _ => Err(format!("{text:?} is not NAME=VALUE")),
    }
}

/// Files a request reads (`readFile`): one named by a path relative to the
/// project file, or a whole one.
struct Files {
    base: PathBuf,
}

impl FileReader for Files {
    fn read(&self, file: &str, _: Option<BaseDir>) -> Result<Vec<u8>, String> {
        if file.starts_with(cyberapi_core::send::PAGE_FILE) {
            return Err("this file was chosen in the browser and is not on this machine".into());
        }
        let path = self.base.join(file);
        std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))
    }
}

/// `env(NAME)` (D2): this process's environment — CI's secrets.
struct ProcessEnv;

impl EnvReader for ProcessEnv {
    fn read(&self, names: &[String]) -> Env {
        Env::Read(
            names
                .iter()
                .map(|name| (name.clone(), std::env::var(name).ok()))
                .collect(),
        )
    }
}

/// `op("op://...")` (R10): reads 1Password CLI (`op read --no-newline <ref>`)
/// directly without a shell, timeout-bounded, cached in process RAM only.
#[derive(Default)]
struct ProcessOp {
    cache: Mutex<HashMap<String, String>>,
}

impl OpReader for ProcessOp {
    fn read(&self, refs: &[String]) -> Op {
        let mut read = HashMap::with_capacity(refs.len());
        for reference in refs {
            if !is_valid_op_ref(reference) {
                read.insert(reference.clone(), None);
                continue;
            }
            if let Some(cached) = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(reference)
                .cloned()
            {
                read.insert(reference.clone(), Some(cached));
                continue;
            }
            match read_one_op(reference) {
                Ok(Some(secret)) => {
                    self.cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .insert(reference.clone(), secret.clone());
                    read.insert(reference.clone(), Some(secret));
                }
                Ok(None) => {
                    read.insert(reference.clone(), None);
                }
                Err(reason) => return Op::Unread(reason),
            }
        }
        Op::Read(read)
    }
}

fn read_one_op(reference: &str) -> Result<Option<String>, String> {
    const WAIT: std::time::Duration = std::time::Duration::from_secs(10);
    use std::io::Read as _;
    use std::process::{Command, Stdio};

    let mut child = match Command::new("op")
        .args(["read", "--no-newline", reference])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("1Password CLI (`op`) was not found in PATH".into());
        }
        Err(error) => return Err(format!("failed to start `op`: {error}")),
    };
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let (out_tx, out_rx) = std::sync::mpsc::channel();
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        let _ = out_tx.send(bytes);
    });
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        let _ = err_tx.send(bytes);
    });
    let deadline = Instant::now() + WAIT;
    let Ok(out_bytes) = out_rx.recv_timeout(WAIT) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("1Password CLI (`op`) timed out after {}s", WAIT.as_secs()));
    };
    let Ok(err_bytes) = err_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("1Password CLI (`op`) timed out after {}s", WAIT.as_secs()));
    };
    let status = child.wait().map_err(|_| "failed waiting for `op`".to_string())?;
    if status.success() {
        let secret = String::from_utf8(out_bytes).map_err(|_| "1Password secret is not valid UTF-8".to_string())?;
        return Ok((!secret.is_empty()).then_some(secret));
    }
    let stderr_text = String::from_utf8_lossy(&err_bytes).trim().to_string();
    let lower = stderr_text.to_ascii_lowercase();
    if lower.contains("could not be found")
        || lower.contains("could not find")
        || lower.contains("isn't an item")
        || lower.contains("is not an item")
        || lower.contains("does not exist")
        || lower.contains("no such field")
        || (lower.contains("not found") && !lower.contains("command not found"))
    {
        Ok(None)
    } else if stderr_text.is_empty() {
        Err(format!("1Password CLI (`op`) exited with status {status}"))
    } else {
        Err(stderr_text)
    }
}

fn main() -> ExitCode {
    let Command::Run(args) = Cli::parse().command;
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let handle = runtime.handle().clone();
    match runtime.block_on(run(args, handle)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn read_dir_yaml(root: &Path) -> Result<Vec<(String, String)>, String> {
    let mut stack = vec![root.to_path_buf()];
    let mut files = Vec::new();
    let mut total_bytes = 0usize;

    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("{}: {error}", dir.display()))?;
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let kind = entry
                .file_type()
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if kind.is_dir() {
                stack.push(path);
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            if !lower.ends_with(".yaml") && !lower.ends_with(".yml") {
                continue;
            }
            if files.len() >= MAX_ZIP_ENTRIES {
                return Err(format!(
                    "too many YAML files under {} (max {MAX_ZIP_ENTRIES})",
                    root.display()
                ));
            }
            let text = std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            total_bytes = total_bytes.saturating_add(text.len());
            if total_bytes > MAX_ZIP_TOTAL_BYTES {
                return Err(format!("YAML files under {} exceed size limit", root.display()));
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|error| format!("{}: {error}", path.display()))?
                .to_string_lossy()
                .replace('\\', "/");
            files.push((rel, text));
        }
    }
    Ok(files)
}

fn load_project(path: &Path) -> Result<(ProjectConfig, PathBuf), String> {
    if path.is_dir() {
        let files = read_dir_yaml(path)?;
        let parsed = parse_dir(&files).map_err(|error| format!("{}: {error}", path.display()))?;
        return Ok((parsed.config, path.to_path_buf()));
    }
    if path.file_name().and_then(|name| name.to_str()) == Some(ROOT_FILE)
        && let Some(parent) = path.parent()
    {
        let files = read_dir_yaml(parent)?;
        let parsed = parse_dir(&files).map_err(|error| format!("{}: {error}", path.display()))?;
        return Ok((parsed.config, parent.to_path_buf()));
    }
    let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let is_zip = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        || bytes.starts_with(b"PK\x03\x04");
    let base = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if is_zip {
        let files = unpack_dir_zip(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
        let parsed = parse_dir(&files).map_err(|error| format!("{}: {error}", path.display()))?;
        return Ok((parsed.config, base));
    }
    let text = String::from_utf8(bytes).map_err(|_| format!("{}: not valid UTF-8", path.display()))?;
    let mut config: ProjectConfig = rules::project(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    // CyberAPI's own export says no name: the file's.
    if config.name.trim().is_empty() {
        config.name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "CyberAPI".into());
    }
    Ok((config, base))
}

/// The folder `wanted` names: its id, or its path of names from the top.
fn folder(tree: &Tree, wanted: &str) -> Option<ItemId> {
    let id = ItemId::new(wanted);
    if tree.get(&id).is_some_and(|node| node.kind() == ItemKind::Folder) {
        return Some(id);
    }
    let mut level = tree.top_level_ids();
    let mut found = None;
    for name in wanted.split('/').map(str::trim).filter(|name| !name.is_empty()) {
        let next = level.iter().find(|id| {
            tree.get(id)
                .is_some_and(|node| node.kind() == ItemKind::Folder && node.name() == name)
        })?;
        found = Some(next.clone());
        level = tree.get(next).map(|node| node.children().to_vec()).unwrap_or_default();
    }
    found
}

struct BuiltSteps {
    steps: Vec<PlannedStep>,
    places: Vec<report::Place>,
    assertions: Vec<Vec<cyberapi_core::assertions::Assertion>>,
    plan: Option<RunPlan>,
}

fn build_cli_steps(
    config: &ProjectConfig,
    tree_data: &cyberapi_core::tree::TreeData,
    tree: &Tree,
    folder_arg: Option<&str>,
    plan_arg: Option<&str>,
) -> Result<BuiltSteps, String> {
    if let Some(wanted) = plan_arg {
        let plan = find_plan(&config.settings.run_plans, wanted).cloned().ok_or_else(|| {
            let named: Vec<&str> = config.settings.run_plans.iter().map(|p| p.name.as_str()).collect();
            format!("no run plan {wanted:?}; the project has {}", report::listed(&named))
        })?;
        let mut steps = Vec::new();
        let mut places = Vec::new();
        let mut assertions = Vec::new();
        for step in plan.steps.iter().filter(|s| s.enabled) {
            if let Some(api) = tree_data.apis.iter().find(|a| a.id == step.api) {
                places.push(report::place(tree, &api.id));
                assertions.push(api.request.assertions.clone());
                steps.push(PlannedStep::Step(Box::new(RunStep {
                    api: api.id.clone(),
                    name: api.name.clone(),
                    request: api.request.clone(),
                    inherited: inherit::inherited(tree_data, &api.id),
                    condition: step.condition.clone(),
                })));
            } else {
                let id_str = step.api.as_str().to_string();
                places.push(report::Place {
                    folders: String::new(),
                    name: format!("[missing: {id_str}]"),
                });
                assertions.push(Vec::new());
                steps.push(PlannedStep::Skipped {
                    api: step.api.clone(),
                    name: id_str.clone(),
                    reason: format!("API {id_str} no longer exists in the project"),
                });
            }
        }
        if steps.is_empty() {
            return Err("nothing to run: the plan has no enabled steps".into());
        }
        return Ok(BuiltSteps {
            steps,
            places,
            assertions,
            plan: Some(plan),
        });
    }

    let within = match folder_arg {
        Some(wanted) => Some(folder(tree, wanted).ok_or_else(|| format!("no folder {wanted:?} in the project"))?),
        None => None,
    };
    let planned = rules::plan(tree_data, within.as_ref());
    if planned.is_empty() {
        return Err("nothing to run: no API there".into());
    }
    let mut steps = Vec::with_capacity(planned.len());
    let mut places = Vec::with_capacity(planned.len());
    let mut assertions = Vec::with_capacity(planned.len());
    for id in planned {
        let Some(api) = tree_data.apis.iter().find(|api| api.id == id) else {
            continue;
        };
        places.push(report::place(tree, &api.id));
        assertions.push(api.request.assertions.clone());
        steps.push(PlannedStep::Step(Box::new(RunStep {
            api: api.id.clone(),
            name: api.name.clone(),
            request: api.request.clone(),
            inherited: inherit::inherited(tree_data, &api.id),
            condition: Default::default(),
        })));
    }
    Ok(BuiltSteps {
        steps,
        places,
        assertions,
        plan: None,
    })
}

fn load_cli_rows(data_file: Option<&Path>, cli_vars: &[(String, String)]) -> Result<Vec<Values>, String> {
    let rows: Vec<Values> = match data_file {
        Some(file) => rules::rows(&read(file)?).map_err(|error| format!("{}: {error}", file.display()))?,
        None => Vec::new(),
    };
    if rows.is_empty() {
        return Ok(if cli_vars.is_empty() {
            Vec::new()
        } else {
            vec![cli_vars.to_vec()]
        });
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut values = cli_vars.to_vec();
            for (name, value) in row {
                rules::set(&mut values, &name, value);
            }
            values
        })
        .collect())
}

struct ReportTargets<'a> {
    junit: Option<&'a Path>,
    html: Option<&'a Path>,
    secrets: &'a SecretValues,
}

fn write_cli_reports(
    suite: &str,
    results: &[StepResult],
    built: &BuiltSteps,
    passes: usize,
    targets: ReportTargets<'_>,
) -> Result<(), String> {
    if targets.junit.is_none() && targets.html.is_none() {
        return Ok(());
    }
    let masked_suite = secrets::mask(suite, targets.secrets);
    let cases: Vec<rules::Case> = results
        .iter()
        .map(|result| {
            report::masked_case(
                result,
                &built.places[result.step],
                passes > 1,
                &built.assertions[result.step],
                targets.secrets,
            )
        })
        .collect();
    if let Some(file) = targets.junit {
        std::fs::write(file, rules::junit(&masked_suite, &cases))
            .map_err(|error| format!("{}: {error}", file.display()))?;
    }
    if let Some(file) = targets.html {
        std::fs::write(file, rules::html_report(&masked_suite, &cases))
            .map_err(|error| format!("{}: {error}", file.display()))?;
    }
    Ok(())
}

fn resolve_cli_environment(
    config: &ProjectConfig,
    requested: Option<&str>,
) -> Result<Option<cyberapi_core::model::Environment>, String> {
    let Some(wanted) = requested else {
        return Ok(None);
    };
    config
        .environments
        .iter()
        .find(|environment| environment.name.eq_ignore_ascii_case(wanted.trim()))
        .cloned()
        .map(Some)
        .ok_or_else(|| {
            let named: Vec<&str> = config.environments.iter().map(|e| e.name.as_str()).collect();
            format!("no environment {wanted:?}; the project has {}", report::listed(&named))
        })
}

struct CliSenderArgs {
    storage: cyberapi_store::Storage,
    engine: Arc<NativeEngine>,
    base: PathBuf,
    environment: Option<cyberapi_core::model::Environment>,
    secrets: SecretValues,
    follow_redirects: bool,
    insecure: bool,
}

fn build_cli_sender(args: CliSenderArgs) -> Sender {
    Sender {
        storage: args.storage,
        engine: args.engine,
        files: Arc::new(Files { base: args.base }),
        env: Arc::new(ProcessEnv),
        op: Arc::new(ProcessOp::default()),
        user_agent: format!("CyberAPI/{} (cli)", version::VERSION),
        timeouts: Timeouts::default(),
        sending: SendPrefs {
            follow_redirects: args.follow_redirects,
            accept_invalid_certs: args.insecure,
            ..Default::default()
        },
        inherited: Default::default(),
        environment: args.environment,
        tokens: Default::default(),
        secrets: args.secrets,
        runtime: Vec::new(),
        cookie_scope: Default::default(),
        scripts: Default::default(),
    }
}

async fn load_source_project(
    args: &RunArgs,
    engine: &NativeEngine,
) -> Result<(Option<cyberapi_core::model::Collection>, ProjectConfig, PathBuf), String> {
    match remote::validate_source(
        args.file.as_deref(),
        args.server.as_deref(),
        args.token.as_deref(),
        args.project.as_deref(),
    )? {
        remote::ProjectSource::File(path) => {
            let (config, base) = load_project(path)?;
            Ok((None, config, base))
        }
        remote::ProjectSource::Remote { server, token, project } => {
            let snapshot =
                remote::fetch_snapshot(engine, server, token, project, args.insecure, &args.resolves).await?;
            let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            Ok((Some(snapshot.collection), snapshot.config, base))
        }
    }
}

/// Runs it; whether every non-skipped send held, or why it could not run.
async fn run(args: RunArgs, handle: tokio::runtime::Handle) -> Result<bool, String> {
    let engine = Arc::new(
        NativeEngine::new(handle, TargetPolicy::Anywhere)
            .with_proxies()
            .with_host_mappings(),
    );
    let (remote_collection, mut config, base) = load_source_project(&args, &engine).await?;
    let mut from_file = None;
    for file in &args.env_files {
        let bundle: ImportBundle =
            import::parse(&read(file)?).map_err(|error| format!("{}: {error}", file.display()))?;
        rules::add_environments(&mut config, &bundle.environment, &bundle.environments);
        if let [environment] = &bundle.environments[..] {
            from_file = Some(environment.name.clone());
        }
    }
    if !args.resolves.is_empty() {
        let mut combined = args.resolves;
        combined.extend(std::mem::take(&mut config.settings.host_mappings));
        config.settings.host_mappings = combined;
    }
    let tree_data = config.tree();
    let tree = Tree::build(&tree_data);
    let built = build_cli_steps(&config, &tree_data, &tree, args.folder.as_deref(), args.plan.as_deref())?;
    let environment = resolve_cli_environment(&config, args.env.as_deref().or(from_file.as_deref()))?;
    let rows = load_cli_rows(args.data.as_deref(), &args.vars)?;
    let passes = rows.len().max(1);

    let secret_res = remote::resolve_secrets(&config, &args.secrets);
    let (storage, collection_id) =
        remote::prepare_memory_storage(remote_collection.as_ref(), &config, &secret_res.store_values).await?;

    let sender = build_cli_sender(CliSenderArgs {
        storage,
        engine,
        base,
        environment,
        secrets: secret_res.store_values,
        follow_redirects: args.follow_redirects,
        insecure: args.insecure,
    });
    let started = Instant::now();
    let results: Arc<Mutex<Vec<StepResult>>> = Arc::default();
    let told = results.clone();
    let printed = built.places.clone();
    let assertions_for_log = built.assertions.clone();
    let mask_secrets = secret_res.mask_values.clone();
    let plan_opts = built.plan.as_ref().map(RunPlan::options).unwrap_or_default();
    let options = rules::RunOptions {
        delay_ms: args.delay_ms.unwrap_or(plan_opts.delay_ms),
        retries: args.retries.unwrap_or(plan_opts.retries),
        bail: args.bail.unwrap_or(plan_opts.bail),
    }
    .bounded();
    cyberapi_service::run_planned_with_options(
        sender,
        RunPlanExecution {
            collection: collection_id,
            steps: built.steps.clone(),
            rows,
            answers: Answers {
                file: None,
                prompts: args.prompts.into_iter().collect(),
            },
            options,
            sleep: Arc::new(|duration| Box::pin(tokio::time::sleep(duration))),
            report: Arc::new(move |result| {
                let place = &printed[result.step];
                println!(
                    "{}",
                    secrets::mask(&report::line(&result, place, passes > 1), &mask_secrets)
                );
                for detail in report::details(&result, &assertions_for_log[result.step]) {
                    println!("    {}", secrets::mask(&detail, &mask_secrets));
                }
                if let Ok(mut results) = told.lock() {
                    results.push(result);
                }
            }),
        },
    )
    .await;
    let results = results.lock().map(|results| results.clone()).unwrap_or_default();
    let held = results.iter().filter(|result| result.held()).count();
    let skipped = results.iter().filter(|result| result.is_skipped()).count();
    let failed = results.len() - held - skipped;
    println!();
    if skipped > 0 {
        println!(
            "{held} held, {failed} failed, {skipped} skipped, in {:.2} s",
            started.elapsed().as_secs_f64()
        );
    } else {
        println!(
            "{held} held, {failed} failed, in {:.2} s",
            started.elapsed().as_secs_f64()
        );
    }
    write_cli_reports(
        &config.name,
        &results,
        &built,
        passes,
        ReportTargets {
            junit: args.junit.as_deref(),
            html: args.html.as_deref(),
            secrets: &secret_res.mask_values,
        },
    )?;
    Ok(failed == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::CollectionId;
    use cyberapi_core::dir_format::export_dir;
    use cyberapi_core::model::{ApiSetting, Folder, HttpMethod, HttpRequest};
    use cyberapi_service::dir_zip::pack_dir_zip;

    #[test]
    fn cli_loads_b12_directory_cyberapi_yaml_and_zip_preserving_ids_and_base() {
        let cid = CollectionId::new("01JCLICOL00000000000000001");
        let fid = ItemId::new("01JCLIFLD00000000000000001");
        let aid = ItemId::new("01JCLIAPI00000000000000001");
        let config = ProjectConfig {
            name: "CLI Dir Project".into(),
            folders: vec![Folder {
                id: fid.clone(),
                collection: cid.clone(),
                name: "users".into(),
                children: vec![aid.clone()],
                ..Default::default()
            }],
            apis: vec![ApiSetting {
                id: aid.clone(),
                collection: cid.clone(),
                name: "list".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://example.com/users".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec![fid.clone()],
            ..Default::default()
        };

        let files = export_dir(&cid, &config);
        let dir = tempfile::tempdir().expect("tempdir");
        for (rel, content) in &files {
            let full = dir.path().join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("mkdir");
            }
            std::fs::write(&full, content).expect("write");
        }
        // Non-YAML assets and hidden `.git/` files must be ignored by `load_project`.
        std::fs::create_dir_all(dir.path().join("fixtures")).expect("mkdir fixtures");
        std::fs::write(dir.path().join("fixtures/body.json"), r#"{"ok":true}"#).expect("write fixture");
        std::fs::create_dir_all(dir.path().join(".git")).expect("mkdir .git");
        std::fs::write(dir.path().join(".git/HEAD"), "ref: refs/heads/main\n").expect("write HEAD");

        let (loaded, base) = load_project(dir.path()).expect("load directory");
        assert_eq!(base, dir.path());
        assert_eq!(loaded.name, "CLI Dir Project");
        assert_eq!(loaded.apis[0].id, aid);
        assert_eq!(folder(&Tree::build(&loaded.tree()), "users"), Some(fid.clone()));

        let (loaded_via_root, root_base) = load_project(&dir.path().join(ROOT_FILE)).expect("load cyberapi.yaml");
        assert_eq!(root_base, dir.path());
        assert_eq!(loaded_via_root, loaded);

        let zip_path = dir.path().join("export.zip");
        std::fs::write(&zip_path, pack_dir_zip(&files).expect("pack")).expect("write zip");
        let (loaded_zip, zip_base) = load_project(&zip_path).expect("load zip");
        assert_eq!(zip_base, dir.path());
        assert_eq!(loaded_zip, loaded);
    }

    #[test]
    fn cli_runs_b12_directory_and_json_with_shared_scripts() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub");
        let addr = listener.local_addr().expect("addr");
        let seen_sigs: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen_clone = seen_sigs.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).expect("read");
                let req_text = String::from_utf8_lossy(&buf[..n]).into_owned();
                for line in req_text.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("x-shared-sig")
                    {
                        seen_clone.lock().expect("seen").push(v.trim().to_string());
                    }
                }
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
            }
        });

        let cid = CollectionId::new("01JCLISHARED00000000000001");
        let fid = ItemId::new("01JCLISHAREDFLD00000000001");
        let aid = ItemId::new("01JCLISHAREDAPI00000000001");
        let config = ProjectConfig {
            name: "Shared CLI".into(),
            settings: cyberapi_core::model::ProjectSettings {
                shared_script: "export function tag(v) { return 'p:' + v; }".into(),
                ..Default::default()
            },
            folders: vec![Folder {
                id: fid.clone(),
                collection: cid.clone(),
                name: "auth".into(),
                children: vec![aid.clone()],
                settings: cyberapi_core::model::FolderSettings {
                    shared_script: "export function sign(v) { return 'f:' + tag(v); }".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            apis: vec![ApiSetting {
                id: aid.clone(),
                collection: cid.clone(),
                name: "ping".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: format!("http://{addr}/ping"),
                    headers: vec![cyberapi_core::model::KvParam {
                        key: "X-Shared-Sig".into(),
                        value: "{{sign(cli)}}".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec![fid],
            ..Default::default()
        };

        let dir = tempfile::tempdir().expect("tempdir");
        for (rel, content) in export_dir(&cid, &config) {
            let full = dir.path().join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).expect("mkdir");
            }
            std::fs::write(&full, content).expect("write");
        }
        let json_path = dir.path().join("project.json");
        let json_export = cyberapi_core::import::export_project(
            &cyberapi_core::tree::TreeData {
                folders: vec![],
                apis: vec![config.apis[0].clone()],
                top_order: vec![aid],
                settings: cyberapi_core::model::ProjectSettings {
                    shared_script: "export function sign(v) { return 'json:' + v; }".into(),
                    ..Default::default()
                },
            },
            "Shared Json",
            &[],
            &[],
        );
        std::fs::write(&json_path, json_export).expect("write json");

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("rt");
        let run_args = |file: PathBuf| RunArgs {
            file: Some(file),
            server: None,
            token: None,
            project: None,
            secrets: vec![],
            folder: None,
            plan: None,
            env: None,
            env_files: vec![],
            vars: vec![],
            data: None,
            prompts: vec![],
            junit: None,
            html: None,
            delay_ms: None,
            retries: None,
            bail: Some(true),
            follow_redirects: false,
            insecure: false,
            resolves: vec![],
        };
        assert!(
            runtime
                .block_on(run(run_args(dir.path().to_path_buf()), runtime.handle().clone()))
                .expect("dir run")
        );
        assert!(
            runtime
                .block_on(run(run_args(json_path), runtime.handle().clone()))
                .expect("json run")
        );
        server.join().expect("server");
        assert_eq!(*seen_sigs.lock().expect("sigs"), ["f:p:cli", "json:cli"]);
    }

    #[test]
    fn cli_run_honors_resolve_precedence_and_preserves_host_header() {
        use clap::Parser as _;
        use cyberapi_core::import::export_project;
        use cyberapi_core::model::{ApiSetting, HttpMethod, HttpRequest, ProjectSettings};
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let parsed = Cli::try_parse_from([
            "cyberapi-cli",
            "run",
            "project.json",
            "--resolve",
            "example.invalid:443:[::1]",
            "--resolve",
            "*.example.invalid:8443:127.0.0.1",
        ])
        .expect("clap parses bracketed IPv6 and wildcard --resolve");
        let Command::Run(parsed_args) = parsed.command;
        assert_eq!(parsed_args.resolves.len(), 2);
        assert_eq!(parsed_args.resolves[0].address, "::1");
        assert_eq!(parsed_args.resolves[1].host, "*.example.invalid");

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let seen_host = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let seen_host_srv = seen_host.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).expect("read");
            let req = String::from_utf8_lossy(&buf[..n]);
            for line in req.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("host")
                {
                    *seen_host_srv.lock().expect("host") = v.trim().to_string();
                }
            }
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        });

        let aid = cyberapi_core::ItemId::new("01ARZ3NDEKTSV4RRFFQ69G5FB1");
        let dir = tempfile::tempdir().expect("tempdir");
        let json_path = dir.path().join("project.json");
        let json_export = export_project(
            &cyberapi_core::tree::TreeData {
                folders: vec![],
                apis: vec![ApiSetting {
                    id: aid.clone(),
                    collection: cyberapi_core::CollectionId::default(),
                    name: "mapped".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: format!("http://example.invalid:{}/ping", addr.port()),
                        ..Default::default()
                    },
                    ..Default::default()
                }],
                top_order: vec![aid],
                settings: ProjectSettings {
                    // Project rule at same specificity would fail if not overridden by CLI --resolve.
                    host_mappings: vec![cyberapi_core::host_map::HostMapping {
                        enabled: true,
                        host: "example.invalid".into(),
                        port: Some(addr.port()),
                        address: "192.0.2.1".into(),
                        description: String::new(),
                    }],
                    ..Default::default()
                },
            },
            "Resolve CLI",
            &[],
            &[],
        );
        std::fs::write(&json_path, json_export).expect("write json");

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("rt");
        let resolve = cyberapi_core::host_map::parse_resolve(&format!("example.invalid:{}:127.0.0.1", addr.port()))
            .expect("parse resolve");
        let args = RunArgs {
            file: Some(json_path),
            server: None,
            token: None,
            project: None,
            secrets: vec![],
            folder: None,
            plan: None,
            env: None,
            env_files: vec![],
            vars: vec![],
            data: None,
            prompts: vec![],
            junit: None,
            html: None,
            delay_ms: None,
            retries: None,
            bail: Some(true),
            follow_redirects: false,
            insecure: false,
            resolves: vec![resolve],
        };
        assert!(
            runtime
                .block_on(run(args, runtime.handle().clone()))
                .expect("cli resolve run")
        );
        server.join().expect("server");
        assert_eq!(
            seen_host.lock().expect("seen host").as_str(),
            format!("example.invalid:{}", addr.port())
        );
    }

    #[test]
    fn cli_run_plan_resolves_by_id_or_name_honors_conditions_writes_junit_and_overrides() {
        use clap::Parser as _;
        use cyberapi_core::assertions::{Assertion, Extraction, Op, Subject};
        use cyberapi_core::import::export_project;
        use cyberapi_core::model::{ApiSetting, HttpMethod, HttpRequest, ProjectSettings};
        use cyberapi_core::run_plan::{RunPlanStep, StepCondition};
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        assert!(Cli::try_parse_from(["cyberapi-cli", "run", "p.json", "--folder", "a", "--plan", "b"]).is_err());

        let parsed = Cli::try_parse_from(["cyberapi-cli", "run", "p.json", "--plan", "Smoke", "--bail=false"])
            .expect("parse --plan with --bail=false");
        let Command::Run(parsed_args) = parsed.command;
        assert_eq!(parsed_args.plan.as_deref(), Some("Smoke"));
        assert_eq!(parsed_args.bail, Some(false));
        assert_eq!(parsed_args.delay_ms, None);

        let parsed_flag = Cli::try_parse_from(["cyberapi-cli", "run", "--bail", "p.json", "--plan", "Smoke"])
            .expect("parse --bail flag without eating file arg");
        let Command::Run(flag_args) = parsed_flag.command;
        assert_eq!(flag_args.file, Some(PathBuf::from("p.json")));
        assert_eq!(flag_args.bail, Some(true));

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hit_paths = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let hit_paths_srv = hit_paths.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..5 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).expect("read");
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("")
                    .to_string();
                hit_paths_srv.lock().expect("hits").push(path.clone());
                let (status, body) = match path.as_str() {
                    "/login" => ("200 OK", r#"{"token":"tok-1"}"#),
                    "/fail" => ("500 Internal Server Error", r#"{"ok":false}"#),
                    _ => ("200 OK", r#"{"ok":true}"#),
                };
                let resp = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let login_id = cyberapi_core::ItemId::new("01CLIP_LOGIN00000000000001");
        let profile_id = cyberapi_core::ItemId::new("01CLIP_PROF000000000000002");
        let fail_id = cyberapi_core::ItemId::new("01CLIP_FAIL000000000000003");
        let plan_id = "01CLIP_PLAN000000000000001".to_string();
        let dir = tempfile::tempdir().expect("tempdir");
        let json_path = dir.path().join("project.json");
        let data_path = dir.path().join("rows.json");
        let junit_path = dir.path().join("junit.xml");
        std::fs::write(&data_path, r#"[{"n":"1"},{"n":"2"}]"#).expect("data");

        let json_export = export_project(
            &cyberapi_core::tree::TreeData {
                folders: vec![],
                apis: vec![
                    ApiSetting {
                        id: login_id.clone(),
                        name: "Login".into(),
                        request: HttpRequest {
                            method: HttpMethod::Post,
                            uri: format!("http://127.0.0.1:{}/login", addr.port()),
                            extractions: vec![Extraction {
                                name: "token".into(),
                                subject: Subject::Json,
                                target: "$.token".into(),
                                ..Default::default()
                            }],
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    ApiSetting {
                        id: profile_id.clone(),
                        name: "Profile".into(),
                        request: HttpRequest {
                            method: HttpMethod::Get,
                            uri: format!("http://127.0.0.1:{}/profile", addr.port()),
                            assertions: vec![Assertion {
                                enabled: true,
                                subject: Subject::Status,
                                op: Op::Equals,
                                expected: "200".into(),
                                ..Default::default()
                            }],
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    ApiSetting {
                        id: fail_id.clone(),
                        name: "Fail".into(),
                        request: HttpRequest {
                            method: HttpMethod::Get,
                            uri: format!("http://127.0.0.1:{}/fail", addr.port()),
                            assertions: vec![Assertion {
                                enabled: true,
                                subject: Subject::Status,
                                op: Op::Equals,
                                expected: "200".into(),
                                ..Default::default()
                            }],
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                ],
                top_order: vec![fail_id, login_id.clone(), profile_id.clone()],
                settings: ProjectSettings {
                    run_plans: vec![
                        RunPlan {
                            id: plan_id.clone(),
                            name: "Smoke Flow".into(),
                            delay_ms: 0,
                            retries: 0,
                            bail: true,
                            steps: vec![
                                // Runs only on pass 1 when token is missing.
                                RunPlanStep {
                                    id: "s1".into(),
                                    api: login_id,
                                    enabled: true,
                                    condition: StepCondition::VarMissing { name: "token".into() },
                                },
                                // Runs on both passes once token exists.
                                RunPlanStep {
                                    id: "s2".into(),
                                    api: profile_id.clone(),
                                    enabled: true,
                                    condition: StepCondition::VarExists { name: "token".into() },
                                },
                            ],
                            ..Default::default()
                        },
                        RunPlan {
                            id: "01CLIP_PLAN000000000000002".into(),
                            name: "Bail Override".into(),
                            bail: true,
                            steps: vec![
                                RunPlanStep {
                                    id: "s3".into(),
                                    api: ItemId::new("01CLIP_FAIL000000000000003"),
                                    enabled: true,
                                    condition: StepCondition::Always,
                                },
                                RunPlanStep {
                                    id: "s4".into(),
                                    api: profile_id,
                                    enabled: true,
                                    condition: StepCondition::Always,
                                },
                            ],
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
            },
            "Plan CLI",
            &[],
            &[],
        );
        std::fs::write(&json_path, json_export).expect("write json");

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("rt");
        // Run by case-insensitive plan name across 2 passes: pass 1 runs Login+Profile, pass 2 skips Login + runs Profile.
        let passed = runtime
            .block_on(run(
                RunArgs {
                    file: Some(json_path.clone()),
                    server: None,
                    token: None,
                    project: None,
                    secrets: vec![],
                    folder: None,
                    plan: Some("  smoke flow ".into()),
                    env: None,
                    env_files: vec![],
                    vars: vec![],
                    data: Some(data_path),
                    prompts: vec![],
                    junit: Some(junit_path.clone()),
                    html: None,
                    delay_ms: None,
                    retries: None,
                    bail: None,
                    follow_redirects: false,
                    insecure: false,
                    resolves: vec![],
                },
                runtime.handle().clone(),
            ))
            .expect("smoke flow run");
        assert!(passed, "skipped steps must not fail CLI exit status");
        let junit = std::fs::read_to_string(&junit_path).expect("junit");
        assert!(junit.contains("<skipped message="), "{junit}");

        // Now run plan 2 by ULID id with `--bail=false` overriding plan's `bail: true`.
        let bail_overridden = runtime
            .block_on(run(
                RunArgs {
                    file: Some(json_path),
                    server: None,
                    token: None,
                    project: None,
                    secrets: vec![],
                    folder: None,
                    plan: Some("01CLIP_PLAN000000000000002".into()),
                    env: None,
                    env_files: vec![],
                    vars: vec![],
                    data: None,
                    prompts: vec![],
                    junit: None,
                    html: None,
                    delay_ms: None,
                    retries: None,
                    bail: Some(false),
                    follow_redirects: false,
                    insecure: false,
                    resolves: vec![],
                },
                runtime.handle().clone(),
            ))
            .expect("bail override run");
        assert!(!bail_overridden, "failing step fails exit status");

        server.join().expect("server");
        let paths = hit_paths.lock().expect("hits").clone();
        assert_eq!(paths, ["/login", "/profile", "/profile", "/fail", "/profile"]);
    }
}
