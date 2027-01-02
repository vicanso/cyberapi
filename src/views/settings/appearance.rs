//! Appearance and Editor section state initialization and row rendering for
//! [`SettingsView`].

use super::{Choices, SettingsView, setting_row};
use crate::json_view_local::JsonView;
use crate::states::AppStore;
use crate::this_build;
use crate::views::design;
use crate::views::json_tree::json_view_label;
use cyberapi_core::prefs::{AppPrefs, MotionPreference, TextPrefs, ThemeMode};
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEvent, InputState, NumberInput};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::{AnyElement, App, AppContext as _, Context, Entity, SharedString, Subscription, Window};
use rust_i18n::t;
use std::ops::RangeInclusive;

/// The languages offered (F15.2), each named in itself; `None` follows the
/// system.
const LANGUAGES: [(Option<&str>, &str); 3] = [(None, ""), (Some("zh-CN"), "中文"), (Some("en"), "English")];

/// F14.1, in the list's order.
const THEMES: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

/// Motion policy choices in the Appearance section.
const MOTIONS: [MotionPreference; 3] = [
    MotionPreference::System,
    MotionPreference::Reduce,
    MotionPreference::Allow,
];

/// A font family offered in the editor font picker; empty value means the
/// bundled default (`TextPrefs::DEFAULT_EDITOR_FONT`).
#[derive(Clone)]
pub(super) struct FontChoice {
    label: SharedString,
    value: String,
}

impl SelectItem for FontChoice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &String {
        &self.value
    }
}

pub(super) type FontChoices = Entity<SelectState<SearchableVec<FontChoice>>>;

pub(super) struct AppearanceInit {
    pub theme: Choices,
    pub motion: Choices,
    pub language: Choices,
    pub json_view: Choices,
    pub ui_size: Entity<InputState>,
    pub ui_font: Option<FontChoices>,
    pub editor_size: Entity<InputState>,
    pub editor_font: Option<FontChoices>,
}

pub(super) struct FontConfig<'a> {
    pub default_label: String,
    pub fonts: Vec<String>,
    pub saved: &'a str,
    pub default_name: Option<&'a str>,
    pub set: fn(&mut TextPrefs, String),
}

pub(super) struct SizeFieldConfig<F, S> {
    pub value: u32,
    pub sizes: RangeInclusive<u32>,
    pub default: u32,
    pub current: F,
    pub store: S,
}

