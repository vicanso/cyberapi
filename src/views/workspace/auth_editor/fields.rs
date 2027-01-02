//! Field indices, control constructors, and section renderers for [`super::AuthEditor`].

use super::AuthEditor;
use crate::views::design;
use crate::views::settings::Choice;
use crate::views::template_hints::{self, HintSource};
use cyberapi_core::auth::{Auth, KeyPlace};
use cyberapi_core::aws_sigv4::AwsSigV4;
use cyberapi_core::jwt_bearer::JwtBearer;
use cyberapi_core::oauth::{ClientAuth, Grant, OAuth2};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, InputState, NumberInput};
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IndexPath, h_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, Window, div, relative, rems,
};
use rust_i18n::t;

pub(super) const USERNAME: usize = 0;
pub(super) const PASSWORD: usize = 1;
pub(super) const TOKEN: usize = 2;
pub(super) const KEY_VALUE: usize = 3;
pub(super) const TOKEN_URL: usize = 4;
pub(super) const DEVICE_AUTHORIZATION_URL: usize = 5;
pub(super) const CLIENT_ID: usize = 6;
pub(super) const CLIENT_SECRET: usize = 7;
pub(super) const CLIENT_KEY_ID: usize = 8;
pub(super) const CLIENT_PRIVATE_KEY: usize = 9;
pub(super) const SCOPE: usize = 10;
pub(super) const AUDIENCE: usize = 11;
pub(super) const RESOURCE: usize = 12;
pub(super) const AUTHORIZATION_URL: usize = 13;
pub(super) const AWS_ACCESS_KEY: usize = 14;
pub(super) const AWS_SECRET_KEY: usize = 15;
pub(super) const AWS_SESSION_TOKEN: usize = 16;
pub(super) const AWS_REGION: usize = 17;
pub(super) const AWS_SERVICE: usize = 18;
pub(super) const JWT_SECRET: usize = 19;
pub(super) const JWT_PREFIX: usize = 20;
pub(super) const JWT_QUERY_PARAM: usize = 21;
pub(super) const TEMPLATED_COUNT: usize = 22;

/// Returns whether `field` stores a secret masked with a visibility toggle.
pub(super) fn is_secret_field(field: usize) -> bool {
    matches!(
        field,
        PASSWORD
            | TOKEN
            | KEY_VALUE
            | CLIENT_SECRET
            | CLIENT_PRIVATE_KEY
            | AWS_SECRET_KEY
            | AWS_SESSION_TOKEN
            | JWT_SECRET
    )
}

pub(super) struct InitialFields {
    pub username: String,
    pub password: String,
    pub token: String,
    pub name: String,
    pub value: String,
    pub place_now: KeyPlace,
    pub oauth: OAuth2,
    pub aws: AwsSigV4,
    pub jwt: JwtBearer,
}

pub(super) fn unpack_auth(auth: &Auth) -> InitialFields {
    let mut fields = InitialFields {
        username: String::new(),
        password: String::new(),
        token: String::new(),
        name: String::new(),
        value: String::new(),
        place_now: KeyPlace::default(),
        oauth: OAuth2::default(),
        aws: AwsSigV4::default(),
        jwt: JwtBearer::default(),
    };
    match auth {
        Auth::Basic {
            username: user,
            password: secret,
        }
        | Auth::Digest {
            username: user,
            password: secret,
        } => {
            fields.username = user.clone();
            fields.password = secret.clone();
        }
        Auth::Bearer { token: own } => fields.token = own.clone(),
        Auth::JwtBearer(own) => fields.jwt = own.as_ref().clone(),
        Auth::ApiKey {
            name: own,
            value: key,
            place,
        } => {
            fields.name = own.clone();
            fields.value = key.clone();
            fields.place_now = *place;
        }
        Auth::OAuth2(own) => {
            fields.oauth = own.as_ref().clone();
            fields.username = own.username.clone();
            fields.password = own.password.clone();
        }
        Auth::AwsSigV4(own) => fields.aws = own.as_ref().clone(),
        Auth::Inherit | Auth::None => {}
    }
    fields
}

