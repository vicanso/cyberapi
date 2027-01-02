//! How an API, a folder or the project signs in (#66 / R6): inherited, none,
//! Basic, Bearer, JWT Bearer, API Key, Digest, OAuth 2.0 (`client_credentials`,
//! `password`, `authorization_code` + PKCE, `implicit`, `device_code` with
//! `Header`/`Body`/`private_key_jwt`), or AWS SigV4.

mod authorize;
mod device_dialog;
mod fields;
#[cfg(test)]
mod tests;

use self::authorize::AuthNote;
use self::fields::{
    AUDIENCE, AUTHORIZATION_URL, AWS_ACCESS_KEY, AWS_REGION, AWS_SECRET_KEY, AWS_SERVICE, AWS_SESSION_TOKEN, CLIENT_ID,
    CLIENT_KEY_ID, CLIENT_PRIVATE_KEY, CLIENT_SECRET, DEVICE_AUTHORIZATION_URL, JWT_PREFIX, JWT_QUERY_PARAM,
    JWT_SECRET, KEY_VALUE, PASSWORD, RESOURCE, SCOPE, TEMPLATED_COUNT, TOKEN, TOKEN_URL, USERNAME,
    build_templated_inputs, field_input, json_editor, listed, pem_editor, render_jwt_rows, render_oauth_rows,
    unpack_auth,
};
use crate::states::{ApiState, WorkspaceState};
use crate::views::design;
use crate::views::settings::Choice;
use crate::views::template_hints::{self, FieldHints, HintKey, HintSource, Hints};
use cyberapi_core::ItemId;
use cyberapi_core::auth::{Auth, AuthKind, KeyPlace};
use cyberapi_core::aws_sigv4::AwsSigV4;
use cyberapi_core::inherit::AuthSource;
use cyberapi_core::jwt_bearer::{JwtAlgorithm, JwtBearer};
use cyberapi_core::model::HttpMethod;
use cyberapi_core::oauth::{ClientAuth, Grant, OAuth2};
use cyberapi_core::template_hints::Hint;
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Task, Window, div, rems,
};
use rust_i18n::t;

type Choices = Entity<SelectState<Vec<Choice>>>;

pub(super) const PLACES: [KeyPlace; 2] = [KeyPlace::Header, KeyPlace::Query];
pub(super) const GRANTS: [Grant; 5] = [
    Grant::ClientCredentials,
    Grant::Password,
    Grant::AuthorizationCode,
    Grant::Implicit,
    Grant::DeviceCode,
];
pub(super) const CLIENT_AUTHS: [ClientAuth; 3] = [ClientAuth::Header, ClientAuth::Body, ClientAuth::PrivateKeyJwt];

/// Whose auth it edits.
#[derive(Clone)]
pub enum AuthFor {
    /// An API's, written to it as it changes.
    Api(Entity<ApiState>),
    /// A folder's, kept till its dialog saves.
    Folder(ItemId),
    /// The project's, kept till its dialog saves: nothing is above it.
    Project,
}

/// The project has nothing to inherit: its "none" is kept as inheriting,
/// which is the same and leaves it nothing to keep.
const PROJECT_KINDS: [AuthKind; 8] = [
    AuthKind::None,
    AuthKind::Basic,
    AuthKind::Bearer,
    AuthKind::JwtBearer,
    AuthKind::ApiKey,
    AuthKind::Digest,
    AuthKind::OAuth2,
    AuthKind::AwsSigV4,
];

