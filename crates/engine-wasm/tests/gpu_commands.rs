//! GPU-computed commands through the engine host: the same history and
//! pixels as `execute`, including preview sessions and GPU loss.

use engine_gpu::{GpuBudget, GpuContext, GpuRenderer, GpuRequest};
use engine_render::ViewState;
use engine_wasm::commands::Command;
use engine_wasm::host::EngineHost;
use serde_json::{Value, json};

fn renderer() -> Option<GpuRenderer> {
    match pollster::block_on(GpuContext::new(GpuRequest::default())) {
        Ok(ctx) => {
            let budget = GpuBudget::from_total(256 << 20, ctx.max_binding());
            Some(GpuRenderer::new(ctx, budget).expect("renderer"))
        }
        Err(e) => {
            assert!(
                std::env::var("RV_REQUIRE_GPU").is_err(),
                "RV_REQUIRE_GPU is set but no adapter is available: {e}"
            );
            eprintln!("skipping GPU test: {e}");
            None
        }
    }
}

fn cmd(v: Value) -> Command {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("bad command {v}: {e}"))
}

fn exec(h: &mut EngineHost, doc: u32, v: Value) -> Value {
    let r = h
        .execute(doc, cmd(v.clone()))
        .unwrap_or_else(|e| panic!("command {v} failed: {e}"));
    serde_json::to_value(&r).expect("json")
}

/// A document with varied content on a layer, 1300 px wide (two chunks).
fn host() -> (EngineHost, u32, Value) {
    let mut h = EngineHost::new();
    let doc = h
        .create_document(
            "gpu",
            1300,
            700,
            None,
            Some(engine_core::pixel::Rgba::WHITE),
        )
        .expect("doc");
    let layer = exec(&mut h, doc, json!({"cmd": "new-layer", "name": "Paint"}))["value"].clone();
    exec(
        &mut h,
        doc,
        json!({"cmd": "stroke-begin", "layer": layer, "params": {
            "tip": {"diameter": 40.0, "hardness": 0.3},
            "opacity": 1.0, "flow": 1.0,
            "color": {"r": 0.9, "g": 0.2, "b": 0.1, "a": 1.0},
            "kind": {"type": "paint"}
        }}),
    );
    exec(
        &mut h,
        doc,
        json!({"cmd": "stroke-add", "points": [
            {"x": 20.0, "y": 30.0}, {"x": 1250.0, "y": 650.0, "pressure": 0.4},
            {"x": 1200.0, "y": 40.0}, {"x": 60.0, "y": 600.0}
        ]}),
    );
    exec(&mut h, doc, json!({"cmd": "stroke-end"}));
    (h, doc, layer)
}

fn frame(h: &mut EngineHost, doc: u32) -> Vec<u8> {
    let view = ViewState::fit(1300, 700, 1300, 700);
    let mut out = vec![0u8; 1300 * 700 * 4];
    h.render(doc, &view, &mut out).expect("render");
    out
}

fn max_diff(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0)
}

fn history(h: &EngineHost, doc: u32) -> Value {
    h.info(doc).expect("info")["history"].clone()
}

/// Runs a started GPU command to completion; returns its result.
fn finish(h: &mut EngineHost, r: &mut Option<GpuRenderer>) -> Value {
    loop {
        if let Some(g) = r.as_ref() {
            let _ = g
                .ctx
                .device
                .poll(engine_gpu::wgpu::PollType::wait_indefinitely());
        }
        if let Some(res) = h.gpu_command_step(r.as_mut()).expect("step") {
            return serde_json::to_value(&res).expect("json");
        }
    }
}

#[test]
fn applied_filters_match_execute() {
    let Some(r) = renderer() else { return };
    let mut r = Some(r);
    for filter in [
        json!({"type": "gaussian-blur", "radius": 7.0}),
        json!({"type": "unsharp-mask", "amount": 1.2, "radius": 2.5, "threshold": 0.0}),
        json!({"type": "edge-detect", "operator": "sobel"}),
    ] {
        let (mut cpu, doc, layer) = host();
        let c = json!({"cmd": "apply-filter", "id": layer, "filter": filter});
        let expected = exec(&mut cpu, doc, c.clone());
        let (mut gpu, doc2, _) = host();
        assert!(gpu.gpu_command_begin(doc2, &cmd(c.clone())).expect("begin"));
        // Other commands on the document wait for the GPU command.
        assert!(gpu.execute(doc2, cmd(json!({"cmd": "undo"}))).is_err());
        let got = finish(&mut gpu, &mut r);
        assert_eq!(got["value"], expected["value"], "{filter}");
        assert_eq!(got["dirty"], expected["dirty"], "{filter}");
        assert_eq!(history(&gpu, doc2), history(&cpu, doc), "{filter}");
        let d = max_diff(&frame(&mut cpu, doc), &frame(&mut gpu, doc2));
        assert!(d <= 1, "{filter}: frames differ by {d}");
        // Undo restores the original pixels.
        exec(&mut gpu, doc2, json!({"cmd": "undo"}));
        exec(&mut cpu, doc, json!({"cmd": "undo"}));
        assert_eq!(frame(&mut cpu, doc), frame(&mut gpu, doc2));
    }
}

