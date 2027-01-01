//! The application's settings (M14), laid out as zedis lays out its own:
//! the sections down the left, the chosen one's settings on the right, each
//! a row of what it is and what it does, with its control on the right. A
//! window of its own on the desktop; a dialog over the page in the browser,
//! which has one canvas a tab.

mod appearance;
mod certificates;
mod data;
pub(super) mod host_mappings;
mod requests;
#[cfg(not(target_family = "wasm"))]
mod window;

#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
pub use window::is_settings_window;

use self::appearance::FontChoices;
use self::data::Clearing;
use crate::states::{AppStore, UpdateEvent};
use crate::this_build;
use crate::views::ai_section::AiSection;
use crate::views::fixed_rem::fixed_rem;
use crate::views::server_section::ServerSection;
use gpui_kit::base::InteractiveElementExt as _;
#[cfg(any(test, target_family = "wasm"))]
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::InputState;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::select::{SelectEvent, SelectItem, SelectState};
use gpui_kit::component::{ActiveTheme as _, IndexPath, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, point, px, rems,
};
use rust_i18n::t;
use std::time::Duration;

/// How long typing in a number field waits before it counts.
const COMMIT_DELAY: Duration = Duration::from_millis(600);

/// Opens the settings in a window of their own, or brings that window
/// forward when it is open. `window` is the main one, which the Window
/// section sizes.
#[cfg(not(target_family = "wasm"))]
pub fn open_settings(window: &mut Window, cx: &mut App) {
    let main = window.window_handle();
    window::open(cx, move |window, cx| {
        cx.new(|cx| SettingsView::new(Some(main), window, cx))
    });
}

/// The page is one canvas, so a dialog over it, with a body tall enough to
/// scroll in: the page's height less the dialog's title and margins, up to
/// what the desktop's window shows.
#[cfg(target_family = "wasm")]
pub fn open_settings(window: &mut Window, cx: &mut App) {
    // One at a time: a second copy would stack on the first.
    if window.has_active_dialog(cx) {
        return;
    }
    let view = cx.new(|cx| SettingsView::new(None, window, cx));
    // Sized by the text as it was when opened: measured afresh, a dialog
    // centred on the page widened on both sides with each step of the text
    // size, and the step button ran from under the pointer.
    let rem = cx.theme().font_size;
    window.open_dialog(cx, move |dialog, window, cx| {
        let viewport = window.viewport_size();
        let height = (viewport.height - px(160.)).min(rem * 40.).max(px(280.));
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("settings.title").to_string())
            // Within a narrow page, at the largest text too.
            .w((rem * 54.).min(viewport.width - px(32.)).max(px(480.)))
            .child(div().w_full().h(height).child(view.clone()))
            // Enter is a field's own: it sets a number; it does not close
            // the settings.
            .on_ok(|_, _, _| false)
    });
}

/// The groups the settings are in, in the order the list shows them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Section {
    #[default]
    Appearance,
    Editor,
    Requests,
    Window,
    Server,
    Ai,
    Data,
    About,
}

impl Section {
    fn title(self) -> String {
        match self {
            Self::Appearance => t!("settings.section_appearance"),
            Self::Editor => t!("settings.section_editor"),
            Self::Requests => t!("settings.section_requests"),
            Self::Window => t!("settings.section_window"),
            Self::Server => t!("server.title"),
            Self::Ai => t!("settings.section_ai"),
            Self::Data => t!("settings.section_data"),
            Self::About => t!("settings.section_about"),
        }
        .to_string()
    }

    fn description(self) -> String {
        match self {
            Self::Appearance => t!("settings.section_appearance_desc"),
            Self::Editor => t!("settings.section_editor_desc"),
            Self::Requests => t!("settings.section_requests_desc"),
            Self::Window => t!("settings.section_window_desc"),
            Self::Server => t!("server.hint"),
            Self::Ai => t!("settings.section_ai_desc"),
            Self::Data => t!("settings.section_data_desc"),
            Self::About => t!("settings.section_about_desc"),
        }
        .to_string()
    }

    fn id(self) -> &'static str {
        match self {
            Self::Appearance => "settings-appearance",
            Self::Editor => "settings-editor",
            Self::Requests => "settings-requests",
            Self::Window => "settings-window",
            Self::Server => "settings-server",
            Self::Ai => "settings-ai",
            Self::Data => "settings-data",
            Self::About => "settings-about",
        }
    }
}

/// An entry of a list: its label, and its place in the list.
#[derive(Clone)]
pub(super) struct Choice {
    pub(super) label: SharedString,
    pub(super) index: usize,
}

impl SelectItem for Choice {
    type Value = usize;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &usize {
        &self.index
    }
}

type Choices = Entity<SelectState<Vec<Choice>>>;

