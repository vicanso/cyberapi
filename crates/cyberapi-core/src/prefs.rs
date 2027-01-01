//! What a reader keeps for themselves: the application settings (4.7) and,
//! per project, the state of its workspace (4.6). Never shared with a team.
//!
//! Both are documents: every field defaults, so a field added later reads
//! from a document written before it, and one that is gone is ignored.

use crate::collection::SortOrder;
use crate::model::{ContentType, HttpMethod, HttpRequest};
use crate::{CollectionId, ItemId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::RangeInclusive;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppPrefs {
    pub theme: ThemeMode,
    /// Motion preference: follow the system, reduce, or allow.
    pub motion: MotionPreference,
    /// Whether macOS desktop uses translucent blurred materials on title bar
    /// and sidebar (`true` by default; ignored on other platforms and web).
    #[serde(default = "default_true")]
    pub translucent_materials: bool,
    /// `None` follows the system language (F15.2).
    pub language: Option<String>,
    /// Text sizes and wrapping (F14.6, F14.7).
    pub text: TextPrefs,
    pub collection_sort: SortOrder,
    pub columns: ColumnWidths,
    pub window: WindowPrefs,
    /// Where the window last sat on each monitor, keyed by that monitor's
    /// stable id, and whether it was zoomed there. Desktop only; a page
    /// leaves this empty. The size here is the one before a zoom, never the
    /// frame that fills the monitor: a zoomed window opens zoomed and
    /// returns to it.
    pub monitors: BTreeMap<String, MonitorPlacement>,
    /// The monitor the window was on last. Empty when none was recorded.
    /// The next launch opens there while it is connected, else on another
    /// connected monitor in `monitors`, else as [`WindowPrefs`] says (see
    /// [`opening_monitor`]).
    pub last_monitor: String,
    pub timeouts: Timeouts,
    /// How a request goes out besides its timeouts (F14.8, F14.9).
    pub sending: SendPrefs,
    /// The project open when the app last left it, opened again at the
    /// next start (F1.1, F1.9); `None` was the project list.
    pub last_collection: Option<CollectionId>,
    /// The reader's groups of the project list: a project's group by its
    /// id. A project not here is in none.
    pub project_groups: BTreeMap<CollectionId, String>,
    /// The groups folded on the project list; `""` is the projects in none.
    pub folded_groups: Vec<String>,
    /// The desktop's update check. A page leaves it as it is.
    pub updates: UpdatePrefs,
    /// F6: the desktop's own backups. A page leaves it as it is.
    pub backups: BackupPrefs,
    /// G10: whether a browser administrator has seen the post-deployment self-check page.
    pub seen_self_check: bool,
}

fn default_true() -> bool {
    true
}

impl Default for AppPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeMode::default(),
            motion: MotionPreference::default(),
            translucent_materials: true,
            language: None,
            text: TextPrefs::default(),
            collection_sort: SortOrder::default(),
            columns: ColumnWidths::default(),
            window: WindowPrefs::default(),
            monitors: BTreeMap::new(),
            last_monitor: String::new(),
            timeouts: Timeouts::default(),
            sending: SendPrefs::default(),
            last_collection: None,
            project_groups: BTreeMap::new(),
            folded_groups: Vec::new(),
            updates: UpdatePrefs::default(),
            backups: BackupPrefs::default(),
            seen_self_check: false,
        }
    }
}

/// F6: whether the desktop backs its data up by itself, once a day
/// (`crate::backup::due`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BackupPrefs {
    pub auto: bool,
}

impl Default for BackupPrefs {
    fn default() -> Self {
        Self { auto: true }
    }
}

/// How the desktop looks for a newer release ([`crate::update`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UpdatePrefs {
    /// Look at start, at most once in [`UpdatePrefs::INTERVAL`].
    pub auto_check: bool,
    /// When it last looked, by itself or asked, in Unix seconds; 0 for
    /// never.
    pub last_check: i64,
    /// A version the reader asked not to be told of again. Asked to look,
    /// the app still says it is there.
    pub skipped: String,
}

impl UpdatePrefs {
    /// Two days between the automatic checks.
    pub const INTERVAL: i64 = 2 * 24 * 60 * 60;
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        Self {
            auto_check: true,
            last_check: 0,
            skipped: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeMode {
    /// Follows the system, and keeps following it (F14.1).
    #[default]
    System,
    Light,
    Dark,
}

/// How the interface handles motion and animations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MotionPreference {
    /// Follows the operating system or browser `prefers-reduced-motion` setting.
    #[default]
    System,
    /// Replaces spatial slides and springs with subtle cross-fades or static changes.
    Reduce,
    /// Enables full motion regardless of the system setting.
    Allow,
}

/// How text shows: sizes in pixels, `0` the default (F14.6), whether long
/// lines in the code editors wrap (F14.7), and the UI / editor font families (#97).
/// The open APIs' tab bar belongs here too: it shows unless a document says
/// otherwise.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TextPrefs {
    /// The interface's: the rem everything is measured in.
    pub ui_size: u32,
    /// The interface's font family (`""` follows the system UI font).
    /// Desktop only; a page ignores it and leaves the stored value untouched.
    pub ui_font: String,
    /// The code editors': a request's body and a response's.
    pub editor_size: u32,
    /// The code editors' font family (`""` means the built-in default,
    /// JetBrains Mono). Desktop only; a page ignores it and leaves the stored
    /// value untouched.
    pub editor_font: String,
    pub wrap: bool,
    /// The open APIs above the request and the response. Off, they stay
    /// open and the shortcuts still reach them; the bar is not drawn.
    /// Pins in the title bar are separate and always drawn.
    pub show_tabs: bool,
    /// Edit query parameters directly in the URL input (`?k1=v1&k2=v2`) and
    /// hide the standalone Query table editor (`false` by default).
    #[serde(default)]
    pub query_in_url: bool,
}

impl Default for TextPrefs {
    fn default() -> Self {
        Self {
            ui_size: 0,
            ui_font: String::new(),
            editor_size: 0,
            editor_font: String::new(),
            wrap: true,
            show_tabs: true,
            query_in_url: false,
        }
    }
}

