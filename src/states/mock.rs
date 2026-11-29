//! G2: a project's mock server, as its dialog runs it: started on a port
//! of this machine's loopback address (`this_build::start_mock`, the
//! desktop's alone), answering from the project's examples as they are
//! now — what answers is made again shortly after the project changes —
//! and the requests it answered, newest first. It stops when the reader
//! stops it or the project closes.

use super::WorkspaceState;
use crate::this_build;
use cyberapi_core::mock::{Heard, MAX_MOCK_DELAY_MS, MockCounts, Routes};
use futures::StreamExt as _;
use gpui_kit::{Context, Entity, Subscription, Task, WeakEntity};
use std::time::Duration;

/// The port a mock server is offered first.
pub const DEFAULT_PORT: u16 = 4010;

/// How many answered requests the log keeps.
const HEARD_KEPT: usize = 100;

/// How long the project is left to settle before what answers is made
/// again.
const REBUILD_DELAY: Duration = Duration::from_millis(300);

/// A running server, whichever build made it.
pub trait MockHandle: Send {
    /// Where it listens: `http://127.0.0.1:4010`.
    fn address(&self) -> String;
    fn set_routes(&self, routes: Routes);
    fn set_delay_ms(&self, delay_ms: u64);
}

pub struct MockState {
    workspace: WeakEntity<WorkspaceState>,
    port: u16,
    delay_ms: u64,
    server: Option<Box<dyn MockHandle>>,
    starting: bool,
    /// Why the last start failed.
    error: Option<String>,
    heard: Vec<Heard>,
    /// How many APIs answer, with examples vs response schemas.
    counts: MockCounts,
    _listening: Option<Task<()>>,
    _rebuild: Option<Task<()>>,
    _starting: Option<Task<()>>,
    _observe: Option<Subscription>,
}

impl MockState {
    pub fn new(workspace: WeakEntity<WorkspaceState>, cx: &mut Context<Self>) -> Self {
        let mock = cx.entity().downgrade();
        // Deferred so callers inside `workspace.update` (`WorkspaceState::mock`)
        // do not panic on GPUI entity re-entrancy.
        cx.defer(move |cx| {
            let _ = mock.update(cx, |this, cx| this.sync_routes(cx));
        });
        let observe = workspace
            .upgrade()
            .map(|workspace| cx.observe(&workspace, |this, _, cx| this.rebuild_later(cx)));
        Self {
            workspace,
            port: DEFAULT_PORT,
            delay_ms: 0,
            server: None,
            starting: false,
            error: None,
            heard: Vec::new(),
            counts: MockCounts::default(),
            _listening: None,
            _rebuild: None,
            _starting: None,
            _observe: observe,
        }
    }

    /// G2b: where the project's shared mock routes live on the bridge.
    pub fn server_url(&self, cx: &gpui_kit::App) -> Option<String> {
        self.workspace.upgrade()?.read(cx).server_mock_url(cx)
    }

    fn routes(&self, cx: &Context<Self>) -> Routes {
        self.workspace
            .upgrade()
            .map(|workspace| Routes::of(workspace.read(cx).tree_data()))
            .unwrap_or_default()
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn set_port(&mut self, port: u16, cx: &mut Context<Self>) {
        if self.port != port {
            self.port = port;
            cx.notify();
        }
    }

    pub fn delay_ms(&self) -> u64 {
        self.delay_ms
    }

    pub fn set_delay_ms(&mut self, delay_ms: u64, cx: &mut Context<Self>) {
        let clamped = delay_ms.min(MAX_MOCK_DELAY_MS);
        if self.delay_ms != clamped {
            self.delay_ms = clamped;
            if let Some(server) = &self.server {
                server.set_delay_ms(clamped);
            }
            cx.notify();
        }
    }

    /// Where it listens, while it runs.
    pub fn address(&self) -> Option<String> {
        self.server.as_ref().map(|server| server.address())
    }

    pub fn starting(&self) -> bool {
        self.starting
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The requests answered, newest first.
    pub fn heard(&self) -> &[Heard] {
        &self.heard
    }

    /// How many APIs answer, and how many of them have an example or schema.
    pub fn count(&self) -> (usize, usize) {
        (self.counts.apis, self.counts.answering)
    }

    /// Detailed breakdown of mockable APIs.
    pub fn counts(&self) -> MockCounts {
        self.counts
    }

    fn request_missing_bodies(
        workspace: &Entity<WorkspaceState>,
        cx: &mut Context<Self>,
        then: fn(&mut Self, &mut Context<Self>),
    ) -> bool {
        let missing = {
            let workspace = workspace.read(cx);
            !workspace.bodies_present(&workspace.apis_in(None))
        };
        if !missing {
            return false;
        }
        let mock = cx.entity().downgrade();
        workspace.update(cx, |workspace, cx| {
            let ids = workspace.apis_in(None);
            workspace.with_bodies(
                ids,
                Box::new(move |_, cx| {
                    // Defer until `WorkspaceState::update` drops its borrow so
                    // `MockState` can safely read `workspace.tree_data()`.
                    cx.defer(move |cx| {
                        let _ = mock.update(cx, then);
                    });
                }),
                cx,
            );
        });
        true
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.server.is_some() || self.starting {
            return;
        }
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        if Self::request_missing_bodies(&workspace, cx, Self::start_now) {
            return;
        }
        self.start_now(cx);
    }

    fn start_now(&mut self, cx: &mut Context<Self>) {
        if self.server.is_some() || self.starting {
            return;
        }
        self.starting = true;
        self.error = None;
        let routes = self.routes(cx);
        self.counts = routes.counts_detail();
        let (heard, mut told) = futures::channel::mpsc::unbounded();
        let starting = this_build::start_mock(self.port, routes, heard, cx);
        self._starting = Some(cx.spawn(async move |this, cx| {
            let started = starting.await;
            let _ = this.update(cx, |this, cx| {
                this.starting = false;
                match started {
                    Ok(server) => {
                        server.set_delay_ms(this.delay_ms);
                        this.server = Some(server);
                        this.heard.clear();
                    }
                    Err(why) => this.error = Some(why),
                }
                cx.notify();
            });
        }));
        self._listening = Some(cx.spawn(async move |this, cx| {
            while let Some(heard) = told.next().await {
                let kept = this.update(cx, |this, cx| {
                    this.heard.insert(0, heard);
                    this.heard.truncate(HEARD_KEPT);
                    cx.notify();
                });
                if kept.is_err() {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// Stops it: the port is free again.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.server = None;
        self._listening = None;
        self._starting = None;
        self.starting = false;
        cx.notify();
    }

    fn rebuild_now(&mut self, cx: &mut Context<Self>) {
        let routes = self.routes(cx);
        self.counts = routes.counts_detail();
        if let Some(server) = &self.server {
            server.set_routes(routes);
        }
        cx.notify();
    }

    fn sync_routes(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        if Self::request_missing_bodies(&workspace, cx, Self::rebuild_now) {
            return;
        }
        self.rebuild_now(cx);
    }

    /// The project changed: once it settles, what answers is made again.
    fn rebuild_later(&mut self, cx: &mut Context<Self>) {
        self._rebuild = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REBUILD_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.sync_routes(cx);
            });
        }));
    }
}