#[test]
fn previews_replace_each_other_and_commit_once() {
    let Some(r) = renderer() else { return };
    let mut r = Some(r);
    let (mut cpu, doc, layer) = host();
    exec(
        &mut cpu,
        doc,
        json!({"cmd": "apply-filter", "id": layer, "filter": {"type": "gaussian-blur", "radius": 9.0}}),
    );
    let (mut gpu, doc2, _) = host();
    exec(
        &mut gpu,
        doc2,
        json!({"cmd": "preview-begin", "label": "Gaussian Blur"}),
    );
    for radius in [2.0, 30.0, 9.0] {
        let c = json!({"cmd": "preview-set", "command":
            {"cmd": "apply-filter", "id": layer, "filter": {"type": "gaussian-blur", "radius": radius}}});
        assert!(gpu.gpu_command_begin(doc2, &cmd(c)).expect("begin"));
        finish(&mut gpu, &mut r);
        assert_eq!(gpu.info(doc2).expect("info")["session"], json!("preview"));
    }
    exec(&mut gpu, doc2, json!({"cmd": "preview-commit"}));
    let labels = |h: &EngineHost, d| history(h, d)["labels"].clone();
    assert_eq!(labels(&gpu, doc2), labels(&cpu, doc));
    let d = max_diff(&frame(&mut cpu, doc), &frame(&mut gpu, doc2));
    assert!(d <= 1, "frames differ by {d}");
}

#[test]
fn a_failed_preview_keeps_the_session() {
    let Some(r) = renderer() else { return };
    let mut r = Some(r);
    let (mut h, doc, layer) = host();
    let before = frame(&mut h, doc);
    exec(
        &mut h,
        doc,
        json!({"cmd": "preview-begin", "label": "Blur"}),
    );
    let c = json!({"cmd": "preview-set", "command":
        {"cmd": "apply-filter", "id": layer, "filter": {"type": "gaussian-blur", "radius": 4.0}}});
    assert!(h.gpu_command_begin(doc, &cmd(c)).expect("begin"));
    finish(&mut h, &mut r);
    assert_ne!(frame(&mut h, doc), before);
    // An invalid preview is rejected and leaves the state at preview-begin.
    let bad = json!({"cmd": "preview-set", "command":
        {"cmd": "apply-filter", "id": 999, "filter": {"type": "gaussian-blur", "radius": 4.0}}});
    assert!(h.gpu_command_begin(doc, &cmd(bad)).is_err());
    assert!(!h.gpu_command_pending());
    assert_eq!(h.info(doc).expect("info")["session"], json!("preview"));
    assert_eq!(frame(&mut h, doc), before);
    exec(&mut h, doc, json!({"cmd": "preview-cancel"}));
    assert_eq!(frame(&mut h, doc), before);
}

#[test]
fn a_detached_renderer_finishes_on_the_cpu() {
    let Some(r) = renderer() else { return };
    let mut r = Some(r);
    let (mut cpu, doc, layer) = host();
    let c = json!({"cmd": "apply-filter", "id": layer, "filter": {"type": "gaussian-blur", "radius": 5.0}});
    exec(&mut cpu, doc, c.clone());
    let (mut gpu, doc2, _) = host();
    assert!(gpu.gpu_command_begin(doc2, &cmd(c)).expect("begin"));
    // The first chunk is submitted, then the renderer goes away.
    assert!(gpu.gpu_command_step(r.as_mut()).expect("step").is_none());
    gpu.gpu_detached();
    finish(&mut gpu, &mut None);
    assert_eq!(frame(&mut cpu, doc), frame(&mut gpu, doc2));
}

#[test]
fn commands_without_a_gpu_path_use_execute() {
    let (mut h, doc, layer) = host();
    for c in [
        json!({"cmd": "apply-filter", "id": layer, "filter": {"type": "median", "radius": 2}}),
        json!({"cmd": "apply-adjustment", "id": layer, "adjustment": {"type": "invert"}}),
        json!({"cmd": "apply-filter", "id": layer, "target": "mask",
               "filter": {"type": "gaussian-blur", "radius": 2.0}}),
        json!({"cmd": "preview-set", "command": null}),
    ] {
        assert!(
            !h.gpu_command_begin(doc, &cmd(c.clone())).expect("begin"),
            "{c}"
        );
    }
    assert!(!h.gpu_command_pending());
}