impl TextPrefs {
    /// The kit's 16 px is a document's; a tool's panels read better
    /// denser, as Zed's do.
    pub const DEFAULT_UI: u32 = 14;
    /// The kit's code size.
    pub const DEFAULT_EDITOR: u32 = 13;
    /// The bundled monospace font family used when no custom font is chosen.
    pub const DEFAULT_EDITOR_FONT: &'static str = "JetBrains Mono";
    /// The sizes offered. The interface stops at 18: rows of a fixed height
    /// hold no larger text.
    pub const UI_SIZES: RangeInclusive<u32> = 12..=18;
    pub const EDITOR_SIZES: RangeInclusive<u32> = 11..=20;

    /// The interface's size to use: the setting, kept to the sizes offered,
    /// or the default.
    pub fn ui(&self) -> u32 {
        within(self.ui_size, Self::DEFAULT_UI, Self::UI_SIZES)
    }

    /// The interface's custom font family, or `None` to follow the system font.
    pub fn ui_font(&self) -> Option<&str> {
        let font = self.ui_font.trim();
        (!font.is_empty()).then_some(font)
    }

    /// The code editors' size to use, as [`Self::ui`].
    pub fn editor(&self) -> u32 {
        within(self.editor_size, Self::DEFAULT_EDITOR, Self::EDITOR_SIZES)
    }

    /// The code editors' font family to use, falling back to
    /// [`Self::DEFAULT_EDITOR_FONT`] when empty.
    pub fn editor_font(&self) -> &str {
        let font = self.editor_font.trim();
        if font.is_empty() {
            Self::DEFAULT_EDITOR_FONT
        } else {
            font
        }
    }
}

/// `value` within `sizes`; `0` is `default`.
fn within(value: u32, default: u32, sizes: RangeInclusive<u32>) -> u32 {
    if value == 0 {
        default
    } else {
        value.clamp(*sizes.start(), *sizes.end())
    }
}

/// How a request goes out besides its timeouts. The switches off is how the
/// old app sent, and what a document from before them reads as.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SendPrefs {
    /// A redirect is followed to where it points (F14.8); off, the
    /// redirect is the answer.
    pub follow_redirects: bool,
    /// HTTPS goes to a server whose certificate does not verify:
    /// self-signed, expired, or for another name (F14.9).
    pub accept_invalid_certs: bool,
    /// F14.10.
    pub http_version: HttpVersion,
    /// #60: on the desktop; a page's requests go from the bridge, which
    /// takes no proxy from them.
    pub proxy: crate::proxy::ProxyPrefs,
    /// C5: on the desktop, as the proxy.
    pub certificates: crate::certificates::CertificatePrefs,
    /// Custom host-to-IP mappings (desktop and CLI only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_mappings: Vec<crate::host_map::HostMapping>,
    /// D4: how many responses each API keeps; `0` is the default
    /// ([`crate::response::HISTORY_LIMIT`]). Read by [`Self::history_size`].
    pub history_size: u32,
    /// How many MiB of a text body the panel shows; `0` is the default
    /// ([`crate::response::DISPLAY_MIB`]). Read by [`Self::display_mib`].
    /// The wire view uses the same number. Hex and the JSON tree do not.
    pub display_mib: u32,
}

impl SendPrefs {
    /// D4: how many responses each API keeps: the setting, kept to
    /// [`crate::response::HISTORY_SIZES`], or the default.
    pub fn history_size(&self) -> usize {
        use crate::response::{HISTORY_LIMIT, HISTORY_SIZES};
        let sizes = *HISTORY_SIZES.start() as u32..=*HISTORY_SIZES.end() as u32;
        within(self.history_size, HISTORY_LIMIT as u32, sizes) as usize
    }

    /// How many MiB of a text body the panel shows: the setting, kept to
    /// [`crate::response::DISPLAY_SIZES`], or the default.
    pub fn display_mib(&self) -> u32 {
        use crate::response::{DISPLAY_MIB, DISPLAY_SIZES};
        within(self.display_mib, DISPLAY_MIB, DISPLAY_SIZES)
    }

    /// [`Self::display_mib`] as bytes. The panel clips a text body and the
    /// wire view here.
    pub fn display_limit(&self) -> usize {
        self.display_mib() as usize * 1024 * 1024
    }
}

/// What one API overrides of the settings' sending (#71): each it leaves
/// unset — a timeout at `0`, the rest at `None` — follows the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RequestSettings {
    #[serde(skip_serializing_if = "Timeouts::is_unset")]
    pub timeouts: Timeouts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_redirects: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accept_invalid_certs: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_version: Option<HttpVersion>,
}

impl RequestSettings {
    /// Nothing overridden.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The settings' `timeouts` with this API's in place of those it sets.
    pub fn timeouts_over(&self, settings: Timeouts) -> Timeouts {
        let pick = |own: u32, theirs: u32| if own > 0 { own } else { theirs };
        Timeouts {
            connect: pick(self.timeouts.connect, settings.connect),
            write: pick(self.timeouts.write, settings.write),
            read: pick(self.timeouts.read, settings.read),
        }
    }

    /// The settings' `sending` with this API's choices in place of those it
    /// makes.
    pub fn sending_over(&self, sending: &SendPrefs) -> SendPrefs {
        SendPrefs {
            follow_redirects: self.follow_redirects.unwrap_or(sending.follow_redirects),
            accept_invalid_certs: self.accept_invalid_certs.unwrap_or(sending.accept_invalid_certs),
            http_version: self.http_version.unwrap_or(sending.http_version),
            proxy: sending.proxy.clone(),
            certificates: sending.certificates.clone(),
            host_mappings: sending.host_mappings.clone(),
            history_size: sending.history_size,
            display_mib: sending.display_mib,
        }
    }
}

/// Which HTTP a request speaks (F14.10).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HttpVersion {
    /// HTTP/2 where the TLS handshake agrees on it, HTTP/1.1 otherwise and
    /// over plain HTTP: what browsers and curl do.
    #[default]
    Auto,
    /// HTTP/1.1 only, as the old app sent.
    Http1,
    /// HTTP/2 only: a server that does not agree to it over TLS fails the
    /// request, and plain HTTP starts in HTTP/2 straight away (h2c).
    Http2,
}