pub(super) fn init(
    prefs: &AppPrefs,
    shown_json_view: JsonView,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> AppearanceInit {
    let theme = SettingsView::choices(
        vec![
            t!("settings.theme_system").to_string(),
            t!("settings.theme_light").to_string(),
            t!("settings.theme_dark").to_string(),
        ],
        THEMES.iter().position(|theme| *theme == prefs.theme).unwrap_or(0),
        |index, cx| {
            let app = AppStore::global(cx).state().clone();
            app.update(cx, |app, cx| app.set_theme(THEMES[index], cx));
        },
        window,
        cx,
        subscriptions,
    );
    let motion = SettingsView::choices(
        vec![
            t!("settings.motion_system").to_string(),
            t!("settings.motion_reduce").to_string(),
            t!("settings.motion_allow").to_string(),
        ],
        MOTIONS.iter().position(|motion| *motion == prefs.motion).unwrap_or(0),
        |index, cx| {
            let motion = MOTIONS[index];
            let app = AppStore::global(cx).state().clone();
            app.update(cx, |app, cx| app.set_motion(motion, cx));
            crate::views::design::apply_motion_preference(motion, cx);
            cx.refresh_windows();
        },
        window,
        cx,
        subscriptions,
    );
    let language = SettingsView::choices(
        LANGUAGES
            .iter()
            .map(|(code, name)| match code {
                None => t!("settings.language_system").to_string(),
                Some(_) => name.to_string(),
            })
            .collect(),
        LANGUAGES
            .iter()
            .position(|(code, _)| *code == prefs.language.as_deref())
            .unwrap_or(0),
        |index, cx| {
            let app = AppStore::global(cx).state().clone();
            let language = LANGUAGES[index].0.map(str::to_string);
            app.update(cx, |app, cx| app.set_language(language, cx));
        },
        window,
        cx,
        subscriptions,
    );
    let json_view = SettingsView::choices(
        JsonView::ALL.into_iter().map(json_view_label).collect(),
        JsonView::ALL
            .iter()
            .position(|view| *view == shown_json_view)
            .unwrap_or(0),
        |index, cx| {
            let app = AppStore::global(cx).state().clone();
            app.update(cx, |app, cx| app.set_json_view(JsonView::ALL[index], cx));
        },
        window,
        cx,
        subscriptions,
    );
    // F14.6.
    let ui_size = text_size(
        TextSizeConfig {
            value: prefs.text.ui(),
            sizes: TextPrefs::UI_SIZES,
            default: TextPrefs::DEFAULT_UI,
            current: |text| text.ui(),
            set: |text, size| text.ui_size = size,
        },
        window,
        cx,
        subscriptions,
    );
    let editor_size = text_size(
        TextSizeConfig {
            value: prefs.text.editor(),
            sizes: TextPrefs::EDITOR_SIZES,
            default: TextPrefs::DEFAULT_EDITOR,
            current: |text| text.editor(),
            set: |text, size| text.editor_size = size,
        },
        window,
        cx,
        subscriptions,
    );
    let (ui_font, editor_font) = init_fonts(prefs, window, cx, subscriptions);
    AppearanceInit {
        theme,
        motion,
        language,
        json_view,
        ui_size,
        ui_font,
        editor_size,
        editor_font,
    }
}

fn init_fonts(
    prefs: &AppPrefs,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> (Option<FontChoices>, Option<FontChoices>) {
    if !this_build::picks_fonts() {
        return (None, None);
    }
    (
        Some(font_selector(
            FontConfig {
                default_label: t!("settings.ui_font_system").to_string(),
                fonts: this_build::ui_fonts(cx),
                saved: &prefs.text.ui_font,
                default_name: None,
                set: |text, font| text.ui_font = font,
            },
            window,
            cx,
            subscriptions,
        )),
        Some(font_selector(
            FontConfig {
                default_label: t!("settings.editor_font_default", font = TextPrefs::DEFAULT_EDITOR_FONT).to_string(),
                fonts: this_build::editor_fonts(cx),
                saved: &prefs.text.editor_font,
                default_name: Some(TextPrefs::DEFAULT_EDITOR_FONT),
                set: |text, font| text.editor_font = font,
            },
            window,
            cx,
            subscriptions,
        )),
    )
}

/// Searchable dropdown of system fonts (#97); index 0 is the default
/// (`""`). `default_name` treats that literal family name as index 0 too.
pub(super) fn font_selector(
    config: FontConfig<'_>,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> FontChoices {
    let mut items = Vec::with_capacity(config.fonts.len() + 1);
    items.push(FontChoice {
        label: config.default_label.into(),
        value: String::new(),
    });
    items.extend(config.fonts.into_iter().map(|name| FontChoice {
        label: name.clone().into(),
        value: name,
    }));
    let saved = config.saved.trim();
    let chosen = if saved.is_empty() || config.default_name.is_some_and(|default| saved == default) {
        0
    } else {
        items.iter().position(|item| item.value == saved).unwrap_or(0)
    };
    let state = cx.new(|cx| {
        SelectState::new(SearchableVec::new(items), Some(IndexPath::new(chosen)), window, cx).searchable(true)
    });
    let set = config.set;
    subscriptions.push(cx.subscribe(
        &state,
        move |_, _, event: &SelectEvent<SearchableVec<FontChoice>>, cx| {
            if let SelectEvent::Confirm(Some(font)) = event {
                let app = AppStore::global(cx).state().clone();
                let mut text = app.read(cx).prefs().text.clone();
                set(&mut text, font.clone());
                app.update(cx, |app, cx| app.set_text(text, cx));
            }
        },
    ));
    state
}

struct TextSizeConfig {
    value: u32,
    sizes: RangeInclusive<u32>,
    default: u32,
    current: fn(&TextPrefs) -> u32,
    set: fn(&mut TextPrefs, u32),
}

/// F14.6: a size in pixels within `sizes`, as [`size_field`].
fn text_size(
    config: TextSizeConfig,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> Entity<InputState> {
    let set = config.set;
    let current = config.current;
    size_field(
        SizeFieldConfig {
            value: config.value,
            sizes: config.sizes,
            default: config.default,
            current: move |prefs: &AppPrefs| current(&prefs.text),
            store: move |size, cx: &mut App| {
                let app = AppStore::global(cx).state().clone();
                let mut text = app.read(cx).prefs().text.clone();
                set(&mut text, size);
                app.update(cx, |app, cx| app.set_text(text, cx));
            },
        },
        window,
        cx,
        subscriptions,
    )
}

/// A number within `sizes`, saved as it is typed or stepped once it is
/// one; leaving the field puts what it shows right. The default is
/// stored as `0`, so it follows a new default.
pub(super) fn size_field(
    config: SizeFieldConfig<impl Fn(&AppPrefs) -> u32 + 'static, impl Fn(u32, &mut App) + 'static>,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> Entity<InputState> {
    let SizeFieldConfig {
        value,
        sizes,
        default,
        current,
        store,
    } = config;
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(value.to_string())
            .step(1.)
            .min(f64::from(*sizes.start()))
            .max(f64::from(*sizes.end()))
    });
    let save = move |size: u32, cx: &mut App| store(if size == default { 0 } else { size }, cx);
    subscriptions.push(
        cx.subscribe_in(&input, window, move |_, input, event: &InputEvent, window, cx| {
            let typed = input.read(cx).value().trim().parse::<u32>().ok();
            match event {
                InputEvent::Change => {
                    if let Some(size) = typed.filter(|size| sizes.contains(size)) {
                        save(size, cx);
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    let shown = current(AppStore::global(cx).state().read(cx).prefs());
                    let size = typed
                        .map(|size| size.clamp(*sizes.start(), *sizes.end()))
                        .unwrap_or(shown);
                    if input.read(cx).value().as_ref() != size.to_string() {
                        input.update(cx, |input, cx| input.set_value(size.to_string(), window, cx));
                    }
                    save(size, cx);
                }
                _ => {}
            }
        }),
    );
    input
}

/// The text of a size row: its range and its default.
pub(super) fn size_description(sizes: RangeInclusive<u32>, default: u32, key: &str) -> String {
    t!(key, min = sizes.start(), max = sizes.end(), default = default).to_string()
}

pub(super) fn render_appearance(
    view: &SettingsView,
    prefs: &AppPrefs,
    cx: &mut Context<SettingsView>,
) -> Vec<AnyElement> {
    // The text size first: each step makes the rows above it
    // taller, so with none its buttons stay under the pointer.
    let mut rows = vec![setting_row(
        t!("settings.ui_size").to_string(),
        Some(size_description(
            TextPrefs::UI_SIZES,
            TextPrefs::DEFAULT_UI,
            "settings.ui_size_desc",
        )),
        NumberInput::new(&view.ui_size),
        cx,
    )];
    if let Some(ui_font) = &view.ui_font {
        rows.push(setting_row(
            t!("settings.ui_font").to_string(),
            Some(t!("settings.ui_font_desc").to_string()),
            design::form_select(Select::new(ui_font).search_placeholder(t!("settings.font_search").to_string())),
            cx,
        ));
    }
    rows.extend([
        setting_row(
            t!("settings.theme").to_string(),
            Some(t!("settings.theme_desc").to_string()),
            design::form_select(Select::new(&view.theme)),
            cx,
        ),
        setting_row(
            t!("settings.motion").to_string(),
            Some(t!("settings.motion_desc").to_string()),
            design::form_select(Select::new(&view.motion)),
            cx,
        ),
        setting_row(
            t!("settings.language").to_string(),
            Some(t!("settings.language_desc").to_string()),
            design::form_select(Select::new(&view.language)),
            cx,
        ),
    ]);
    if this_build::supports_translucent_materials() {
        let desc = if this_build::system_reduces_transparency() {
            format!(
                "{} {}",
                t!("settings.translucent_desc"),
                t!("settings.translucent_system_note")
            )
        } else {
            t!("settings.translucent_desc").to_string()
        };
        rows.push(setting_row(
            t!("settings.translucent").to_string(),
            Some(desc),
            Switch::new("settings-translucent")
                .checked(prefs.translucent_materials)
                .on_click(|checked, _, cx| {
                    let app = AppStore::global(cx).state().clone();
                    app.update(cx, |app, cx| app.set_translucent_materials(*checked, cx));
                    cx.refresh_windows();
                }),
            cx,
        ));
    }
    rows
}

pub(super) fn render_editor(view: &SettingsView, prefs: &AppPrefs, cx: &mut Context<SettingsView>) -> Vec<AnyElement> {
    let mut rows = vec![setting_row(
        t!("settings.editor_size").to_string(),
        Some(size_description(
            TextPrefs::EDITOR_SIZES,
            TextPrefs::DEFAULT_EDITOR,
            "settings.editor_size_desc",
        )),
        NumberInput::new(&view.editor_size),
        cx,
    )];
    if let Some(editor_font) = &view.editor_font {
        rows.push(setting_row(
            t!("settings.editor_font").to_string(),
            Some(t!("settings.editor_font_desc", default = TextPrefs::DEFAULT_EDITOR_FONT).to_string()),
            design::form_select(Select::new(editor_font).search_placeholder(t!("settings.font_search").to_string())),
            cx,
        ));
    }
    rows.extend([
        setting_row(
            t!("settings.wrap").to_string(),
            Some(t!("settings.wrap_desc").to_string()),
            Switch::new("settings-wrap")
                .checked(prefs.text.wrap)
                .on_click(|checked, _, cx| {
                    let app = AppStore::global(cx).state().clone();
                    let text = TextPrefs {
                        wrap: *checked,
                        ..app.read(cx).prefs().text.clone()
                    };
                    app.update(cx, |app, cx| app.set_text(text, cx));
                }),
            cx,
        ),
        setting_row(
            t!("settings.show_tabs").to_string(),
            Some(t!("settings.show_tabs_desc").to_string()),
            Switch::new("settings-tabs")
                .checked(prefs.text.show_tabs)
                .on_click(|checked, _, cx| {
                    let app = AppStore::global(cx).state().clone();
                    let text = TextPrefs {
                        show_tabs: *checked,
                        ..app.read(cx).prefs().text.clone()
                    };
                    app.update(cx, |app, cx| app.set_text(text, cx));
                }),
            cx,
        ),
        setting_row(
            t!("settings.query_in_url").to_string(),
            Some(t!("settings.query_in_url_desc").to_string()),
            Switch::new("settings-query-in-url")
                .checked(prefs.text.query_in_url)
                .on_click(|checked, _, cx| {
                    let app = AppStore::global(cx).state().clone();
                    let text = TextPrefs {
                        query_in_url: *checked,
                        ..app.read(cx).prefs().text.clone()
                    };
                    app.update(cx, |app, cx| app.set_text(text, cx));
                }),
            cx,
        ),
        setting_row(
            t!("settings.json_view").to_string(),
            Some(t!("settings.json_view_desc").to_string()),
            design::form_select(Select::new(&view.json_view)),
            cx,
        ),
    ]);
    rows
}