pub(super) fn listed(
    labels: Vec<String>,
    at: usize,
    window: &mut Window,
    cx: &mut Context<AuthEditor>,
) -> Entity<gpui_kit::component::select::SelectState<Vec<Choice>>> {
    let choices: Vec<Choice> = labels
        .into_iter()
        .enumerate()
        .map(|(index, label)| Choice {
            label: label.into(),
            index,
        })
        .collect();
    cx.new(|cx| gpui_kit::component::select::SelectState::new(choices, Some(IndexPath::new(at)), window, cx))
}

pub(super) fn field_input(
    text: String,
    label: String,
    masked: bool,
    window: &mut Window,
    cx: &mut Context<AuthEditor>,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(label)
            .masked(masked)
            .default_value(text)
    })
}

pub(super) fn pem_editor(
    value: String,
    placeholder: String,
    hints: &HintSource,
    window: &mut Window,
    cx: &mut Context<AuthEditor>,
) -> Entity<EditorState> {
    cx.new(|cx| {
        let mut editor = EditorState::new(window, cx)
            .line_number(false)
            .soft_wrap(true)
            .searchable(false)
            .placeholder(placeholder)
            .default_value(value);
        template_hints::complete_in(&mut editor, hints);
        editor
    })
}

pub(super) fn json_editor(
    value: String,
    placeholder: Option<&'static str>,
    hints: &HintSource,
    window: &mut Window,
    cx: &mut Context<AuthEditor>,
) -> Entity<EditorState> {
    cx.new(|cx| {
        let mut editor = EditorState::new(window, cx)
            .language("json")
            .line_number(false)
            .soft_wrap(true)
            .searchable(false)
            .tab_size(crate::views::json_tab());
        if let Some(ph) = placeholder {
            editor = editor.placeholder(ph);
        }
        editor = editor.default_value(value);
        template_hints::complete_in(&mut editor, hints);
        editor
    })
}

pub(super) fn build_templated_inputs(
    init: &InitialFields,
    jwt_sym_secret: String,
    window: &mut Window,
    cx: &mut Context<AuthEditor>,
) -> [Entity<InputState>; TEMPLATED_COUNT] {
    let f = |val: &str, key: String, masked: bool, w: &mut Window, cx: &mut Context<AuthEditor>| {
        field_input(val.to_string(), key, masked, w, cx)
    };
    [
        f(&init.username, t!("editor.user").to_string(), false, window, cx),
        f(&init.password, t!("editor.password").to_string(), true, window, cx),
        f(&init.token, t!("editor.auth_token").to_string(), true, window, cx),
        f(&init.value, t!("editor.auth_key_value").to_string(), true, window, cx),
        f(
            &init.oauth.token_url,
            t!("editor.auth_token_url").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.oauth.device_authorization_url,
            t!("editor.auth_device_authorization_url").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.oauth.client_id,
            t!("editor.auth_client_id").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.oauth.client_secret,
            t!("editor.auth_client_secret").to_string(),
            true,
            window,
            cx,
        ),
        f(
            &init.oauth.client_key_id,
            t!("editor.auth_client_key_id_placeholder").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.oauth.client_private_key,
            t!("editor.auth_client_private_key_placeholder").to_string(),
            true,
            window,
            cx,
        ),
        f(
            &init.oauth.scope,
            t!("editor.auth_scope").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.oauth.audience,
            t!("editor.auth_audience_placeholder").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.oauth.resource,
            t!("editor.auth_resource_placeholder").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.oauth.authorization_url,
            t!("editor.auth_authorization_url").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.aws.access_key,
            t!("editor.auth_aws_access_key").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.aws.secret_key,
            t!("editor.auth_aws_secret_key").to_string(),
            true,
            window,
            cx,
        ),
        f(
            &init.aws.session_token,
            t!("editor.auth_aws_session_token").to_string(),
            true,
            window,
            cx,
        ),
        f(
            &init.aws.region,
            t!("editor.auth_aws_region_placeholder").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.aws.service,
            t!("editor.auth_aws_service_placeholder").to_string(),
            false,
            window,
            cx,
        ),
        field_input(
            jwt_sym_secret,
            t!("editor.auth_jwt_secret").to_string(),
            true,
            window,
            cx,
        ),
        f(
            &init.jwt.prefix,
            t!("editor.auth_jwt_prefix_placeholder").to_string(),
            false,
            window,
            cx,
        ),
        f(
            &init.jwt.query_param,
            t!("editor.auth_jwt_query_param_placeholder").to_string(),
            false,
            window,
            cx,
        ),
    ]
}

