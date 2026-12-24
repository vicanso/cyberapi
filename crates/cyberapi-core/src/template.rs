//! Template functions (M6): `{{fn(param)}}` and chains like
//! `{{b64.rf(a.png)}}` in a body, a query value or a header value.
//!
//! Parsing and the pure functions live here. What a function needs from the
//! world — a file, the reader's choice of a file, another API's last
//! response, a custom variable, the time — is gathered first by the caller
//! ([`needs`] says what), handed in as [`Inputs`] and a [`FileReader`], and
//! evaluation is then a pure function of them.
//!
//! Rules kept from the old app (`src/commands/fn.ts`): a chain runs right to
//! left, each function taking the one before's result; parameters split on
//! `,`, trimmed of spaces and quotes, one parameter is a string and several
//! a list; each result replaces the first occurrence of its expression; an
//! unknown function is an error: the old app passed its input through, so
//! `{{uuid()}}` went out as an empty value and nothing said why (#48). One
//! other rule is not kept: an expression without parentheses (`{{name}}`)
//! used to stop every expression after it from being read; it is now left
//! as it is and the rest still run.
//!
//! Functions the old app did not have (#67): `uuid`, `random`,
//! `randomString`, `now`, `hmacSha256`, `urlEncode`. Their randomness and
//! the local time's offset come in [`Inputs`] too. `prompt(label, start?)`
//! (D1) is what the reader types as the request is sent: the caller asks
//! for each [`Needs::prompts`] names and hands the answers in [`Answers`].
//! `env(NAME)` (D2) is one of this machine's environment variables, read by
//! the caller's [`EnvReader`] for each [`Needs::env`] names: the desktop's;
//! a page has none, and the bridge never gives its own. `op("op://...")`
//! (R10) reads an external secret from 1Password CLI via [`OpReader`]:
//! desktop and CLI only; a page, the bridge, scripts, and MCP use [`NoOp`].

use crate::script::{SharedTemplateCall, SharedTemplateOutcome};
use base64::Engine as _;
use hmac::{KeyInit as _, Mac as _};
use md5::Digest as _;
use serde_json::Value as Json;
use snafu::Snafu;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// One `{{…}}` with a parameter list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expr {
    /// The whole expression as written, braces included: what is replaced.
    pub text: String,
    /// The functions, in writing order (they run from the last).
    pub chain: Vec<String>,
    pub params: Vec<String>,
}

/// The base directory a file name is read from (`readFile(name, dir)`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BaseDir {
    #[default]
    Download,
    Document,
    Desktop,
}

impl BaseDir {
    /// `document` and `desktop`, in any case; anything else is downloads.
    pub fn parse_lenient(text: &str) -> Self {
        match text.to_ascii_lowercase().as_str() {
            "document" => Self::Document,
            "desktop" => Self::Desktop,
            _ => Self::Download,
        }
    }
}

#[derive(Debug, Snafu, PartialEq, Eq)]
pub enum TemplateError {
    /// `get` takes an API id and a path.
    #[snafu(display("get needs an API id and a path: {text}"))]
    GetParams { text: String },
    /// No such template function (#48).
    #[snafu(display("unknown function {name}"))]
    Unknown { name: String },
    #[snafu(display("{file} could not be read: {message}"))]
    ReadFile { file: String, message: String },
    /// A function given what it cannot take: `random(a)`.
    #[snafu(display("{name}({text}): {expected}"))]
    Params {
        name: String,
        text: String,
        expected: &'static str,
    },
    /// D2: `env(NAME)` of a variable this machine has not set.
    #[snafu(display("the environment variable {name} is not set"))]
    EnvUnset { name: String },
    /// D2: `env` where no machine's variables are read: why.
    #[snafu(display("env({name}): {message}"))]
    EnvUnread { name: String, message: String },
    /// R10: `op("op://...")` reference could not be found in 1Password.
    #[snafu(display("1Password secret {reference} could not be read or does not exist"))]
    OpUnset { reference: String },
    /// R10: `op` where 1Password CLI cannot be read here or failed: why.
    #[snafu(display("op({reference}): {message}"))]
    OpUnread { reference: String, message: String },
    /// A13: a shared script helper threw, timed out, or failed serialization.
    #[snafu(display("{name}: {message}"))]
    SharedScript { name: String, message: String },
}

/// Reads a file for `readFile` / `readTextFile`, and a multipart field's
/// `file://` value. The browser build has none to read.
pub trait FileReader {
    fn read(&self, file: &str, dir: Option<BaseDir>) -> Result<Vec<u8>, String>;
}

/// No files: every read fails with `message`.
pub struct NoFiles(pub &'static str);

impl FileReader for NoFiles {
    fn read(&self, _: &str, _: Option<BaseDir>) -> Result<Vec<u8>, String> {
        Err(self.0.to_string())
    }
}

/// Reads this machine's environment variables for `env` (D2). A page has
/// none, and the bridge never reads its own: an editor of a project would
/// read the server's secrets.
pub trait EnvReader {
    /// `names`, each one's value or `None` where it is not set; or why none
    /// can be read here.
    fn read(&self, names: &[String]) -> Env;
}

/// No variables: every `env` fails with `message`.
pub struct NoEnv(pub &'static str);

impl EnvReader for NoEnv {
    fn read(&self, _: &[String]) -> Env {
        Env::Unread(self.0.to_string())
    }
}

/// What `env` reads (D2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Env {
    /// The variables [`Needs::env`] named: each one's value, or `None`
    /// where it is not set.
    Read(HashMap<String, Option<String>>),
    /// None can be read here, and why.
    Unread(String),
}

impl Default for Env {
    fn default() -> Self {
        Self::Read(HashMap::new())
    }
}

/// Reads external secrets from 1Password CLI (`op read --no-newline <ref>`)
/// for `op("op://...")` (R10). Desktop and CLI only: a page, the bridge,
/// scripts, and MCP never invoke `op`.
pub trait OpReader {
    /// `refs`, each `op://` reference's value or `None` where not found; or
    /// why none can be read here.
    fn read(&self, refs: &[String]) -> Op;
}

/// No 1Password CLI: every `op` fails with `message`.
pub struct NoOp(pub &'static str);

impl OpReader for NoOp {
    fn read(&self, _: &[String]) -> Op {
        Op::Unread(self.0.to_string())
    }
}

/// What `op` reads (R10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// The references [`Needs::op`] named: each one's value, or `None`
    /// where not found.
    Read(HashMap<String, Option<String>>),
    /// None can be read here, and why.
    Unread(String),
}

impl Default for Op {
    fn default() -> Self {
        Self::Read(HashMap::new())
    }
}

impl Op {
    /// All resolved non-empty secret values gathered in [`Op::Read`] (never errors).
    pub fn resolved_values(&self) -> impl Iterator<Item = &str> {
        let map = match self {
            Self::Read(map) => Some(map),
            Self::Unread(_) => None,
        };
        map.into_iter().flat_map(|m| m.values()).flatten().map(String::as_str)
    }
}

/// Whether `reference` is a well-formed 1Password secret reference (`op://...`)
/// with a non-empty path and no control characters.
pub fn is_valid_op_ref(reference: &str) -> bool {
    reference
        .strip_prefix("op://")
        .is_some_and(|rest| !rest.trim().is_empty())
        && !reference.chars().any(char::is_control)
}

/// What the expressions of some text need from the world.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    /// The APIs whose last response `get` reads.
    pub responses: Vec<String>,
    /// `openFile` asks the reader for a file.
    pub picks_file: bool,
    /// What `prompt` asks the reader for, each label once, in the order
    /// first written, with the first start written for it.
    pub prompts: Vec<Prompt>,
    /// The environment variables `env` reads, each once.
    pub env: Vec<String>,
    /// R10: the 1Password secret references `op` reads, each once.
    pub op: Vec<String>,
}

