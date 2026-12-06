//! G9: blocking `git2` bare-repository mirror engine.

use base64::Engine as _;
use cyberapi_core::CollectionId;
use cyberapi_core::dir_format::{export_dir, short_id};
use cyberapi_core::self_check::GitMirrorSnapshot;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_service::dir_zip::{MAX_ZIP_ENTRIES, MAX_ZIP_TOTAL_BYTES};
use cyberapi_store_sql::GitMirrorJob;
use git2::{
    CertificateCheckStatus, Cred, Direction, ErrorCode, FetchOptions, FileMode, ObjectType, PushOptions,
    RemoteCallbacks, Repository, Signature, Time, Tree, TreeWalkMode, TreeWalkResult, build::TreeUpdateBuilder,
};
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha1::Sha1;
use sha2::{Digest as _, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_PUSH_ATTEMPTS: usize = 2;

/// Validated runtime configuration for pushing commits to a git remote.
#[derive(Clone, Debug)]
pub(crate) struct GitRepoConfig {
    pub url: String,
    pub branch: String,
    pub auth: GitAuth,
    pub ssh_known_hosts: Option<String>,
    pub committer_name: String,
    pub committer_email: String,
    pub cache_dir: PathBuf,
    pub io_lock: Arc<Mutex<()>>,
}

#[derive(Clone, Debug)]
pub(crate) enum GitAuth {
    None,
    Token(String),
    SshKey(PathBuf),
}

impl GitRepoConfig {
    fn cache_repo_path(&self) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(self.url.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.branch.as_bytes());
        let digest = hex::encode(hasher.finalize());
        self.cache_dir.join(format!("{}.git", &digest[..16]))
    }

    fn ssh_port_from_url(&self) -> Option<u16> {
        let parsed = url::Url::parse(&self.url).ok()?;
        (parsed.scheme() == "ssh").then(|| parsed.port()).flatten()
    }
}

/// Pushes `jobs` in order to the configured remote branch without force-pushing.
pub(crate) fn push_batch(cfg: &GitRepoConfig, jobs: &[GitMirrorJob]) -> Result<(), String> {
    if jobs.is_empty() {
        return Ok(());
    }
    let _guard = cfg.io_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let repo_dir = cfg.cache_repo_path();
    ensure_private_dir(&cfg.cache_dir)?;
    let repo = open_or_init_bare(&repo_dir, &cfg.url)?;
    let remote_ref = format!("refs/remotes/origin/{}", cfg.branch);
    let local_ref = format!("refs/heads/{}", cfg.branch);
    let push_spec = format!("{local_ref}:{local_ref}");

    for attempt in 1..=MAX_PUSH_ATTEMPTS {
        fetch_remote(&repo, cfg)?;
        let tip = match repo.find_reference(&remote_ref) {
            Ok(reference) => Some(reference.peel_to_commit().map_err(git_err)?),
            Err(err) if err.code() == ErrorCode::NotFound => None,
            Err(err) => return Err(git_err(err)),
        };
        let Some(head_oid) = build_commits(&repo, cfg, tip, jobs)? else {
            return Ok(());
        };
        repo.reference(&local_ref, head_oid, true, "cyberapi git mirror")
            .map_err(git_err)?;
        match push_ref(&repo, cfg, &push_spec) {
            Ok(()) => return Ok(()),
            Err(PushOutcome::NonFastForward(msg)) if attempt < MAX_PUSH_ATTEMPTS => {
                tracing::debug!(attempt, %msg, "remote git branch moved; fetching tip to retry without force push");
                continue;
            }
            Err(PushOutcome::NonFastForward(msg) | PushOutcome::Fatal(msg)) => return Err(msg),
        }
    }
    Ok(())
}

/// G10: verifies local mirror cache writability and live push connectivity/auth against `origin`
/// without creating or pushing any commit.
pub(crate) fn check_push_access(cfg: &GitRepoConfig) -> Result<(), String> {
    let _guard = cfg.io_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let repo_dir = cfg.cache_repo_path();
    ensure_private_dir(&cfg.cache_dir)?;
    let repo = open_or_init_bare(&repo_dir, &cfg.url)?;
    let mut remote = repo.find_remote("origin").map_err(git_err)?;
    remote
        .connect_auth(Direction::Push, Some(callbacks(cfg, None)), None)
        .map_err(git_err)?;
    let list_res = remote.list().map(|_| ()).map_err(git_err);
    let _ = remote.disconnect();
    list_res
}

#[derive(Debug)]
pub(crate) enum FetchMirrorError {
    NotMirroredYet,
    Backend(String),
}