/// Renders one horizontal `label: control` row.
pub(super) fn row(label: String, control: impl IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .gap_3()
        .items_center()
        .child(
            div()
                .w(rems(9.))
                .max_w(relative(0.32))
                .flex_none()
                .text_sm()
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

/// Top-aligned row for multi-line editor controls.
pub(super) fn top_row(label: String, control: impl IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .gap_3()
        .items_start()
        .child(
            div()
                .w(rems(9.))
                .max_w(relative(0.32))
                .pt_1()
                .flex_none()
                .text_sm()
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

/// Bordered container around a multi-line [`Editor`].
pub(super) fn editor_box(editor: &Entity<EditorState>, height: gpui_kit::Rems, cx: &App) -> AnyElement {
    div()
        .h(height)
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .child(Editor::new(editor).h_full().bordered(false))
        .into_any_element()
}

/// Appends the fields for `AuthKind::JwtBearer`.
pub(super) fn render_jwt_rows(this: &AuthEditor, grpc: bool, cx: &mut Context<AuthEditor>, rows: &mut Vec<AnyElement>) {
    let narrow = |select: Select<Vec<Choice>>| div().w(rems(13.)).child(design::form_select(select));
    let alg = this.jwt_algorithm_now(cx);
    rows.push(row(
        t!("editor.auth_jwt_algorithm").to_string(),
        narrow(Select::new(&this.jwt_algorithm)),
    ));
    if alg.is_symmetric() {
        rows.push(row(
            t!("editor.auth_jwt_secret").to_string(),
            this.templated_field(JWT_SECRET, cx),
        ));
        rows.push(row(
            String::new(),
            Checkbox::new("jwt-secret-base64")
                .checked(this.jwt_secret_base64)
                .label(t!("editor.auth_jwt_base64").to_string())
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.jwt_secret_base64 = *checked;
                    this.write(cx);
                })),
        ));
    } else {
        rows.push(top_row(
            t!("editor.auth_jwt_private_key").to_string(),
            editor_box(&this.jwt_private_key, rems(6.), cx),
        ));
    }
    rows.push(top_row(
        t!("editor.auth_jwt_payload").to_string(),
        editor_box(&this.jwt_payload, rems(7.), cx),
    ));
    rows.push(top_row(
        t!("editor.auth_jwt_header").to_string(),
        editor_box(&this.jwt_header, rems(4.5), cx),
    ));
    let jwt_place = super::PLACES[this.jwt_place.read(cx).selected_value().copied().unwrap_or(0).min(1)];
    if !grpc {
        rows.push(row(
            t!("editor.auth_place").to_string(),
            narrow(Select::new(&this.jwt_place)),
        ));
    }
    if grpc || jwt_place == KeyPlace::Header {
        rows.push(row(
            t!("editor.auth_jwt_prefix").to_string(),
            this.templated_field(JWT_PREFIX, cx),
        ));
    } else {
        rows.push(row(
            t!("editor.auth_jwt_query_param").to_string(),
            this.templated_field(JWT_QUERY_PARAM, cx),
        ));
    }
}

/// Appends the fields for `AuthKind::OAuth2`.
pub(super) fn render_oauth_rows(this: &AuthEditor, cx: &mut Context<AuthEditor>, rows: &mut Vec<AnyElement>) {
    let narrow = |select: Select<Vec<Choice>>| div().w(rems(13.)).child(design::form_select(select));
    let grant_list = div().w(rems(14.5)).child(design::form_select(Select::new(&this.grant)));
    rows.push(row(t!("editor.auth_grant").to_string(), grant_list));
    let grant = this.grant_now(cx);
    let implicit = grant == Grant::Implicit;
    if grant.uses_browser() || grant == Grant::DeviceCode {
        render_interactive_oauth_rows(this, grant, cx, rows);
    }
    if !implicit {
        rows.push(row(
            t!("editor.auth_token_url").to_string(),
            this.templated_field(TOKEN_URL, cx),
        ));
    }
    rows.push(row(
        t!("editor.auth_client_id").to_string(),
        this.templated_field(CLIENT_ID, cx),
    ));
    if !implicit {
        let client_auth = this.client_auth_now(cx);
        render_oauth_client_auth_rows(this, client_auth, narrow, cx, rows);
    }
    if grant == Grant::Password {
        rows.push(row(t!("editor.user").to_string(), this.templated_field(USERNAME, cx)));
        rows.push(row(
            t!("editor.password").to_string(),
            this.templated_field(PASSWORD, cx),
        ));
    }
    rows.push(row(
        t!("editor.auth_scope").to_string(),
        this.templated_field(SCOPE, cx),
    ));
    rows.push(row(
        t!("editor.auth_audience").to_string(),
        this.templated_field(AUDIENCE, cx),
    ));
    rows.push(row(
        t!("editor.auth_resource").to_string(),
        this.templated_field(RESOURCE, cx),
    ));
    if !implicit {
        rows.push(row(
            t!("editor.auth_client_auth").to_string(),
            div()
                .w(rems(14.5))
                .child(design::form_select(Select::new(&this.client_auth))),
        ));
    }
}

fn render_interactive_oauth_rows(
    this: &AuthEditor,
    grant: Grant,
    cx: &mut Context<AuthEditor>,
    rows: &mut Vec<AnyElement>,
) {
    let device = grant == Grant::DeviceCode;
    if device {
        rows.push(
            div()
                .id("oauth-device-url-row")
                .test_support()
                .w_full()
                .child(row(
                    t!("editor.auth_device_authorization_url").to_string(),
                    this.templated_field(DEVICE_AUTHORIZATION_URL, cx),
                ))
                .into_any_element(),
        );
    } else {
        rows.push(row(
            t!("editor.auth_authorization_url").to_string(),
            this.templated_field(AUTHORIZATION_URL, cx),
        ));
        rows.push(row(
            t!("editor.auth_redirect_port").to_string(),
            NumberInput::new(&this.redirect_port).placeholder(t!("editor.auth_redirect_port_placeholder").to_string()),
        ));
    }
    let busy = this.authorizing.is_some();
    let disabled = !device && !crate::this_build::opens_oauth_browser();
    let mut button = Button::new("oauth-authorize")
        .label(match busy {
            true => t!("editor.auth_authorize_cancel").to_string(),
            false => t!("editor.auth_authorize").to_string(),
        })
        .disabled(disabled)
        .on_click(cx.listener(|this, _, window, cx| this.authorize(window, cx)));
    button = match busy {
        true => button.danger(),
        false => button.primary(),
    };
    rows.push(row(String::new(), button));
    if let Some(note) = &this.note {
        let color = match note {
            super::AuthNote::Done => cx.theme().green,
            super::AuthNote::Failed(_) | super::AuthNote::TimedOut => cx.theme().danger,
            super::AuthNote::Waiting | super::AuthNote::Cancelled => cx.theme().muted_foreground,
        };
        rows.push(div().text_xs().text_color(color).child(note.text()).into_any_element());
    }
    let hint = match grant {
        Grant::Implicit => t!("editor.auth_implicit_hint"),
        Grant::DeviceCode => t!("editor.auth_device_hint"),
        _ => t!("editor.auth_code_hint"),
    };
    rows.push(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(hint.to_string())
            .into_any_element(),
    );
    if !device && !crate::this_build::opens_oauth_browser() {
        rows.push(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t!("editor.auth_code_web").to_string())
                .into_any_element(),
        );
    }
}

fn render_oauth_client_auth_rows(
    this: &AuthEditor,
    client_auth: ClientAuth,
    narrow: impl Fn(Select<Vec<Choice>>) -> gpui_kit::Div,
    cx: &mut Context<AuthEditor>,
    rows: &mut Vec<AnyElement>,
) {
    if client_auth != ClientAuth::PrivateKeyJwt {
        rows.push(row(
            t!("editor.auth_client_secret").to_string(),
            this.templated_field(CLIENT_SECRET, cx),
        ));
        return;
    }
    rows.push(row(
        t!("editor.auth_client_assertion_alg").to_string(),
        narrow(Select::new(&this.oauth_alg)),
    ));
    rows.push(row(
        t!("editor.auth_client_key_id").to_string(),
        this.templated_field(CLIENT_KEY_ID, cx),
    ));
    rows.push(
        div()
            .id("oauth-private-key-row")
            .test_support()
            .w_full()
            .child(row(
                t!("editor.auth_client_private_key").to_string(),
                this.templated_field(CLIENT_PRIVATE_KEY, cx),
            ))
            .into_any_element(),
    );
}