impl Needs {
    pub fn add(&mut self, other: Needs) {
        for api in other.responses {
            if !self.responses.contains(&api) {
                self.responses.push(api);
            }
        }
        self.picks_file |= other.picks_file;
        for prompt in other.prompts {
            self.ask(prompt);
        }
        for name in other.env {
            if !self.env.contains(&name) {
                self.env.push(name);
            }
        }
        for reference in other.op {
            if !self.op.contains(&reference) {
                self.op.push(reference);
            }
        }
    }

    /// A label asked twice is asked once, with the first start written.
    fn ask(&mut self, prompt: Prompt) {
        match self.prompts.iter_mut().find(|asked| asked.label == prompt.label) {
            Some(asked) => {
                if asked.start.is_none() {
                    asked.start = prompt.start;
                }
            }
            None => self.prompts.push(prompt),
        }
    }
}

/// One `prompt(label, start?)` (D1): the reader is asked for a value as the
/// request is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    /// What the reader is asked; the answers go by it.
    pub label: String,
    /// What the field starts with when nothing was answered before.
    pub start: Option<String>,
}

impl Prompt {
    /// The label and start of `prompt`'s parameters: a label, then what to
    /// start with, if anything.
    fn of(params: &[String]) -> Option<Self> {
        match params {
            [label] if !label.is_empty() => Some(Self {
                label: label.clone(),
                start: None,
            }),
            [label, start] if !label.is_empty() => Some(Self {
                label: label.clone(),
                start: Some(start.clone()).filter(|start| !start.is_empty()),
            }),
            _ => None,
        }
    }
}

/// What the reader answered before a send.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answers {
    /// The file they picked for `openFile`, if they picked one.
    pub file: Option<String>,
    /// What they typed for each `prompt`, by its label.
    pub prompts: HashMap<String, String>,
}

impl Answers {
    /// The labels of `prompts` nothing was typed for.
    pub fn unanswered<'a>(&self, prompts: &'a [Prompt]) -> Vec<&'a str> {
        prompts
            .iter()
            .filter(|prompt| !self.prompts.contains_key(&prompt.label))
            .map(|prompt| prompt.label.as_str())
            .collect()
    }
}

type SharedCallAnswerMap = HashMap<(String, Vec<String>), VecDeque<SharedTemplateOutcome>>;

/// Recorded results of [`SharedTemplateCall`] invocations for a template render pass (`A13`).
#[derive(Clone, Debug, Default)]
pub struct SharedCallAnswers(Arc<Mutex<SharedCallAnswerMap>>);

impl SharedCallAnswers {
    /// Appends one resolved outcome for `(call.name, call.args)`.
    pub fn record(&self, call: SharedTemplateCall, outcome: SharedTemplateOutcome) {
        if let Ok(mut map) = self.0.lock() {
            map.entry((call.name, call.args)).or_default().push_back(outcome);
        }
    }

    /// Peeks at the `index`-th recorded outcome without removing it (used during multi-round probing).
    pub fn peek_nth(&self, name: &str, args: &[String], index: usize) -> Option<SharedTemplateOutcome> {
        let map = self.0.lock().ok()?;
        let queue = map.get(&(name.to_string(), args.to_vec()))?;
        queue.get(index).cloned()
    }

    /// Consumes the next recorded outcome; retains the last entry so re-rendering a field stays idempotent.
    pub fn take(&self, name: &str, args: &[String]) -> Option<SharedTemplateOutcome> {
        let mut map = self.0.lock().ok()?;
        let queue = map.get_mut(&(name.to_string(), args.to_vec()))?;
        if queue.len() > 1 {
            queue.pop_front()
        } else {
            queue.front().cloned()
        }
    }

    /// Returns an independent snapshot copy for non-destructive multi-round probing.
    pub fn snapshot(&self) -> Self {
        let copy = self.0.lock().map(|g| g.clone()).unwrap_or_default();
        Self(Arc::new(Mutex::new(copy)))
    }
}

/// What the caller gathered for [`render`].
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    /// Unix seconds, for `timestamp`.
    pub now: i64,
    /// The project's enabled custom variables, in store order (`value`).
    pub custom: Vec<(String, String)>,
    /// The last response's JSON of each API [`Needs::responses`] named that
    /// has one.
    pub responses: HashMap<String, Json>,
    /// What the reader answered for `openFile` and `prompt`.
    pub answers: Answers,
    /// This machine's environment variables, for `env`.
    pub env: Env,
    /// R10: external 1Password secrets gathered before rendering, for `op`.
    pub op: Op,
    /// The local time's offset from UTC, in seconds, for `now`.
    pub utc_offset: i32,
    /// What `uuid`, `random` and `randomString` draw from.
    pub draws: Draws,
    /// A13: outcomes of exported shared-script template functions gathered before rendering.
    pub shared: SharedCallAnswers,
}

/// Random numbers from a seed the caller picks at random for each send:
/// each draw is new, across every text of a request, and a fixed seed (a
/// test's) gives the same ones each time.
#[derive(Clone, Debug, Default)]
pub struct Draws {
    seed: u64,
    taken: Arc<AtomicU64>,
}

impl Draws {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            taken: Arc::default(),
        }
    }

    /// Forks a fresh draw cursor with the same seed so probe passes do not advance real sends.
    pub fn fork(&self) -> Self {
        Self::new(self.seed)
    }

    /// SplitMix64 of the seed and how many draws came before.
    pub(crate) fn next(&self) -> u64 {
        let taken = self.taken.fetch_add(1, Ordering::Relaxed);
        let mut z = self
            .seed
            .wrapping_add(taken.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A whole number from `min` to `max`, both included.
    pub(crate) fn between(&self, min: i64, max: i64) -> i64 {
        let span = (i128::from(max) - i128::from(min) + 1) as u128;
        (i128::from(min) + (u128::from(self.next()) % span) as i128) as i64
    }
}

/// Every expression in `text`, in order.
pub fn parse(text: &str) -> Vec<Expr> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        // Lazy, like the old `\{\{([\s\S]+?)\}\}`: the first `}}` that leaves
        // at least one character inside.
        let Some(end) = after.get(1..).and_then(|tail| tail.find("}}")).map(|at| at + 1) else {
            break;
        };
        let inner = &after[..end];
        let whole = &rest[start..start + 2 + end + 2];
        if let Some(expr) = parse_inner(whole, inner) {
            found.push(expr);
        }
        rest = &rest[start + 2 + end + 2..];
    }
    found
}

pub(crate) fn parse_inner(whole: &str, inner: &str) -> Option<Expr> {
    let Some(open) = inner.find('(') else {
        return parse_dollar_var(whole, inner.trim());
    };
    if inner.trim_start().starts_with('$') {
        return None;
    }
    let close = open + 1 + inner[open + 1..].find(')')?;
    let names = format!("{}{}", &inner[..open], &inner[close + 1..]);
    Some(Expr {
        text: whole.to_string(),
        chain: names.split('.').map(str::to_string).collect(),
        params: split_params(&inner[open + 1..close]),
    })
}

/// Whether `trimmed` (inside `{{...}}`) is a supported `$...` dynamic variable.
#[cfg(any(test, feature = "full"))]
pub(crate) fn is_known_dollar_var(trimmed: &str) -> bool {
    parse_dollar_var("", trimmed).is_some()
}

