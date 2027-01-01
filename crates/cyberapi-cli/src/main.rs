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

mod report;

use clap::{Parser, Subcommand};
use cyberapi_core::dir_format::{ROOT_FILE, parse_dir};
use cyberapi_core::import::{self, ImportBundle};
use cyberapi_core::inherit;
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::run::{self as rules, Values};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::template::{Answers, BaseDir, Env, EnvReader, FileReader, Op, OpReader, is_valid_op_ref};
use cyberapi_core::tree::{ItemKind, Tree};
use cyberapi_core::{ItemId, version};
use cyberapi_http::{NativeEngine, TargetPolicy};
use cyberapi_service::dir_zip::{MAX_ZIP_ENTRIES, MAX_ZIP_TOTAL_BYTES, unpack_dir_zip};
use cyberapi_service::{RunStep, Sender, StepResult};
use cyberapi_store::{MemoryStore, NewCollection};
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
    /// Runs a project file's APIs, or one folder's, in the tree's order.
    Run(RunArgs),
}

#[derive(clap::Args)]
struct RunArgs {
    /// The project: a CyberAPI YAML directory (or zip), CyberAPI's JSON
    /// export, a Postman collection, an Insomnia export, an OpenAPI document,
    /// a Bruno or Hoppscotch file…
    file: PathBuf,
    /// Runs only the folder of this path (`users/admin`) or id.
    #[arg(long)]
    folder: Option<String>,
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
    #[arg(long = "delay-ms", default_value_t = 0, value_name = "MS")]
    delay_ms: u32,
    /// Retries a failed send up to this many times (up to 10).
    #[arg(long, default_value_t = 0, value_name = "COUNT")]
    retries: u32,
    /// Stops the run as soon as a send fails.
    #[arg(long)]
    bail: bool,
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

/// Runs it; whether every send held, or why it could not run.
async fn run(args: RunArgs, handle: tokio::runtime::Handle) -> Result<bool, String> {
    let (mut config, base) = load_project(&args.file)?;
    // An environment file's own environment, the last one's.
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
    let within = match &args.folder {
        Some(wanted) => Some(folder(&tree, wanted).ok_or_else(|| format!("no folder {wanted:?} in the project"))?),
        None => None,
    };
    let environment = match args.env.as_ref().or(from_file.as_ref()) {
        Some(wanted) => Some(
            config
                .environments
                .iter()
                .find(|environment| environment.name.eq_ignore_ascii_case(wanted.trim()))
                .cloned()
                .ok_or_else(|| {
                    let named: Vec<&str> = config.environments.iter().map(|e| e.name.as_str()).collect();
                    format!("no environment {wanted:?}; the project has {}", report::listed(&named))
                })?,
        ),
        None => None,
    };
    let rows: Vec<Values> = match &args.data {
        Some(file) => rules::rows(&read(file)?).map_err(|error| format!("{}: {error}", file.display()))?,
        None => Vec::new(),
    };
    // --var under each row's values, which stand for it.
    let rows: Vec<Values> = if rows.is_empty() {
        if args.vars.is_empty() {
            Vec::new()
        } else {
            vec![args.vars.clone()]
        }
    } else {
        rows.into_iter()
            .map(|row| {
                let mut values = args.vars.clone();
                for (name, value) in row {
                    rules::set(&mut values, &name, value);
                }
                values
            })
            .collect()
    };
    let passes = rows.len().max(1);

    let storage = MemoryStore::new().storage();
    let collection = storage
        .collections()
        .create(NewCollection {
            name: config.name.clone(),
            ..Default::default()
        })
        .await
        .map_err(|error| error.to_string())?;
    storage
        .tree()
        .replace(collection.id.clone(), config.clone(), None)
        .await
        .map_err(|error| error.to_string())?;

    let planned = rules::plan(&tree_data, within.as_ref());
    if planned.is_empty() {
        return Err("nothing to run: no API there".into());
    }
    let steps: Vec<RunStep> = planned
        .iter()
        .filter_map(|id| tree_data.apis.iter().find(|api| &api.id == id))
        .map(|api| RunStep {
            api: api.id.clone(),
            name: api.name.clone(),
            request: api.request.clone(),
            inherited: inherit::inherited(&tree_data, &api.id),
        })
        .collect();
    let sender = Sender {
        storage,
        engine: Arc::new(
            NativeEngine::new(handle, TargetPolicy::Anywhere)
                .with_proxies()
                .with_host_mappings(),
        ),
        files: Arc::new(Files { base }),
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
        environment,
        // One run's: each token is asked for once.
        tokens: Default::default(),
        secrets: Default::default(),
        runtime: Vec::new(),
        cookie_scope: Default::default(),
        scripts: Default::default(),
    };
    let places: HashMap<ItemId, report::Place> = steps
        .iter()
        .map(|step| (step.api.clone(), report::place(&tree, &step.api)))
        .collect();
    let named: Vec<report::Place> = steps.iter().map(|step| places[&step.api].clone()).collect();
    let started = Instant::now();
    let results: Arc<Mutex<Vec<StepResult>>> = Arc::default();
    let told = results.clone();
    let printed = named.clone();
    let steps_kept = steps.clone();
    let options = rules::RunOptions {
        delay_ms: args.delay_ms,
        retries: args.retries,
        bail: args.bail,
    }
    .bounded();
    cyberapi_service::run_with_options(
        sender,
        collection.id,
        steps.clone(),
        rows,
        Answers {
            file: None,
            prompts: args.prompts.into_iter().collect(),
        },
        options,
        Arc::new(|duration| Box::pin(tokio::time::sleep(duration))),
        Arc::new(move |result| {
            let place = &printed[result.step];
            println!("{}", report::line(&result, place, passes > 1));
            for detail in report::details(&result, &steps[result.step].request.assertions) {
                println!("    {detail}");
            }
            if let Ok(mut results) = told.lock() {
                results.push(result);
            }
        }),
    )
    .await;
    let results = results.lock().map(|results| results.clone()).unwrap_or_default();
    let held = results.iter().filter(|result| result.held()).count();
    println!();
    println!(
        "{held} held, {} failed, in {:.2} s",
        results.len() - held,
        started.elapsed().as_secs_f64()
    );
    if args.junit.is_some() || args.html.is_some() {
        let cases: Vec<rules::Case> = results
            .iter()
            .map(|result| {
                let assertions = &steps_kept[result.step].request.assertions;
                report::case(result, &named[result.step], passes > 1, assertions)
            })
            .collect();
        if let Some(file) = &args.junit {
            std::fs::write(file, rules::junit(&config.name, &cases))
                .map_err(|error| format!("{}: {error}", file.display()))?;
        }
        if let Some(file) = &args.html {
            std::fs::write(file, rules::html_report(&config.name, &cases))
                .map_err(|error| format!("{}: {error}", file.display()))?;
        }
    }
    Ok(held == results.len())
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
            file,
            folder: None,
            env: None,
            env_files: vec![],
            vars: vec![],
            data: None,
            prompts: vec![],
            junit: None,
            html: None,
            delay_ms: 0,
            retries: 0,
            bail: true,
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
            file: json_path,
            folder: None,
            env: None,
            env_files: vec![],
            vars: vec![],
            data: None,
            prompts: vec![],
            junit: None,
            html: None,
            delay_ms: 0,
            retries: 0,
            bail: true,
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
}
