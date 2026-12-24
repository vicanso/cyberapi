use super::*;
use cyberapi_core::CollectionId;
use cyberapi_core::merge::merge_configs;
use cyberapi_core::model::{ApiCategory, ApiSetting, Collection, Folder, HttpMethod, HttpRequest};
use cyberapi_core::sync::ProjectConfig;
use gpui_kit::component::{Root, Theme, ThemeMode};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext, div, px, size};
use std::cell::RefCell;

struct EmptyRoot;

impl Render for EmptyRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

fn api(id: &str, name: &str, uri: &str) -> ApiSetting {
    ApiSetting {
        id: id.into(),
        collection: "shop".into(),
        name: name.into(),
        category: ApiCategory::Http,
        request: HttpRequest {
            method: HttpMethod::Get,
            uri: uri.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn two_conflicts_prepared() -> PreparedMerge {
    let base = ProjectConfig {
        name: "Shop".into(),
        apis: vec![
            api("a1", "Login", "https://base.test/login"),
            api("a2", "Logout", "https://base.test/logout"),
        ],
        top_order: vec!["a1".into(), "a2".into()],
        ..Default::default()
    };
    let mut mine = base.clone();
    mine.apis[0].request.uri = "https://mine.test/login".into();
    mine.apis.push(api("a3", "Mine Extra", "https://mine.test/extra"));
    mine.top_order.push("a3".into());

    let mut theirs = base.clone();
    theirs.name = "Server Shop".into();
    theirs.apis[0].request.uri = "https://server.test/login".into();
    theirs.apis[1].request.uri = "https://server.test/logout".into();

    // Create a second conflict: rename on both sides on base[1].
    mine.apis[1].name = "Mine Sign Out".into();
    theirs.apis[1].name = "Server Sign Out".into();

    let outcome = merge_configs(Some(&base), &mine, &theirs);
    assert_eq!(outcome.conflicts.len(), 2);

    PreparedMerge {
        collection: Collection {
            id: CollectionId::new("shop"),
            name: "Shop".into(),
            ..Default::default()
        },
        outcome,
        mine_folders: Vec::<Folder>::new(),
        theirs,
        theirs_rev: 9,
        local_count: 1,
    }
}

type AppliedCapture = Rc<RefCell<Option<(ProjectConfig, ProjectConfig, u64, usize)>>>;

fn open_window(
    width: f32,
    dark: bool,
    prepared: PreparedMerge,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, AppliedCapture) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    });
    let applied = Rc::new(RefCell::new(None));
    let capture = applied.clone();
    let handle: AnyWindowHandle = cx
        .open_window(size(px(width), px(720.)), |window, cx| {
            let root = cx.new(|_| EmptyRoot);
            Root::new(root, window, cx)
        })
        .into();
    cx.update_window(handle, |_, window, cx| {
        open_merge_conflict_dialog(prepared, window, cx, move |resolved, prev_theirs, rev, local, _| {
            *capture.borrow_mut() = Some((resolved, prev_theirs, rev, local));
        });
    })
    .expect("open conflict dialog");
    cx.run_until_parked();
    (handle, applied)
}

#[gpui_kit::test]
async fn conflict_dialog_renders_and_gates_apply_until_all_resolved(cx: &mut TestAppContext) {
    let prepared = two_conflicts_prepared();
    let (handle, applied) = open_window(980., false, prepared, cx);

    let (has_all_mine, has_all_theirs, has_apply) = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            (
                window.try_find("merge-all-mine").is_some(),
                window.try_find("merge-all-theirs").is_some(),
                window.try_find("merge-apply").is_some(),
            )
        })
        .expect("window");
    assert!(has_all_mine && has_all_theirs && has_apply);

    // Apply stays disabled while unresolved.
    cx.update_window(handle, |_, window, cx| {
        window.click("merge-apply", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "cannot apply when 0/2 resolved");
    })
    .expect("window");
    assert!(applied.borrow().is_none());

    // Pick first conflict only -> still cannot submit.
    cx.update_window(handle, |_, window, cx| {
        window.click("merge-pick-mine-0", cx);
        window.render_frame(cx);
        window.click("merge-apply", cx);
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "cannot apply when 1/2 resolved");
    })
    .expect("window");
    assert!(applied.borrow().is_none());

    // Resolve second conflict with Server's -> Apply succeeds and closes dialog.
    cx.update_window(handle, |_, window, cx| {
        window.click("merge-pick-theirs-1", cx);
        window.render_frame(cx);
        window.click("merge-apply", cx);
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
    })
    .expect("window");
    cx.run_until_parked();

    let (resolved, _, rev, local_count) = applied.borrow_mut().take().expect("applied");
    assert_eq!(rev, 9);
    assert_eq!(local_count, 1);
    assert_eq!(resolved.name, "Server Shop", "auto-merged theirs name stays");
    assert!(
        resolved.apis.iter().any(|a| a.id.as_str() == "a3"),
        "auto-merged mine api stays"
    );
    let a1 = resolved.apis.iter().find(|a| a.id.as_str() == "a1").expect("a1");
    assert_eq!(a1.request.uri, "https://mine.test/login");
    let a2 = resolved.apis.iter().find(|a| a.id.as_str() == "a2").expect("a2");
    assert_eq!(a2.name, "Server Sign Out");
    assert_eq!(
        a2.request.uri, "https://server.test/logout",
        "non-conflicting theirs uri kept"
    );
}

#[gpui_kit::test]
async fn conflict_dialog_bulk_action_and_narrow_dark_mode_render(cx: &mut TestAppContext) {
    let prepared = two_conflicts_prepared();
    let (handle, applied) = open_window(640., true, prepared, cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("merge-all-theirs").is_some());
        window.click("merge-all-theirs", cx);
        window.render_frame(cx);
        window.click("merge-apply", cx);
        window.render_frame(cx);
        assert!(!window.has_active_dialog(cx));
    })
    .expect("window");
    cx.run_until_parked();

    let (resolved, _, _, _) = applied.borrow_mut().take().expect("applied");
    let a1 = resolved.apis.iter().find(|a| a.id.as_str() == "a1").expect("a1");
    assert_eq!(a1.request.uri, "https://server.test/login");
}
