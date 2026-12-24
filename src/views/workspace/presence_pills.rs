//! Compact avatar/initial presence pills for shared server APIs in
//! `tree_panel` and `tabs`.

use crate::views::design::tabular_nums;
use cyberapi_core::ItemId;
use cyberapi_core::presence::ApiViewer;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, ColorName, StyledExt as _, h_flex};
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use rust_i18n::t;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

const PALETTE: [ColorName; 6] = [
    ColorName::Blue,
    ColorName::Green,
    ColorName::Amber,
    ColorName::Purple,
    ColorName::Orange,
    ColorName::Red,
];

/// Renders up to `max_visible` circular teammate initial pills plus an
/// optional `+N` overflow badge, with a tooltip listing all `AccountInfo::label()`s.
pub(super) fn render_presence_pills(
    prefix: &str,
    item_id: &ItemId,
    viewers: &[&ApiViewer],
    max_visible: usize,
    cx: &App,
) -> Option<AnyElement> {
    if viewers.is_empty() || max_visible == 0 {
        return None;
    }
    let theme = cx.theme();
    let is_dark = theme.mode.is_dark();
    let border_ring = theme.background;
    let shown = viewers.iter().take(max_visible);
    let extra = viewers.len().saturating_sub(max_visible);
    let tip = viewing_tooltip(viewers);
    let id = ElementId::from(SharedString::from(format!("{prefix}-{item_id}")));

    let mut strip = h_flex()
        .id(id)
        .flex_none()
        .items_center()
        .gap_0p5()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));

    for viewer in shown {
        let hue = palette_color(viewer.account.as_str());
        let bg = hue
            .scale(if is_dark { 400 } else { 500 })
            .opacity(if is_dark { 0.28 } else { 0.2 });
        let fg = hue.scale(if is_dark { 300 } else { 700 });
        strip = strip.child(
            div()
                .flex_none()
                .size(px(16.))
                .rounded_full()
                .border_1()
                .border_color(border_ring)
                .bg(bg)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(9.5))
                .font_bold()
                .text_color(fg)
                .child(viewer.initial()),
        );
    }

    if extra > 0 {
        strip = strip.child(
            div()
                .flex_none()
                .h(px(16.))
                .px_1()
                .rounded_full()
                .border_1()
                .border_color(border_ring)
                .bg(theme.secondary)
                .flex()
                .items_center()
                .justify_center()
                .font_features(tabular_nums())
                .text_size(px(9.))
                .font_semibold()
                .text_color(theme.muted_foreground)
                .child(format!("+{extra}")),
        );
    }

    Some(strip.test_support().into_any_element())
}

fn palette_color(account: &str) -> ColorName {
    let mut hasher = DefaultHasher::new();
    account.hash(&mut hasher);
    PALETTE[(hasher.finish() as usize) % PALETTE.len()]
}

