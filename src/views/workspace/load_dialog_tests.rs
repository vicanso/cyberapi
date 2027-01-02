use super::*;
use crate::Extras;
use crate::states::AppStore;
use cyberapi_core::assertions::{Assertion, Op, Subject};
use cyberapi_core::prefs::AppPrefs;
use cyberapi_core::run_plan::{RunPlan, RunPlanStep};
use cyberapi_http::{Exchange, HttpEngine, PreparedRequest, SendFuture};
use cyberapi_store::{MemoryStore, NewCollection};
use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext, size};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

struct SlowOkEngine;

impl HttpEngine for SlowOkEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(async {
            Ok(Exchange {
                status: 200,
                body: br#"{"ok":true}"#.to_vec(),
                body_size: 11,
                ..Default::default()
            })
        })
    }
}

#[gpui_kit::test]
async fn load_view_renders_charts_toggles_metric_and_exports_reports(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let storage = MemoryStore::new().storage();
    cx.update(|cx| {
        AppStore::init(
            storage.clone(),
            Arc::new(SlowOkEngine),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let collection = storage
        .collections()
        .create(NewCollection {
            name: "LoadDemo".into(),
            ..Default::default()
        })
        .await
        .expect("create");
    let workspace = cx.new(|cx| {
        let sender = AppStore::global(cx).sender(cx);
        WorkspaceState::new(sender, collection, cx)
    });
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| ws.create_api(None, "Get Orders".into(), cx));
    cx.run_until_parked();
    let api_id = workspace.read_with(cx, |ws, _| ws.tabs()[0].id.clone());
    let api = workspace.read_with(cx, |ws, _| ws.kept_api(&api_id).cloned().expect("kept"));
    api.update(cx, |api, cx| {
        api.set_uri("http://load.test/orders".into(), cx);
        api.add_assertions(
            vec![Assertion {
                subject: Subject::Status,
                op: Op::Equals,
                expected: "200".into(),
                ..Default::default()
            }],
            cx,
        );
    });
    cx.run_until_parked();

    let saved_plan = workspace.update(cx, |ws, cx| {
        ws.save_run_plan(
            RunPlan {
                id: String::new(),
                name: "Orders Flow".into(),
                description: String::new(),
                steps: vec![RunPlanStep {
                    id: String::new(),
                    api: api_id.clone(),
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            cx,
        )
        .expect("plan")
    });
    cx.run_until_parked();

    let mut view_holder = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(900.), px(600.)), |window, cx| {
            let lv = cx.new(|cx| {
                LoadView::new(
                    workspace.clone(),
                    Some(api_id.clone()),
                    LoadTargetKind::Api(api_id.clone()),
                    "Get Orders".into(),
                    window,
                    cx,
                )
            });
            view_holder = Some(lv.clone());
            Root::new(lv, window, cx)
        })
        .into();
    let view = view_holder.expect("load view");
    cx.run_until_parked();

    // Verify 200 concurrency accepted, high-concurrency warning > 50, ramp-up validation, and RunPlan switching.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |v, cx| {
            v.senders.update(cx, |input, cx| input.set_value("120", window, cx));
            v.ramp_up.update(cx, |input, cx| input.set_value("4", window, cx));
            v.assertion_sample = AssertionSample::All;
            let plan = v.plan(cx).expect("200 concurrency plan valid");
            assert_eq!(plan.senders, 120);
            assert_eq!(plan.ramp_up_secs, 4);
            assert_eq!(plan.assertion_sample, AssertionSample::All);
            assert!(v.parsed_senders(cx).is_some_and(|n| n > HIGH_SENDERS_WARN));
            v.select_target(LoadTargetKind::Plan(saved_plan.id.clone()), window, cx);
            assert_eq!(v.display_name(cx), "Orders Flow");
        });
        window.render_frame(cx);
    })
    .expect("validate controls");

    let load = view.read_with(cx, |v, _| v.load.clone());
    load.update(cx, |load, cx| {
        load.start(
            Plan {
                senders: 2,
                limit: Limit::Count(20),
                ramp_up_secs: 0,
                assertion_sample: AssertionSample::All,
            },
            HashMap::new(),
            cx,
        );
    });
    for _ in 0..50 {
        cx.run_until_parked();
        if !load.read_with(cx, |l, _| l.running()) {
            break;
        }
        cx.executor().advance_clock(Duration::from_millis(300));
    }

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let load_ref = load.read(cx);
        assert_eq!(load_ref.summary().sent, 20);
        assert_eq!(load_ref.summary().assertions_checked, 20);
        assert_eq!(load_ref.summary().assertions_failed, 0);
        assert!(!load_ref.histogram().is_empty());
        assert!(!load_ref.timeline().is_empty());

        let csv = load_ref.export_csv().expect("csv report");
        assert!(csv.starts_with("offset_ms,step,status,grpc_status,duration_us,bytes,assertion_result,error\n"));
        assert!(csv.contains(",Get Orders,200,,"));

        let json = load_ref.export_json("Orders Flow").expect("json report");
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(parsed["summary"]["sent"], 20);
        assert_eq!(parsed["summary"]["assertionsChecked"], 20);
        assert!(!parsed["histogram"].as_array().expect("histogram").is_empty());
        assert!(!parsed["timeline"].as_array().expect("timeline").is_empty());

        let html = load_ref.export_html("Orders Flow").expect("html report");
        assert!(html.contains("<svg "));
        assert!(html.contains("Orders Flow"));
        assert!(html.contains("Assertion Pass Rate"));

        view.update(cx, |v, cx| {
            v.metric = TimelineMetric::Latency;
            cx.notify();
        });
        window.render_frame(cx);

        // Dark 18px narrow 900x600 pass + high concurrency warning + export buttons.
        gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, Some(window), cx);
        gpui_kit::component::Theme::global_mut(cx).font_size = px(18.);
        window.render_frame(cx);

        assert!(window.find("load-export-csv").bounds().size.width > px(0.));
        assert!(window.find("load-export-json").bounds().size.width > px(0.));
        assert!(window.find("load-export-html").bounds().size.width > px(0.));
    })
    .expect("render load view");
}