/// The workspace's columns (F14.5): the tree in pixels, then the request
/// editor's share of what is left; the response takes the rest. Also tracks
/// whether the tree sidebar is collapsed and whether the editor/response
/// split is vertical (top / bottom).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ColumnWidths {
    pub tree: f32,
    pub editor_ratio: f32,
    #[serde(default)]
    pub tree_collapsed: bool,
    #[serde(default)]
    pub vertical_split: bool,
}

impl Default for ColumnWidths {
    fn default() -> Self {
        Self {
            tree: 240.,
            editor_ratio: 0.5,
            tree_collapsed: false,
            vertical_split: false,
        }
    }
}

/// How the main window opens (F1.3). Desktop only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WindowPrefs {
    pub maximized: bool,
    /// The size when not maximized; `0` lets the app choose. Never below
    /// 720 × 600 (F14.2).
    pub width: u32,
    pub height: u32,
}

impl WindowPrefs {
    /// The size the app chooses.
    pub const DEFAULT_WIDTH: u32 = 1280;
    pub const DEFAULT_HEIGHT: u32 = 800;
    /// The smallest the window is made (F14.2).
    pub const MIN_WIDTH: u32 = 720;
    pub const MIN_HEIGHT: u32 = 600;
}

/// Position and content size of the window on one monitor, and whether it
/// was zoomed there. The origin is that monitor's top left, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MonitorPlacement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// Maximized, full screen or filling the monitor when the window last
    /// left it: it opens there maximized, and the frame above is the one
    /// it returns to. Not written while false, as before there was one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub zoomed: bool,
}

impl MonitorPlacement {
    /// Large enough to open. A zoom animation passes through smaller frames.
    pub fn usable(self) -> bool {
        self.width >= WindowPrefs::MIN_WIDTH && self.height >= WindowPrefs::MIN_HEIGHT
    }

    /// Says something about how the window opens: a frame to open at, or
    /// that it opens zoomed.
    pub fn kept(self) -> bool {
        self.usable() || self.zoomed
    }

    /// Moved, and shrunk when larger, into `area`: the monitor's visible
    /// part, in the same coordinates. Never below the smallest window. A
    /// monitor whose resolution or arrangement changed since still shows
    /// the whole window; an empty area changes nothing.
    pub fn fitted(self, area: MonitorPlacement) -> Self {
        if area.width == 0 || area.height == 0 {
            return self;
        }
        let width = self.width.min(area.width).max(WindowPrefs::MIN_WIDTH);
        let height = self.height.min(area.height).max(WindowPrefs::MIN_HEIGHT);
        let within = |at: i32, start: i32, room: u32, length: u32| {
            let last = i64::from(start) + i64::from(room) - i64::from(length);
            i64::from(at).min(last).max(i64::from(start)) as i32
        };
        Self {
            x: within(self.x, area.x, area.width, width),
            y: within(self.y, area.y, area.height, height),
            width,
            height,
            zoomed: self.zoomed,
        }
    }
}

/// The placement kept for `monitor`, when it says how to open there (see
/// [`MonitorPlacement::kept`]).
pub fn placement_for<'a>(
    monitors: &'a BTreeMap<String, MonitorPlacement>,
    monitor: &str,
) -> Option<&'a MonitorPlacement> {
    let placement = monitors.get(monitor)?;
    placement.kept().then_some(placement)
}

/// The monitor the window opens on, among those `connected` now (the one a
/// window opens on by default first), and the placement kept for it. The
/// monitor it was on last while that one is connected, with its placement
/// when one was kept (`None`: centered there); else the first connected
/// monitor that has one. `None` when neither: the default monitor, centered.
/// A zoomed placement opens maximized, over its frame when it has a usable
/// one and over the centered size when not.
pub fn opening_monitor<'a>(
    monitors: &BTreeMap<String, MonitorPlacement>,
    last: &str,
    connected: &[&'a str],
) -> Option<(&'a str, Option<MonitorPlacement>)> {
    if let Some(id) = connected.iter().find(|id| !last.is_empty() && **id == last) {
        return Some((id, placement_for(monitors, id).copied()));
    }
    connected
        .iter()
        .find_map(|id| Some((*id, Some(*placement_for(monitors, id)?))))
}

/// A double-click Fill sits a few pixels inside the monitor (the system's
/// margins for tiled windows). That frame is the monitor, a zoom, not a size
/// to restore. Only a few pixels: on a laptop's screen a window made large
/// by hand is well within a wider margin, and is a size to keep.
pub fn fills_monitor(width: u32, height: u32, monitor_width: u32, monitor_height: u32) -> bool {
    const MARGIN: u32 = 16;
    if monitor_width == 0 || monitor_height == 0 {
        return false;
    }
    width + MARGIN >= monitor_width
        && height + MARGIN >= monitor_height
        && width <= monitor_width.saturating_add(MARGIN)
        && height <= monitor_height.saturating_add(MARGIN)
}

/// What keeping a sample changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorRecord {
    pub monitors: BTreeMap<String, MonitorPlacement>,
    pub last_monitor: String,
}

/// `zoomed` marks the monitor the window is on as zoomed and leaves the
/// frame from before the zoom, to return to. A windowed sample replaces that
/// monitor's position and size, and the mark.
pub fn remember_monitor(
    monitors: &BTreeMap<String, MonitorPlacement>,
    last: &str,
    id: &str,
    placement: MonitorPlacement,
    zoomed: bool,
) -> Option<MonitorRecord> {
    if id.is_empty() {
        return None;
    }
    let next = if zoomed {
        MonitorPlacement {
            zoomed: true,
            ..monitors.get(id).copied().unwrap_or_default()
        }
    } else if placement.usable() {
        MonitorPlacement {
            zoomed: false,
            ..placement
        }
    } else {
        return None;
    };
    if last == id && monitors.get(id) == Some(&next) {
        return None;
    }
    let mut monitors = monitors.clone();
    monitors.insert(id.to_string(), next);
    Some(MonitorRecord {
        monitors,
        last_monitor: id.to_string(),
    })
}