/// Whether `name` is a built-in template function or alias handled by [`evaluate`].
pub fn is_known_function(name: &str) -> bool {
    matches!(
        name,
        "readTextFile"
            | "rtf"
            | "readFile"
            | "rf"
            | "base64"
            | "b64"
            | "md5"
            | "sha256"
            | "sha1"
            | "sha512"
            | "base64Decode"
            | "b64d"
            | "urlDecode"
            | "hmacSha1"
            | "hmacSha512"
            | "openFile"
            | "of"
            | "prompt"
            | "env"
            | "op"
            | "timestamp"
            | "ts"
            | "uuid"
            | "random"
            | "randomString"
            | "cnName"
            | "cnPhone"
            | "cnIdCard"
            | "now"
            | "hmacSha256"
            | "urlEncode"
            | "get"
            | "g"
            | "value"
    )
}

/// Postman / HTTP client built-in dynamic variables (`{{$guid}}`,
/// `{{$timestamp}}`, `{{$randomInt}}`, `{{$randomEmail}}`, …) mapped to
/// template functions or built-in Faker evaluation.
fn parse_dollar_var(whole: &str, trimmed: &str) -> Option<Expr> {
    let (chain, params) = match trimmed {
        "$guid" | "$uuid" | "$randomUUID" | "$random.uuid" => (vec!["uuid".into()], vec!["".into()]),
        "$timestamp" => (vec!["timestamp".into()], vec!["".into()]),
        "$isoTimestamp" => (vec!["now".into()], vec!["iso".into(), "utc".into()]),
        "$randomInt" => (vec!["random".into()], vec!["0".into(), "1000".into()]),
        "$randomAlphaNumeric" => (vec!["randomString".into()], vec!["1".into()]),
        "$randomString" => (vec!["randomString".into()], vec!["".into()]),
        name if crate::faker::is_known(name) => (vec![name.into()], vec![String::new()]),
        _ => return None,
    };
    Some(Expr {
        text: whole.to_string(),
        chain,
        params,
    })
}

fn split_params(text: &str) -> Vec<String> {
    text.split(',')
        .map(|param| param.trim().trim_matches('\'').trim_matches('"').to_string())
        .collect()
}

/// What the expressions in `text` need gathered before [`render`].
pub fn needs(text: &str) -> Needs {
    let mut needs = Needs::default();
    for expr in parse(text) {
        for name in &expr.chain {
            match name.as_str() {
                "get" | "g" => {
                    if let Some(api) = expr.params.first().filter(|_| expr.params.len() == 2)
                        && !needs.responses.contains(api)
                    {
                        needs.responses.push(api.clone());
                    }
                }
                "openFile" | "of" => needs.picks_file = true,
                _ => {}
            }
        }
        // A prompt or an env that runs first is known by its parameters;
        // one fed by another function's result has no label or name until
        // it runs.
        match (expr.chain.last().map(String::as_str), expr.params.as_slice()) {
            (Some("prompt"), params) => {
                if let Some(prompt) = Prompt::of(params) {
                    needs.ask(prompt);
                }
            }
            (Some("env"), [name]) if !name.is_empty() && !needs.env.contains(name) => needs.env.push(name.clone()),
            (Some("op"), [reference]) if is_valid_op_ref(reference) && !needs.op.contains(reference) => {
                needs.op.push(reference.clone());
            }
            _ => {}
        }
    }
    needs
}

/// A7b / R3: whether `text` calls any template function or `$random*` dynamic
/// variable whose result changes from one send to the next.
pub fn has_dynamic(text: &str) -> bool {
    parse(text).iter().any(|expr| {
        expr.chain.iter().any(|name| {
            matches!(
                name.as_str(),
                "uuid" | "random" | "randomString" | "cnName" | "cnPhone" | "cnIdCard" | "now" | "timestamp" | "ts"
            ) || crate::faker::is_known(name)
        })
    })
}

/// What flows along a chain.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Text(String),
    List(Vec<String>),
    Bytes(Vec<u8>),
    Json(Json),
}

impl Value {
    fn from_params(params: &[String]) -> Self {
        match params {
            [one] => Self::Text(one.clone()),
            many => Self::List(many.to_vec()),
        }
    }

    /// As lodash's `toString` would print it, but JSON for objects.
    fn into_text(self) -> String {
        match self {
            Self::Text(text) => text,
            Self::List(items) => items.join(","),
            Self::Bytes(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Self::Json(Json::String(text)) => text,
            Self::Json(Json::Null) => String::new(),
            Self::Json(json) => json.to_string(),
        }
    }

    fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Bytes(bytes) => bytes,
            other => other.into_text().into_bytes(),
        }
    }

    /// The file and directory of `readFile(file, dir?)`.
    fn file_params(&self) -> (String, Option<BaseDir>) {
        match self {
            Self::List(items) => (
                items.first().cloned().unwrap_or_default(),
                items
                    .get(1)
                    .filter(|dir| !dir.is_empty())
                    .map(|dir| BaseDir::parse_lenient(dir)),
            ),
            other => (other.clone().into_text(), None),
        }
    }
}

const MAX_VAR_DEPTH: usize = 4;

/// Runs one expression.
pub fn evaluate(expr: &Expr, inputs: &Inputs, files: &dyn FileReader) -> Result<String, TemplateError> {
    evaluate_depth(expr, inputs, files, 0)
}

fn evaluate_depth(expr: &Expr, inputs: &Inputs, files: &dyn FileReader, depth: usize) -> Result<String, TemplateError> {
    let mut value = Value::from_params(&expr.params);
    for name in expr.chain.iter().rev() {
        value = match name.as_str() {
            "readTextFile" | "rtf" => Value::Text(String::from_utf8_lossy(&read(&value, files)?).into_owned()),
            "readFile" | "rf" => Value::Bytes(read(&value, files)?),
            "base64" | "b64" => Value::Text(base64::engine::general_purpose::STANDARD.encode(value.into_bytes())),
            // Of the bytes a file or `base64Decode` gives, as they are
            // (BUG-27).
            "md5" => Value::Text(hex(&md5::Md5::digest(value.into_bytes()))),
            "sha256" => Value::Text(hex(&sha2::Sha256::digest(value.into_bytes()))),
            // D7.
            "sha1" => Value::Text(hex(&sha1::Sha1::digest(value.into_bytes()))),
            "sha512" => Value::Text(hex(&sha2::Sha512::digest(value.into_bytes()))),
            "base64Decode" | "b64d" => Value::Bytes(base64_decode(&value)?),
            "urlDecode" => Value::Text(
                percent_encoding::percent_decode_str(&value.into_text())
                    .decode_utf8_lossy()
                    .into_owned(),
            ),
            "hmacSha1" => Value::Text(hmac::<sha1::Sha1>("hmacSha1", &value)?),
            "hmacSha512" => Value::Text(hmac::<sha2::Sha512>("hmacSha512", &value)?),
            "openFile" | "of" => match &inputs.answers.file {
                Some(file) => Value::Text(file.clone()),
                None => value,
            },
            // Unanswered — the code of a request is not asked for — its
            // start stands, or else its label.
            "prompt" => {
                let Some(prompt) = Prompt::of(&params(&value)) else {
                    return Err(params_error("prompt", &value, "a label, then what to start with"));
                };
                Value::Text(match inputs.answers.prompts.get(&prompt.label) {
                    Some(answer) => answer.clone(),
                    None => prompt.start.unwrap_or(prompt.label),
                })
            }
            "env" => Value::Text(env(&value, inputs)?),
            "op" => Value::Text(op(&value, inputs)?),
            "timestamp" | "ts" => Value::Text(inputs.now.to_string()),
            "uuid" => Value::Text(uuid(&inputs.draws)),
            "random" => Value::Text(random(&value, &inputs.draws)?.to_string()),
            "randomString" => Value::Text(random_string(&value, &inputs.draws)?),
            "cnName" => Value::Text(crate::faker::cn_name(&inputs.draws)),
            "cnPhone" => Value::Text(crate::faker::cn_phone(&inputs.draws)),
            "cnIdCard" => Value::Text(crate::faker::cn_id_card(&inputs.draws)),
            other if other.starts_with('$') => match crate::faker::eval(other, inputs) {
                Some(generated) => Value::Text(generated),
                None => return UnknownSnafu { name: name.clone() }.fail(),
            },
            "now" => Value::Text(now(&value, inputs)?),
            "hmacSha256" => Value::Text(hmac::<sha2::Sha256>("hmacSha256", &value)?),
            "urlEncode" => Value::Text(crate::send::encode_uri_bytes(&value.into_bytes())),
            "get" | "g" => {
                let text = value.into_text();
                let [api, path] = text.split(',').collect::<Vec<_>>()[..] else {
                    return GetParamsSnafu { text }.fail();
                };
                match inputs.responses.get(api.trim()) {
                    Some(json) => Value::Json(json_path(json, path.trim()).cloned().unwrap_or(Json::Null)),
                    None => Value::Text(text),
                }
            }
            "value" => {
                let name = value.clone().into_text();
                match inputs.custom.iter().find(|(custom, _)| *custom == name) {
                    Some((_, found)) => {
                        let resolved = if found.contains("{{") && depth < MAX_VAR_DEPTH {
                            render_depth(found, inputs, files, depth + 1)?
                        } else {
                            found.clone()
                        };
                        Value::Text(resolved)
                    }
                    None => value,
                }
            }
            _ => match inputs.shared.take(name, &params(&value)) {
                Some(SharedTemplateOutcome::Value(text)) => Value::Text(text),
                Some(SharedTemplateOutcome::Failed(message)) => {
                    return Err(TemplateError::SharedScript {
                        name: name.clone(),
                        message,
                    });
                }
                Some(SharedTemplateOutcome::Unknown) | None => {
                    return UnknownSnafu { name: name.clone() }.fail();
                }
            },
        };
    }
    Ok(value.into_text())
}