/// G9b: fetches the remote branch and extracts all YAML directory files for `collection`.
pub(crate) fn fetch_project_dir(
    cfg: &GitRepoConfig,
    collection: &CollectionId,
    candidates: &[String],
) -> Result<GitMirrorSnapshot, FetchMirrorError> {
    let _guard = cfg.io_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    ensure_private_dir(&cfg.cache_dir).map_err(FetchMirrorError::Backend)?;
    let repo = open_or_init_bare(&cfg.cache_repo_path(), &cfg.url).map_err(FetchMirrorError::Backend)?;
    fetch_remote(&repo, cfg).map_err(FetchMirrorError::Backend)?;

    let remote_ref = format!("refs/remotes/origin/{}", cfg.branch);
    let reference = match repo.find_reference(&remote_ref) {
        Ok(reference) => reference,
        Err(err) if err.code() == ErrorCode::NotFound => return Err(FetchMirrorError::NotMirroredYet),
        Err(err) => return Err(FetchMirrorError::Backend(git_err(err))),
    };
    let commit = reference
        .peel_to_commit()
        .map_err(|err| FetchMirrorError::Backend(git_err(err)))?;
    let commit_short = short_id(&commit.id().to_string()).to_string();
    let root_tree = commit.tree().map_err(|err| FetchMirrorError::Backend(git_err(err)))?;
    let Some((directory, subtree)) = find_project_subtree(&repo, &root_tree, collection, candidates)? else {
        return Err(FetchMirrorError::NotMirroredYet);
    };
    let files = collect_yaml_files(&repo, &subtree, &directory)?;
    Ok(GitMirrorSnapshot {
        branch: cfg.branch.clone(),
        commit: commit_short,
        directory,
        files,
    })
}

fn find_project_subtree<'r>(
    repo: &'r Repository,
    root: &Tree<'r>,
    collection: &CollectionId,
    candidates: &[String],
) -> Result<Option<(String, Tree<'r>)>, FetchMirrorError> {
    let mut tried = HashSet::new();
    for raw in candidates {
        let dir = raw.trim_matches('/').to_string();
        if dir.is_empty() || !tried.insert(dir.clone()) {
            continue;
        }
        if let Some(tree) = subtree_if_project(repo, root, Path::new(&dir), collection)? {
            return Ok(Some((dir, tree)));
        }
    }
    let suffix = format!("-{}", short_id(collection.as_str()));
    for owner_entry in root.iter() {
        if owner_entry.kind() != Some(ObjectType::Tree) {
            continue;
        }
        let Ok(owner_name) = owner_entry.name() else {
            continue;
        };
        let owner_tree = owner_entry
            .to_object(repo)
            .and_then(|obj| obj.peel_to_tree())
            .map_err(|err| FetchMirrorError::Backend(git_err(err)))?;
        for proj_entry in owner_tree.iter() {
            if proj_entry.kind() != Some(ObjectType::Tree) {
                continue;
            }
            let Ok(proj_name) = proj_entry.name() else {
                continue;
            };
            if !proj_name.ends_with(&suffix) {
                continue;
            }
            let rel = format!("{owner_name}/{proj_name}");
            if let Some(tree) = subtree_if_project(repo, root, Path::new(&rel), collection)? {
                return Ok(Some((rel, tree)));
            }
        }
    }
    Ok(None)
}

fn subtree_if_project<'r>(
    repo: &'r Repository,
    root: &Tree<'r>,
    path: &Path,
    expected_id: &CollectionId,
) -> Result<Option<Tree<'r>>, FetchMirrorError> {
    let entry = match root.get_path(path) {
        Ok(entry) => entry,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(None),
        Err(err) => return Err(FetchMirrorError::Backend(git_err(err))),
    };
    if entry.kind() != Some(ObjectType::Tree) {
        return Ok(None);
    }
    let tree = entry
        .to_object(repo)
        .and_then(|obj| obj.peel_to_tree())
        .map_err(|err| FetchMirrorError::Backend(git_err(err)))?;
    let matches_id = {
        let Some(root_entry) = tree.get_name(cyberapi_core::dir_format::ROOT_FILE) else {
            return Ok(None);
        };
        if root_entry.kind() != Some(ObjectType::Blob) {
            return Ok(None);
        }
        let blob = root_entry
            .to_object(repo)
            .and_then(|obj| obj.peel_to_blob())
            .map_err(|err| FetchMirrorError::Backend(git_err(err)))?;
        let Ok(root_text) = std::str::from_utf8(blob.content()) else {
            return Ok(None);
        };
        cyberapi_core::dir_format::root_project_id(root_text).as_ref() == Some(expected_id)
    };
    Ok(matches_id.then_some(tree))
}