/// Request timeouts in seconds; `0` is the default (F5.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Timeouts {
    pub connect: u32,
    pub write: u32,
    pub read: u32,
}

impl Timeouts {
    pub const DEFAULT_CONNECT: u32 = 10;
    pub const DEFAULT_WRITE: u32 = 120;
    pub const DEFAULT_READ: u32 = 300;

    /// None set: every one the default, or, an API's, the settings'.
    pub fn is_unset(&self) -> bool {
        *self == Self::default()
    }

    /// The timeouts to use: each setting above `0`, the default otherwise.
    pub fn effective(&self) -> Self {
        let pick = |value: u32, default: u32| if value > 0 { value } else { default };
        Self {
            connect: pick(self.connect, Self::DEFAULT_CONNECT),
            write: pick(self.write, Self::DEFAULT_WRITE),
            read: pick(self.read, Self::DEFAULT_READ),
        }
    }
}

/// F1: a request that is not in the project's tree. Its id is also one of
/// the open tabs. Closing that tab drops it; saving it into a folder makes
/// it an API and drops this.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scratch {
    pub id: ItemId,
    pub name: String,
    pub request: HttpRequest,
}

/// B10: the periodic source sync / poll intervals offered in the UI, in minutes.
pub const SOURCE_SYNC_INTERVALS: [u32; 4] = [5, 15, 30, 60];

/// B10: the default periodic source sync / poll interval, in minutes.
pub const DEFAULT_SOURCE_SYNC_MINUTES: u32 = 15;

/// Clamps `minutes` to one of [`SOURCE_SYNC_INTERVALS`], falling back to
/// [`DEFAULT_SOURCE_SYNC_MINUTES`].
pub fn clamp_source_sync_minutes(minutes: u32) -> u32 {
    if SOURCE_SYNC_INTERVALS.contains(&minutes) {
        minutes
    } else {
        DEFAULT_SOURCE_SYNC_MINUTES
    }
}

/// One reader's state of one project's workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkspacePrefs {
    /// Open folders (F3.3).
    pub expanded: Vec<ItemId>,
    /// The API last selected, restored on the next visit (F3.8). Kept per
    /// project; the old app kept one for all of them (#20).
    pub selected: Option<ItemId>,
    /// F1: the APIs open as tabs, in their order. The one in the editor
    /// is the selection, or a pin opened over it. A scratch request's id
    /// is here too, and also in [`WorkspacePrefs::scratches`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<ItemId>,
    /// F1: per-API usage scores for Stable Top-5 Frecency tab ordering.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tab_usage: BTreeMap<ItemId, crate::tab_order::TabUsage>,
    /// F1: requests that are not in the tree. The reader's own — not project
    /// content, so they are not synced — and still here after a restart.
    /// Closing the tab drops the request.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scratches: Vec<Scratch>,
    /// Pinned APIs, in pin order (M12). The application keeps the list on
    /// the machine and writes this empty; the field stays so a document
    /// from before that still parses, and is copied across once.
    pub pinned: Vec<ItemId>,
    /// The request editor's tab per API when it is not the default (F4.12).
    pub tabs: BTreeMap<ItemId, String>,
    /// The JSONPath each API's JSON responses are narrowed by (#63).
    pub filters: BTreeMap<ItemId, String>,
    /// The named environment the reader sends in (#61); none is the
    /// variables every environment shares, alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<crate::EnvironmentId>,
    /// B10: exact `http(s)` source URLs this reader opted in to poll
    /// periodically (read-only) for live field-description matching and
    /// upstream update notices. Kept per reader (not synced in the project)
    /// and matched by exact URL so an address changed by another editor is
    /// never fetched without opting in again (Q-1).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub auto_fetch_sources: Vec<String>,
    /// B10: exact `http(s)` source URLs this reader opted in to auto-sync
    /// periodically into the project on this device, mapped to their sync
    /// interval in minutes (`5`, `15`, `30`, or `60`; default `15`). Kept per
    /// reader (not synced in the project) and matched by exact URL so an
    /// address changed by another editor is never fetched or merged without
    /// opting in again (Q-1).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub auto_sync_sources: BTreeMap<String, u32>,
    /// R19: when true, requests in this project use this project's own cookie
    /// jar instead of the shared jar across projects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub isolated_cookies: bool,
}

/// The request editor's tabs (F4.12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RequestTab {
    Body,
    Query,
    Headers,
    /// How it signs in (F4.12 / #66).
    Auth,
    /// Pre-request / post-response JavaScript (A5).
    Scripts,
    /// What its answers are checked against (A1).
    Assertions,
    /// The API's own sending settings (#71).
    Settings,
    /// What it is for, and its examples (F3).
    Docs,
    /// Per-API comments and `@username` mentions on synced server projects (#11).
    Comments,
}

impl RequestTab {
    /// In the editor's order, the first shown first: Body first for body-heavy
    /// methods and GraphQL, Query before Body on non-GraphQL GET (#110), and
    /// gRPC with message/metadata and no query.
    pub fn for_request(request: &HttpRequest) -> &'static [Self] {
        if request.method == HttpMethod::Grpc {
            &[
                Self::Body,
                Self::Headers,
                Self::Auth,
                Self::Scripts,
                Self::Assertions,
                Self::Settings,
                Self::Docs,
                Self::Comments,
            ]
        } else if request.method == HttpMethod::Get && request.content_type != ContentType::GraphQl {
            &[
                Self::Query,
                Self::Body,
                Self::Headers,
                Self::Auth,
                Self::Scripts,
                Self::Assertions,
                Self::Settings,
                Self::Docs,
                Self::Comments,
            ]
        } else if request.has_body_tab() {
            &[
                Self::Body,
                Self::Query,
                Self::Headers,
                Self::Auth,
                Self::Scripts,
                Self::Assertions,
                Self::Settings,
                Self::Docs,
                Self::Comments,
            ]
        } else {
            &[
                Self::Query,
                Self::Headers,
                Self::Auth,
                Self::Scripts,
                Self::Assertions,
                Self::Settings,
                Self::Docs,
                Self::Comments,
            ]
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Body => "body",
            Self::Query => "query",
            Self::Headers => "header",
            Self::Auth => "auth",
            Self::Scripts => "scripts",
            Self::Assertions => "assertions",
            Self::Settings => "settings",
            Self::Docs => "docs",
            Self::Comments => "comments",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "body" => Some(Self::Body),
            "query" => Some(Self::Query),
            "header" => Some(Self::Headers),
            "auth" => Some(Self::Auth),
            "scripts" => Some(Self::Scripts),
            "assertions" => Some(Self::Assertions),
            "settings" => Some(Self::Settings),
            "docs" => Some(Self::Docs),
            "comments" => Some(Self::Comments),
            _ => None,
        }
    }
}

