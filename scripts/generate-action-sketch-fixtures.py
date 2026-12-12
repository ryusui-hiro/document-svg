#!/usr/bin/env python3
"""Write the self-made action sketch fixtures (RFC #325) in tests/fixtures/action-sketch.

Everything here is synthetic: the camera frames are named by the SHA-256 of a
short made-up label, never by a real picture; there are no third-party images,
model outputs or dataset samples. `--check` rewrites nothing and fails when a
file differs from what this script would write.
"""

from __future__ import annotations

import copy
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "tests/fixtures/action-sketch"


def h(label: str) -> str:
    return "sha256:" + hashlib.sha256(label.encode()).hexdigest()


CLOCK = "recording-01"


def place_cup() -> dict:
    """The example of RFC #325, as a valid sketch."""
    return {
        "format": "document-svg/robot-sketch",
        "schemaVersion": "0.1",
        "sessionId": "demo-01",
        "taskId": "place-cup",
        "stepId": "step-02",
        "sketchId": "sketch-02",
        "planRevision": 4,
        "referenceObservationId": "obs-0042",
        "source": {"kind": "camera-frame", "contentHash": h("synthetic frame obs-0042"), "fileName": "frame.png"},
        "observation": {
            "id": "obs-0042",
            "cameraId": "base-camera",
            "frameId": "base_camera_optical",
            "capturedAt": "2026-12-12T01:02:03.000Z",
            "clockDomain": CLOCK,
            "clockStatus": "synced",
            "sequence": 42,
            "width": 640,
            "height": 480,
            "calibrationId": "calib-base",
            "calibrationRevision": 3,
        },
        "display": {"displayAssetRevision": 8, "viewportRevision": 1, "imageToView": [1, 0, 0, 1, 0, 0]},
        "space": {"kind": "image-pixel", "origin": "top-left"},
        "primitives": [
            {"id": "cup-region", "kind": "box", "xyxy": [120, 180, 220, 290], "label": "cup", "objectTrackId": "track-cup-1", "trackStatus": "tracked"},
            {"id": "grasp-point", "kind": "point", "xy": [170, 230]},
            {"id": "goal-point", "kind": "point", "xy": [430, 260], "label": "goal"},
            {"id": "move-cue", "kind": "translation-arrow", "fromPointId": "grasp-point", "toPointId": "goal-point"},
        ],
        "relations": [
            {"id": "r1", "kind": "part-of", "from": "grasp-point", "to": "cup-region"},
            {"id": "r2", "kind": "move-to", "from": "cup-region", "to": "goal-point"},
        ],
        "intent": {
            "operation": "pick-and-place",
            "targetRef": "cup-region",
            "destinationRef": "goal-point",
            "resolution": "image-only",
            "instruction": "put the cup on the tray",
        },
        "provenance": {"kind": "human-edit", "parentRevision": 3, "actor": "operator-a"},
    }