pub struct SettingsView {
    section: Section,
    /// Where the focus goes when the section changes: the field that held
    /// it leaves with its section.
    focus_handle: FocusHandle,
    /// The language the lists and fields were built in. Their labels are
    /// strings made in `new`, so a language changed here builds the view
    /// again (see `render`).
    built_in: String,
    /// The main window, which the Window section sizes. The desktop's only.
    main: Option<AnyWindowHandle>,
    /// The rem the view opened with, which it keeps: changed here, the text
    /// size would move the rows, and its own buttons from under the pointer.
    rem: Pixels,
    theme: Choices,
    motion: Choices,
    language: Choices,
    json_view: Choices,
    http_version: Choices,
    /// #60, on the desktop: where the proxy comes from, and the settings'.
    proxy_mode: Choices,
    proxy_url: Entity<InputState>,
    proxy_bypass: Entity<InputState>,
    host_mappings: Entity<host_mappings::HostMappingsEditor>,
    ui_size: Entity<InputState>,
    /// #97, on the desktop: system font family for the interface.
    ui_font: Option<FontChoices>,
    editor_size: Entity<InputState>,
    /// #97, on the desktop: system font family for the code editors.
    editor_font: Option<FontChoices>,
    /// D4: how many responses each API keeps.
    history_size: Entity<InputState>,
    /// How many MiB of a text body the response panel shows.
    display_mib: Entity<InputState>,
    connect: Entity<InputState>,
    write: Entity<InputState>,
    read: Entity<InputState>,
    width: Entity<InputState>,
    height: Entity<InputState>,
    /// A number saved once typing pauses.
    pending: Option<Task<()>>,
    /// What the Data section is asking to confirm.
    confirming: Option<Clearing>,
    /// Scroll state for `settings-rows`, used by `ScrollBounce` and to bring
    /// newly opened inline confirmations cleanly into view.
    scroll: ScrollHandle,
    /// Deadline until which an opening confirmation continues scrolling into
    /// view as its `MotionReveal` height expands.
    confirm_scroll_until: Option<web_time::Instant>,
    /// The desktop's bridge (`docs/server-sync.md` step 5).
    server: Option<Entity<ServerSection>>,
    /// H3: desktop-local AI provider settings.
    ai: Option<Entity<AiSection>>,
    /// What the last update check asked for here answered, when it found
    /// nothing to show.
    update_note: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    fn new(main: Option<AnyWindowHandle>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app = AppStore::global(cx).state().clone();
        let prefs = app.read(cx).prefs().clone();
        let shown_json_view = app.read(cx).json_view();
        let mut subscriptions = vec![cx.observe(&app, |_, _, cx| cx.notify())];

        let appearance = appearance::init(&prefs, shown_json_view, window, cx, &mut subscriptions);
        let reqs = requests::init(&prefs, window, cx, &mut subscriptions);
        let (history_size, display_mib) = data::init_fields(&prefs, window, cx, &mut subscriptions);

        let server = AppStore::global(cx)
            .server()
            .cloned()
            .map(|state| cx.new(|cx| ServerSection::new(state, window, cx)));
        let ai = this_build::configures_local_ai().then(|| cx.new(|cx| AiSection::new(window, cx)));
        if let Some(updates) = AppStore::global(cx).updates().cloned() {
            subscriptions.push(cx.observe(&updates, |_, _, cx| cx.notify()));
            subscriptions.push(cx.subscribe(&updates, |this: &mut Self, _, event, cx| {
                this.update_note = match event {
                    UpdateEvent::UpToDate => Some(t!("update.up_to_date", version = crate::VERSION).to_string()),
                    UpdateEvent::CheckFailed(error) => Some(t!("update.check_failed", error = error).to_string()),
                    _ => None,
                };
                cx.notify();
            }));
        }
        Self {
            section: Section::default(),
            focus_handle: cx.focus_handle(),
            built_in: rust_i18n::locale().to_string(),
            // The theme's size, which the window takes as its rem when it
            // draws: a new settings window's own is still the default here.
            rem: cx.theme().font_size,
            main,
            theme: appearance.theme,
            motion: appearance.motion,
            language: appearance.language,
            json_view: appearance.json_view,
            http_version: reqs.http_version,
            proxy_mode: reqs.proxy_mode,
            proxy_url: reqs.proxy_url,
            proxy_bypass: reqs.proxy_bypass,
            host_mappings: reqs.host_mappings,
            ui_size: appearance.ui_size,
            ui_font: appearance.ui_font,
            editor_size: appearance.editor_size,
            editor_font: appearance.editor_font,
            history_size,
            display_mib,
            connect: reqs.connect,
            write: reqs.write,
            read: reqs.read,
            width: reqs.width,
            height: reqs.height,
            pending: None,
            confirming: None,
            scroll: ScrollHandle::default(),
            confirm_scroll_until: None,
            server,
            ai,
            update_note: None,
            _subscriptions: subscriptions,
        }
    }