impl WorkspacePrefs {
    /// The tab `api` shows: the one kept, if its request has it, or the
    /// default. `body`: the request has a Body tab.
    pub fn tab(&self, api: &ItemId, request: &HttpRequest) -> RequestTab {
        let tabs = RequestTab::for_request(request);
        self.tabs
            .get(api)
            .and_then(|tab| RequestTab::parse(tab))
            .filter(|tab| tabs.contains(tab))
            .unwrap_or(tabs[0])
    }

    /// The response filter of `api`; empty for none.
    pub fn filter(&self, api: &ItemId) -> &str {
        self.filters.get(api).map(String::as_str).unwrap_or_default()
    }

    /// Keeps `filter` for `api`; a blank one is kept as nothing. Whether it
    /// changed.
    pub fn set_filter(&mut self, api: &ItemId, filter: &str) -> bool {
        let filter = filter.trim();
        if filter == self.filter(api) {
            return false;
        }
        if filter.is_empty() {
            self.filters.remove(api);
        } else {
            self.filters.insert(api.clone(), filter.to_string());
        }
        true
    }

    /// Keeps `tab` for `api`; the request's first is kept as nothing.
    pub fn set_tab(&mut self, api: &ItemId, request: &HttpRequest, tab: RequestTab) {
        if tab == RequestTab::for_request(request)[0] {
            self.tabs.remove(api);
        } else {
            self.tabs.insert(api.clone(), tab.as_str().to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #71: an API's settings stand in for the settings' where it sets one.
    #[test]
    fn an_apis_settings_stand_in_for_the_settings_it_sets() {
        let settings = Timeouts {
            connect: 5,
            write: 0,
            read: 60,
        };
        let own = RequestSettings {
            timeouts: Timeouts {
                connect: 0,
                write: 30,
                read: 600,
            },
            follow_redirects: Some(true),
            http_version: Some(HttpVersion::Http1),
            ..Default::default()
        };
        assert_eq!(
            own.timeouts_over(settings),
            Timeouts {
                connect: 5,
                write: 30,
                read: 600
            }
        );
        let sending = SendPrefs {
            follow_redirects: false,
            accept_invalid_certs: true,
            http_version: HttpVersion::Auto,
            host_mappings: vec![crate::host_map::HostMapping {
                enabled: true,
                host: "api.example.com".into(),
                port: Some(443),
                address: "127.0.0.1".into(),
                description: "staging".into(),
            }],
            ..Default::default()
        };
        let over = own.sending_over(&sending);
        assert!(over.follow_redirects);
        assert!(over.accept_invalid_certs, "not set here: the settings'");
        assert_eq!(over.http_version, HttpVersion::Http1);
        assert_eq!(over.host_mappings, sending.host_mappings);
        assert_eq!(RequestSettings::default().sending_over(&sending), sending);
        assert_eq!(RequestSettings::default().timeouts_over(settings), settings);

        let serialized = serde_json::to_string(&sending).expect("serialize");
        assert!(serialized.contains("hostMappings"), "{serialized}");
        let round_tripped: SendPrefs = serde_json::from_str(&serialized).expect("deserialize");
        assert_eq!(round_tripped.host_mappings, sending.host_mappings);
        assert!(
            !serde_json::to_string(&SendPrefs::default())
                .expect("empty")
                .contains("hostMappings")
        );
    }

    /// The panel shows 1 MiB of a text body unless the settings say 2, and
    /// never more than history keeps.
    #[test]
    fn the_shown_body_stays_between_one_and_two_mib() {
        use crate::response::{DISPLAY_LIMIT, DISPLAY_SIZES, HISTORY_BODY_LIMIT};
        assert_eq!(
            *DISPLAY_SIZES.end() as usize * 1024 * 1024,
            HISTORY_BODY_LIMIT,
            "the panel never shows more of a text body than history keeps"
        );
        let mut sending = SendPrefs::default();
        assert_eq!(sending.display_mib(), 1);
        assert_eq!(sending.display_limit(), DISPLAY_LIMIT);
        sending.display_mib = 2;
        assert_eq!(sending.display_mib(), 2);
        assert_eq!(sending.display_limit(), HISTORY_BODY_LIMIT);
        sending.display_mib = 9;
        assert_eq!(sending.display_mib(), 2);
        assert_eq!(sending.display_limit(), HISTORY_BODY_LIMIT);
        sending.display_mib = 0;
        assert_eq!(sending.display_limit(), DISPLAY_LIMIT);
        let stored: SendPrefs = serde_json::from_str(r#"{"displayMib":2}"#).expect("json");
        assert_eq!(stored.display_limit(), HISTORY_BODY_LIMIT);
        let missing: SendPrefs = serde_json::from_str("{}").expect("defaults");
        assert_eq!(missing.display_limit(), DISPLAY_LIMIT);
    }

    #[test]
    fn an_api_without_settings_of_its_own_writes_none() {
        let plain = crate::model::HttpRequest::default();
        assert!(!plain.to_json().contains("settings"));
        let own = crate::model::HttpRequest {
            settings: RequestSettings {
                accept_invalid_certs: Some(false),
                ..Default::default()
            },
            ..Default::default()
        };
        let json = own.to_json();
        assert!(json.contains(r#""settings":{"acceptInvalidCerts":false}"#), "{json}");
        assert_eq!(crate::model::HttpRequest::from_json_lenient(&json), own);
    }

    #[test]
    fn an_empty_document_is_the_defaults() {
        let prefs: AppPrefs = serde_json::from_str("{}").expect("defaults");
        assert_eq!(prefs, AppPrefs::default());
        assert_eq!(prefs.columns.tree, 240., "the tree starts at 240 px");
        assert!(prefs.text.wrap, "long lines wrap, as they did before the setting");
        assert!(prefs.text.show_tabs, "the tab bar shows, as it did before the setting");
        let hidden: AppPrefs = serde_json::from_str(r#"{"text":{"showTabs":false}}"#).expect("parses");
        assert!(!hidden.text.show_tabs);
        assert!(hidden.text.wrap, "turning the bar off leaves wrapping as it was");
        assert_eq!(
            prefs.sending,
            SendPrefs::default(),
            "redirects stay answers, certificates are checked"
        );
        let text: TextPrefs = serde_json::from_str(r#"{"uiSize":16}"#).expect("defaults");
        assert_eq!(
            text,
            TextPrefs {
                ui_size: 16,
                ..TextPrefs::default()
            }
        );
        assert_eq!(text.ui_font, "");
        assert_eq!(text.ui_font(), None);
        assert_eq!(
            TextPrefs {
                ui_font: "   ".into(),
                ..TextPrefs::default()
            }
            .ui_font(),
            None
        );
        assert_eq!(text.editor_font, "");
        assert_eq!(text.editor_font(), TextPrefs::DEFAULT_EDITOR_FONT);
        assert_eq!(
            TextPrefs {
                editor_font: "   ".into(),
                ..TextPrefs::default()
            }
            .editor_font(),
            TextPrefs::DEFAULT_EDITOR_FONT
        );
        let custom = TextPrefs {
            ui_font: " Inter ".into(),
            editor_font: " Fira Code ".into(),
            ..TextPrefs::default()
        };
        assert_eq!(custom.ui_font(), Some("Inter"));
        assert_eq!(custom.editor_font(), "Fira Code");
        let serialized = serde_json::to_string(&custom).expect("json");
        assert!(serialized.contains(r#""uiFont":" Inter ""#), "{serialized}");
        assert!(serialized.contains(r#""editorFont":" Fira Code ""#), "{serialized}");
        let round_tripped: TextPrefs = serde_json::from_str(&serialized).expect("back");
        assert_eq!(round_tripped, custom);
        let workspace: WorkspacePrefs = serde_json::from_str(r#"{"pinned":["a"],"gone":1}"#).expect("defaults");
        assert_eq!(workspace.pinned, vec![ItemId::from("a")]);
        assert!(
            workspace.scratches.is_empty(),
            "a document from before scratches has none"
        );
        let scratch = Scratch {
            id: ItemId::from("scratch-1-0"),
            name: "Scratch".into(),
            request: HttpRequest {
                uri: "http://x".into(),
                ..Default::default()
            },
        };
        let written = WorkspacePrefs {
            scratches: vec![scratch.clone()],
            ..Default::default()
        };
        let back: WorkspacePrefs = serde_json::from_str(&serde_json::to_string(&written).expect("json")).expect("back");
        assert_eq!(back.scratches, vec![scratch]);
    }

    #[test]
    fn tabs_default_by_method_and_keep_only_the_others() {
        let api = ItemId::from("a");
        let request = |method| HttpRequest {
            method,
            ..Default::default()
        };
        let (get, post, head, grpc) = (
            request(HttpMethod::Get),
            request(HttpMethod::Post),
            request(HttpMethod::Head),
            request(HttpMethod::Grpc),
        );
        let mut prefs = WorkspacePrefs::default();
        assert_eq!(prefs.tab(&api, &get), RequestTab::Query);
        assert_eq!(prefs.tab(&api, &post), RequestTab::Body);
        assert_eq!(prefs.tab(&api, &head), RequestTab::Query);
        prefs.set_tab(&api, &post, RequestTab::Headers);
        assert_eq!(prefs.tabs.get(&api).map(String::as_str), Some("header"));
        assert_eq!(prefs.tab(&api, &post), RequestTab::Headers);
        prefs.set_tab(&api, &post, RequestTab::Body);
        assert!(prefs.tabs.is_empty(), "the default is kept as nothing");
        // GET has a Body tab after Query, so a kept Body tab stays Body on GET
        // and falls back to Query on a method without one (e.g. HEAD).
        prefs.tabs.insert(api.clone(), "body".into());
        assert_eq!(prefs.tab(&api, &get), RequestTab::Body);
        assert_eq!(prefs.tab(&api, &head), RequestTab::Query);
        // A gRPC call has no query.
        prefs.tabs.insert(api.clone(), "query".into());
        assert_eq!(prefs.tab(&api, &grpc), RequestTab::Body);
        assert_eq!(
            RequestTab::for_request(&grpc),
            [
                RequestTab::Body,
                RequestTab::Headers,
                RequestTab::Auth,
                RequestTab::Scripts,
                RequestTab::Assertions,
                RequestTab::Settings,
                RequestTab::Docs,
                RequestTab::Comments
            ]
        );
        // An API's own settings (#71) are kept as the tab it was on, and its
        // assertions (A1).
        prefs.set_tab(&api, &post, RequestTab::Settings);
        assert_eq!(prefs.tab(&api, &post), RequestTab::Settings);
        prefs.set_tab(&api, &get, RequestTab::Assertions);
        assert_eq!(prefs.tabs.get(&api).map(String::as_str), Some("assertions"));
        assert_eq!(prefs.tab(&api, &get), RequestTab::Assertions);
    }

    /// A frame on a monitor, not zoomed.
    fn frame(x: i32, y: i32, width: u32, height: u32) -> MonitorPlacement {
        MonitorPlacement {
            x,
            y,
            width,
            height,
            zoomed: false,
        }
    }

    #[test]
    fn a_zoom_is_remembered_over_the_size_from_before_it() {
        let placed = frame(40, 24, 1100, 720);
        let mut monitors = BTreeMap::new();
        monitors.insert("a".into(), placed);

        let zoomed = remember_monitor(&monitors, "a", "a", MonitorPlacement::default(), true).expect("zoom");
        assert_eq!(
            zoomed.monitors.get("a"),
            Some(&MonitorPlacement { zoomed: true, ..placed }),
            "the frame from before the zoom is kept under the mark"
        );
        assert_eq!(
            remember_monitor(&zoomed.monitors, "a", "a", MonitorPlacement::default(), true),
            None,
            "zooming again writes nothing"
        );
        let unzoomed = remember_monitor(&zoomed.monitors, "a", "a", placed, false).expect("back to a window");
        assert_eq!(unzoomed.monitors.get("a"), Some(&placed));

        let elsewhere =
            remember_monitor(&monitors, "a", "b", MonitorPlacement::default(), true).expect("other monitor");
        assert_eq!(elsewhere.last_monitor, "b");
        assert_eq!(elsewhere.monitors.get("a"), Some(&placed));
        assert_eq!(
            elsewhere.monitors.get("b"),
            Some(&MonitorPlacement {
                zoomed: true,
                ..MonitorPlacement::default()
            }),
            "zoomed on a monitor it has no frame for yet"
        );
        assert!(
            placement_for(&elsewhere.monitors, "b").is_some(),
            "a zoom alone says how to open"
        );

        let next = frame(80, 10, 1000, 700);
        let recorded = remember_monitor(&monitors, "a", "a", next, false).expect("resize");
        assert_eq!(recorded.monitors.get("a"), Some(&next));
        assert_eq!(remember_monitor(&recorded.monitors, "a", "a", next, false), None);
        let sampled = remember_monitor(&monitors, "a", "a", MonitorPlacement { zoomed: true, ..next }, false)
            .expect("a windowed sample");
        assert_eq!(sampled.monitors.get("a"), Some(&next), "a window is not zoomed");
        assert_eq!(
            remember_monitor(&monitors, "a", "a", frame(40, 24, 700, 700), false),
            None,
            "below the minimum is not a size"
        );
        assert!(
            remember_monitor(&monitors, "a", "a", frame(40, 24, 720, 600), false).is_some(),
            "720 x 600 meets the minimum window size"
        );
        assert_eq!(remember_monitor(&monitors, "a", "", next, false), None);
        assert_eq!(placement_for(&monitors, "missing"), None);
        assert_eq!(placement_for(&recorded.monitors, "a").copied(), Some(next));
    }

    #[test]
    fn a_placement_kept_before_the_zoom_mark_reads_as_it_was() {
        let written = r#"{"x":153,"y":108,"width":1281,"height":801}"#;
        let old: MonitorPlacement = serde_json::from_str(written).expect("parses");
        assert_eq!(old, frame(153, 108, 1281, 801));
        assert_eq!(
            serde_json::to_string(&old).expect("writes"),
            written,
            "no mark while not zoomed"
        );
        let zoomed = MonitorPlacement { zoomed: true, ..old };
        let again: MonitorPlacement =
            serde_json::from_str(&serde_json::to_string(&zoomed).expect("writes")).expect("parses");
        assert_eq!(again, zoomed);
    }

    #[test]
    fn the_window_opens_on_a_connected_monitor_it_was_placed_on() {
        let on = |x| frame(x, 40, 1100, 720);
        let zoomed_only = MonitorPlacement {
            zoomed: true,
            ..MonitorPlacement::default()
        };
        let mut monitors = BTreeMap::new();
        monitors.insert("a".to_string(), on(10));
        monitors.insert("b".to_string(), on(20));
        monitors.insert("small".to_string(), MonitorPlacement { width: 400, ..on(30) });
        monitors.insert("z".to_string(), zoomed_only);

        assert_eq!(
            opening_monitor(&monitors, "b", &["a", "b"]),
            Some(("b", Some(on(20)))),
            "the last monitor while it is connected"
        );
        assert_eq!(
            opening_monitor(&monitors, "b", &["c", "a"]),
            Some(("a", Some(on(10)))),
            "the last one is gone: a connected one with a position"
        );
        assert_eq!(
            opening_monitor(&monitors, "c", &["c", "a"]),
            Some(("c", None)),
            "the last one, without a position, is centered on"
        );
        assert_eq!(
            opening_monitor(&monitors, "z", &["a", "z"]),
            Some(("z", Some(zoomed_only))),
            "zoomed there with no frame: maximized over the centered size"
        );
        assert_eq!(opening_monitor(&monitors, "gone", &["small", "c"]), None);
        assert_eq!(
            opening_monitor(&monitors, "", &["", "c"]),
            None,
            "no monitor was recorded"
        );
    }

    #[test]
    fn a_placement_is_kept_inside_the_monitor() {
        let area = frame(75, 30, 1845, 1050);
        let placed = frame(300, 120, 1100, 720);
        assert_eq!(placed.fitted(area), placed, "already inside");
        assert_eq!(placed.fitted(MonitorPlacement::default()), placed, "no area known");

        let past_the_edge = MonitorPlacement {
            x: 1500,
            y: 900,
            ..placed
        };
        assert_eq!(
            past_the_edge.fitted(area),
            MonitorPlacement {
                x: 75 + 1845 - 1100,
                y: 30 + 1050 - 720,
                ..placed
            }
        );
        let above = MonitorPlacement { x: -40, y: 0, ..placed };
        assert_eq!(above.fitted(area), MonitorPlacement { x: 75, y: 30, ..placed });
        let zoomed = MonitorPlacement {
            zoomed: true,
            ..past_the_edge
        };
        assert!(zoomed.fitted(area).zoomed, "fitting keeps the mark");

        let larger = frame(0, 0, 2400, 1400);
        assert_eq!(larger.fitted(area), area, "shrunk to the visible part");
        let tiny = frame(100, 100, 640, 500);
        assert_eq!(
            placed.fitted(tiny),
            frame(100, 100, WindowPrefs::MIN_WIDTH, WindowPrefs::MIN_HEIGHT),
            "never below the smallest window"
        );
    }

    #[test]
    fn a_frame_that_fills_the_monitor_is_not_a_window_size() {
        // A laptop's visible area, below the menu bar and beside the Dock.
        assert!(fills_monitor(1441, 949, 1441, 949), "the monitor itself");
        assert!(
            fills_monitor(1425, 933, 1441, 949),
            "a Fill, inside the system's margins"
        );
        assert!(!fills_monitor(1380, 890, 1441, 949), "a window made large by hand");
        assert!(!fills_monitor(1100, 720, 1441, 949));
        assert!(!fills_monitor(1441, 949, 0, 0));
    }

    /// A document written before the update check looks for updates.
    #[test]
    fn the_update_check_is_on_unless_turned_off() {
        let old: AppPrefs = serde_json::from_str("{}").expect("parses");
        assert!(old.updates.auto_check);
        let empty: AppPrefs = serde_json::from_str(r#"{"updates":{}}"#).expect("parses");
        assert_eq!(empty.updates, UpdatePrefs::default());
        let off: AppPrefs =
            serde_json::from_str(r#"{"updates":{"autoCheck":false,"skipped":"0.3.0"}}"#).expect("parses");
        assert!(!off.updates.auto_check);
        assert_eq!(off.updates.skipped, "0.3.0");
    }

    #[test]
    fn text_sizes_default_and_stay_within_those_offered() {
        let text = TextPrefs::default();
        assert_eq!((text.ui(), text.editor()), (14, 13));
        let chosen = TextPrefs {
            ui_size: 16,
            editor_size: 20,
            wrap: false,
            show_tabs: true,
            ..Default::default()
        };
        assert_eq!((chosen.ui(), chosen.editor()), (16, 20));
        // A document edited by hand cannot make the window unreadable.
        let odd = TextPrefs {
            ui_size: 3,
            editor_size: 90,
            wrap: true,
            show_tabs: true,
            ..Default::default()
        };
        assert_eq!((odd.ui(), odd.editor()), (12, 20));
        assert!(TextPrefs::UI_SIZES.contains(&TextPrefs::DEFAULT_UI));
        assert!(TextPrefs::EDITOR_SIZES.contains(&TextPrefs::DEFAULT_EDITOR));
        let inside = TextPrefs {
            ui_size: 17,
            editor_size: 19,
            wrap: true,
            show_tabs: true,
            ..Default::default()
        };
        assert_eq!((inside.ui(), inside.editor()), (17, 19), "any size in the range");
    }

    #[test]
    fn test_text_prefs_query_in_url_defaults_false() {
        let default_text = TextPrefs::default();
        assert!(!default_text.query_in_url);

        let old_doc: AppPrefs = serde_json::from_str("{}").expect("parses");
        assert!(!old_doc.text.query_in_url);

        let enabled = AppPrefs {
            text: TextPrefs {
                query_in_url: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let json = serde_json::to_string(&enabled).expect("serialize");
        assert!(json.contains("\"queryInUrl\":true"), "{json}");
        let roundtrip: AppPrefs = serde_json::from_str(&json).expect("deserialize");
        assert!(roundtrip.text.query_in_url);
    }

    #[test]
    fn zero_timeouts_are_the_defaults() {
        let timeouts = Timeouts {
            connect: 0,
            write: 5,
            read: 0,
        };
        assert_eq!(
            timeouts.effective(),
            Timeouts {
                connect: 10,
                write: 5,
                read: 300
            }
        );
    }

    #[test]
    fn source_sync_intervals_clamp_and_round_trip() {
        for mins in SOURCE_SYNC_INTERVALS {
            assert_eq!(clamp_source_sync_minutes(mins), mins);
        }
        assert_eq!(clamp_source_sync_minutes(0), DEFAULT_SOURCE_SYNC_MINUTES);
        assert_eq!(clamp_source_sync_minutes(7), DEFAULT_SOURCE_SYNC_MINUTES);
        assert_eq!(clamp_source_sync_minutes(999), DEFAULT_SOURCE_SYNC_MINUTES);

        let prefs = WorkspacePrefs {
            auto_sync_sources: [("https://api.example.com/openapi.json".into(), 30)]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let json = serde_json::to_string(&prefs).expect("serialize");
        assert!(json.contains("autoSyncSources"), "{json}");
        assert!(!json.contains("isolatedCookies"), "{json}");
        let back: WorkspacePrefs = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, prefs);

        let isolated = WorkspacePrefs {
            isolated_cookies: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&isolated).expect("serialize");
        assert!(json.contains("\"isolatedCookies\":true"), "{json}");
        let back: WorkspacePrefs = serde_json::from_str(&json).expect("deserialize");
        assert!(back.isolated_cookies);
    }

    #[test]
    fn motion_and_translucent_materials_default_and_round_trip() {
        let legacy: AppPrefs = serde_json::from_str("{}").expect("parses legacy prefs");
        assert_eq!(legacy.motion, MotionPreference::System);
        assert!(legacy.translucent_materials);

        let custom = AppPrefs {
            motion: MotionPreference::Reduce,
            translucent_materials: false,
            ..AppPrefs::default()
        };
        let json = serde_json::to_string(&custom).expect("serialize");
        assert!(json.contains("\"motion\":\"reduce\""), "{json}");
        assert!(json.contains("\"translucentMaterials\":false"), "{json}");
        let roundtrip: AppPrefs = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(roundtrip.motion, MotionPreference::Reduce);
        assert!(!roundtrip.translucent_materials);
    }

    #[test]
    fn column_widths_layout_flags_default_false_and_round_trip() {
        assert_eq!(WindowPrefs::MIN_WIDTH, 720);
        let legacy: ColumnWidths = serde_json::from_str(r#"{"tree":260,"editorRatio":0.6}"#).expect("legacy");
        assert_eq!(legacy.tree, 260.);
        assert_eq!(legacy.editor_ratio, 0.6);
        assert!(!legacy.tree_collapsed);
        assert!(!legacy.vertical_split);

        let custom = ColumnWidths {
            tree: 280.,
            editor_ratio: 0.45,
            tree_collapsed: true,
            vertical_split: true,
        };
        let json = serde_json::to_string(&custom).expect("serialize");
        assert!(json.contains(r#""treeCollapsed":true"#), "{json}");
        assert!(json.contains(r#""verticalSplit":true"#), "{json}");
        let back: ColumnWidths = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, custom);
    }
}