def tray_wipe() -> dict:
    """A top camera over a table: a path, an arrow and a rotation cue."""
    return {
        "format": "document-svg/robot-sketch",
        "schemaVersion": "0.1",
        "sessionId": "tray-01",
        "taskId": "wipe-tray",
        "sketchId": "tray-sketch",
        "planRevision": 1,
        "referenceObservationId": "top-0007",
        "source": {"kind": "camera-frame", "contentHash": h("synthetic frame top-0007"), "fileName": "top.png"},
        "observation": {
            "id": "top-0007",
            "cameraId": "top-camera",
            "frameId": "top_camera_optical",
            "capturedAt": "2026-12-12T02:00:00.000Z",
            "clockDomain": "recording-02",
            "clockStatus": "synced",
            "sequence": 7,
            "width": 640,
            "height": 480,
            "calibrationId": "calib-table",
            "calibrationRevision": "2",
        },
        "display": {
            "displayAssetRevision": 2,
            "viewportRevision": 1,
            "imageToView": [-1.25, 0, 0, 1.25, 700, 0],
            "steps": [
                {"op": "crop", "x": 80, "y": 0, "width": 480, "height": 480},
                {"op": "mirror", "axis": "horizontal"},
                {"op": "letterbox", "width": 600, "height": 600},
            ],
            "viewport": {"zoom": 1.5, "pan": [40, 10], "devicePixelRatio": 2},
        },
        "space": {"kind": "image-pixel", "origin": "top-left", "unit": "px"},
        "primitives": [
            {"id": "sponge", "kind": "box", "xyxy": [100, 100, 160, 140]},
            {"id": "start", "kind": "point", "xy": [130, 120]},
            {"id": "end", "kind": "point", "xy": [500, 300]},
            {"id": "stroke", "kind": "translation-arrow", "fromPointId": "start", "toPointId": "end"},
            {"id": "wipe-path", "kind": "path", "points": [[200, 200], [300, 220], [400, 260], [450, 420]]},
            {"id": "turn", "kind": "rotation-cue", "centerPointId": "end", "axis": "z", "axisFrame": "table", "direction": "ccw", "angleDeg": 90},
        ],
        "relations": [
            {"id": "rel-grip", "kind": "part-of", "from": "start", "to": "sponge"},
            {"id": "rel-wipe", "kind": "move-to", "from": "sponge", "to": "end"},
        ],
        "intent": {"operation": "wipe", "targetRef": "sponge", "destinationRef": "end", "resolution": "image-only"},
        "provenance": {"kind": "human-drawn", "actor": "operator-b"},
    }


def failures() -> tuple[dict[str, object], dict[str, dict]]:
    """(file name → sketch or raw text, file name → expectation)."""
    base = place_cup()
    files: dict[str, object] = {}
    expected: dict[str, dict] = {}

    def case(name, change, codes, valid=False, profile=False, raw=None):
        sketch = copy.deepcopy(base)
        change(sketch)
        files[name] = raw if raw is not None else sketch
        expected[name] = {"valid": valid, "codes": codes, "profile": profile}

    def prim(sketch, pid):
        return next(p for p in sketch["primitives"] if p["id"] == pid)

    case("inverted-box.json", lambda s: prim(s, "cup-region").update(xyxy=[220, 180, 120, 290]), ["inverted_box"])
    nan_text = json.dumps(base, indent=2).replace('"xy": [\n        170,\n        230\n      ]', '"xy": [NaN, 230]')
    assert "NaN" in nan_text
    case("non-finite.json", lambda s: None, ["non_finite_number"], raw=nan_text)
    huge_text = json.dumps(base, indent=2).replace('"xy": [\n        430,\n        260\n      ]', '"xy": [1e999, 260]')
    assert "1e999" in huge_text
    case("infinite.json", lambda s: None, ["non_finite_number"], raw=huge_text)
    case("dangling-arrow.json", lambda s: prim(s, "move-cue").update(toPointId="nowhere"), ["dangling_reference"])
    case("arrow-to-box.json", lambda s: prim(s, "move-cue").update(toPointId="cup-region"), ["reference_kind_mismatch"])
    case("out-of-bounds.json", lambda s: prim(s, "goal-point").update(xy=[700, 260]), ["out_of_bounds"])
    case("unknown-primitive.json", lambda s: s["primitives"].append({"id": "lasso-1", "kind": "lasso", "points": [[1, 2], [3, 4]]}), ["unknown_primitive"])
    case("unknown-relation.json", lambda s: s["relations"].append({"id": "r9", "kind": "push-hard", "from": "cup-region", "to": "goal-point"}), ["unknown_relation"])
    case("empty-sketch.json", lambda s: (s.update(primitives=[], relations=[]), s.pop("intent")), ["empty_sketch"])
    case("point-outside-parent.json", lambda s: prim(s, "grasp-point").update(xy=[100, 230]), ["point_outside_parent"])
    case("wrong-unit.json", lambda s: s["space"].update(unit="m"), ["unit_mismatch"])
    case("rotation-without-frame.json", lambda s: s["primitives"].append({"id": "twist", "kind": "rotation-cue", "center": [170, 230], "axis": "x", "direction": "cw"}), ["missing_frame"])
    case("observation-mismatch.json", lambda s: s.update(referenceObservationId="obs-0043"), ["observation_mismatch"])
    case("duplicate-track.json", lambda s: s["primitives"].append({"id": "cup-copy", "kind": "box", "xyxy": [300, 180, 400, 290], "objectTrackId": "track-cup-1"}), ["duplicate_track"])
    case("duplicate-id.json", lambda s: s["primitives"].append({"id": "goal-point", "kind": "point", "xy": [1, 1]}), ["duplicate_id"])
    case("invalid-hash.json", lambda s: s["source"].update(contentHash="frame.png"), ["invalid_hash"])
    case("unknown-field.json", lambda s: s.update(execute="move_arm(1, 2)"), ["unknown_field"])
    case("transform-mismatch.json", lambda s: s["display"].update(steps=[{"op": "resize", "width": 320, "height": 240}]), ["transform_mismatch"])
    case("invalid-time.json", lambda s: s["observation"].update(capturedAt="12/12/2026 01:02"), ["invalid_time"])
    case("space-source-mismatch.json", lambda s: s["space"].update(kind="page-pt"), ["space_source_mismatch"])
    case("stale-confirmation.json", lambda s: s.update(review={"status": "confirmed", "by": "operator-a", "planRevision": 3, "contentHash": h("revision 3")}), ["stale_confirmation"], valid=True)
    case("unresolved-track.json", lambda s: prim(s, "cup-region").update(trackStatus="unresolved"), ["track_unresolved"], valid=True)
    case("goal-outside-box-is-fine.json", lambda s: prim(s, "goal-point").update(xy=[600, 20]), [], valid=True)
    case("unsupported-rotation.json", lambda s: s["primitives"].append({"id": "twist", "kind": "rotation-cue", "center": [170, 230], "axis": "x", "axisFrame": "base-camera-image", "direction": "cw"}), ["unsupported_primitive"], profile=True)
    case("unsupported-relation.json", lambda s: s["relations"].append({"id": "r3", "kind": "avoid", "from": "move-cue", "to": "cup-region"}), ["unsupported_relation"], profile=True)
    return files, expected