fn collect_yaml_files(
    repo: &Repository,
    subtree: &Tree<'_>,
    directory: &str,
) -> Result<Vec<(String, String)>, FetchMirrorError> {
    let mut files = Vec::new();
    let mut total_bytes = 0usize;
    let mut walk_err: Option<String> = None;

    let res = subtree.walk(TreeWalkMode::PreOrder, |parent_rel, entry| {
        let Ok(name) = entry.name() else {
            return TreeWalkResult::Ok;
        };
        if name.starts_with('.') {
            return if entry.kind() == Some(ObjectType::Tree) {
                TreeWalkResult::Skip
            } else {
                TreeWalkResult::Ok
            };
        }
        if entry.kind() != Some(ObjectType::Blob) {
            return TreeWalkResult::Ok;
        }
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".yaml") && !lower.ends_with(".yml") {
            return TreeWalkResult::Ok;
        }
        if files.len() >= MAX_ZIP_ENTRIES {
            walk_err = Some(format!("too many YAML files in {directory} (max {MAX_ZIP_ENTRIES})"));
            return TreeWalkResult::Abort;
        }
        let rel = format!("{parent_rel}{name}");
        let Ok(obj) = entry.to_object(repo) else {
            walk_err = Some(format!("failed to read mirror entry {rel}"));
            return TreeWalkResult::Abort;
        };
        let Ok(blob) = obj.peel_to_blob() else {
            walk_err = Some(format!("mirror entry {rel} is not a blob"));
            return TreeWalkResult::Abort;
        };
        let Ok(text) = std::str::from_utf8(blob.content()) else {
            walk_err = Some(format!("mirror file {rel} is not valid UTF-8"));
            return TreeWalkResult::Abort;
        };
        total_bytes = total_bytes.saturating_add(text.len());
        if total_bytes > MAX_ZIP_TOTAL_BYTES {
            walk_err = Some(format!("mirror YAML files in {directory} exceed size limit"));
            return TreeWalkResult::Abort;
        }
        files.push((rel, text.to_string()));
        TreeWalkResult::Ok
    });
    if let Some(msg) = walk_err {
        return Err(FetchMirrorError::Backend(msg));
    }
    res.map_err(|err| FetchMirrorError::Backend(git_err(err)))?;
    files.sort_by(|(a, _), (b, _)| a.cmp(b));
    Ok(files)
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("failed to create mirror cache {}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn open_or_init_bare(path: &Path, url: &str) -> Result<Repository, String> {
    let repo = if path.exists() {
        Repository::open_bare(path).map_err(git_err)?
    } else {
        Repository::init_bare(path).map_err(git_err)?
    };
    if repo.find_remote("origin").is_ok() {
        repo.remote_set_url("origin", url).map_err(git_err)?;
    } else {
        repo.remote("origin", url).map_err(git_err)?;
    }
    Ok(repo)
}

fn fetch_remote(repo: &Repository, cfg: &GitRepoConfig) -> Result<(), String> {
    let mut remote = repo.find_remote("origin").map_err(git_err)?;
    let mut opts = FetchOptions::new();
    opts.remote_callbacks(callbacks(cfg, None));
    remote
        .fetch(&["+refs/heads/*:refs/remotes/origin/*"], Some(&mut opts), None)
        .map_err(git_err)
}

enum PushOutcome {
    NonFastForward(String),
    Fatal(String),
}

fn push_ref(repo: &Repository, cfg: &GitRepoConfig, push_spec: &str) -> Result<(), PushOutcome> {
    let rejected: RefCell<Option<String>> = RefCell::new(None);
    let mut remote = repo.find_remote("origin").map_err(|e| PushOutcome::Fatal(git_err(e)))?;
    let mut opts = PushOptions::new();
    opts.remote_callbacks(callbacks(cfg, Some(&rejected)));
    let push_res = remote.push(&[push_spec], Some(&mut opts));
    drop(opts);
    drop(remote);
    if let Some(reason) = rejected.into_inner() {
        if looks_non_fast_forward(&reason) {
            return Err(PushOutcome::NonFastForward(reason));
        }
        return Err(PushOutcome::Fatal(format!("remote rejected push: {reason}")));
    }
    if let Err(err) = push_res {
        let code = err.code();
        let msg = git_err(err);
        if code == ErrorCode::NotFastForward || looks_non_fast_forward(&msg) {
            return Err(PushOutcome::NonFastForward(msg));
        }
        return Err(PushOutcome::Fatal(msg));
    }
    Ok(())
}

fn looks_non_fast_forward(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("non-fast-forward") || lower.contains("fetch first")
}

