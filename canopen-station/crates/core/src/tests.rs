use std::{fs, path::Path};

use axum::{
    body::{to_bytes, Body},
    http::{header, Request},
};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join(format!("station-{name}-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        Self(directory)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn app_state(directory: &Path, history: Option<&Path>) -> AppState {
    let templates = Arc::new(templates::Templates::new(directory.join("templates")));
    templates.ensure().unwrap();
    let mut args = Args::parse_from(["station-core"]);
    args.history_dir = history.map(Path::to_owned);
    let paths = args.data_paths(directory);
    AppState {
        args: Arc::new(args),
        record_dir: paths.record_dir,
        history_dir: paths.history_dir,
        monitor: Arc::default(),
        control: Arc::default(),
        serial: Arc::default(),
        logs: Arc::default(),
        recording: Arc::default(),
        notes: Arc::new(notes::NoteStore::load(directory.join("notes.json"))),
        devices: Arc::new(devices::DeviceStore::load(
            directory.join("devices.json"),
            directory.join("eds"),
        )),
        templates,
        active_template: Arc::default(),
        t0_ms: now_ms(),
        started: Instant::now(),
        snapshot: Arc::new(Mutex::new(Snapshot::new(None, 1000).unwrap())),
        tx: broadcast::channel(8).0,
    }
}

async fn request(app: &Router, method: &str, uri: &str, body: Body) -> Response {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    app.clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap()
}

async fn response_json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn device_import_distinguishes_live_nodes_from_offline_eds() {
    let directory = TestDir::new("device-import-routes");
    let state = app_state(&directory.0, None);
    let app = router(state.clone());
    let create = |value: Value| Body::from(value.to_string());

    state.snapshot.lock().unwrap().interface = Some("vcan0".into());
    let detected = json!({"name":"Detected", "node":16, "interface":"vcan0", "generation":1});
    let response = request(&app, "POST", "/api/devices", create(detected.clone())).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    state
        .monitor
        .lock()
        .unwrap()
        .receive(0x710, &[5], Duration::from_secs(2));
    let response = request(&app, "POST", "/api/devices", create(detected.clone())).await;
    assert_eq!(response.status(), StatusCode::OK);
    let imported = response_json(response).await;
    assert_eq!(
        state.devices.binding("vcan0", 16).unwrap().device,
        imported["id"].as_str().unwrap()
    );
    let mut duplicate = detected.clone();
    duplicate["name"] = json!("Duplicate");
    let response = request(&app, "POST", "/api/devices", create(duplicate)).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        state.devices.bound_device("vcan0", 16).unwrap().name,
        "Detected"
    );

    state
        .monitor
        .lock()
        .unwrap()
        .receive(0x710, &[0], Duration::from_secs(2));
    let response = request(&app, "POST", "/api/devices", create(detected)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    state.snapshot.lock().unwrap().interface = None;
    let eds = "[DeviceInfo]\nVendorNumber=16\nProductNumber=32\nProductName=Offline\n[1000]\nDataType=7\nAccessType=ro\n";
    let incoming = json!({"filename":"offline.eds", "eds":eds});
    let response = request(&app, "POST", "/api/devices/import", create(incoming)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let offline = response_json(response).await;
    let changed = eds.replace("ProductName=Offline", "ProductName=Replacement");
    let response = request(
        &app,
        "POST",
        "/api/devices/import",
        create(json!({"filename":"replacement.eds", "eds":changed})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let response = request(
        &app,
        "POST",
        "/api/devices/import",
        create(json!({"filename":"replacement.eds", "eds":changed, "device":offline["id"]})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response_json(response).await["id"], offline["id"]);
    assert_eq!(state.devices.list().devices.len(), 2);
}

#[test]
fn startup_waits_for_web_can_connection_by_default() {
    assert_eq!(Args::parse_from(["station-core"]).startup_interface(), None);
    assert_eq!(
        Args::parse_from(["station-core", "--interface", "vcan0"]).startup_interface(),
        Some("vcan0")
    );
    assert_eq!(
        Args::parse_from(["station-core", "--interface", "can0", "--no-can"]).startup_interface(),
        None
    );
}

#[tokio::test]
async fn manual_rpdo_uses_typed_preview_and_checks_confirmation_before_sending() {
    let directory = TestDir::new("manual-rpdo");
    let app = router(app_state(&directory.0, None));
    let mut data = json!({
        "node": 16, "pdo": 512, "revision": 0,
        "mapping": { "rawCobId": 0x210, "fields": [
            { "index": 0x2000, "subindex": 0, "offset": 0, "bits": 16 },
            { "index": 0x2001, "subindex": 0, "offset": 16, "bits": 32 },
            { "index": 0x2002, "subindex": 0, "offset": 48, "bits": 4 }
        ] },
        "values": [{ "text": "-2", "dataType": 3 }, { "text": "1.5", "dataType": 8 }, { "text": "0xA" }]
    });
    let body = |data: &Value| Body::from(data.to_string());
    let response = request(&app, "POST", "/api/canopen/rpdo/preview", body(&data)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let preview = response_json(response).await;
    assert_eq!(
        preview,
        json!({ "cobId": 0x210, "payload": [0xfe, 0xff, 0, 0, 0xc0, 0x3f, 0xa] })
    );

    data["preview"] = preview.clone();
    let send = "/api/canopen/rpdo/send";
    assert_eq!(
        request(&app, "POST", send, body(&data)).await.status(),
        StatusCode::PRECONDITION_FAILED
    );
    data["confirmed"] = json!(true);
    data["preview"]["payload"][0] = json!(0);
    assert_eq!(
        request(&app, "POST", send, body(&data)).await.status(),
        StatusCode::CONFLICT
    );
    data["preview"] = preview;
    assert_eq!(
        request(&app, "POST", send, body(&data)).await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );

    data["mapping"]["rawCobId"] = json!(0x80);
    assert_eq!(
        request(&app, "POST", "/api/canopen/rpdo/preview", body(&data))
            .await
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[tokio::test]
async fn manual_sync_validates_requests_and_reports_idle_status() {
    let directory = TestDir::new("manual-sync");
    let app = router(app_state(&directory.0, None));
    let uri = "/api/canopen/sync";
    let status = request(&app, "GET", uri, Body::empty()).await;
    assert_eq!(status.status(), StatusCode::OK);
    assert_eq!(response_json(status).await["running"], false);

    for (data, expected) in [
        (
            json!({ "action": "once", "revision": 0 }),
            StatusCode::PRECONDITION_FAILED,
        ),
        (
            json!({ "action": "once", "revision": 1, "confirmed": true }),
            StatusCode::CONFLICT,
        ),
        (
            json!({ "action": "start", "periodMs": 60001, "overflow": 0, "revision": 0, "confirmed": true }),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            json!({ "action": "start", "periodMs": 100, "overflow": 2, "revision": 0, "confirmed": true }),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            json!({ "action": "stop", "revision": 0, "confirmed": true }),
            StatusCode::OK,
        ),
    ] {
        assert_eq!(
            request(&app, "POST", uri, Body::from(data.to_string()))
                .await
                .status(),
            expected
        );
    }
}

#[test]
fn tpdo_watch_uses_the_standard_frame_id_when_rtr_is_disabled() {
    let directory = TestDir::new("tpdo-rtr-flag");
    let state = app_state(&directory.0, None);
    let raw_cob_id = 0x4000_0190;
    let mapping = diagnostics::Tpdo {
        raw_cob_id,
        fields: Vec::new(),
    };
    let described =
        serde_json::to_value(pdo_monitor::describe_mapping(&state, mapping, false).unwrap())
            .unwrap();
    assert_eq!(described["rawCobId"], raw_cob_id);
    assert_eq!(
        described["watch"],
        json!({"cobId": 0x190, "afterFrames": 0})
    );
}

#[tokio::test]
async fn tpdo_watch_ignores_pre_mapping_frames_and_decodes_new_frames() {
    let directory = TestDir::new("tpdo-live");
    let state = app_state(&directory.0, None);
    let app = router(state.clone());
    let cob_id = 0x321;
    let mapping = serde_json::from_value(json!({
        "rawCobId": cob_id,
        "fields": [
            { "index": 0x2000, "subindex": 0, "offset": 0, "bits": 1 },
            { "index": 0x2001, "subindex": 0, "offset": 1, "bits": 7 },
            { "index": 0x2002, "subindex": 0, "offset": 8, "bits": 16 },
            { "index": 0x2003, "subindex": 0, "offset": 24, "bits": 32 }
        ]
    }))
    .unwrap();
    let capture = |id, data: &[u8], time| {
        state
            .snapshot
            .lock()
            .unwrap()
            .pdo_frames
            .capture(id, data, time)
    };
    capture(cob_id, &[0; 7], (Instant::now(), 1));
    let described =
        serde_json::to_value(pdo_monitor::describe_mapping(&state, mapping, false).unwrap())
            .unwrap();
    assert_eq!(
        described["watch"],
        json!({ "cobId": cob_id, "afterFrames": 1 })
    );
    let data = json!({ "revision": 0, "mappings": [{
        "cobId": cob_id, "afterFrames": described["watch"]["afterFrames"], "fields": [
            { "offset": 0, "bits": 1, "dataType": 1 },
            { "offset": 1, "bits": 7 },
            { "offset": 8, "bits": 16, "dataType": 3 },
            { "offset": 24, "bits": 32, "dataType": 8 }
        ]
    }] });
    let route = "/api/canopen/tpdo/live";
    let response = request(&app, "POST", route, Body::from(data.to_string())).await;
    assert_eq!(response_json(response).await, json!([null]));

    capture(0x190, &[0], (Instant::now(), 2));
    capture(
        cob_id,
        &[0xab, 0xfe, 0xff, 0, 0, 0xc0, 0x3f],
        (Instant::now(), 3),
    );
    let response = request(&app, "POST", route, Body::from(data.to_string())).await;
    assert_eq!(
        response_json(response).await,
        json!([{
            "frames": 1, "timeMs": 3, "stale": false, "payload": [0xab, 0xfe, 0xff, 0, 0, 0xc0, 0x3f],
            "matchesLength": true, "fields": [
                { "raw": "0x1", "value": "1" }, { "raw": "0x55", "value": null },
                { "raw": "0xFFFE", "value": "-2" }, { "raw": "0x3FC00000", "value": "1.5" }
            ]
        }])
    );

    capture(
        cob_id,
        &[0x11],
        (Instant::now() - Duration::from_secs(2), 4),
    );
    let response = request(&app, "POST", route, Body::from(data.to_string())).await;
    assert_eq!(
        response_json(response).await,
        json!([{
            "frames": 2, "timeMs": 4, "stale": true, "payload": [0x11], "matchesLength": false, "fields": []
        }])
    );
    state.snapshot.lock().unwrap().revision += 1;
    assert_eq!(
        request(&app, "POST", route, Body::from(data.to_string()))
            .await
            .status(),
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn local_console_can_apply_project() {
    let directory = TestDir::new("local-console");
    let app = router(app_state(&directory.0, None));
    let response = request(
        &app,
        "PUT",
        "/api/project",
        Body::from(r#"{"format":1,"name":"local project"}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response_json(response).await["name"], "local project");
}

#[tokio::test]
async fn saving_the_active_template_leaves_runtime_unchanged_until_apply() {
    let directory = TestDir::new("save-template");
    let state = app_state(&directory.0, None);
    let (id, original) = state.templates.create("Test", None).unwrap();
    let mut modified = original.clone();
    modified.name = "Updated".into();
    let template_url = format!("/api/templates/{id}");
    let apply_url = format!("{template_url}/apply");
    let app = router(state.clone());
    assert_eq!(
        request(&app, "POST", &apply_url, Body::empty())
            .await
            .status(),
        StatusCode::OK
    );
    let old_revision = state.snapshot.lock().unwrap().revision;

    let body = Body::from(serde_json::to_vec(&modified).unwrap());
    let saved = request(&app, "PUT", &template_url, body).await;
    assert_eq!(saved.status(), StatusCode::NO_CONTENT);
    assert_eq!(state.templates.load(&id).unwrap().name, "Updated");
    assert_eq!(state.snapshot.lock().unwrap().revision, old_revision);
    let running = request(&app, "GET", "/api/project", Body::empty()).await;
    assert_eq!(response_json(running).await["name"], original.name);

    let applied = request(&app, "POST", &apply_url, Body::empty()).await;
    assert_eq!(applied.status(), StatusCode::OK);
    assert_eq!(response_json(applied).await["name"], "Updated");
    assert_eq!(state.snapshot.lock().unwrap().revision, old_revision + 1);
}

#[tokio::test]
async fn local_data_uses_checkout_root_when_started_from_web() {
    let directory = TestDir::new("template-directory");
    for marker in [
        "crates/core/Cargo.toml",
        "crates/protocol/Cargo.toml",
        "web/vite.config.ts",
    ] {
        let path = directory.0.join(marker);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }
    let web = directory.0.join("web");
    fs::create_dir(web.join("templates")).unwrap();
    fs::create_dir(web.join("eds")).unwrap();
    let mut state = app_state(&directory.0, None);
    let paths = state.args.data_paths(&web);
    assert_eq!(paths.templates, directory.0.join("templates"));
    assert_eq!(paths.devices, directory.0.join("devices.json"));
    assert_eq!(paths.eds_dir, directory.0.join("eds"));
    assert_eq!(paths.notes_file, directory.0.join("node-notes.json"));
    assert_eq!(paths.record_dir, Some(directory.0.join("recordings")));
    assert_eq!(paths.history_dir, directory.0.join("recordings"));
    fs::write(
        paths.templates.join("quality.json"),
        include_str!("../../../templates/quality.json"),
    )
    .unwrap();
    fs::write(
        paths.templates.join("feeder-demo.json"),
        include_str!("../../../templates/feeder-demo.json"),
    )
    .unwrap();
    fs::write(paths.templates.join(".default"), "quality.json\n").unwrap();
    fs::write(
        &paths.devices,
        r#"{
        "format": 1,
        "devices": [{"id":"sensor","name":"测试设备","eds":"sensor.eds"}],
        "bindings": [{"interface":"can0","node":16,"device":"sensor"}]
    }"#,
    )
    .unwrap();
    fs::write(
        paths.eds_dir.join("sensor.eds"),
        "[1000]\nDataType=7\nAccessType=ro\n",
    )
    .unwrap();
    fs::write(&paths.notes_file, r#"{"nodes":{"16":"测试节点"}}"#).unwrap();

    state.templates = Arc::new(templates::Templates::new(paths.templates));
    state.devices = Arc::new(devices::DeviceStore::load(paths.devices, paths.eds_dir));
    state.notes = Arc::new(notes::NoteStore::load(paths.notes_file));
    assert_eq!(state.notes.get(16).as_deref(), Some("测试节点"));
    let (snapshot, active) = startup_snapshot(&state.templates, state.args.stale_ms).unwrap();
    *state.snapshot.lock().unwrap() = snapshot;
    *state.active_template.lock().unwrap() = active;

    let app = router(state);
    let response = request(&app, "GET", "/api/templates", Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let items = response_json(response).await;
    assert_eq!(items[0]["id"], "quality.json");
    assert_eq!(items[0]["active"], true);
    assert_eq!(items[0]["default"], true);
    assert_eq!(items[1]["id"], "feeder-demo.json");

    let response = request(&app, "GET", "/api/devices", Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let library = response_json(response).await;
    assert_eq!(library["devices"][0]["id"], "sensor");
    assert_eq!(library["devices"][0]["objects"], 1);
    assert_eq!(library["bindings"][0]["node"], 16);

    let custom = Args::parse_from([
        "station-core",
        "--devices",
        "custom.json",
        "--eds-dir",
        "custom-eds",
    ])
    .data_paths(&web);
    assert_eq!(custom.devices, web.join("custom.json"));
    assert_eq!(custom.eds_dir, web.join("custom-eds"));
    assert_eq!(custom.templates, directory.0.join("templates"));
}

#[tokio::test]
async fn default_recording_uses_default_history_and_can_be_disabled() {
    let directory = TestDir::new("default-recording");
    let state = app_state(&directory.0, None);
    let recordings = directory.0.join("recordings");
    assert_eq!(state.record_dir.as_deref(), Some(recordings.as_path()));
    assert_eq!(state.history_dir, recordings);

    let readonly = Args::parse_from(["station-core", "--no-record"]).data_paths(&directory.0);
    assert!(readonly.record_dir.is_none());
    assert_eq!(readonly.history_dir, recordings);
    let custom = Args::parse_from([
        "station-core",
        "--record-dir",
        "capture",
        "--history-dir",
        "archive",
    ])
    .data_paths(&directory.0);
    assert_eq!(custom.record_dir, Some(directory.0.join("capture")));
    assert_eq!(custom.history_dir, directory.0.join("archive"));

    let app = router(state.clone());
    let history = request(&app, "GET", "/api/sessions", Body::empty()).await;
    assert_eq!(history.status(), StatusCode::OK);
    assert_eq!(response_json(history).await, json!([]));

    fs::write(&recordings, "not a directory").unwrap();
    assert!(
        recording::Recorder::start_for_connection(&recordings, state.recording.clone()).is_none()
    );
    assert!(matches!(
        recording_status(&state, &state.snapshot.lock().unwrap()),
        Some(RecordingStatus::Failed { .. })
    ));
}

#[test]
fn recording_columns_follow_signals_even_when_charts_share_a_signal() {
    let config = ProjectConfig::from_json(r#"{
        "format": 1,
        "signals": [
            {"id":"displayed", "source":"canopenTpdo", "dataType":"0x0008", "address":{"node":16,"pdo":0,"index":"0x2000","bits":32}},
            {"id":"archive-only", "source":"canopenTpdo", "dataType":"0x0008", "address":{"node":16,"pdo":0,"index":"0x2001","offset":32,"bits":32}},
            {"id":"ignored", "recorded":false}
        ],
        "charts":[{"id":"chart1", "signalIds":["displayed"]}, {"id":"chart2", "signalIds":["displayed"]}]
    }"#).unwrap();
    let layout = Snapshot::new(Some(config), 1000).unwrap().layout.unwrap();
    assert_eq!(layout.metadata.columns, ["displayed", "archive-only"]);
    assert_eq!(layout.slots, [0, 1]);
}

#[tokio::test]
async fn cross_pdo_difference_reaches_live_snapshots_and_recording() {
    let directory = TestDir::new("derived-recording");
    let state = app_state(&directory.0, None);
    let app = router(state.clone());
    let config = r#"{
        "format":1, "name":"电机",
        "signals":[
            {"id":"target", "unit":"rpm", "recorded":false, "source":"canopenTpdo", "dataType":"0x0003", "address":{"node":16,"pdo":0,"index":"0x2000","bits":16}},
            {"id":"actual", "unit":"rpm", "recorded":false, "source":"canopenTpdo", "dataType":"0x0003", "address":{"node":16,"pdo":1,"index":"0x2001","bits":16}},
            {"id":"error", "key":"speed_error", "unit":"rpm", "source":"derived", "derived":{"leftSignalId":"target", "rightSignalId":"actual", "operation":"subtract", "maxSkewMs":50}}
        ],
        "charts":[{"id":"chart", "signalIds":["error"]}],
        "cards":[{"id":"card", "signalId":"error"}]
    }"#;
    let response = request(&app, "PUT", "/api/project", Body::from(config)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let project = response_json(response).await;
    assert_eq!(project["signals"][2]["derived"]["maxSkewMs"], 50);

    let mut recorder =
        recording::Recorder::start(state.record_dir.clone().unwrap(), state.recording.clone())
            .unwrap();
    let timeout = Duration::from_millis(state.args.stale_ms);
    let start = Instant::now() - Duration::from_millis(100);
    let mut snapshot = state.snapshot.lock().unwrap();
    assert_eq!(
        snapshot.layout.as_ref().unwrap().metadata.columns,
        ["speed_error"]
    );
    for (ms, cob_id, reading, expected) in [
        (0, 0x190, 1500i16, None),
        (50, 0x290, 1450, Some(50.0)),
        (51, 0x290, 1450, None),
    ] {
        let time = (start + Duration::from_millis(ms), 1000 + ms);
        let Snapshot {
            plan,
            channels,
            layout,
            ..
        } = &mut *snapshot;
        let frame = &plan.as_ref().unwrap()[&cob_id];
        frame.update(&reading.to_le_bytes(), channels, time, timeout);
        if expected.is_some() {
            // A late second sample must not extend the first input's lifetime.
            assert_eq!(channels[2].current(start + timeout, timeout), None);
        }
        let layout = layout.as_ref().unwrap();
        recorder.enqueue(recording::Sample {
            values: frame
                .archive_values(&layout.slots, channels, time.0)
                .unwrap(),
            layout: layout.clone(),
            received: time.0,
            received_ms: time.1,
        });
        assert_eq!(current_batch(&state, &snapshot).values[2], expected);
    }
    drop(snapshot);
    recorder.finish();

    let response = request(
        &app,
        "GET",
        "/api/sessions/session-1000-0.swave/csv",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let csv = to_bytes(response.into_body(), 4096).await.unwrap();
    let mut lines = std::str::from_utf8(&csv).unwrap().lines();
    assert_eq!(lines.next(), Some("time_s,\"speed_error\""));
    assert_eq!(
        lines
            .map(|line| line.split(',').last().unwrap())
            .collect::<Vec<_>>(),
        ["", "50", ""]
    );
}

#[tokio::test]
async fn archived_formulas_restore_cross_frame_inputs_at_the_start_of_a_range() {
    let directory = TestDir::new("formula-archive");
    let state = app_state(&directory.0, None);
    let app = router(state.clone());
    let config = ProjectConfig::from_json(r#"{
        "format":1,
        "signals":[
            {"id":"error", "source":"derived", "derived":{"left":"target", "right":"actual", "operation":"subtract", "maxSkewMs":50}},
            {"id":"actual", "unit":"rpm", "source":"canopenTpdo", "dataType":"0x0003", "address":{"node":16,"pdo":1,"index":"0x2001","bits":16}},
            {"id":"target", "unit":"rpm", "source":"canopenTpdo", "dataType":"0x0003", "address":{"node":16,"pdo":0,"index":"0x2000","bits":16}},
            {"id":"fixed-error", "source":"derived", "derived":{"left":{"value":1500}, "right":"actual", "operation":"subtract", "maxSkewMs":0}}
        ]
    }"#).unwrap();
    let mut snapshot = Snapshot::new(Some(config), state.args.stale_ms).unwrap();
    let layout = snapshot.layout.take().unwrap();
    assert_eq!(layout.slots, [1, 2]);
    assert_eq!(layout.metadata.columns, ["actual", "target"]);
    assert_eq!(layout.metadata.replay.as_ref().unwrap().derived.len(), 2);

    let recordings = state.record_dir.as_ref().unwrap();
    let mut recorder =
        recording::Recorder::start(recordings.clone(), state.recording.clone()).unwrap();
    let start = Instant::now();
    let timeout = Duration::from_millis(state.args.stale_ms);
    for (ms, cob_id, payload, error, fixed_error) in [
        (0, 0x190, Some(1500i16), None, None),
        (20, 0x290, Some(1450), Some(50.0), Some(50.0)),
        (30, 0x190, Some(1490), Some(40.0), Some(50.0)),
        (40, 0x290, None, None, None),
        (45, 0x190, Some(1500), None, None),
        (60, 0x290, Some(1400), Some(100.0), Some(100.0)),
    ] {
        let time = (start + Duration::from_millis(ms), 1000 + ms);
        let payload = payload.map(i16::to_le_bytes);
        let frame = &snapshot.plan.as_ref().unwrap()[&cob_id];
        frame.update(
            payload
                .as_ref()
                .map(|bytes| bytes.as_slice())
                .unwrap_or_default(),
            &mut snapshot.channels,
            time,
            timeout,
        );
        assert_eq!(snapshot.channels[0].current(time.0, timeout), error);
        assert_eq!(snapshot.channels[3].current(time.0, timeout), fixed_error);
        recorder.enqueue(recording::Sample {
            values: frame
                .archive_values(&layout.slots, &snapshot.channels, time.0)
                .unwrap(),
            layout: layout.clone(),
            received: time.0,
            received_ms: time.1,
        });
    }
    recorder.finish();
    let id = "session-1000-0.swave";
    assert_eq!(
        fs::metadata(recordings.join(id)).unwrap().len(),
        24 + 6 * 24
    );

    let list = response_json(request(&app, "GET", "/api/sessions", Body::empty()).await).await;
    assert_eq!(
        list[0]["columns"],
        json!(["error", "actual", "target", "fixed-error"])
    );
    let uri = format!("/api/sessions/{id}/view?from=0.02&to=0.06");
    let view = response_json(request(&app, "GET", &uri, Body::empty()).await).await;
    assert_eq!(view["sourceRows"], 5);
    assert_eq!(view["rows"][0]["values"], json!([50.0, 1450.0, null, 50.0]));
    assert_eq!(view["rows"][1]["values"], json!([40.0, null, 1490.0, null]));
    assert_eq!(view["rows"][3]["values"], json!([null, null, 1500.0, null]));
    assert_eq!(
        view["rows"][4]["values"],
        json!([100.0, 1400.0, null, 100.0])
    );

    assert_eq!(
        view["gaps"],
        json!([[[0.03, 0.06]], [[0.02, 0.06]], [], [[0.02, 0.06]]])
    );
    let uri = format!("/api/sessions/{id}/csv?from=0.02&to=0.02");
    let response = request(&app, "GET", &uri, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    assert_eq!(
        std::str::from_utf8(&bytes).unwrap().lines().nth(1),
        Some("0.02,50,1450,,50")
    );
}

#[tokio::test]
async fn history_keeps_invalid_and_expired_intervals_even_after_decimation() {
    use station_protocol::archive::{write_sample, Header, INVALID, UNCHANGED};

    let directory = TestDir::new("history-gap");
    let state = app_state(&directory.0, Some(&directory.0));
    let file = directory.0.join("session-gap.swave");
    let mut bytes = Vec::new();
    Header::write_v3(&mut bytes, 2, 1000).unwrap();
    for (time, values) in [
        (0.00, [1.0, 10.0]),
        (0.01, [UNCHANGED, 11.0]),
        (0.02, [INVALID, 12.0]),
        (0.03, [2.0, 13.0]),
        (0.05, [1.5, 14.0]),
        (0.09, [UNCHANGED, 15.0]),
        (0.17, [2.5, 16.0]),
    ] {
        write_sample(&mut bytes, time, &values).unwrap();
    }
    fs::write(&file, bytes).unwrap();
    fs::write(
        file.with_extension("json"),
        r#"{"project":"gap","columns":["a","b"],"staleMs":100}"#,
    )
    .unwrap();
    let app = router(state);
    let uri = "/api/sessions/session-gap.swave/view";
    let view = response_json(request(&app, "GET", uri, Body::empty()).await).await;
    assert_eq!(view["sourceRows"], 7);
    assert_eq!(view["gaps"], json!([[[0.00, 0.03], [0.05, 0.17]], []]));

    let view =
        response_json(request(&app, "GET", &format!("{uri}?to=400"), Body::empty()).await).await;
    assert_eq!(view["rows"].as_array().unwrap().len(), 2);
    assert_eq!(view["gaps"], json!([[[0.00, 0.17]], []]));
}

#[tokio::test]
async fn session_zip_is_streamed_in_chunks_and_contains_samples_and_metadata() {
    use std::io::{Cursor, Read};

    let directory = TestDir::new("history-export");
    let state = app_state(&directory.0, Some(&directory.0));
    let name = "session-export.swave";
    let mut seed = 1u32;
    let samples: Vec<_> = (0..192 * 1024)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    let meta = b"{\"columns\":[\"signal\"]}";
    fs::write(directory.0.join(name), &samples).unwrap();
    fs::write(directory.0.join("session-export.json"), meta).unwrap();

    let response = request(
        &router(state),
        "GET",
        &format!("/api/sessions/{name}/export"),
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let length: usize = response.headers()[header::CONTENT_LENGTH]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let mut stream = response.into_body().into_data_stream();
    let mut bytes = Vec::new();
    let mut chunks = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.unwrap();
        assert!(chunk.len() <= 64 * 1024);
        chunks += 1;
        bytes.extend_from_slice(&chunk);
    }
    assert!(chunks > 1);
    assert_eq!(length, bytes.len());

    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(archive.len(), 2);
    for (name, expected) in [
        (name, samples.as_slice()),
        ("session-export.json", meta.as_slice()),
    ] {
        let mut actual = Vec::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_end(&mut actual)
            .unwrap();
        assert_eq!(actual, expected);
    }
    assert!(!fs::read_dir(&directory.0).unwrap().any(|entry| entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".station-export-")));
}

#[tokio::test]
async fn a_legacy_shortcut_cannot_use_a_selected_node_as_its_target() {
    let directory = TestDir::new("fixed-shortcut-node");
    let app = router(app_state(&directory.0, None));
    let config = Body::from(
        r#"{"format":1,"commands":[{"id":"read","kind":"sdoRead","index":"0x1000","node":"0x00"}]}"#,
    );
    let response = request(&app, "PUT", "/api/project", config).await;
    assert_eq!(response.status(), StatusCode::OK);
    let run = Body::from(r#"{"id":"read","revision":1,"selectedNode":16}"#);
    let response = request(&app, "POST", "/api/commands/execute", run).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    assert!(std::str::from_utf8(&bytes)
        .unwrap()
        .contains("指定目标节点"));
}

#[test]
fn invalid_default_template_is_rejected_and_startup_uses_demo() {
    let directory = TestDir::new("invalid-template");
    let templates = templates::Templates::new(directory.0.clone());
    let mut invalid =
        ProjectConfig::from_json(include_str!("../../../templates/quality.json")).unwrap();
    invalid.signals[0].data_type = 0;
    fs::write(
        directory.0.join("invalid.json"),
        invalid.to_json_pretty().unwrap(),
    )
    .unwrap();
    assert!(templates.set_default("invalid.json").is_err());
    assert!(templates.create("copy", Some(invalid.clone())).is_err());
    assert!(templates.save("invalid.json", &invalid).is_err());
    assert!(!templates.list(None).unwrap()[0].valid);

    fs::write(directory.0.join(".default"), "invalid.json\n").unwrap();
    let (snapshot, active_template) = startup_snapshot(&templates, 1000).unwrap();
    assert!(snapshot.project.is_none());
    assert!(active_template.is_none());
}

#[tokio::test]
async fn project_hello_precedes_batches_with_its_revision() {
    let directory = TestDir::new("ws-revision");
    let state = app_state(&directory.0, None);
    let mut rx = state.tx.subscribe();
    let push = tokio::spawn(broadcaster(state.clone()));
    let config = ProjectConfig::from_json(include_str!("../../../templates/quality.json")).unwrap();
    apply_project(&state, config).await.unwrap();

    let messages = tokio::time::timeout(Duration::from_secs(2), async {
        let mut messages = Vec::new();
        loop {
            let next: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
            if next["revision"] == 1 {
                let is_batch = next["t"] == "batch";
                messages.push(next);
                if is_batch {
                    break messages;
                }
            }
        }
    })
    .await
    .unwrap();
    push.abort();
    assert_eq!(messages[0]["t"], "hello");
    assert_eq!(messages.last().unwrap()["values"], json!([null, null]));
}

#[tokio::test]
async fn recording_status_tracks_session_rotation_and_disk_errors() {
    let directory = TestDir::new("recording-status");
    let mut state = app_state(&directory.0, None);
    let recordings = directory.0.join("recordings");
    let status = |state: &AppState| recording_status(state, &state.snapshot.lock().unwrap());
    state.record_dir = None;
    assert!(matches!(status(&state), Some(RecordingStatus::Disabled)));
    state.record_dir = Some(recordings.clone());
    assert!(matches!(
        status(&state),
        Some(RecordingStatus::WaitingForCan)
    ));
    state.snapshot.lock().unwrap().interface = Some("vcan0".into());
    assert!(matches!(
        status(&state),
        Some(RecordingStatus::WaitingForSignals)
    ));
    let config = ProjectConfig::from_json(include_str!("../../../templates/quality.json")).unwrap();
    apply_project(&state, config.clone()).await.unwrap();
    assert!(matches!(
        status(&state),
        Some(RecordingStatus::WaitingForData)
    ));

    let mut recorder =
        recording::Recorder::start(recordings.clone(), state.recording.clone()).unwrap();
    let sample = |ms| recording::Sample {
        layout: state.snapshot.lock().unwrap().layout.clone().unwrap(),
        values: vec![42.0, 43.0],
        received: Instant::now(),
        received_ms: ms,
    };
    recorder.enqueue(sample(123));
    tokio::time::timeout(Duration::from_secs(2), async {
        while !matches!(status(&state), Some(RecordingStatus::Recording)) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();

    apply_project(&state, config).await.unwrap();
    assert!(matches!(
        status(&state),
        Some(RecordingStatus::WaitingForData)
    ));
    fs::rename(recordings, directory.0.join("moved")).unwrap();
    recorder.enqueue(sample(456));
    let failure = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(RecordingStatus::Failed { message }) = status(&state) {
                break message;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(failure.contains("归档写入失败"));
    assert!(state.recording.lock().unwrap().active_path().is_none());
    recorder.finish();

    let mut events = state.tx.subscribe();
    let push = tokio::spawn(broadcaster(state));
    let reported = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let event: Value = serde_json::from_str(&events.recv().await.unwrap()).unwrap();
            if event["t"] == "stats" {
                break event;
            }
        }
    })
    .await
    .unwrap();
    push.abort();
    assert_eq!(
        reported["recording"],
        json!({ "state": "failed", "message": failure })
    );
}

#[cfg(unix)]
#[tokio::test]
async fn active_recording_is_listed_and_protected_through_a_directory_alias() {
    let directory = TestDir::new("history-alias");
    let recordings = directory.0.join("recordings");
    let alias = directory.0.join("alias");
    std::os::unix::fs::symlink(&recordings, &alias).unwrap();
    let state = app_state(&directory.0, Some(&alias));
    let mut recorder =
        recording::Recorder::start(recordings.clone(), state.recording.clone()).unwrap();
    recorder.enqueue(recording::Sample {
        layout: Arc::new(recording::Layout {
            metadata: station_protocol::archive::Metadata {
                project: "test".into(),
                columns: vec!["signal".into()],
                stale_ms: None,
                replay: None,
            },
            slots: vec![0],
        }),
        values: vec![42.0],
        received: Instant::now(),
        received_ms: 123,
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while state.recording.lock().unwrap().active_path().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();

    let app = router(state);
    let id = "session-123-0.swave";
    let uri = format!("/api/sessions/{id}");
    let list = request(&app, "GET", "/api/sessions", Body::empty()).await;
    assert_eq!(response_json(list).await[0]["active"], true);
    assert_eq!(
        request(&app, "DELETE", &uri, Body::empty()).await.status(),
        StatusCode::CONFLICT
    );
    let cleanup = request(&app, "DELETE", "/api/sessions", Body::empty()).await;
    assert_eq!(response_json(cleanup).await["skipped"], id);
    assert!(recordings.join(id).is_file());

    recorder.finish();
    assert_eq!(
        request(&app, "DELETE", &uri, Body::empty()).await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(!recordings.join(id).exists());
}