def answer(obj) -> str:
    return json.dumps(obj, separators=(",", ":"))


def zeros(h_, d):
    return [[0.0] * d for _ in range(h_)]


def ramp(h_, d):
    return [[round(0.01 * (i + j), 2) for j in range(d)] for i in range(h_)]


def response(key, obs="obs-0042", session="demo-01", revision=4, text="", is_action=False, action=None, **extra):
    r = {
        "requestId": key,
        "sessionId": session,
        "sketchId": "sketch-02",
        "planRevision": revision,
        "referenceObservationId": obs,
        "text": text,
        "isAction": is_action,
        "imageWidth": 256,
        "imageHeight": 256,
    }
    if action is not None:
        r["action"] = action
    r.update(extra)
    return r


ACTION_CONTRACT = {"actionUnit": "normalized", "normalization": "demo-norm-stats", "embodiment": "demo-arm-7dof", "environment": "demo-tabletop"}
PROPOSAL = {"bbox": [[48, 96, 88, 154.67]], "point": [[68, 122.67], [172, 138.67]], "arrow": [[[68, 122.67], [172, 138.67]]]}


def place_cup_recording() -> dict:
    sketch = place_cup()
    events = []

    def at(step: float) -> str:
        # Half a second of recording time per step after the capture at
        # 01:02:03.000, so everything up to step 2.8 is inside the 2 s
        # freshness budget of the demo profile.
        millis = 3000 + round(step * 500)
        return f"2026-12-12T01:02:{millis // 1000:02d}.{millis % 1000:03d}Z"

    def ev(t, body, expect, note=None):
        e = {"seq": len(events) + 1, "at": at(t), **body, "expect": expect}
        if note:
            e["note"] = note
        events.append(e)

    ev(0.1, {"type": "sketch", "sketch": sketch}, ["valid"])
    ev(0.2, {"type": "validate", "sketchId": "sketch-02", "policy": True}, ["valid", "receipt_issued"])
    ev(0.3, {"type": "round-trip", "sketchId": "sketch-02"}, ["round_trip_ok"], "JSON and SVG export then import keep ids, source hash, revision and provenance")
    ev(0.4, {"type": "policy-request", "requestId": "req-1", "sketchId": "sketch-02", "idempotencyKey": "k-1"}, ["accepted"])
    ev(0.8, {"type": "policy-response", "idempotencyKey": "k-1", "response": response(
        "req-1", text="<BOR>the cup is left of the tray<EOR><answer>{}</answer><answer>" + answer(PROPOSAL) + "</answer>",
        action=zeros(10, 7))}, ["sketch_proposed", "action_discarded"],
        "reasoning mode returns the reference code's zero action: discarded, not a stop")
    ev(0.9, {"type": "policy-request", "requestId": "req-1-retry", "sketchId": "sketch-02", "idempotencyKey": "k-1"}, ["duplicate"], "the same command again returns the first result")
    ev(1.0, {"type": "policy-request", "requestId": "req-2", "sketchId": "sketch-02", "idempotencyKey": "k-2"}, ["accepted"])
    ev(1.2, {"type": "policy-response", "idempotencyKey": "k-2", "response": response(
        "req-2", text="<BOA>", is_action=True, action=ramp(10, 7), **ACTION_CONTRACT)}, ["action_candidate"])
    ev(1.3, {"type": "policy-request", "requestId": "req-3", "sketchId": "sketch-02", "idempotencyKey": "k-3"}, ["accepted"])
    ev(1.35, {"type": "cancel", "idempotencyKey": "k-3"}, ["cancelled"])
    ev(1.5, {"type": "policy-response", "idempotencyKey": "k-3", "response": response(
        "req-3", text="<BOA>", is_action=True, action=ramp(10, 7), **ACTION_CONTRACT)}, ["late_result_discarded"],
        "a result after cancel is dropped; cancelling never means the robot stopped")
    ev(1.6, {"type": "policy-request", "requestId": "req-4", "sketchId": "sketch-02", "idempotencyKey": "k-4"}, ["accepted"])
    ev(1.65, {"type": "observation", "observation": {"id": "obs-0043", "contentHash": h("synthetic frame obs-0043"), "cameraId": "base-camera", "capturedAt": "2026-12-12T01:02:03.000Z", "clockDomain": CLOCK}}, ["observed"],
       "a newer frame with the same capture time as obs-0042")
    ev(1.7, {"type": "policy-response", "idempotencyKey": "k-4", "response": response(
        "req-4", obs="obs-0043", text="<BOA>", is_action=True, action=ramp(10, 7), **ACTION_CONTRACT)}, ["rejected", "stale_observation"],
        "made on another observation id; equal timestamps do not make it the same")
    ev(1.75, {"type": "check-receipt", "sketchId": "sketch-02"}, ["validated", "newer_observation"], "a new frame alone does not discard the plan")
    ev(1.8, {"type": "policy-request", "requestId": "req-5", "sketchId": "sketch-02", "idempotencyKey": "k-5"}, ["accepted"])
    ev(1.85, {"type": "policy-response", "idempotencyKey": "k-5", "response": response(
        "req-5", session="demo-02", text="<BOA>", is_action=True, action=ramp(10, 7), **ACTION_CONTRACT)}, ["rejected", "session_mismatch"],
        "session B's output never answers session A")
    ev(1.9, {"type": "policy-request", "requestId": "req-6", "sketchId": "sketch-02", "idempotencyKey": "k-6"}, ["accepted"])
    ev(1.95, {"type": "policy-response", "idempotencyKey": "k-6", "response": response(
        "req-6", text="<BOA>", is_action=True, action=ramp(8, 7), actionUnit="normalized", embodiment="demo-arm-7dof", environment="demo-tabletop")},
        ["rejected", "action_shape_mismatch", "action_contract_unknown"])
    ev(1.96, {"type": "policy-request", "requestId": "req-6b", "sketchId": "sketch-02", "idempotencyKey": "k-6b"}, ["accepted"])
    ev(1.97, {"type": "policy-response", "idempotencyKey": "k-6b", "response": response(
        "req-6b", text="<BOA>", is_action=True, action=ramp(10, 7), imageWidth=224, imageHeight=224, **ACTION_CONTRACT)},
        ["rejected", "image_shape_mismatch"])
    for key, text, codes in [
        ("k-7", '<BOR>x<EOR><answer>{"bbox": [1, 2</answer>', ["rejected", "malformed_answer"]),
        ("k-8", '<BOR>x<EOR><answer>{"point": [[10, 10]]}', ["rejected", "partial_answer"]),
        ("k-9", '<BOR>x<EOR><answer>{"lasso": [[10, 10]]}</answer>', ["rejected", "unknown_symbol"]),
        ("k-10", '<BOR>x<EOR><answer>{"rotation_x_cw": [[60, 60]]}</answer>', ["rejected", "unsupported_primitive"]),
        ("k-11", "<BOR>thinking about <BOA> tokens<EOR>", ["no_result", "mode_token_ignored"]),
    ]:
        ev(2.0, {"type": "policy-request", "requestId": "req-" + key, "sketchId": "sketch-02", "idempotencyKey": key}, ["accepted"])
        ev(2.05, {"type": "policy-response", "idempotencyKey": key, "response": response("req-" + key, text=text, action=zeros(10, 7))}, codes)
    ev(2.1, {"type": "policy-request", "requestId": "req-12", "sketchId": "sketch-02", "idempotencyKey": "k-12"}, ["accepted"])
    patch = {
        "format": "document-svg/robot-sketch-patch", "schemaVersion": "0.1", "patchId": "patch-1",
        "sessionId": "demo-01", "sketchId": "sketch-02", "basePlanRevision": 4, "actor": "operator-a", "at": at(2.2),
        "ops": [{"op": "select", "ids": ["goal-point"]}, {"op": "move", "id": "goal-point", "dx": 20, "dy": -10}],
    }
    ev(2.2, {"type": "patch", "patch": patch}, ["applied"])
    stale = copy.deepcopy(patch)
    stale.update(patchId="patch-old", ops=[{"op": "move", "id": "cup-region", "dx": 5, "dy": 0}])
    ev(2.25, {"type": "patch", "patch": stale}, ["rejected", "revision_conflict"], "an edit made on revision 4 arrives after revision 5")
    ev(2.3, {"type": "policy-response", "idempotencyKey": "k-12", "response": response(
        "req-12", text="<BOA>", is_action=True, action=ramp(10, 7), **ACTION_CONTRACT)}, ["rejected", "stale_plan"],
        "the plan was edited while the policy worked")
    ev(2.35, {"type": "check-receipt", "sketchId": "sketch-02"}, ["superseded", "plan_revised"])
    ev(2.4, {"type": "policy-request", "requestId": "req-1-again", "sketchId": "sketch-02", "idempotencyKey": "k-1"}, ["conflict"], "the same key for another revision")
    ev(2.5, {"type": "validate", "sketchId": "sketch-02", "policy": True}, ["valid", "receipt_issued"])
    ev(2.6, {"type": "check-receipt", "sketchId": "sketch-02"}, ["validated"])
    ev(2.7, {"type": "calibration", "calibration": "calib-base@4"}, ["calibration_set"])
    ev(2.8, {"type": "check-receipt", "sketchId": "sketch-02"}, ["stale", "calibration_changed"])
    ev(9.0, {"type": "check-receipt", "sketchId": "sketch-02"}, ["stale", "freshness_expired"], "judged on the recording's clock: 4.5 s after capture, the budget is 2 s")
    return {
        "format": "document-svg/robot-sketch-recording",
        "schemaVersion": "0.1",
        "recordingId": "place-cup-01",
        "clockDomain": CLOCK,
        "description": "Synthetic: a cup to be placed, a recorded policy's reasoning and action outputs, stale and duplicate commands, an edit and a calibration change. No model or robot was run.",
        "events": events,
    }