/// A chain's parameters, one by one: none for `f()`.
fn params(value: &Value) -> Vec<String> {
    match value {
        Value::List(items) => items.clone(),
        Value::Text(text) if text.is_empty() => Vec::new(),
        other => vec![other.clone().into_text()],
    }
}

fn params_error(name: &str, value: &Value, expected: &'static str) -> TemplateError {
    TemplateError::Params {
        name: name.to_string(),
        text: params(value).join(", "),
        expected,
    }
}

/// A version 4 UUID.
pub(crate) fn uuid(draws: &Draws) -> String {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&draws.next().to_be_bytes());
    bytes[8..].copy_from_slice(&draws.next().to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = hex(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// `random()` is 0 to 100, `random(max)` 0 to `max`, `random(min, max)`
/// `min` to `max`, both ends included.
fn random(value: &Value, draws: &Draws) -> Result<i64, TemplateError> {
    let numbers = params(value)
        .iter()
        .map(|param| param.parse::<i64>())
        .collect::<Result<Vec<_>, _>>();
    let (min, max) = match numbers.as_deref() {
        Ok([]) => (0, 100),
        Ok([max]) => (0, *max),
        Ok([min, max]) => (*min, *max),
        _ => (1, 0),
    };
    if min > max {
        return Err(params_error("random", value, "whole numbers, min then max"));
    }
    Ok(draws.between(min, max))
}

const RANDOM_STRING: usize = 16;
const RANDOM_STRING_LIMIT: usize = 1024;

/// Letters and digits: 16 of them, or as many as asked, up to 1024.
fn random_string(value: &Value, draws: &Draws) -> Result<String, TemplateError> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let length = match params(value).as_slice() {
        [] => RANDOM_STRING,
        [length] => length
            .parse::<usize>()
            .ok()
            .filter(|length| *length <= RANDOM_STRING_LIMIT)
            .ok_or_else(|| params_error("randomString", value, "a length up to 1024"))?,
        _ => return Err(params_error("randomString", value, "a length up to 1024")),
    };
    Ok((0..length)
        .map(|_| char::from(ALPHABET[(draws.next() % ALPHABET.len() as u64) as usize]))
        .collect())
}

/// The time now: ISO 8601 (`2026-10-25T14:30:00+08:00`), or in a strftime
/// format (`%Y-%m-%d %H:%M:%S`); local, or UTC when the last parameter is
/// `utc`. `now(utc)` is ISO 8601 in UTC. D7: shifted by a parameter such
/// as `-1d` before `utc`: `now(%Y-%m-%d, -1d)` is yesterday.
fn now(value: &Value, inputs: &Inputs) -> Result<String, TemplateError> {
    let mut params = params(value);
    let utc = params.last().is_some_and(|last| last.eq_ignore_ascii_case("utc"));
    if utc {
        params.pop();
    }
    // D7: shifted, as `now(%Y-%m-%d, -1d)`.
    let shifted = match params.last().and_then(|last| shift(last)) {
        Some(Some(shifted)) => {
            params.pop();
            Some(shifted)
        }
        Some(None) => return Err(params_error("now", value, FAR_SHIFT)),
        None => None,
    };
    let format = match params.as_slice() {
        [] => "",
        [format] => format.as_str(),
        _ => {
            return Err(params_error(
                "now",
                value,
                "a format, then a shift such as -1d, then utc — each or nothing",
            ));
        }
    };
    let offset = if utc { 0 } else { inputs.utc_offset };
    // Past what the calendar holds, an error: `+` would panic, and a
    // release build aborts on a panic — the bridge too, for an assistant's
    // send.
    let at = jiff::Timestamp::from_second(inputs.now)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .checked_add(shifted.unwrap_or_default())
        .map_err(|_| params_error("now", value, FAR_SHIFT))?;
    let tz_offset = jiff::tz::Offset::from_seconds(offset).unwrap_or(jiff::tz::Offset::UTC);
    if format.is_empty() || format.eq_ignore_ascii_case("iso") {
        return Ok(crate::Timestamp::new(at, tz_offset).to_rfc3339());
    }
    let zoned = at.to_zoned_datetime(jiff::tz::TimeZone::fixed(tz_offset));
    jiff::fmt::strtime::format(format, &zoned)
        .map_err(|_| params_error("now", value, "a strftime format such as %Y-%m-%d"))
}

/// An HMAC (`D`: SHA-256, or D7's SHA-1 and SHA-512) of the data under
/// the key, in hex. The data is everything after the first parameter,
/// commas and all.
fn hmac<D: hmac::EagerHash>(name: &str, value: &Value) -> Result<String, TemplateError> {
    let params = params(value);
    let [key, data @ ..] = params.as_slice() else {
        return Err(params_error(name, value, "a key, then the data"));
    };
    if data.is_empty() {
        return Err(params_error(name, value, "a key, then the data"));
    }
    let mut mac = hmac::Hmac::<D>::new_from_slice(key.as_bytes()).expect("HMAC takes a key of any length");
    mac.update(data.join(",").as_bytes());
    Ok(hex(&mac.finalize().into_bytes()))
}

/// D7: Base64 read back, standard or URL-safe, padded or not.
fn base64_decode(value: &Value) -> Result<Vec<u8>, TemplateError> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    let text = value.clone().into_text();
    let text = text.trim();
    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|engine| engine.decode(text).ok())
        .ok_or_else(|| params_error("base64Decode", value, "Base64 text"))
}

/// What `now` says of a shift past what the calendar holds.
const FAR_SHIFT: &str = "a shift the calendar reaches, such as -1d";

/// D7: a shift of `now`'s time — `-1d`, `+2h`, `30m`, `10s`, `1w`: `None`
/// when `text` is no shift, `Some(None)` when it is one too far to hold.
fn shift(text: &str) -> Option<Option<jiff::SignedDuration>> {
    let text = text.trim();
    let unit = text.chars().last()?;
    let count: i64 = text[..text.len() - unit.len_utf8()]
        .trim_start_matches('+')
        .parse()
        .ok()?;
    let secs = match unit {
        's' => Some(count),
        'm' => count.checked_mul(60),
        'h' => count.checked_mul(3600),
        'd' => count.checked_mul(86_400),
        'w' => count.checked_mul(7 * 86_400),
        _ => return None,
    };
    Some(secs.map(jiff::SignedDuration::from_secs))
}