fn build_commits<'a>(
    repo: &'a Repository,
    cfg: &GitRepoConfig,
    mut parent: Option<git2::Commit<'a>>,
    jobs: &[GitMirrorJob],
) -> Result<Option<git2::Oid>, String> {
    let empty_tree_oid = repo.treebuilder(None).and_then(|tb| tb.write()).map_err(git_err)?;
    let empty_tree = repo.find_tree(empty_tree_oid).map_err(git_err)?;
    let mut live_dirs: HashMap<CollectionId, Option<String>> = HashMap::new();
    let mut advanced = false;

    for job in jobs {
        let prev_dir = live_dirs
            .get(&job.collection)
            .cloned()
            .unwrap_or_else(|| job.previous_dir.clone());
        let base_tree = match &parent {
            Some(commit) => commit.tree().map_err(git_err)?,
            None => empty_tree.clone(),
        };
        let next_commit = apply_job(repo, cfg, parent.as_ref(), &base_tree, prev_dir.as_deref(), job)?;
        if job.deleted {
            live_dirs.insert(job.collection.clone(), None);
        } else {
            live_dirs.insert(job.collection.clone(), Some(job.target_dir.clone()));
        }
        if let Some(commit) = next_commit {
            parent = Some(commit);
            advanced = true;
        }
    }
    Ok(advanced.then(|| parent.map(|c| c.id())).flatten())
}

fn apply_job<'r>(
    repo: &'r Repository,
    cfg: &GitRepoConfig,
    parent: Option<&git2::Commit<'r>>,
    base_tree: &Tree<'r>,
    prev_dir: Option<&str>,
    job: &GitMirrorJob,
) -> Result<Option<git2::Commit<'r>>, String> {
    let mut existing = BTreeSet::new();
    if let Some(prev) = prev_dir {
        collect_subtree_paths(repo, base_tree, prev, &mut existing)?;
    }
    if prev_dir != Some(job.target_dir.as_str()) {
        collect_subtree_paths(repo, base_tree, &job.target_dir, &mut existing)?;
    }

    let mut builder = TreeUpdateBuilder::new();
    let message = if job.deleted {
        if existing.is_empty() {
            return Ok(None);
        }
        for old_path in existing {
            builder.remove(old_path);
        }
        format!("{}: deleted by {}", job.project_name, job.actor_name)
    } else {
        let config: ProjectConfig =
            serde_json::from_str(&job.doc).map_err(|e| format!("corrupt mirror config for {}: {e}", job.collection))?;
        let exported = export_dir(&job.collection, &config);
        let next_paths: HashSet<String> = exported
            .iter()
            .map(|(rel, _)| format!("{}/{rel}", job.target_dir))
            .collect();
        for old_path in existing {
            if !next_paths.contains(&old_path) {
                builder.remove(old_path);
            }
        }
        for (rel, content) in exported {
            let oid = repo.blob(content.as_bytes()).map_err(git_err)?;
            builder.upsert(format!("{}/{rel}", job.target_dir), oid, FileMode::Blob);
        }
        format!("{}: r{} by {}", job.project_name, job.revision, job.actor_name)
    };

    let next_tree_oid = builder.create_updated(repo, base_tree).map_err(git_err)?;
    let next_tree = repo.find_tree(next_tree_oid).map_err(git_err)?;
    let author = make_author(job)?;
    let committer = make_committer(cfg)?;
    let parents: Vec<&git2::Commit<'r>> = parent.into_iter().collect();
    let commit_oid = repo
        .commit(None, &author, &committer, &message, &next_tree, &parents)
        .map_err(git_err)?;
    repo.find_commit(commit_oid).map(Some).map_err(git_err)
}

fn collect_subtree_paths(
    repo: &Repository,
    root_tree: &Tree<'_>,
    subdir: &str,
    out: &mut BTreeSet<String>,
) -> Result<(), String> {
    let trimmed = subdir.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(());
    }
    let entry = match root_tree.get_path(Path::new(trimmed)) {
        Ok(entry) => entry,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(()),
        Err(err) => return Err(git_err(err)),
    };
    if entry.kind() == Some(ObjectType::Blob) {
        out.insert(trimmed.to_string());
        return Ok(());
    }
    if entry.kind() != Some(ObjectType::Tree) {
        return Ok(());
    }
    let subtree = entry
        .to_object(repo)
        .and_then(|obj| obj.peel_to_tree())
        .map_err(git_err)?;
    subtree
        .walk(TreeWalkMode::PreOrder, |parent_rel, entry| {
            if entry.kind() == Some(ObjectType::Blob)
                && let Ok(name) = entry.name()
            {
                out.insert(format!("{trimmed}/{parent_rel}{name}"));
            }
            TreeWalkResult::Ok
        })
        .map_err(git_err)
}