def tray_recording() -> dict:
    sketch = tray_wipe()
    events = []

    def at(seconds: float) -> str:
        return f"2026-12-12T02:00:{int(seconds):02d}.{round((seconds % 1) * 1000):03d}Z"

    def ev(t, body, expect, note=None):
        e = {"seq": len(events) + 1, "at": at(t), **body, "expect": expect}
        if note:
            e["note"] = note
        events.append(e)

    ev(0.1, {"type": "sketch", "sketch": sketch}, ["valid"])
    ev(0.2, {"type": "validate", "sketchId": "tray-sketch"}, ["valid", "receipt_issued"])
    ev(0.3, {"type": "round-trip", "sketchId": "tray-sketch"}, ["round_trip_ok"], "crop, mirror, letterbox and a zoomed, panned 2x viewport")
    ev(0.4, {"type": "resolve", "sketchId": "tray-sketch", "calibration": "table-plane"},
       ["unsupported", "point:resolved", "point:ambiguous", "point:unsupported", "cartesian:refused"],
       "the plane resolves points on it; the box and the path point off the plane are ambiguous; the rotation cue is not mapped")
    ev(0.5, {"type": "resolve", "sketchId": "tray-sketch", "calibration": "table-depth"},
       ["point:resolved", "point:missing-depth", "cartesian:refused"])
    ev(0.6, {"type": "resolve", "sketchId": "tray-sketch", "calibration": "table-plane-mm"}, ["unsupported"], "a calibration in millimetres is the wrong unit")
    ev(0.7, {"type": "resolve", "sketchId": "tray-sketch", "calibration": "table-distorted"}, ["unsupported"], "lens distortion is not applied by this adapter")
    viewport_only = copy.deepcopy(sketch)
    viewport_only["display"]["viewportRevision"] = 2
    viewport_only["display"]["viewport"] = {"zoom": 3, "pan": [200, 120], "devicePixelRatio": 1}
    ev(0.8, {"type": "sketch", "sketch": viewport_only}, ["valid"])
    ev(0.9, {"type": "check-receipt", "sketchId": "tray-sketch"}, ["validated", "viewport_only"], "zoom, pan and pixel ratio do not invalidate the validation")
    ev(1.0, {"type": "calibration", "calibration": "calib-table@3"}, ["calibration_set"])
    ev(1.1, {"type": "check-receipt", "sketchId": "tray-sketch"}, ["stale", "calibration_changed"])
    recal = copy.deepcopy(viewport_only)
    recal["observation"]["calibrationRevision"] = "3"
    recal["planRevision"] = 2
    recal["provenance"] = {"kind": "human-edit", "parentRevision": 1, "actor": "operator-b"}
    ev(1.2, {"type": "sketch", "sketch": recal}, ["valid"])
    ev(1.3, {"type": "resolve", "sketchId": "tray-sketch", "calibration": "table-plane"}, ["stale-calibration"], "the plane is calibration revision 2")
    ev(1.4, {"type": "validate", "sketchId": "tray-sketch"}, ["valid", "receipt_issued"])
    same_name = copy.deepcopy(recal)
    same_name["planRevision"] = 3
    same_name["provenance"] = {"kind": "human-edit", "parentRevision": 2, "actor": "operator-b"}
    same_name["referenceObservationId"] = "top-0008"
    same_name["observation"]["id"] = "top-0008"
    same_name["observation"]["sequence"] = 8
    same_name["source"]["contentHash"] = h("synthetic frame top-0008")
    ev(1.5, {"type": "sketch", "sketch": same_name}, ["valid"], "the same file name top.png with other bytes")
    ev(1.6, {"type": "check-receipt", "sketchId": "tray-sketch"}, ["stale", "plan_revised", "observation_changed"])
    other_session = copy.deepcopy(same_name)
    other_session["sessionId"] = "tray-02"
    ev(1.7, {"type": "validate", "sketchId": "tray-sketch"}, ["valid", "receipt_issued"])
    ev(1.8, {"type": "sketch", "sketch": other_session}, ["valid"], "the same camera and sketch id in another session")
    ev(1.9, {"type": "check-receipt", "sketchId": "tray-sketch"}, ["stale", "session_mismatch"])
    identity = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
    calibrations = {
        "planar": {
            "table-plane": {"calibrationId": "calib-table", "revision": "2", "cameraId": "top-camera", "imageWidth": 640, "imageHeight": 480,
                            "frameId": "table", "unit": "m", "handedness": "right",
                            "homography": [0.001, 0, -0.32, 0, -0.001, 0.24, 0, 0, 1], "planeZ": 0.0, "validRegion": [0, 0, 640, 400]},
            "table-plane-mm": {"calibrationId": "calib-table", "revision": "2", "cameraId": "top-camera", "imageWidth": 640, "imageHeight": 480,
                               "frameId": "table", "unit": "mm", "handedness": "right",
                               "homography": [1, 0, -320, 0, -1, 240, 0, 0, 1], "planeZ": 0.0, "validRegion": [0, 0, 640, 480]},
        },
        "pinhole": {
            "table-depth": {"calibrationId": "calib-table", "revision": "2", "cameraId": "top-camera", "imageWidth": 640, "imageHeight": 480,
                            "fx": 600, "fy": 600, "cx": 320, "cy": 240, "distortion": [0, 0, 0, 0, 0],
                            "cameraToFrame": [1, 0, 0, 0, 0, -1, 0, 0, 0, 0, -1, 0.9, 0, 0, 0, 1], "frameId": "table", "unit": "m", "handedness": "right",
                            "depthObservationId": "top-0007",
                            "depth": [{"xy": [130, 120], "depth": 0.85}, {"xy": [500, 300], "depth": 0.9}, {"xy": [200, 200]}],
                            "sampleRadiusPx": 3},
            "table-distorted": {"calibrationId": "calib-table", "revision": "2", "cameraId": "top-camera", "imageWidth": 640, "imageHeight": 480,
                                "fx": 600, "fy": 600, "cx": 320, "cy": 240, "distortion": [0.12, -0.03, 0, 0, 0],
                                "cameraToFrame": identity, "frameId": "table", "unit": "m", "handedness": "right",
                                "depthObservationId": "top-0007", "depth": [], "sampleRadiusPx": 3},
        },
    }
    return {
        "format": "document-svg/robot-sketch-recording",
        "schemaVersion": "0.1",
        "recordingId": "tray-wipe-01",
        "clockDomain": "recording-02",
        "description": "Synthetic: a table seen from above, resolved through a plane, a pinhole camera with sparse depth, a calibration in the wrong unit and a distorted lens; receipts across a viewport change, a recalibration, a new frame with the same file name and another session. No camera, model or robot was used.",
        "calibrations": calibrations,
        "events": events,
    }