/// The environment variable `env(NAME)` names: one gathered beforehand, by
/// the name written in it.
fn env(value: &Value, inputs: &Inputs) -> Result<String, TemplateError> {
    let [name] = params(value)
        .try_into()
        .map_err(|_| params_error("env", value, "a variable's name"))?;
    match &inputs.env {
        Env::Unread(message) => Err(TemplateError::EnvUnread {
            name,
            message: message.clone(),
        }),
        Env::Read(read) => match read.get(&name) {
            Some(Some(found)) => Ok(found.clone()),
            Some(None) => Err(TemplateError::EnvUnset { name }),
            // Named by another function's result: not looked for.
            None => Err(params_error("env", value, "a variable's name, as written")),
        },
    }
}

const OP_EXPECTED: &str = "a 1Password reference starting with op://";

/// R10: the 1Password secret `op("op://...")` names: one gathered beforehand,
/// by the reference written in it. Never embeds resolved secret values in errors.
fn op(value: &Value, inputs: &Inputs) -> Result<String, TemplateError> {
    let [reference] = params(value)
        .try_into()
        .map_err(|_| params_error("op", value, OP_EXPECTED))?;
    if !is_valid_op_ref(&reference) {
        return Err(params_error("op", value, OP_EXPECTED));
    }
    match &inputs.op {
        Op::Unread(message) => Err(TemplateError::OpUnread {
            reference,
            message: message.clone(),
        }),
        Op::Read(read) => match read.get(&reference) {
            Some(Some(found)) => Ok(found.clone()),
            Some(None) => Err(TemplateError::OpUnset { reference }),
            // Named by another function's result: not looked for.
            None => Err(params_error(
                "op",
                value,
                "a 1Password reference starting with op://, as written",
            )),
        },
    }
}

fn read(value: &Value, files: &dyn FileReader) -> Result<Vec<u8>, TemplateError> {
    let (file, dir) = value.file_params();
    files
        .read(&file, Some(dir.unwrap_or_default()))
        .map_err(|message| TemplateError::ReadFile { file, message })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// lodash `get`: `data.0.name`, `data[0].name`, and `$.data.0.name`.
pub(crate) fn json_path<'a>(json: &'a Json, path: &str) -> Option<&'a Json> {
    path.strip_prefix('$')
        .unwrap_or(path)
        .replace('[', ".")
        .replace(']', "")
        .split('.')
        .filter(|key| !key.is_empty())
        .try_fold(json, |at, key| match at {
            Json::Object(map) => map.get(key),
            Json::Array(items) => key.parse::<usize>().ok().and_then(|index| items.get(index)),
            _ => None,
        })
}

/// `text` with each expression replaced by its result.
pub fn render(text: &str, inputs: &Inputs, files: &dyn FileReader) -> Result<String, TemplateError> {
    render_depth(text, inputs, files, 0)
}

fn render_depth(text: &str, inputs: &Inputs, files: &dyn FileReader, depth: usize) -> Result<String, TemplateError> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.get(1..).and_then(|tail| tail.find("}}")).map(|at| at + 1) else {
            break;
        };
        out.push_str(&rest[..start]);
        let inner = &after[..end];
        let whole = &rest[start..start + 2 + end + 2];
        if let Some(expr) = parse_inner(whole, inner) {
            out.push_str(&evaluate_depth(&expr, inputs, files, depth)?);
        } else if let Some((_, found)) = inputs.custom.iter().find(|(custom, _)| custom == inner.trim()) {
            if found.contains("{{") && depth < MAX_VAR_DEPTH {
                out.push_str(&render_depth(found, inputs, files, depth + 1)?);
            } else {
                out.push_str(found);
            }
        } else {
            out.push_str(whole);
        }
        rest = &rest[start + 2 + end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// A13: scans `texts` in evaluation order (expanding nested `{{var}}` references)
/// and returns shared-script function calls whose results are not yet in `inputs.shared`.
pub fn pending_shared_calls<S: AsRef<str>>(
    texts: &[S],
    inputs: &Inputs,
    files: &dyn FileReader,
) -> Vec<SharedTemplateCall> {
    let forked = Inputs {
        draws: inputs.draws.fork(),
        shared: inputs.shared.snapshot(),
        ..inputs.clone()
    };
    let mut seen: HashMap<(String, Vec<String>), usize> = HashMap::new();
    let mut pending = Vec::new();
    for text in texts {
        probe_text(text.as_ref(), &forked, files, 0, &mut seen, &mut pending);
    }
    pending
}

fn probe_text(
    text: &str,
    inputs: &Inputs,
    files: &dyn FileReader,
    depth: usize,
    seen: &mut HashMap<(String, Vec<String>), usize>,
    pending: &mut Vec<SharedTemplateCall>,
) {
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.get(1..).and_then(|tail| tail.find("}}")).map(|at| at + 1) else {
            break;
        };
        let inner = &after[..end];
        let whole = &rest[start..start + 2 + end + 2];
        if let Some(expr) = parse_inner(whole, inner) {
            probe_expr(&expr, inputs, files, depth, seen, pending);
        } else if let Some((_, found)) = inputs.custom.iter().find(|(custom, _)| custom == inner.trim())
            && found.contains("{{")
            && depth < MAX_VAR_DEPTH
        {
            probe_text(found, inputs, files, depth + 1, seen, pending);
        }
        rest = &rest[start + 2 + end + 2..];
    }
}

fn probe_expr(
    expr: &Expr,
    inputs: &Inputs,
    files: &dyn FileReader,
    depth: usize,
    seen: &mut HashMap<(String, Vec<String>), usize>,
    pending: &mut Vec<SharedTemplateCall>,
) {
    let mut value = Value::from_params(&expr.params);
    for name in expr.chain.iter().rev() {
        let step_name = name.as_str();
        if step_name == "value" {
            let var_name = value.clone().into_text();
            let Some((_, found)) = inputs.custom.iter().find(|(custom, _)| *custom == var_name) else {
                continue;
            };
            if found.contains("{{") && depth < MAX_VAR_DEPTH {
                probe_text(found, inputs, files, depth + 1, seen, pending);
            }
            if let Ok(resolved) = evaluate_depth(
                &Expr {
                    text: String::new(),
                    chain: vec!["value".into()],
                    params: vec![var_name],
                },
                inputs,
                files,
                depth,
            ) {
                value = Value::Text(resolved);
            } else {
                return;
            }
            continue;
        }
        if is_known_function(step_name) || (step_name.starts_with('$') && crate::faker::is_known(step_name)) {
            let single = Expr {
                text: String::new(),
                chain: vec![name.clone()],
                params: params(&value),
            };
            let Ok(next) = evaluate_single_builtin(&single, value, inputs, files, depth) else {
                return;
            };
            value = next;
            continue;
        }
        let args = params(&value);
        let key = (name.clone(), args.clone());
        let occ = {
            let count = seen.entry(key.clone()).or_insert(0);
            let current = *count;
            *count += 1;
            current
        };
        match inputs.shared.peek_nth(&key.0, &key.1, occ) {
            Some(SharedTemplateOutcome::Value(text)) => value = Value::Text(text),
            Some(SharedTemplateOutcome::Failed(_) | SharedTemplateOutcome::Unknown) => return,
            None => {
                pending.push(SharedTemplateCall {
                    name: key.0,
                    args: key.1,
                });
                return;
            }
        }
    }
}