fn make_author(job: &GitMirrorJob) -> Result<Signature<'static>, String> {
    let display = safe_sig_field(&job.actor_display, &job.actor_name, "CyberAPI");
    let email = if job.actor_name.contains('@') {
        safe_sig_field(&job.actor_name, "cyberapi@localhost", "cyberapi@localhost")
    } else {
        let user = safe_sig_field(&job.actor_name, "user", "user");
        format!("{user}@users.noreply.local")
    };
    let time = Time::new(job.created_at.as_second(), 0);
    Signature::new(&display, &email, &time).map_err(git_err)
}

fn make_committer(cfg: &GitRepoConfig) -> Result<Signature<'static>, String> {
    let name = safe_sig_field(&cfg.committer_name, "CyberAPI", "CyberAPI");
    let email = safe_sig_field(&cfg.committer_email, "cyberapi@localhost", "cyberapi@localhost");
    let now = jiff::Timestamp::now().as_second();
    Signature::new(&name, &email, &Time::new(now, 0)).map_err(git_err)
}

fn safe_sig_field(primary: &str, secondary: &str, fallback: &str) -> String {
    for raw in [primary, secondary, fallback] {
        let cleaned: String = raw
            .chars()
            .filter(|ch| !matches!(ch, '<' | '>' | '\n' | '\r' | '\0'))
            .collect();
        let trimmed = cleaned.trim().trim_matches(['.', ',']);
        if !trimmed.is_empty() {
            return trimmed.chars().take(128).collect();
        }
    }
    fallback.to_string()
}

fn callbacks<'a>(cfg: &'a GitRepoConfig, rejected: Option<&'a RefCell<Option<String>>>) -> RemoteCallbacks<'a> {
    let mut cb = RemoteCallbacks::new();
    let tries = Cell::new(0u8);
    cb.credentials(move |_url, username_from_url, allowed| {
        let count = tries.get();
        tries.set(count.saturating_add(1));
        if count >= 2 {
            return Err(git2::Error::from_str("git remote authentication rejected"));
        }
        match &cfg.auth {
            GitAuth::None => {
                if allowed.is_username()
                    && let Some(user) = username_from_url
                {
                    return Cred::username(user);
                }
                if allowed.is_default() {
                    return Cred::default();
                }
                Err(git2::Error::from_str("no credentials configured for git mirror"))
            }
            GitAuth::Token(token) => {
                if allowed.is_user_pass_plaintext() {
                    let user = username_from_url.unwrap_or("x-access-token");
                    Cred::userpass_plaintext(user, token)
                } else {
                    Err(git2::Error::from_str("remote does not accept HTTP token credentials"))
                }
            }
            GitAuth::SshKey(path) => {
                if allowed.is_ssh_key() {
                    let user = username_from_url.unwrap_or("git");
                    Cred::ssh_key(user, None, path, None)
                } else if allowed.is_username() {
                    Cred::username(username_from_url.unwrap_or("git"))
                } else {
                    Err(git2::Error::from_str("remote does not accept SSH key credentials"))
                }
            }
        }
    });

    cb.certificate_check(move |cert, host| {
        let Some(hostkey) = cert.as_hostkey() else {
            return Ok(CertificateCheckStatus::CertificatePassthrough);
        };
        let Some(known_hosts) = cfg.ssh_known_hosts.as_deref() else {
            return Ok(CertificateCheckStatus::CertificateOk);
        };
        let Some(key_bytes) = hostkey.hostkey() else {
            return Err(git2::Error::from_str("SSH server offered no raw host key"));
        };
        let Some(key_type) = hostkey.hostkey_type() else {
            return Err(git2::Error::from_str("SSH server offered unknown host key type"));
        };
        let port = cfg.ssh_port_from_url();
        verify_known_hosts(known_hosts, host, port, key_type.name(), key_bytes)
            .map(|()| CertificateCheckStatus::CertificateOk)
            .map_err(|msg| git2::Error::from_str(&msg))
    });

    if let Some(rejected) = rejected {
        cb.push_update_reference(move |_refname, status| {
            if let Some(reason) = status {
                *rejected.borrow_mut() = Some(reason.to_string());
            }
            Ok(())
        });
    }
    cb
}