    /// The view built anew, on the section the reader is in: after a new
    /// language, or the settings put back to their defaults.
    fn rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let section = self.section;
        *self = Self::new(self.main, window, cx);
        self.section = section;
        self.focus_handle.focus(window, cx);
    }

    /// A drop-down list of `labels` with `chosen` picked; `on_choose` gets
    /// the place of what is picked.
    fn choices(
        labels: Vec<String>,
        chosen: usize,
        on_choose: impl Fn(usize, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Choices {
        let items: Vec<Choice> = labels
            .into_iter()
            .enumerate()
            .map(|(index, label)| Choice {
                label: label.into(),
                index,
            })
            .collect();
        let state = cx.new(|cx| SelectState::new(items, Some(IndexPath::new(chosen)), window, cx));
        subscriptions.push(cx.subscribe(&state, move |_, _, event: &SelectEvent<Vec<Choice>>, cx| {
            if let SelectEvent::Confirm(Some(index)) = event {
                on_choose(*index, cx);
            }
        }));
        state
    }

    /// Which sections this build has: the Window only where the app sizes
    /// its window, the Server only where it signs in to one.
    fn sections(&self) -> Vec<Section> {
        [
            Section::Appearance,
            Section::Editor,
            Section::Requests,
            Section::Window,
            Section::Server,
            Section::Ai,
            Section::Data,
            Section::About,
        ]
        .into_iter()
        .filter(|section| match section {
            Section::Window => this_build::sizes_window(),
            Section::Server => self.server.is_some(),
            Section::Ai => self.ai.is_some(),
            _ => true,
        })
        .collect()
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let wash = crate::views::design::active_wash(cx);
        let selected_active = crate::views::design::active_selected_bg(cx);
        let radius = cx.theme().radius;
        v_flex()
            .flex_none()
            .w(rems(11.))
            .h_full()
            .p_2()
            .gap_0p5()
            .bg(crate::views::design::sidebar_bg(cx))
            .border_r_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .children(self.sections().into_iter().map(|section| {
                let selected = section == self.section;
                let active_bg = if selected { selected_active } else { wash };
                ListItem::new(section.id())
                    .rounded(radius)
                    .overflow_hidden()
                    .selected(selected)
                    .active(move |style| style.bg(active_bg))
                    .child(div().text_sm().child(section.title()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.section = section;
                        this.confirming = None;
                        this.confirm_scroll_until = None;
                        this.scroll.set_offset(point(px(0.), px(0.)));
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    }))
            }))
    }

    fn render_rows(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, Option<usize>) {
        let prefs = AppStore::global(cx).state().read(cx).prefs().clone();
        match self.section {
            Section::Appearance => (appearance::render_appearance(self, &prefs, cx), None),
            Section::Editor => (appearance::render_editor(self, &prefs, cx), None),
            Section::Requests => (requests::render_requests(self, &prefs, cx), None),
            Section::Window => (requests::render_window(self, &prefs, cx), None),
            Section::Server => (
                self.server
                    .clone()
                    .map(|server| server.into_any_element())
                    .into_iter()
                    .collect(),
                None,
            ),
            Section::Ai => (
                self.ai.clone().map(|ai| ai.into_any_element()).into_iter().collect(),
                None,
            ),
            Section::Data => data::render_data(self, cx),
            Section::About => {
                let mut rows = data::render_updates(self, cx);
                rows.push(data::render_about(cx));
                (rows, None)
            }
        }
    }
}

/// One setting: what it is and what it does on the left, its control on
/// the right, as zedis lays its settings out.
pub(super) fn setting_row(
    label: String,
    description: Option<String>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .gap_8()
        .py_2()
        .child(
            // `min_w_0` lets a long description wrap rather than push the
            // control out of the row.
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(div().text_sm().child(label))
                .children(description.map(|text| div().text_xs().text_color(muted).child(text))),
        )
        // The controls line up on the right; `flex_none` keeps their column
        // against a long description.
        .child(h_flex().w(rems(14.)).flex_none().justify_end().child(control))
        .into_any_element()
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if *rust_i18n::locale() != *self.built_in {
            self.rebuild(window, cx);
        }
        let muted = cx.theme().muted_foreground;
        let header = v_flex()
            .flex_none()
            .gap_1()
            .pt_5()
            .pb_4()
            .child(
                div()
                    .text_base()
                    .font_semibold()
                    .line_height(rems(1.3))
                    .child(self.section.title()),
            )
            .child(div().text_xs().text_color(muted).child(self.section.description()));
        let (rows, confirm_ix) = self.render_rows(cx);
        if let (Some(until), Some(ix)) = (self.confirm_scroll_until, confirm_ix) {
            self.scroll.scroll_to_item(1 + ix);
            if cx.background_executor().now() >= until {
                self.confirm_scroll_until = None;
            } else {
                window.request_animation_frame();
            }
        }
        let list = v_flex()
            .id("settings-rows")
            .size_full()
            .px_6()
            .overflow_y_scroll()
            .lock_scroll_axis()
            .track_scroll(&self.scroll)
            .child(header)
            .children(rows.into_iter().map(|row| div().w_full().flex_none().child(row)))
            .child(div().h_4().flex_none());
        let content = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(cx.theme().background)
            .child(gpui_kit::base::ScrollBounce::new(
                "settings-rows-bounce",
                &self.scroll,
                list,
            ))
            .child(div().absolute().inset_0().child(Scrollbar::vertical(&self.scroll)));
        let view = h_flex()
            .track_focus(&self.focus_handle)
            .size_full()
            .items_start()
            .child(self.render_nav(cx))
            .child(content);
        fixed_rem(self.rem, view)
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