pub struct AuthEditor {
    owner: AuthFor,
    workspace: Entity<WorkspaceState>,
    kinds: &'static [AuthKind],
    kind: Choices,
    place: Choices,
    grant: Choices,
    client_auth: Choices,
    oauth_alg: Choices,
    jwt_algorithm: Choices,
    jwt_place: Choices,
    jwt_secret_base64: bool,
    jwt_private_key: Entity<EditorState>,
    jwt_payload: Entity<EditorState>,
    jwt_header: Entity<EditorState>,
    templated: [Entity<InputState>; TEMPLATED_COUNT],
    redirect_port: Entity<InputState>,
    key_name: Entity<InputState>,
    authorizing: Option<Task<()>>,
    note: Option<AuthNote>,
    hints: HintSource,
    menu: Option<FieldHints>,
    hints_later: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

fn kind_label(kind: AuthKind) -> String {
    match kind {
        AuthKind::Inherit => t!("editor.auth_inherit"),
        AuthKind::None => t!("editor.auth_none"),
        AuthKind::Basic => t!("editor.auth_basic"),
        AuthKind::Bearer => t!("editor.auth_bearer"),
        AuthKind::JwtBearer => t!("editor.auth_jwt_bearer"),
        AuthKind::ApiKey => t!("editor.auth_api_key"),
        AuthKind::Digest => t!("editor.auth_digest"),
        AuthKind::OAuth2 => t!("editor.auth_oauth2"),
        AuthKind::AwsSigV4 => t!("editor.auth_aws_sigv4"),
    }
    .to_string()
}

fn grant_label(grant: Grant) -> String {
    match grant {
        Grant::ClientCredentials => t!("editor.auth_grant_client"),
        Grant::Password => t!("editor.auth_grant_password"),
        Grant::AuthorizationCode => t!("editor.auth_grant_code"),
        Grant::Implicit => t!("editor.auth_grant_implicit"),
        Grant::DeviceCode => t!("editor.auth_grant_device"),
    }
    .to_string()
}

fn client_auth_label(place: ClientAuth) -> String {
    match place {
        ClientAuth::Header => t!("editor.auth_client_in_header"),
        ClientAuth::Body => t!("editor.auth_client_in_body"),
        ClientAuth::PrivateKeyJwt => t!("editor.auth_client_private_key_jwt"),
    }
    .to_string()
}

fn place_label(place: KeyPlace) -> String {
    match place {
        KeyPlace::Header => t!("editor.auth_in_header"),
        KeyPlace::Query => t!("editor.auth_in_query"),
    }
    .to_string()
}

impl AuthEditor {
    pub fn new(owner: AuthFor, workspace: Entity<WorkspaceState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let auth = match &owner {
            AuthFor::Api(api) => api.read(cx).request().auth.clone(),
            AuthFor::Folder(id) => workspace
                .read(cx)
                .folder(id)
                .map(|folder| folder.settings.auth.clone())
                .unwrap_or_default(),
            AuthFor::Project => workspace.read(cx).project_settings().auth.clone(),
        };
        let kinds: &'static [AuthKind] = match owner {
            AuthFor::Project => &PROJECT_KINDS,
            _ => &Auth::KINDS,
        };
        let shown = match auth.kind() {
            AuthKind::Inherit if matches!(owner, AuthFor::Project) => AuthKind::None,
            kind => kind,
        };
        let kind_index = kinds.iter().position(|kind| *kind == shown).unwrap_or(0);
        let kind = listed(
            kinds.iter().map(|kind| kind_label(*kind)).collect(),
            kind_index,
            window,
            cx,
        );
        let hints = match &owner {
            AuthFor::Api(api) => HintSource::for_api(&workspace, api),
            AuthFor::Folder(id) => HintSource::for_folder(&workspace, id.clone()),
            AuthFor::Project => HintSource::for_project(&workspace),
        };
        let init = unpack_auth(&auth);
        let place_index = PLACES.iter().position(|place| *place == init.place_now).unwrap_or(0);
        let place = listed(PLACES.map(place_label).to_vec(), place_index, window, cx);
        let grant = listed(
            GRANTS.map(grant_label).to_vec(),
            GRANTS.iter().position(|each| *each == init.oauth.grant).unwrap_or(0),
            window,
            cx,
        );
        let client_auth = listed(
            CLIENT_AUTHS.map(client_auth_label).to_vec(),
            CLIENT_AUTHS
                .iter()
                .position(|each| *each == init.oauth.client_auth)
                .unwrap_or(0),
            window,
            cx,
        );
        let oauth_alg = listed(
            JwtAlgorithm::ASYMMETRIC
                .iter()
                .map(|a| a.as_str().to_string())
                .collect(),
            JwtAlgorithm::ASYMMETRIC
                .iter()
                .position(|a| *a == init.oauth.client_assertion_alg)
                .unwrap_or(0),
            window,
            cx,
        );
        let jwt_algorithm = listed(
            JwtAlgorithm::ALL.iter().map(|a| a.as_str().to_string()).collect(),
            JwtAlgorithm::ALL
                .iter()
                .position(|a| *a == init.jwt.algorithm)
                .unwrap_or(0),
            window,
            cx,
        );
        let jwt_place = listed(
            PLACES.map(place_label).to_vec(),
            PLACES.iter().position(|place| *place == init.jwt.place).unwrap_or(0),
            window,
            cx,
        );
        let jwt_secret_base64 = init.jwt.secret_base64;
        let (jwt_sym_secret, jwt_pem_secret) = if init.jwt.algorithm.is_symmetric() {
            (init.jwt.secret.clone(), String::new())
        } else {
            (String::new(), init.jwt.secret.clone())
        };
        let jwt_private_key = pem_editor(
            jwt_pem_secret,
            t!("editor.auth_jwt_private_key_placeholder").to_string(),
            &hints,
            window,
            cx,
        );
        let jwt_payload = json_editor(init.jwt.payload.clone(), None, &hints, window, cx);
        let jwt_header = json_editor(init.jwt.header.clone(), Some(r#"{"kid": ""}"#), &hints, window, cx);
        let templated = build_templated_inputs(&init, jwt_sym_secret, window, cx);
        let redirect_port = field_input(
            match init.oauth.redirect_port {
                0 => String::new(),
                port => port.to_string(),
            },
            t!("editor.auth_redirect_port_placeholder").to_string(),
            false,
            window,
            cx,
        );
        let key_name = field_input(init.name, t!("editor.auth_key_name").to_string(), false, window, cx);
        let mut editor = Self {
            owner,
            workspace,
            kinds,
            kind,
            place,
            grant,
            client_auth,
            oauth_alg,
            jwt_algorithm,
            jwt_place,
            jwt_secret_base64,
            jwt_private_key,
            jwt_payload,
            jwt_header,
            templated,
            redirect_port,
            key_name,
            hints,
            menu: None,
            hints_later: None,
            authorizing: None,
            note: None,
            _subscriptions: Vec::new(),
        };
        editor._subscriptions = editor.subscribe_controls(cx);
        editor
    }

    fn subscribe_controls(&self, cx: &mut Context<Self>) -> Vec<Subscription> {
        let mut subscriptions = vec![cx.observe(&self.workspace, |_, _, cx| cx.notify())];
        for select in [
            &self.kind,
            &self.place,
            &self.grant,
            &self.client_auth,
            &self.oauth_alg,
            &self.jwt_algorithm,
            &self.jwt_place,
        ] {
            let clear_menu = select == &self.kind;
            subscriptions.push(
                cx.subscribe(select, move |this, _, event: &SelectEvent<Vec<Choice>>, cx| {
                    if let SelectEvent::Confirm(Some(_)) = event {
                        if clear_menu {
                            this.menu = None;
                        }
                        this.write(cx);
                    }
                }),
            );
        }
        for input in [&self.key_name, &self.redirect_port] {
            subscriptions.push(cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.write(cx);
                }
            }));
        }
        for editor in [&self.jwt_private_key, &self.jwt_payload, &self.jwt_header] {
            subscriptions.push(cx.subscribe(editor, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.write(cx);
                }
            }));
        }
        for input in &self.templated {
            subscriptions.push(cx.subscribe(input, |this, input, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.write(cx);
                    this.refresh_hints(&input, cx);
                }
                InputEvent::Blur => this.close_hints(&input, cx),
                _ => {}
            }));
        }
        subscriptions
    }

    fn kind_now(&self, cx: &App) -> AuthKind {
        let index = self.kind.read(cx).selected_value().copied().unwrap_or(0);
        self.kinds.get(index).copied().unwrap_or(self.kinds[0])
    }

    /// What the fields say, as it is kept.
    pub fn auth(&self, cx: &App) -> Auth {
        let auth = self.chosen(cx);
        match (&self.owner, auth) {
            (AuthFor::Project, Auth::None) => Auth::Inherit,
            (_, auth) => auth,
        }
    }

    fn chosen(&self, cx: &App) -> Auth {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        match self.kind_now(cx) {
            AuthKind::Inherit => Auth::Inherit,
            AuthKind::None => Auth::None,
            AuthKind::Basic => Auth::Basic {
                username: text(&self.templated[USERNAME]),
                password: text(&self.templated[PASSWORD]),
            },
            AuthKind::Bearer => Auth::Bearer {
                token: text(&self.templated[TOKEN]),
            },
            AuthKind::JwtBearer => {
                let algorithm = self.jwt_algorithm_now(cx);
                let secret = if algorithm.is_symmetric() {
                    text(&self.templated[JWT_SECRET])
                } else {
                    self.jwt_private_key.read(cx).value().to_string()
                };
                Auth::from(JwtBearer {
                    algorithm,
                    secret,
                    secret_base64: algorithm.is_symmetric() && self.jwt_secret_base64,
                    payload: self.jwt_payload.read(cx).value().to_string(),
                    header: self.jwt_header.read(cx).value().to_string(),
                    place: PLACES[self.jwt_place.read(cx).selected_value().copied().unwrap_or(0).min(1)],
                    prefix: text(&self.templated[JWT_PREFIX]),
                    query_param: text(&self.templated[JWT_QUERY_PARAM]),
                })
            }
            AuthKind::Digest => Auth::Digest {
                username: text(&self.templated[USERNAME]),
                password: text(&self.templated[PASSWORD]),
            },
            AuthKind::ApiKey => Auth::ApiKey {
                name: text(&self.key_name),
                value: text(&self.templated[KEY_VALUE]),
                place: PLACES[self.place.read(cx).selected_value().copied().unwrap_or(0).min(1)],
            },
            AuthKind::OAuth2 => self.chosen_oauth(cx),
            AuthKind::AwsSigV4 => Auth::from(AwsSigV4 {
                access_key: text(&self.templated[AWS_ACCESS_KEY]),
                secret_key: text(&self.templated[AWS_SECRET_KEY]),
                session_token: text(&self.templated[AWS_SESSION_TOKEN]),
                region: text(&self.templated[AWS_REGION]),
                service: text(&self.templated[AWS_SERVICE]),
            }),
        }
    }

    fn chosen_oauth(&self, cx: &App) -> Auth {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let grant = self.grant_now(cx);
        let client_auth = self.client_auth_now(cx);
        let password = grant == Grant::Password;
        let browser = grant.uses_browser();
        let implicit = grant == Grant::Implicit;
        let device = grant == Grant::DeviceCode;
        let private_key_jwt = !implicit && client_auth == ClientAuth::PrivateKeyJwt;
        let user = |field: usize| {
            if password {
                text(&self.templated[field])
            } else {
                String::new()
            }
        };
        Auth::from(OAuth2 {
            grant,
            token_url: if implicit {
                String::new()
            } else {
                text(&self.templated[TOKEN_URL])
            },
            authorization_url: if browser {
                text(&self.templated[AUTHORIZATION_URL])
            } else {
                String::new()
            },
            device_authorization_url: if device {
                text(&self.templated[DEVICE_AUTHORIZATION_URL])
            } else {
                String::new()
            },
            redirect_port: if browser { self.port_now(cx) } else { 0 },
            client_id: text(&self.templated[CLIENT_ID]),
            client_secret: if implicit || private_key_jwt {
                String::new()
            } else {
                text(&self.templated[CLIENT_SECRET])
            },
            client_assertion_alg: self.oauth_alg_now(cx),
            client_private_key: if private_key_jwt {
                text(&self.templated[CLIENT_PRIVATE_KEY])
            } else {
                String::new()
            },
            client_key_id: if private_key_jwt {
                text(&self.templated[CLIENT_KEY_ID])
            } else {
                String::new()
            },
            username: user(USERNAME),
            password: user(PASSWORD),
            scope: text(&self.templated[SCOPE]),
            audience: text(&self.templated[AUDIENCE]),
            resource: text(&self.templated[RESOURCE]),
            client_auth,
        })
    }

    fn grant_now(&self, cx: &App) -> Grant {
        let index = self.grant.read(cx).selected_value().copied().unwrap_or(0);
        GRANTS[index.min(GRANTS.len() - 1)]
    }

    fn client_auth_now(&self, cx: &App) -> ClientAuth {
        let index = self.client_auth.read(cx).selected_value().copied().unwrap_or(0);
        CLIENT_AUTHS[index.min(CLIENT_AUTHS.len() - 1)]
    }

    fn oauth_alg_now(&self, cx: &App) -> JwtAlgorithm {
        let index = self.oauth_alg.read(cx).selected_value().copied().unwrap_or(0);
        JwtAlgorithm::ASYMMETRIC[index.min(JwtAlgorithm::ASYMMETRIC.len() - 1)]
    }

    fn jwt_algorithm_now(&self, cx: &App) -> JwtAlgorithm {
        let index = self.jwt_algorithm.read(cx).selected_value().copied().unwrap_or(0);
        JwtAlgorithm::ALL[index.min(JwtAlgorithm::ALL.len() - 1)]
    }

    fn port_now(&self, cx: &App) -> u16 {
        let text = self.redirect_port.read(cx).value().trim().to_string();
        if text.is_empty() { 0 } else { text.parse().unwrap_or(0) }
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        if let AuthFor::Api(api) = &self.owner {
            let auth = self.auth(cx);
            api.update(cx, |api, cx| api.set_auth(auth, cx));
        }
        cx.notify();
    }

    fn shadowed_note(&self, grpc: bool, cx: &App) -> Option<String> {
        let AuthFor::Api(api) = &self.owner else {
            return None;
        };
        let request = api.read(cx).request();
        let inherited = self.workspace.read(cx).inherited(&self.api_id(cx)?);
        let (header, name) = inherited
            .auth(&request.auth)
            .shadowed(&request.headers, &request.query, !grpc)?;
        let list = match header {
            true => t!("editor.headers"),
            false => t!("editor.query"),
        };
        Some(t!("editor.auth_shadowed", list = list, name = name).to_string())
    }

    fn about_note(&self, kind: AuthKind, grpc: bool, cx: &App) -> SharedString {
        match kind {
            AuthKind::Inherit => self.inherited_note(cx).unwrap_or_default().into(),
            AuthKind::None if matches!(self.owner, AuthFor::Project) => t!("editor.auth_none_project_hint"),
            AuthKind::None => t!("editor.auth_none_hint"),
            AuthKind::Basic => t!("editor.auth_basic_hint"),
            AuthKind::Digest => t!("editor.auth_digest_hint"),
            AuthKind::Bearer => t!("editor.auth_bearer_hint"),
            AuthKind::JwtBearer => t!("editor.auth_jwt_bearer_hint"),
            AuthKind::ApiKey if grpc => t!("editor.auth_api_key_grpc_hint"),
            AuthKind::ApiKey => t!("editor.auth_api_key_hint"),
            AuthKind::OAuth2 => t!("editor.auth_oauth2_hint"),
            AuthKind::AwsSigV4 => t!("editor.auth_aws_sigv4_hint"),
        }
        .to_string()
        .into()
    }

    fn api_id(&self, cx: &App) -> Option<ItemId> {
        match &self.owner {
            AuthFor::Api(api) => Some(api.read(cx).api().clone()),
            AuthFor::Folder(_) | AuthFor::Project => None,
        }
    }

    fn inherited_note(&self, cx: &App) -> Option<String> {
        let item = match &self.owner {
            AuthFor::Api(api) => api.read(cx).api().clone(),
            AuthFor::Folder(id) => id.clone(),
            AuthFor::Project => return None,
        };
        let inherited = self.workspace.read(cx).inherited(&item);
        let kind = kind_label(inherited.auth.kind());
        Some(
            match (&inherited.from, inherited.auth.signs()) {
                (AuthSource::Folder { name, .. }, true) => t!("editor.auth_from_folder", name = name, kind = kind),
                (AuthSource::Project, true) => t!("editor.auth_from_project", kind = kind),
                (AuthSource::Folder { name, .. }, false) => t!("editor.auth_folder_sends_none", name = name),
                (AuthSource::Project, false) => t!("editor.auth_nothing_above"),
            }
            .to_string(),
        )
    }

    fn refresh_hints(&mut self, input: &Entity<InputState>, cx: &mut Context<Self>) {
        let Some(field) = self.templated.iter().position(|each| each == input) else {
            return;
        };
        let (text, caret) = {
            let state = input.read(cx);
            (state.value().to_string(), state.cursor())
        };
        self.hints_later = None;
        match self.hints.hints(&text, caret, cx) {
            Hints::Now(hints) => self.menu = FieldHints::new(field, hints),
            Hints::Later(hints) => {
                self.menu = None;
                let input = input.downgrade();
                self.hints_later = Some(cx.spawn(async move |this, cx| {
                    let hints = hints.await;
                    let _ = this.update(cx, |this, cx| {
                        let Some(input) = input.upgrade() else { return };
                        let state = input.read(cx);
                        if state.value().as_ref() != text || state.cursor() != caret {
                            return;
                        }
                        this.menu = FieldHints::new(field, hints);
                        cx.notify();
                    });
                }));
            }
        }
        cx.notify();
    }

    fn close_hints(&mut self, input: &Entity<InputState>, cx: &mut Context<Self>) {
        let open = self.menu.as_ref().map(|menu| menu.field);
        if open.is_some_and(|field| self.templated.get(field) == Some(input)) {
            self.menu = None;
            cx.notify();
        }
    }

    fn hint_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        let field = menu.field;
        match menu.key(event) {
            HintKey::Moved => cx.stop_propagation(),
            HintKey::Choose(hint) => {
                cx.stop_propagation();
                self.choose_hint(field, hint, window, cx);
            }
            HintKey::Close => {
                cx.stop_propagation();
                self.menu = None;
            }
            HintKey::Leave => self.menu = None,
            HintKey::Pass => return,
        }
        cx.notify();
    }

    fn choose_hint(&mut self, field: usize, hint: Hint, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(input) = self.templated.get(field).cloned() {
            template_hints::apply(&input, &hint, window, cx);
        }
        cx.notify();
    }

    pub(super) fn templated_field(&self, field: usize, cx: &mut Context<Self>) -> AnyElement {
        let input = &self.templated[field];
        let masked = fields::is_secret_field(field);
        let view = cx.entity().downgrade();
        div()
            .w_full()
            .relative()
            .child(design::form_input(Input::new(input)).when(masked, |input| input.mask_toggle()))
            .when_some(self.menu.as_ref().filter(|menu| menu.field == field), |cell, menu| {
                cell.capture_key_down(
                    cx.listener(|this, event: &KeyDownEvent, window, cx| this.hint_key(event, window, cx)),
                )
                .child(menu.render(
                    move |hint, window, cx| {
                        let _ = view.update(cx, |this, cx| this.choose_hint(field, hint, window, cx));
                    },
                    cx,
                ))
            })
            .into_any_element()
    }
}