pub(crate) fn verify_known_hosts(
    known_hosts: &str,
    host: &str,
    ssh_port: Option<u16>,
    key_type: &str,
    server_key: &[u8],
) -> Result<(), String> {
    let mut candidates = vec![host.to_string()];
    if let Some(port) = ssh_port.filter(|p| *p != 22)
        && !host.starts_with('[')
    {
        candidates.push(format!("[{host}]:{port}"));
    }

    let mut matched = false;
    for raw_line in known_hosts.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        let (revoked, hosts_field, line_type, line_key_b64) = if first == "@revoked" {
            let (Some(h), Some(t), Some(k)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            (true, h, t, k)
        } else if first.starts_with('@') {
            continue;
        } else {
            let (Some(t), Some(k)) = (parts.next(), parts.next()) else {
                continue;
            };
            (false, first, t, k)
        };
        if !host_field_matches(hosts_field, &candidates) || line_type != key_type {
            continue;
        }
        let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(line_key_b64) else {
            continue;
        };
        if decoded == server_key {
            if revoked {
                return Err(format!("SSH host key for {host} is revoked in known_hosts"));
            }
            matched = true;
        }
    }
    if matched {
        Ok(())
    } else {
        Err(format!(
            "SSH host key for {host} ({key_type}) did not match known_hosts"
        ))
    }
}

fn host_field_matches(hosts_field: &str, candidates: &[String]) -> bool {
    if let Some(stripped) = hosts_field.strip_prefix("|1|") {
        let mut segments = stripped.split('|');
        let (Some(salt_b64), Some(digest_b64), None) = (segments.next(), segments.next(), segments.next()) else {
            return false;
        };
        let Ok(salt) = base64::engine::general_purpose::STANDARD.decode(salt_b64) else {
            return false;
        };
        let Ok(expected) = base64::engine::general_purpose::STANDARD.decode(digest_b64) else {
            return false;
        };
        return candidates.iter().any(|cand| {
            let Ok(mut mac) = Hmac::<Sha1>::new_from_slice(&salt) else {
                return false;
            };
            mac.update(cand.as_bytes());
            mac.finalize().into_bytes().as_slice() == expected.as_slice()
        });
    }
    hosts_field
        .split(',')
        .any(|pat| candidates.iter().any(|cand| pat.eq_ignore_ascii_case(cand)))
}