def outputs() -> dict[Path, str]:
    files: dict[Path, str] = {}

    def put(name, value):
        files[OUT / name] = value if isinstance(value, str) else json.dumps(value, indent=2, ensure_ascii=False) + "\n"

    put("place-cup.sketch.json", place_cup())
    put("tray-wipe.sketch.json", tray_wipe())
    put("place-cup.recording.json", place_cup_recording())
    put("tray-wipe.recording.json", tray_recording())
    patch = {
        "format": "document-svg/robot-sketch-patch", "schemaVersion": "0.1", "patchId": "demo-move-goal",
        "sessionId": "demo-01", "sketchId": "sketch-02", "basePlanRevision": 4, "actor": "operator-a",
        "at": "2026-12-12T01:02:05.000Z",
        "ops": [
            {"op": "move", "id": "goal-point", "dx": 20, "dy": -10},
            {"op": "duplicate", "id": "goal-point", "newId": "goal-alt", "dx": 0, "dy": 60},
        ],
    }
    put("place-cup.patch.json", patch)
    tray = tray_recording()
    put("table-plane.calibration.json", tray["calibrations"]["planar"]["table-plane"])
    put("table-depth.calibration.json", tray["calibrations"]["pinhole"]["table-depth"])
    put("place-cup.response.json", response(
        "request-1", text="<BOR>the cup is left of the tray<EOR><answer>" + answer(PROPOSAL) + "</answer>", action=zeros(10, 7)))
    fail_files, expected = failures()
    for name, value in fail_files.items():
        put(f"failures/{name}", value if isinstance(value, str) else value)
    put("failures/expected.json", expected)
    return files


def main() -> int:
    check = "--check" in sys.argv[1:]
    stale = []
    for path, text in outputs().items():
        if check:
            if not path.is_file() or path.read_text("utf-8") != text:
                stale.append(path.relative_to(ROOT).as_posix())
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, "utf-8")
    if stale:
        print("stale fixtures (run without --check):", *stale, sep="\n  ")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