pub(super) fn viewing_tooltip(viewers: &[&ApiViewer]) -> String {
    let labels: Vec<&str> = viewers.iter().map(|v| v.label()).collect();
    if labels.len() == 1 {
        t!("presence.viewing_single", name = labels[0]).to_string()
    } else {
        t!(
            "presence.viewing_many",
            names = labels.join(&t!("workspace.list_separator"))
        )
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::states::{ServerCopy, WorkspaceState};
    use crate::views::workspace::tabs::TabsBar;
    use crate::views::workspace::tree_panel::TreePanel;
    use cyberapi_core::AccountId;
    use cyberapi_core::prefs::SendPrefs;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_service::Sender;
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::{Root, Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Entity, Render, TestAppContext, Window, size};
    use std::sync::Arc;

    struct DummyEngine;
    impl HttpEngine for DummyEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct SplitHarness {
        tree: Entity<TreePanel>,
        tabs: Entity<TabsBar>,
    }

    impl Render for SplitHarness {
        fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            h_flex()
                .w(px(800.))
                .h(px(480.))
                .child(div().w(px(260.)).h(px(480.)).child(self.tree.clone()))
                .child(div().flex_1().min_w_0().h(px(36.)).child(self.tabs.clone()))
        }
    }

    #[gpui_kit::test]
    async fn tree_and_tabs_render_presence_pills_and_overflow_in_light_and_dark(cx: &mut TestAppContext) {
        let storage = MemoryStore::new().storage();
        let col = storage
            .collections()
            .create(NewCollection {
                name: "Shared".into(),
                ..Default::default()
            })
            .await
            .expect("col");
        let a1 = storage
            .tree()
            .create_api(col.id.clone(), None, "Get Users".into())
            .await
            .expect("a1")
            .item;
        let col = storage.collections().get(col.id.clone()).await.expect("get");
        let sender = Sender {
            storage: storage.clone(),
            engine: Arc::new(DummyEngine),
            files: Arc::new(cyberapi_core::template::NoFiles("none")),
            env: Arc::new(cyberapi_core::template::NoEnv("none")),
            op: Arc::new(cyberapi_core::template::NoOp("none")),
            user_agent: "CyberAPI/test".into(),
            timeouts: Default::default(),
            sending: SendPrefs::default(),
            inherited: Default::default(),
            environment: None,
            tokens: Default::default(),
            secrets: Default::default(),
            runtime: Vec::new(),
            cookie_scope: Default::default(),
            scripts: Default::default(),
        };
        let ws = cx.new(|cx| {
            let copy = ServerCopy::page(&col, "alice".into());
            WorkspaceState::server_copy(sender, col.clone(), storage.clone(), copy, cx)
        });
        cx.run_until_parked();
        ws.update(cx, |s, cx| s.select(&a1.id, cx));
        cx.run_until_parked();
        ws.update(cx, |s, cx| s.create_api(None, "Local Draft".into(), cx));
        cx.run_until_parked();
        let local_api = ws.read_with(cx, |s, _| s.selected().cloned()).expect("local api");
        ws.update(cx, |s, cx| s.set_local(&local_api, true, cx));
        cx.run_until_parked();
        ws.update(cx, |s, cx| {
            s.set_peers_for_test(
                vec![
                    ApiViewer {
                        account: AccountId::new("u1"),
                        name: "ann".into(),
                        display_name: "Ann Admin".into(),
                        api: Some(a1.id.clone()),
                    },
                    ApiViewer {
                        account: AccountId::new("u2"),
                        name: "bob".into(),
                        display_name: "".into(),
                        api: Some(a1.id.clone()),
                    },
                    ApiViewer {
                        account: AccountId::new("u3"),
                        name: "cara".into(),
                        display_name: "Cara".into(),
                        api: Some(a1.id.clone()),
                    },
                    ApiViewer {
                        account: AccountId::new("u4"),
                        name: "dan".into(),
                        display_name: "Dan".into(),
                        api: Some(local_api.clone()),
                    },
                ],
                cx,
            );
        });
        cx.run_until_parked();

        let tree_id: &'static str = Box::leak(format!("tree-presence-{}", a1.id).into_boxed_str());
        let tab_id: &'static str = Box::leak(format!("tab-presence-{}", a1.id).into_boxed_str());
        let local_tree_id: &'static str = Box::leak(format!("tree-presence-{local_api}").into_boxed_str());
        let local_tab_id: &'static str = Box::leak(format!("tab-presence-{local_api}").into_boxed_str());
        let viewers_cloned: Vec<ApiViewer> =
            ws.read_with(cx, |s, _| s.viewers_for(&a1.id).into_iter().cloned().collect());
        let viewer_refs: Vec<&ApiViewer> = viewers_cloned.iter().collect();
        let tip = viewing_tooltip(&viewer_refs);
        assert!(tip.contains("Ann Admin") && tip.contains("bob") && tip.contains("Cara"));

        for dark in [false, true] {
            cx.update(|cx| {
                gpui_kit::init(cx);
                crate::states::AppStore::init(
                    storage.clone(),
                    Arc::new(DummyEngine),
                    Default::default(),
                    Default::default(),
                    cx,
                );
                Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
            });
            let ws_clone = ws.clone();
            let handle: gpui_kit::AnyWindowHandle = cx
                .open_window(size(px(800.), px(480.)), |window, cx| {
                    let tree = cx.new(|cx| TreePanel::new(ws_clone.clone(), window, cx));
                    let tabs = cx.new(|cx| TabsBar::new(ws_clone, cx));
                    let harness = cx.new(|_| SplitHarness { tree, tabs });
                    Root::new(harness, window, cx)
                })
                .into();
            cx.run_until_parked();

            let (has_tree, has_tab, has_local_tree, has_local_tab) = cx
                .update_window(handle, |_, window, cx| {
                    window.render_frame(cx);
                    window.render_frame(cx);
                    (
                        window.try_find(tree_id).is_some(),
                        window.try_find(tab_id).is_some(),
                        window.try_find(local_tree_id).is_some(),
                        window.try_find(local_tab_id).is_some(),
                    )
                })
                .expect("window");
            assert!(has_tree, "tree presence pill renders (dark={dark})");
            assert!(has_tab, "tab presence pill renders (dark={dark})");
            assert!(
                !has_local_tree,
                "local_only tree row hides presence pills (dark={dark})"
            );
            assert!(!has_local_tab, "local_only tab hides presence pills (dark={dark})");
        }
    }
}