fn git_err(err: git2::Error) -> String {
    err.message().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::Timestamp;
    use cyberapi_core::model::{ApiCategory, ApiSetting, HttpMethod, HttpRequest};

    fn sample_job(
        seq: i64,
        collection: &str,
        revision: u64,
        name: &str,
        target_dir: &str,
        previous_dir: Option<&str>,
        apis: Vec<(&str, &str)>,
    ) -> GitMirrorJob {
        let mut config = ProjectConfig {
            name: name.to_string(),
            description: format!("rev {revision}"),
            ..Default::default()
        };
        for (id, api_name) in apis {
            config.top_order.push(id.into());
            config.apis.push(ApiSetting {
                id: id.into(),
                collection: collection.into(),
                name: api_name.into(),
                category: ApiCategory::Http,
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: format!("https://example.com/{api_name}"),
                    ..Default::default()
                },
                ..Default::default()
            });
        }
        GitMirrorJob {
            seq,
            collection: CollectionId::new(collection),
            revision,
            project_name: name.to_string(),
            target_dir: target_dir.to_string(),
            previous_dir: previous_dir.map(str::to_string),
            actor_name: "ann".to_string(),
            actor_display: "Ann".to_string(),
            deleted: false,
            doc: serde_json::to_string(&config).expect("json"),
            created_at: Timestamp::from_unix(1_700_000_000 + i64::try_from(revision).unwrap_or(0)),
        }
    }

    fn read_blob(repo: &Repository, rev: &str, path: &str) -> Option<String> {
        let tree = repo.revparse_single(rev).ok()?.peel_to_tree().ok()?;
        let entry = tree.get_path(Path::new(path)).ok()?;
        let blob = entry.to_object(repo).ok()?.peel_to_blob().ok()?;
        Some(String::from_utf8_lossy(blob.content()).into_owned())
    }

    #[test]
    fn pushes_syncs_renames_concurrent_remote_commits_and_deletes_without_force_push() {
        let dir = tempfile::tempdir().expect("tempdir");
        let remote_path = dir.path().join("remote.git");
        let cache_dir = dir.path().join("cache");
        let remote = Repository::init_bare(&remote_path).expect("remote bare repo");

        let cfg = GitRepoConfig {
            url: url::Url::from_file_path(&remote_path).expect("file url").to_string(),
            branch: "main".into(),
            auth: GitAuth::None,
            ssh_known_hosts: None,
            committer_name: "CyberAPI Bot".into(),
            committer_email: "bot@cyberapi.local".into(),
            cache_dir,
            io_lock: Arc::new(Mutex::new(())),
        };

        // 1. Initial push to empty bare remote writes r1 in personal-ann subdir.
        let r1 = sample_job(
            1,
            "01JAPROJ000000000000000001",
            1,
            "Shop",
            "personal-ann/shop-01JAPROJ",
            None,
            vec![("01JAPI0001", "List Users"), ("01JAPI0002", "Old Route")],
        );
        push_batch(&cfg, &[r1]).expect("push r1");
        assert!(read_blob(&remote, "refs/heads/main", "personal-ann/shop-01JAPROJ/cyberapi.yaml").is_some());
        assert!(read_blob(&remote, "refs/heads/main", "personal-ann/shop-01JAPROJ/old-route.yaml").is_some());

        let tip1 = remote
            .find_reference("refs/heads/main")
            .expect("main")
            .peel_to_commit()
            .expect("commit");
        assert_eq!(tip1.message().ok(), Some("Shop: r1 by ann"));
        assert_eq!(tip1.author().name().ok(), Some("Ann"));
        assert_eq!(tip1.author().email().ok(), Some("ann@users.noreply.local"));
        assert_eq!(tip1.committer().name().ok(), Some("CyberAPI Bot"));
        assert_eq!(tip1.committer().email().ok(), Some("bot@cyberapi.local"));

        // 2. Rename project + drop old API inside one batch: old dir & dropped API disappear cleanly.
        let r2 = sample_job(
            2,
            "01JAPROJ000000000000000001",
            2,
            "Orders",
            "Core Team/orders-01JAPROJ",
            Some("personal-ann/shop-01JAPROJ"),
            vec![("01JAPI0001", "List Users")],
        );
        push_batch(&cfg, &[r2]).expect("push r2");
        assert!(read_blob(&remote, "refs/heads/main", "personal-ann/shop-01JAPROJ/cyberapi.yaml").is_none());
        assert!(read_blob(&remote, "refs/heads/main", "Core Team/orders-01JAPROJ/cyberapi.yaml").is_some());
        assert!(read_blob(&remote, "refs/heads/main", "Core Team/orders-01JAPROJ/list-users.yaml").is_some());

        // 3. External contributor pushes README.md concurrently onto remote main; next sync preserves README.md without force push.
        {
            let parent = remote
                .find_reference("refs/heads/main")
                .expect("main")
                .peel_to_commit()
                .expect("parent");
            let base = parent.tree().expect("tree");
            let mut tb = TreeUpdateBuilder::new();
            let blob = remote.blob(b"# External Docs\n").expect("blob");
            tb.upsert("README.md", blob, FileMode::Blob);
            let new_tree = remote
                .find_tree(tb.create_updated(&remote, &base).expect("updated"))
                .expect("tree");
            let sig = Signature::now("Colleague", "colleague@example.com").expect("sig");
            remote
                .commit(
                    Some("refs/heads/main"),
                    &sig,
                    &sig,
                    "docs: add README",
                    &new_tree,
                    &[&parent],
                )
                .expect("external commit");
        }
        let r3 = sample_job(
            3,
            "01JAPROJ000000000000000001",
            3,
            "Orders",
            "Core Team/orders-01JAPROJ",
            Some("Core Team/orders-01JAPROJ"),
            vec![("01JAPI0001", "List Users"), ("01JAPI0003", "Create Order")],
        );
        push_batch(&cfg, &[r3]).expect("push r3 onto external commit");
        assert_eq!(
            read_blob(&remote, "refs/heads/main", "README.md").as_deref(),
            Some("# External Docs\n")
        );
        assert!(
            read_blob(
                &remote,
                "refs/heads/main",
                "Core Team/orders-01JAPROJ/create-order.yaml"
            )
            .is_some()
        );

        // 4. Delete project removes its subdir while leaving README.md intact.
        let mut del = sample_job(
            4,
            "01JAPROJ000000000000000001",
            3,
            "Orders",
            "Core Team/orders-01JAPROJ",
            Some("Core Team/orders-01JAPROJ"),
            vec![],
        );
        del.deleted = true;
        del.doc.clear();
        push_batch(&cfg, &[del]).expect("push delete");
        assert!(read_blob(&remote, "refs/heads/main", "Core Team/orders-01JAPROJ/cyberapi.yaml").is_none());
        assert_eq!(
            read_blob(&remote, "refs/heads/main", "README.md").as_deref(),
            Some("# External Docs\n")
        );

        // 5. Missing remote returns an error cleanly instead of panicking.
        let bad_cfg = GitRepoConfig {
            url: url::Url::from_file_path(dir.path().join("missing.git"))
                .expect("url")
                .to_string(),
            ..cfg
        };
        let r_bad = sample_job(
            5,
            "01JAPROJ000000000000000002",
            1,
            "Other",
            "personal-ann/other-01JAPROJ",
            None,
            vec![],
        );
        assert!(push_batch(&bad_cfg, &[r_bad]).is_err());
    }

    #[test]
    fn known_hosts_verifies_plain_and_hashed_entries_and_rejects_mismatch() {
        let server_key = b"fake-ed25519-key-bytes";
        let key_b64 = base64::engine::general_purpose::STANDARD.encode(server_key);
        let salt = b"random-20-byte-salt!";
        let mut mac = Hmac::<Sha1>::new_from_slice(salt).expect("hmac");
        mac.update(b"[git.internal]:2222");
        let hash = mac.finalize().into_bytes();
        let known_hosts = format!(
            "# comment\ngit.example.com ssh-ed25519 {key_b64}\n|1|{}|{} ssh-ed25519 {key_b64}\n",
            base64::engine::general_purpose::STANDARD.encode(salt),
            base64::engine::general_purpose::STANDARD.encode(hash),
        );

        verify_known_hosts(&known_hosts, "git.example.com", None, "ssh-ed25519", server_key)
            .expect("plain host matches");
        verify_known_hosts(&known_hosts, "git.internal", Some(2222), "ssh-ed25519", server_key)
            .expect("hashed host:port matches");
        assert!(
            verify_known_hosts(&known_hosts, "git.example.com", None, "ssh-ed25519", b"wrong-key").is_err(),
            "changed key must be rejected"
        );
        assert!(
            verify_known_hosts(&known_hosts, "unknown.example.com", None, "ssh-ed25519", server_key).is_err(),
            "unknown host must be rejected"
        );
    }

    #[test]
    fn check_push_access_and_fetch_project_dir_work_against_bare_remote() {
        let dir = tempfile::tempdir().expect("tempdir");
        let remote_path = dir.path().join("remote.git");
        let cache_dir = dir.path().join("cache");
        let _remote = Repository::init_bare(&remote_path).expect("bare");
        let cfg = GitRepoConfig {
            url: url::Url::from_file_path(&remote_path).expect("file url").to_string(),
            branch: "main".into(),
            auth: GitAuth::None,
            ssh_known_hosts: None,
            committer_name: "CyberAPI Bot".into(),
            committer_email: "bot@cyberapi.local".into(),
            cache_dir,
            io_lock: Arc::new(Mutex::new(())),
        };

        check_push_access(&cfg).expect("empty bare remote is reachable for push");
        let col = CollectionId::new("01JAPROJ000000000000000009");
        assert!(matches!(
            fetch_project_dir(&cfg, &col, &["personal-ann/shop-01JAPROJ".into()]),
            Err(FetchMirrorError::NotMirroredYet)
        ));

        let job = sample_job(
            1,
            col.as_str(),
            1,
            "Shop",
            "personal-ann/shop-01JAPROJ",
            None,
            vec![("01JAPI0001", "List Users")],
        );
        push_batch(&cfg, &[job]).expect("push");

        let collision = CollectionId::new("01JAPROJ000000000000000008");
        let job_collision = sample_job(
            2,
            collision.as_str(),
            1,
            "Collision",
            "personal-ann/collision-01JAPROJ",
            None,
            vec![("01JAPI0002", "Other Endpoint")],
        );
        push_batch(&cfg, &[job_collision]).expect("push collision project sharing short_id prefix");

        let snap = fetch_project_dir(&cfg, &col, &["wrong-dir/nope".into()]).expect("fallback verifies exact ID");
        assert_eq!(snap.branch, "main");
        assert_eq!(snap.directory, "personal-ann/shop-01JAPROJ");
        assert_eq!(snap.commit.len(), 8);
        assert!(snap.files.iter().any(|(p, _)| p == "cyberapi.yaml"));
        assert!(snap.files.iter().any(|(p, _)| p == "list-users.yaml"));
        let parsed = cyberapi_core::dir_format::parse_dir(&snap.files).expect("valid dir");
        assert_eq!(parsed.id, col);

        let snap_collision =
            fetch_project_dir(&cfg, &collision, &["wrong-dir/nope".into()]).expect("collision project resolves too");
        assert_eq!(snap_collision.directory, "personal-ann/collision-01JAPROJ");

        let missing_cfg = GitRepoConfig {
            url: url::Url::from_file_path(dir.path().join("missing.git"))
                .expect("url")
                .to_string(),
            ..cfg
        };
        assert!(check_push_access(&missing_cfg).is_err());
    }
}