impl Render for AuthEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grpc = matches!(
            &self.owner,
            AuthFor::Api(api) if api.read(cx).request().method == HttpMethod::Grpc
        );
        let shadowed = self.shadowed_note(grpc, cx);
        let kind = self.kind_now(cx);
        let about = self.about_note(kind, grpc, cx);
        let narrow = |select: Select<Vec<Choice>>| div().w(rems(13.)).child(design::form_select(select));
        let mut rows = vec![fields::row(
            t!("editor.auth_kind").to_string(),
            narrow(Select::new(&self.kind)),
        )];
        match kind {
            AuthKind::Basic | AuthKind::Digest => {
                rows.push(fields::row(
                    t!("editor.user").to_string(),
                    self.templated_field(USERNAME, cx),
                ));
                rows.push(fields::row(
                    t!("editor.password").to_string(),
                    self.templated_field(PASSWORD, cx),
                ));
            }
            AuthKind::Bearer => rows.push(fields::row(
                t!("editor.auth_token").to_string(),
                self.templated_field(TOKEN, cx),
            )),
            AuthKind::JwtBearer => render_jwt_rows(self, grpc, cx, &mut rows),
            AuthKind::ApiKey => {
                rows.push(fields::row(
                    t!("editor.auth_key_name").to_string(),
                    design::form_input(Input::new(&self.key_name)),
                ));
                rows.push(fields::row(
                    t!("editor.auth_key_value").to_string(),
                    self.templated_field(KEY_VALUE, cx),
                ));
                if !grpc {
                    rows.push(fields::row(
                        t!("editor.auth_place").to_string(),
                        narrow(Select::new(&self.place)),
                    ));
                }
            }
            AuthKind::OAuth2 => render_oauth_rows(self, cx, &mut rows),
            AuthKind::AwsSigV4 => {
                for (label, field) in [
                    (t!("editor.auth_aws_access_key"), AWS_ACCESS_KEY),
                    (t!("editor.auth_aws_secret_key"), AWS_SECRET_KEY),
                    (t!("editor.auth_aws_session_token"), AWS_SESSION_TOKEN),
                    (t!("editor.auth_aws_region"), AWS_REGION),
                    (t!("editor.auth_aws_service"), AWS_SERVICE),
                ] {
                    rows.push(fields::row(label.to_string(), self.templated_field(field, cx)));
                }
            }
            AuthKind::Inherit | AuthKind::None => {}
        }
        let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
        let signs = !matches!(kind, AuthKind::Inherit | AuthKind::None);
        v_flex()
            .gap_3()
            .child(rows.remove(0))
            .child(div().text_xs().text_color(muted).child(about))
            .children(rows)
            .children(shadowed.map(|text| div().text_xs().text_color(warning).child(text)))
            .when(signs, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("editor.auth_hint").to_string()),
                )
            })
    }
}