#[gpui_kit::test]
async fn load_plan_dialog_and_run_dialog_button_work_together(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let storage = MemoryStore::new().storage();
    cx.update(|cx| {
        AppStore::init(
            storage.clone(),
            Arc::new(SlowOkEngine),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let collection = storage
        .collections()
        .create(NewCollection {
            name: "RunToLoad".into(),
            ..Default::default()
        })
        .await
        .expect("create");
    let workspace = cx.new(|cx| {
        let sender = AppStore::global(cx).sender(cx);
        WorkspaceState::new(sender, collection, cx)
    });
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| ws.create_api(None, "Ping".into(), cx));
    cx.run_until_parked();
    let api_id = workspace.read_with(cx, |ws, _| ws.tabs()[0].id.clone());
    let saved_plan = workspace.update(cx, |ws, cx| {
        ws.save_run_plan(
            RunPlan {
                id: String::new(),
                name: "Ping Plan".into(),
                description: String::new(),
                steps: vec![RunPlanStep {
                    id: String::new(),
                    api: api_id.clone(),
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            cx,
        )
        .expect("plan")
    });
    cx.run_until_parked();

    let window: AnyWindowHandle = cx
        .open_window(size(px(900.), px(600.)), |window, cx| {
            Root::new(cx.new(|_| gpui_kit::Empty), window, cx)
        })
        .into();
    cx.run_until_parked();

    cx.update_window(window, |_, window, cx| {
        open_load_plan_dialog(
            workspace.clone(),
            LoadTargetKind::Plan(saved_plan.id.clone()),
            Some(api_id.clone()),
            window,
            cx,
        );
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(window.find("load-target-pick").bounds().size.width > px(0.));
        assert!(window.find("load-assertion-sample").bounds().size.width > px(0.));
        let start_h = f32::from(window.find("load-start").bounds().size.height);
        let close_h = f32::from(window.find("load-close").bounds().size.height);
        assert!((start_h - close_h).abs() <= 0.5, "start={start_h}, close={close_h}");
        window.close_dialog(cx);
    })
    .expect("open load plan dialog");
}

#[gpui_kit::test]
async fn load_view_controls_share_exact_form_height_at_14px_and_18px(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let storage = MemoryStore::new().storage();
    cx.update(|cx| {
        AppStore::init(
            storage.clone(),
            Arc::new(SlowOkEngine),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let collection = storage
        .collections()
        .create(NewCollection {
            name: "SizingLoad".into(),
            ..Default::default()
        })
        .await
        .expect("create");
    let workspace = cx.new(|cx| {
        let sender = AppStore::global(cx).sender(cx);
        WorkspaceState::new(sender, collection, cx)
    });
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| ws.create_api(None, "Check".into(), cx));
    cx.run_until_parked();
    let api_id = workspace.read_with(cx, |ws, _| ws.tabs()[0].id.clone());

    let mut view_holder = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(900.), px(680.)), |window, cx| {
            let lv = cx.new(|cx| {
                LoadView::new(
                    workspace.clone(),
                    Some(api_id.clone()),
                    LoadTargetKind::Api(api_id.clone()),
                    "Check".into(),
                    window,
                    cx,
                )
            });
            view_holder = Some(lv.clone());
            Root::new(lv, window, cx)
        })
        .into();
    let view = view_holder.expect("load view");
    cx.run_until_parked();

    for ui_px in [14.0_f32, 18.0] {
        cx.update_window(window, |_, window, cx| {
            gpui_kit::component::Theme::global_mut(cx).font_size = px(ui_px);
            window.set_rem_size(px(ui_px));
            window.render_frame(cx);

            let senders_id = view.read(cx).senders.entity_id();
            let target_h = f32::from(window.find("load-target-pick").bounds().size.height);
            let sample_h = f32::from(window.find("load-assertion-sample").bounds().size.height);
            let limit_h = f32::from(window.find(("load-limit", 0usize)).bounds().size.height);
            let senders_h = f32::from(window.find(("input", senders_id)).bounds().size.height);
            let start_h = f32::from(window.find("load-start").bounds().size.height);
            let expected = 2.0 * ui_px;

            for (name, h) in [
                ("load-target-pick", target_h),
                ("load-assertion-sample", sample_h),
                ("load-limit-0", limit_h),
                ("senders-input", senders_h),
                ("load-start", start_h),
            ] {
                assert!(
                    (h - expected).abs() <= 1.0,
                    "ui={ui_px}: {name} height={h}, expected ~{expected}"
                );
                assert!(
                    (h - target_h).abs() <= 0.5,
                    "ui={ui_px}: {name} ({h}) must equal load-target-pick ({target_h})"
                );
            }
        })
        .expect("verify LoadView uniform control height");
    }
}