fn evaluate_single_builtin(
    expr: &Expr,
    current_value: Value,
    inputs: &Inputs,
    files: &dyn FileReader,
    depth: usize,
) -> Result<Value, TemplateError> {
    let single = Expr {
        text: expr.text.clone(),
        chain: expr.chain.clone(),
        params: params(&current_value),
    };
    if matches!(
        single.chain.last().map(String::as_str),
        Some("readFile" | "rf" | "base64Decode" | "b64d")
    ) {
        let mut val = current_value;
        let name = single.chain[0].as_str();
        val = match name {
            "readFile" | "rf" => Value::Bytes(read(&val, files)?),
            "base64Decode" | "b64d" => Value::Bytes(base64_decode(&val)?),
            _ => val,
        };
        return Ok(val);
    }
    evaluate_depth(&single, inputs, files, depth).map(Value::Text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    struct Files;

    impl FileReader for Files {
        fn read(&self, file: &str, dir: Option<BaseDir>) -> Result<Vec<u8>, String> {
            match (file, dir) {
                ("a.txt", Some(BaseDir::Download)) => Ok(b"hello".to_vec()),
                ("a.txt", Some(BaseDir::Desktop)) => Ok(b"desk".to_vec()),
                _ => Err("no such file".into()),
            }
        }
    }

    fn inputs() -> Inputs {
        Inputs {
            now: 1_700_000_000,
            custom: vec![("token".into(), "t-1".into())],
            responses: HashMap::from([(
                "api-1".to_string(),
                serde_json::json!({"data": [{"name": "tree", "tags": {"a": 1}}]}),
            )]),
            answers: Answers {
                file: Some("/tmp/x.png".into()),
                prompts: HashMap::from([("code".to_string(), "123456".to_string())]),
            },
            env: Env::Read(HashMap::from([
                ("TOKEN".to_string(), Some("t-env".to_string())),
                ("UNSET".to_string(), None),
            ])),
            op: Op::Read(HashMap::from([
                ("op://Vault/Item/token".to_string(), Some("op-secret-99".to_string())),
                ("op://Vault/Item/missing".to_string(), None),
            ])),
            utc_offset: 8 * 3600,
            draws: Draws::new(7),
            shared: SharedCallAnswers::default(),
        }
    }

    fn run(text: &str) -> Result<String, TemplateError> {
        render(text, &inputs(), &Files)
    }

    #[test]
    fn parses_chains_and_params() {
        assert_eq!(
            parse(r#"a {{b64.rf("a.txt", 'desktop')}} b {{ts()}}"#),
            [
                Expr {
                    text: r#"{{b64.rf("a.txt", 'desktop')}}"#.into(),
                    chain: vec!["b64".into(), "rf".into()],
                    params: vec!["a.txt".into(), "desktop".into()],
                },
                Expr {
                    text: "{{ts()}}".into(),
                    chain: vec!["ts".into()],
                    params: vec!["".into()],
                },
            ]
        );
    }

    #[test]
    fn functions_run_right_to_left() {
        assert_eq!(run("{{rtf(a.txt)}}").as_deref(), Ok("hello"));
        assert_eq!(run("{{rtf(a.txt, Desktop)}}").as_deref(), Ok("desk"));
        assert_eq!(run("{{b64.rf(a.txt)}}").as_deref(), Ok("aGVsbG8="));
        assert_eq!(run("{{md5(abc)}}").as_deref(), Ok("900150983cd24fb0d6963f7d28e17f72"));
        assert_eq!(
            run("{{sha256(abc)}}").as_deref(),
            Ok("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(
            run("{{md5.value(token)}}").as_deref(),
            Ok("f3e90ce87a25538f5a4be79a0a7c0fa5")
        );
        assert_eq!(run("t={{ts()}}").as_deref(), Ok("t=1700000000"));
        assert_eq!(run("{{of()}}").as_deref(), Ok("/tmp/x.png"));
    }

    #[test]
    fn get_reads_another_apis_last_response() {
        assert_eq!(run("{{get(api-1, data.0.name)}}").as_deref(), Ok("tree"));
        assert_eq!(run("{{g(api-1, data[0].tags)}}").as_deref(), Ok(r#"{"a":1}"#));
        assert_eq!(run("{{get(api-1, data.9)}}").as_deref(), Ok(""));
        // No response yet: the parameters pass through, as they did.
        assert_eq!(run("{{get(api-2, data)}}").as_deref(), Ok("api-2,data"));
        assert_eq!(
            run("{{get(api-1)}}"),
            Err(TemplateError::GetParams { text: "api-1".into() })
        );
    }

    #[test]
    fn an_unknown_function_is_an_error_and_each_text_is_replaced_once() {
        assert_eq!(run("{{nope(x)}}"), Err(TemplateError::Unknown { name: "nope".into() }));
        assert_eq!(run("{{uuid1()}}"), Err(TemplateError::Unknown { name: "uuid1".into() }));
        // A known function whose variable is missing still passes the name
        // through: that is "not found", not "not a function".
        assert_eq!(run("{{value(missing)}}").as_deref(), Ok("missing"));
        assert_eq!(run("{{ts()}} {{ts()}}").as_deref(), Ok("1700000000 1700000000"));
    }

    #[test]
    fn uuids_and_random_values_differ_each_time() {
        let uuids = render("{{uuid()}} {{uuid()}}", &inputs(), &Files).expect("render");
        let (a, b) = uuids.split_once(' ').expect("two");
        assert_ne!(a, b);
        for uuid in [a, b] {
            let parts: Vec<&str> = uuid.split('-').collect();
            assert_eq!(
                parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
                [8, 4, 4, 4, 12]
            );
            assert!(parts[2].starts_with('4'), "version 4: {uuid}");
            assert!("89ab".contains(&parts[3][..1]), "the RFC 4122 variant: {uuid}");
        }
        // The same seed, the same draws.
        assert_eq!(
            render("{{uuid()}}", &inputs(), &Files),
            render("{{uuid()}}", &inputs(), &Files)
        );

        for _ in 0..200 {
            let n: i64 = run("{{random(-2, 2)}}").expect("random").parse().expect("a number");
            assert!((-2..=2).contains(&n));
            let n: i64 = run("{{random(3)}}").expect("random").parse().expect("a number");
            assert!((0..=3).contains(&n));
        }
        assert_eq!(run("{{random(5, 5)}}").as_deref(), Ok("5"));
        assert!(run("{{random()}}").is_ok());
        assert_eq!(
            run("{{random(9, 1)}}"),
            Err(TemplateError::Params {
                name: "random".into(),
                text: "9, 1".into(),
                expected: "whole numbers, min then max",
            })
        );
        assert!(run("{{random(a)}}").is_err());

        let text = run("{{randomString()}}").expect("random string");
        assert_eq!(text.len(), 16);
        assert!(text.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_eq!(run("{{randomString(40)}}").expect("random string").len(), 40);
        assert_eq!(run("{{randomString(0)}}").as_deref(), Ok(""));
        assert!(run("{{randomString(5000)}}").is_err());
    }

    #[test]
    fn now_is_iso_8601_or_formatted_local_or_utc() {
        // 1_700_000_000 is 2023-11-14 22:13:20 UTC; the inputs are UTC+8.
        assert_eq!(run("{{now()}}").as_deref(), Ok("2023-11-15T06:13:20+08:00"));
        assert_eq!(run("{{now(utc)}}").as_deref(), Ok("2023-11-14T22:13:20Z"));
        assert_eq!(run("{{now(%Y-%m-%d %H:%M:%S)}}").as_deref(), Ok("2023-11-15 06:13:20"));
        assert_eq!(run("{{now('%Y%m%d', UTC)}}").as_deref(), Ok("20231114"));
        assert_eq!(run("{{now(iso, utc)}}").as_deref(), Ok("2023-11-14T22:13:20Z"));
        assert!(run("{{now(%J)}}").is_err(), "not a format: an error, not a panic");
        assert!(run("{{now(a, b, c)}}").is_err());
        // D7: shifted.
        assert_eq!(run("{{now(%Y-%m-%d, -1d, utc)}}").as_deref(), Ok("2023-11-13"));
        assert_eq!(run("{{now(%H:%M, +2h, utc)}}").as_deref(), Ok("00:13"));
        assert_eq!(run("{{now(-1w, utc)}}").as_deref(), Ok("2023-11-07T22:13:20Z"));
        assert_eq!(run("{{now(%M, 30m, utc)}}").as_deref(), Ok("43"));
        // BUG-1: past what the calendar holds, an error and not a panic —
        // a release build aborts on one, the bridge with it.
        for far in [
            "{{now(%Y, 100000000d)}}",
            "{{now(%Y, -100000000d, utc)}}",
            "{{now(9223372036854775807s)}}",
            "{{now(iso, -9223372036854775807w)}}",
        ] {
            assert!(
                matches!(run(far), Err(TemplateError::Params { .. })),
                "{far}: {:?}",
                run(far)
            );
        }
        assert_eq!(run("{{now(%Y, 36500d, utc)}}").as_deref(), Ok("2123"), "a century on");
    }

    /// D7: digests, HMACs and decoding beside the ones there were.
    #[test]
    fn more_digests_and_decoding() {
        assert_eq!(
            run("{{sha1(abc)}}").as_deref(),
            Ok("a9993e364706816aba3e25717850c26c9cd0d89d")
        );
        assert_eq!(
            run("{{sha512(abc)}}").as_deref(),
            Ok(
                "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
            )
        );
        // RFC 2202 and RFC 4231, test case 2.
        assert_eq!(
            run("{{hmacSha1(Jefe, what do ya want for nothing?)}}").as_deref(),
            Ok("effcdf6ae5eb2fa2d27416d5f184df9c259a7c79")
        );
        assert_eq!(
            run("{{hmacSha512(Jefe, what do ya want for nothing?)}}").as_deref(),
            Ok(
                "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"
            )
        );
        assert!(run("{{hmacSha1(only-a-key)}}").is_err());
        assert_eq!(run("{{base64Decode(aGVsbG8=)}}").as_deref(), Ok("hello"));
        assert_eq!(run("{{b64d(aGVsbG8)}}").as_deref(), Ok("hello"), "unpadded");
        assert_eq!(run("{{base64Decode.base64(é)}}").as_deref(), Ok("é"), "both ways");
        assert!(run("{{base64Decode(not base64!)}}").is_err());
        assert_eq!(run("{{urlDecode(a%20b%26c%3Dd%2F%C3%A9)}}").as_deref(), Ok("a b&c=d/é"));
        // BUG-27: the bytes 0, 1, 2, 255 — not text, which has no 255.
        assert_eq!(
            run("{{sha256.base64Decode(AAEC/w==)}}").as_deref(),
            Ok("3d1f57c984978ef98a18378c8166c1cb8ede02c03eeb6aee7e2f121dfeee3e56")
        );
        assert_eq!(
            run("{{md5.base64Decode(AAEC/w==)}}").as_deref(),
            Ok("0416dab819887333af831f8c765ac2ae")
        );
        assert_eq!(
            run("{{sha1.base64Decode(AAEC/w==)}}").as_deref(),
            Ok("c62c27924f4c967f5eddb1850c091d54c7a2ab58")
        );
        assert_eq!(
            run("{{urlEncode.base64Decode(AAEC/w==)}}").as_deref(),
            Ok("%00%01%02%FF")
        );
        assert_eq!(
            run("{{urlEncode(a b/é)}}").as_deref(),
            Ok("a%20b%2F%C3%A9"),
            "text as before"
        );
    }

    #[test]
    fn hmac_and_url_encoding() {
        // RFC 4231, test case 2.
        assert_eq!(
            run("{{hmacSha256(Jefe, what do ya want for nothing?)}}").as_deref(),
            Ok("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
        );
        // The data keeps its commas.
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(b"k").expect("key");
        mac.update(b"a,b");
        assert_eq!(run("{{hmacSha256(k, a,b)}}"), Ok(hex(&mac.finalize().into_bytes())));
        assert!(run("{{hmacSha256(only-a-key)}}").is_err());
        assert_eq!(run("{{urlEncode(a b&c=d/é)}}").as_deref(), Ok("a%20b%26c%3Dd%2F%C3%A9"));
        assert_eq!(run("{{urlEncode.value(token)}}").as_deref(), Ok("t-1"));
    }

    #[test]
    fn plain_braces_are_left_and_do_not_stop_the_rest() {
        assert_eq!(run("{{HOST}} {{value(token)}}").as_deref(), Ok("{{HOST}} t-1"));
        assert_eq!(run("{\"a\": {{}}}").as_deref(), Ok("{\"a\": {{}}}"));
    }

    #[test]
    fn a_failed_read_names_the_file() {
        assert_eq!(
            run("{{rf(b.txt)}}"),
            Err(TemplateError::ReadFile {
                file: "b.txt".into(),
                message: "no such file".into()
            })
        );
    }

    #[test]
    fn needs_lists_responses_and_the_file_picker() {
        let text = "{{get(api-1, a)}} {{g(api-1, b)}} {{b64.rf.of()}} {{get(api-3, c)}}";
        assert_eq!(
            needs(text),
            Needs {
                responses: vec!["api-1".into(), "api-3".into()],
                picks_file: true,
                prompts: Vec::new(),
                env: Vec::new(),
                op: Vec::new(),
            }
        );
    }

    #[test]
    fn env_reads_what_was_gathered_by_its_name() {
        assert_eq!(run("Bearer {{env(TOKEN)}}").as_deref(), Ok("Bearer t-env"));
        assert_eq!(run("{{md5.env(TOKEN)}}"), run("{{md5(t-env)}}"), "in a chain");
        assert_eq!(
            run("{{env(UNSET)}}"),
            Err(TemplateError::EnvUnset { name: "UNSET".into() })
        );
        assert!(
            matches!(run("{{env(OTHER)}}"), Err(TemplateError::Params { .. })),
            "not gathered"
        );
        assert!(matches!(run("{{env()}}"), Err(TemplateError::Params { .. })));
        let page = Inputs {
            env: NoEnv("a page has none").read(&["TOKEN".into()]),
            ..inputs()
        };
        assert_eq!(
            render("{{env(TOKEN)}}", &page, &Files),
            Err(TemplateError::EnvUnread {
                name: "TOKEN".into(),
                message: "a page has none".into()
            })
        );
        assert_eq!(
            needs("{{env(A)}} {{base64.env(B)}} {{env(A)}} {{env.value(C)}}").env,
            ["A", "B"]
        );
    }

    #[test]
    fn op_reads_valid_references_and_rejects_bad_prefixes_and_noop() {
        assert_eq!(
            run(r#"Bearer {{op("op://Vault/Item/token")}}"#).as_deref(),
            Ok("Bearer op-secret-99")
        );
        assert_eq!(
            run("{{md5.op('op://Vault/Item/token')}}"),
            run("{{md5(op-secret-99)}}"),
            "in a chain"
        );
        assert_eq!(
            run(r#"{{op("op://Vault/Item/missing")}}"#),
            Err(TemplateError::OpUnset {
                reference: "op://Vault/Item/missing".into()
            })
        );
        for bad in [
            "{{op()}}",
            r#"{{op("http://example.com")}}"#,
            r#"{{op("op://")}}"#,
            r#"{{op("op://   ")}}"#,
            r#"{{op("op://v/i/f", "extra")}}"#,
        ] {
            assert!(matches!(run(bad), Err(TemplateError::Params { .. })), "{bad}");
        }
        assert!(
            matches!(
                run(r#"{{op("op://Vault/Item/other")}}"#),
                Err(TemplateError::Params { .. })
            ),
            "not gathered"
        );
        let page = Inputs {
            op: NoOp("a page has none").read(&["op://Vault/Item/token".into()]),
            ..inputs()
        };
        assert_eq!(
            render(r#"{{op("op://Vault/Item/token")}}"#, &page, &Files),
            Err(TemplateError::OpUnread {
                reference: "op://Vault/Item/token".into(),
                message: "a page has none".into(),
            })
        );
        // Invalid ref fails validation even when NoOp is active.
        assert!(matches!(
            render(r#"{{op("not-op://x")}}"#, &page, &Files),
            Err(TemplateError::Params { .. })
        ));
        assert_eq!(
            needs(
                r#"{{op("op://V/A/1")}} {{b64.op('op://V/B/2')}} {{op("op://V/A/1")}} {{op("bad")}} {{op.value(X)}}"#
            )
            .op,
            ["op://V/A/1", "op://V/B/2"]
        );
    }

    #[test]
    fn a_prompt_is_answered_by_its_label() {
        assert_eq!(run("{{prompt(code)}}").as_deref(), Ok("123456"));
        assert_eq!(run("{{base64.prompt(code)}}").as_deref(), Ok("MTIzNDU2"));
        // Unanswered, as in a request's code: its start, or its label.
        assert_eq!(
            run("{{prompt(tenant, acme)}} {{prompt(tenant)}}").as_deref(),
            Ok("acme tenant")
        );
        assert!(matches!(run("{{prompt()}}"), Err(TemplateError::Params { .. })));
        assert!(matches!(run("{{prompt(a, b, c)}}"), Err(TemplateError::Params { .. })));
    }

    #[test]
    fn needs_asks_each_label_once_with_the_first_start_written() {
        let mut needs = needs("{{prompt(code, 1)}} {{prompt(tenant)}} {{base64.prompt(code, 2)}} {{prompt.value(x)}}");
        needs.add(super::needs("{{prompt(tenant, acme)}} {{prompt(region)}}"));
        assert_eq!(
            needs.prompts,
            [
                Prompt {
                    label: "code".into(),
                    start: Some("1".into())
                },
                Prompt {
                    label: "tenant".into(),
                    start: Some("acme".into())
                },
                Prompt {
                    label: "region".into(),
                    start: None
                },
            ]
        );
        let answers = Answers {
            file: None,
            prompts: HashMap::from([("tenant".to_string(), "x".to_string())]),
        };
        assert_eq!(answers.unanswered(&needs.prompts), ["code", "region"]);
    }

    #[test]
    fn has_dynamic_recognizes_random_and_time_functions() {
        assert!(!has_dynamic("plain text"));
        assert!(!has_dynamic("{{value(token)}} {{md5(abc)}}"));
        assert!(has_dynamic("{{uuid()}}"));
        assert!(has_dynamic("{{$uuid}}"));
        assert!(has_dynamic("{{$guid}}"));
        assert!(has_dynamic("{{$timestamp}}"));
        assert!(has_dynamic("{{$randomInt}}"));
        assert!(has_dynamic("{{base64.randomString(8)}}"));
        assert!(has_dynamic("{{random(1, 10)}}"));
        assert!(has_dynamic("{{now()}}"));
        assert!(has_dynamic("{{timestamp()}}"));
        assert!(has_dynamic("{{ts()}}"));
        assert!(has_dynamic("{{$randomEmail}}"));
        assert!(has_dynamic("{{$randomDatePast}}"));
        assert!(has_dynamic("{{cnName()}}"));
        assert!(has_dynamic("{{cnPhone()}}"));
        assert!(has_dynamic("{{cnIdCard()}}"));
    }

    #[test]
    fn bare_variables_and_dollar_builtins_resolve() {
        let mut inp = inputs();
        inp.custom
            .push(("SAMPLE_B64".into(), "{{b64.randomString(16)}}".into()));
        assert_eq!(render("Bearer {{token}}", &inp, &Files).as_deref(), Ok("Bearer t-1"));
        assert_eq!(
            render("{{UNKNOWN}} {{token}}", &inp, &Files).as_deref(),
            Ok("{{UNKNOWN}} t-1")
        );
        assert_eq!(render("{{$timestamp}}", &inp, &Files).as_deref(), Ok("1700000000"));
        assert_eq!(
            render("{{$isoTimestamp}}", &inp, &Files).as_deref(),
            Ok("2023-11-14T22:13:20Z")
        );
        assert_eq!(
            render("{{$guid}}", &inputs(), &Files),
            render("{{uuid()}}", &inputs(), &Files)
        );
        let rendered = render("sid={{SAMPLE_B64}}; Path=/", &inp, &Files).expect("render");
        assert!(rendered.starts_with("sid=") && rendered.ends_with("; Path=/"));
        assert!(!rendered.contains("{{SAMPLE_B64}}"));
    }

    #[test]
    fn known_dollar_vars_and_functions_match_evaluator() {
        for var in [
            "$guid",
            "$uuid",
            "$randomUUID",
            "$random.uuid",
            "$timestamp",
            "$isoTimestamp",
            "$randomInt",
            "$randomAlphaNumeric",
            "$randomString",
            "$randomEmail",
            "$randomFullName",
            "$randomLoremSlug",
        ] {
            assert!(is_known_dollar_var(var), "{var}");
        }
        assert!(!is_known_dollar_var("$unknown"));

        for func in [
            "uuid",
            "b64",
            "base64",
            "rf",
            "readFile",
            "rtf",
            "readTextFile",
            "g",
            "get",
            "env",
            "op",
            "prompt",
            "hmacSha256",
            "value",
            "ts",
            "timestamp",
            "now",
            "cnName",
            "cnPhone",
            "cnIdCard",
        ] {
            assert!(is_known_function(func), "{func}");
        }
        assert!(!is_known_function("faker"));
        assert!(!is_known_function("unknownFn"));
    }

    #[test]
    fn shared_call_answers_probe_and_render_with_builtin_priority() {
        let mut inp = inputs();
        inp.custom.push(("nested".into(), "{{innerFn(abc)}}".into()));
        let texts = ["{{b64.sign.value(nested)}}", "{{uuid()}}"];
        // Round 1 discovers innerFn("abc"), does not emit built-in uuid().
        assert_eq!(
            pending_shared_calls(&texts, &inp, &Files),
            vec![SharedTemplateCall {
                name: "innerFn".into(),
                args: vec!["abc".into()],
            }]
        );
        inp.shared.record(
            SharedTemplateCall {
                name: "innerFn".into(),
                args: vec!["abc".into()],
            },
            SharedTemplateOutcome::Value("payload".into()),
        );
        // Round 2 resolves value(nested) -> "payload" and discovers sign("payload").
        assert_eq!(
            pending_shared_calls(&texts, &inp, &Files),
            vec![SharedTemplateCall {
                name: "sign".into(),
                args: vec!["payload".into()],
            }]
        );
        inp.shared.record(
            SharedTemplateCall {
                name: "sign".into(),
                args: vec!["payload".into()],
            },
            SharedTemplateOutcome::Value("ok".into()),
        );
        // Even if shared also had "uuid", built-in uuid() wins over inputs.shared.
        inp.shared.record(
            SharedTemplateCall {
                name: "uuid".into(),
                args: vec!["".into()],
            },
            SharedTemplateOutcome::Value("shadowed".into()),
        );
        assert!(pending_shared_calls(&texts, &inp, &Files).is_empty());
        assert_eq!(
            render("{{b64.sign.value(nested)}}", &inp, &Files).as_deref(),
            Ok("b2s=")
        );
        assert_ne!(render("{{uuid()}}", &inp, &Files).as_deref(), Ok("shadowed"));
    }
}
