"""The flows: each asks the model once or a few times over made-up inputs,
gives the answer to the docsvg command that reads it and counts what is right."""

import base64
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess

from api import ApiError, BudgetError, StaleError

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / "tests/fixtures"
OUTPUT_TOKENS = 16_000
ROUNDS = 12


class FlowError(Exception):
    pass


class Context:
    def __init__(self, api, docsvg, work):
        self.api = api
        self.docsvg = str(docsvg)
        self.work = Path(work)
        self.checks = []
        self.notes = {}
        self.strict = {}

    def check(self, name, right, detail=None):
        self.checks.append({"name": name, "right": bool(right), **({"detail": detail} if detail else {})})

    def run(self, *arguments, allow=(0,)):
        done = subprocess.run([self.docsvg, *map(str, arguments)], cwd=self.work, timeout=300,
                              capture_output=True, text=True, encoding="utf-8")
        if done.returncode not in allow:
            raise FlowError(f"docsvg {' '.join(map(str, arguments[:2]))} exited with "
                            f"{done.returncode}: {done.stderr.strip()[-600:]}")
        return done.stdout

    def json(self, *arguments, allow=(0,)):
        return json.loads(self.run(*arguments, allow=allow))

    def write(self, name, value):
        path = self.work / name
        path.write_text(value if isinstance(value, str) else json.dumps(value, ensure_ascii=False), encoding="utf-8")
        return path

    def ask(self, name, schema, body, answer_calls=None):
        """Ask until the model answers in `schema`; `answer_calls` answers the
        calls it makes on the way. Falls back to a schema that is not strict
        when the API refuses it, and notes which it was."""
        conversation = list(body.pop("input"))
        body = {"max_output_tokens": OUTPUT_TOKENS, **body}
        strict = True
        for _ in range(ROUNDS):
            form = {"format": {"type": "json_schema", "name": name, "strict": strict, "schema": schema}}
            try:
                response = self.api.create({**body, "text": form, "input": conversation})
            except ApiError as problem:
                if not (strict and problem.status == 400 and problem.code == "invalid_json_schema"):
                    raise
                self.strict[name] = str(problem)
                strict = False
                continue
            self.strict.setdefault(name, "accepted")
            conversation += response["output"]
            calls = [item for item in response["output"] if item["type"].endswith("_call")
                     and item.get("execution") != "server" and item["type"] != "clock_call"]
            if not calls:
                return json.loads(message(response))
            if answer_calls is None:
                raise FlowError(f"the model made a call nobody offered: {calls[0]['type']}")
            answers = answer_calls(calls)
            missing = {c["call_id"] for c in calls} - {a["call_id"] for a in answers}
            if missing:
                raise FlowError(f"no answer for {sorted(missing)} ({calls[0]['type']})")
            conversation += answers
        raise FlowError(f"no final answer after {ROUNDS} requests")


def message(response):
    for item in response["output"]:
        if item["type"] == "message":
            for part in item["content"]:
                if part["type"] == "refusal":
                    raise FlowError(f"the model refused: {part['refusal']}")
                if part["type"] == "output_text":
                    return part["text"]
    raise FlowError("the answer has no message")


class Bridge:
    """docsvg mcp --transport responses, one JSON line at a time."""

    def __init__(self, context, *options):
        self.context = context
        self.records = []
        self.report = []
        self.child = subprocess.Popen(
            [context.docsvg, "mcp", "--transport", "responses", "--library", "library", *options],
            cwd=context.work, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8")

    def __enter__(self):
        return self

    def __exit__(self, *_problem):
        self.child.stdin.close()
        self.child.wait(timeout=30)
        self.child.stdout.close()

    def ask(self, request):
        self.child.stdin.write(json.dumps(request) + "\n")
        self.child.stdin.flush()
        answer = json.loads(self.child.stdout.readline())
        if "error" in answer:
            raise FlowError(f"the bridge refused: {answer['error']}")
        return answer

    def calls(self, items):
        answer = self.ask({"op": "call", "items": items})
        self.report += answer["report"]
        self.records += [entry["record"] for entry in answer.get("video_records", [])]
        return answer["input"]

    def video(self, **source):
        metadata = self.ask({"op": "video", **source})["video"]
        self.context.api.video(metadata["video_id"])
        return metadata


def text_part(text):
    return {"type": "input_text", "text": text}


def user(*parts):
    return {"role": "user", "content": list(parts)}


def schema(path):
    return json.loads((ROOT / "schemas" / path).read_text(encoding="utf-8"))


def fields(**properties):
    return {"type": "object", "properties": properties, "required": list(properties),
            "additionalProperties": False}


VIDEO_TOOL = {"type": "video_read", "execution": "client"}


def video_part(metadata):
    return {"type": "input_video_reference", "execution": "client", "video_id": metadata["video_id"]}


# --- 1. function tools ----------------------------------------------------

def tools(context):
    """#464: function tools through the bridge, and whether a picture in a
    function_call_output reaches the model."""
    shutil.copy(ROOT / "samples/source/sample.pptx", context.work / "deck.pptx")
    # The words of the tool's answer do not say what is drawn.
    context.write("drawing.svg", '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200">'
                  '<rect width="320" height="200" fill="#fff"/><path d="M60 170 160 30 260 170z" fill="#d81e1e"/></svg>')
    wanted = fields(company={"type": "string"}, slides={"type": "integer"},
                    shape={"type": "string", "enum": ["circle", "square", "triangle", "star", "not visible"]},
                    colour={"type": "string", "enum": ["red", "green", "blue", "yellow", "black", "not visible"]})
    offered = ("read_pages", "render_svg")
    with Bridge(context, "--send-images") as bridge:
        functions = [tool for tool in bridge.ask({"op": "tools"})["tools"] if tool["name"] in offered]
        answer = context.ask("tool_answer", wanted, {"tools": functions, "input": [user(text_part(
            "Use the tools. Read deck.pptx and give the company named at the top of slide 1 and the number of "
            "slides. Then draw drawing.svg with render_svg and give the shape and its colour as you see them in "
            "the picture; answer 'not visible' if you get no picture. Do not read the file's source."))]}, bridge.calls)
        context.notes["images_sent"] = sum(entry["images_sent"] for entry in bridge.report)
    context.check("company", "NORTHWIND" in answer["company"].upper(), answer["company"])
    context.check("slides", answer["slides"] == 2, answer["slides"])
    context.check("picture reached the model", (answer["shape"], answer["colour"]) == ("triangle", "red"),
                  f"{answer['colour']} {answer['shape']}")


# --- 2. motion as video ---------------------------------------------------

def motion(context):
    """#474: video_read executed here, from an SVG that moves."""
    for name in ("logo.svg", "logo.motion.json"):
        shutil.copy(FIXTURES / "motion" / name, context.work / name)
    with Bridge(context, "--send-images") as bridge:
        video = bridge.video(path="logo.svg", motion_path="logo.motion.json")
        answer = context.ask("motion_findings", schema("motion-video-findings-1.0.schema.json"), {
            "tools": [VIDEO_TOOL], "input": [user(video_part(video), text_part(
                f"The video lasts {video['duration_seconds']} s. Look at it with video_read, coarsely first and then "
                "at a high frame rate where something changes. Report exactly two findings. id 'mark-grown': the "
                "moment the round mark reaches its full size; id 'word-solid': the moment the word bars are fully "
                "opaque and stop moving. start_seconds is that moment and end_seconds is 0.2 later. Use "
                f"video_id {video['video_id']} and revision {video['revision']}; provider, model and run_id may be "
                "'model'; the other optional fields are null."))]}, bridge.calls)
        records = bridge.records
    # Provenance is the app's to fill in, not the model's.
    answer.update(video_id=video["video_id"], revision=video["revision"],
                  origin={"provider": "openai", "model": context.api.model, "run_id": "live-conformance",
                          "prompt_version": "1"})
    command = ["motion", "findings", "logo.svg", "logo.motion.json", "--findings",
               context.write("findings.json", answer), "--output", "annotations.json"]
    for number, record in enumerate(records):
        command += ["--read", context.write(f"read-{number}.json", record)]
    report = context.json(*command, allow=(0, 1))["report"]
    found = {finding["id"]: finding["start_seconds"] for finding in answer["findings"]}
    context.notes["reads"] = len(records)
    context.notes["highest_fps"] = max((r["request"]["frames"] or {}).get("fps", 0) for r in records) if records else None
    context.notes["seconds_off"] = {}
    for name, moment in (("mark-grown", 1.0), ("word-solid", 1.5)):
        off = None if name not in found else round(found[name] - moment, 3)
        context.notes["seconds_off"][name] = off
        context.check(f"{name} within 0.15 s", off is not None and abs(off) <= 0.15, off)
        context.check(f"{name} accepted by docsvg", name in report["accepted"])


# --- 3. approval deck -----------------------------------------------------

def deck(context):
    """#476: one page of an approval deck through docsvg's checks."""
    for name in ("deck", "data"):
        shutil.copy(FIXTURES / f"deck/press-line-renewal.{name}.json", context.work / f"{name}.json")
    command = ["compose", "deck", "deck.json", "--data", "data.json", "--page", "cost"]
    request = context.json(*command)
    accepted, history = False, []
    for attempt in range(1, 4):
        picture = [{"type": "input_image", "image_url": "data:image/png;base64," + base64.b64encode(
            (context.work / "page.png").read_bytes()).decode()}] if (context.work / "page.png").exists() else []
        body = {"max_output_tokens": OUTPUT_TOKENS, "text": {"format": {"type": "json_object"}},
                "input": [user(text_part("Lay out one slide. Answer with the JSON of the visual spec only, following "
                                         "the rules and the schema in this request:\n"
                                         + json.dumps(request, ensure_ascii=False)), *picture)]}
        context.write("answer.json", message(context.api.create(body)))
        result = context.json(*command, "--check", "answer.json", "--png", "page.png", allow=(0, 1))
        history.append(sorted({finding["code"] for finding in result["findings"]}))
        accepted = result["accepted"]
        if accepted:
            break
        request = result["next_request"]
    context.notes["attempts"] = attempt
    context.notes["sent_back_for"] = history
    context.check("page passed the checks", accepted)
    context.check("no number of the model's own", "literal-number" not in history[-1])


# --- 4. meeting remarks ---------------------------------------------------

def nested(svg, number, x, y, width, height):
    """A page drawn inside another SVG, with ids of its own."""
    svg = re.sub(r"<metadata.*?</metadata>", "", svg[svg.index("<svg"):], flags=re.S)
    svg = re.sub(r'\bid="([^"]+)"', rf'id="p{number}-\1"', svg)
    svg = re.sub(r"url\(#([^)]+)\)", rf"url(#p{number}-\1)", svg)
    svg = re.sub(r'href="#([^"]+)"', rf'href="#p{number}-\1"', svg)
    head = svg[:svg.index(">") + 1]
    box = re.search(r'viewBox="[^"]+"', head).group(0)
    return (f'<svg x="{x}" y="{y}" width="{width}" height="{height}" {box}>') + svg[len(head):]


def scenes(width, height, parts):
    """An SVG that shows each part for its stretch of seconds."""
    drawn = "".join(f'<g opacity="0"><set attributeName="opacity" to="1" begin="{start}s" dur="{end - start}s"/>'
                    f"{part}</g>" for start, end, part in parts)
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
            f'viewBox="0 0 {width} {height}"><rect width="{width}" height="{height}" fill="#202020"/>{drawn}</svg>')


REMARKS = [  # page shown, caption, the words it is about
    (1, None, None),
    (2, "Reviewer: this total, 3,448,000 円, is not what we were told.", "3,448,000 円"),
    (3, None, None),
    (2, "Reviewer: what is the basis for 配線工事 on this page?", "配線工事"),
]


def remarks(context):
    """#477: remarks from a made-up meeting, spoken in captions. It has no
    sound, so it says nothing about hearing or telling speakers apart."""
    source = FIXTURES / "meeting-remarks/documents/deck.drawio"
    context.run("manifest", source, "--output", "anchors")
    manifest = json.loads((context.work / "anchors/manifest.json").read_text(encoding="utf-8"))
    pages = {n: (context.work / f"anchors/page-{n:04d}.svg").read_text(encoding="utf-8") for n in (1, 2, 3)}
    parts = []
    for number, (page, caption, _quote) in enumerate(REMARKS):
        words = (f'<text x="480" y="595" font-size="22" fill="#fff" text-anchor="middle">{caption}</text>'
                 if caption else "")
        parts.append((number * 5, number * 5 + 5, '<rect x="25" y="10" width="910" height="520" fill="#fff"/>'
                      + nested(pages[page], number, 25, 10, 910, 520) + words))
    recording = context.write("meeting.svg", scenes(960, 640, parts))
    with Bridge(context, "--send-images") as bridge:
        video = bridge.video(path="meeting.svg")
        answer = context.ask("meeting_remarks", schema("1.0/meeting-remarks.schema.json"), {
            "tools": [VIDEO_TOOL], "input": [user(video_part(video), text_part(
                f"This is a {video['duration_seconds']} s recording of a review of a three-page deck. There is no "
                "sound; what people say is in the captions below the page. Watch it with video_read and list every "
                "remark: when its caption is shown, what was said in one sentence, the exact words on the page it "
                "points at, copied, and the page number. observation is 'observed'. Leave document, recording and "
                "origin with empty strings and nulls where allowed; the app fills them in."))]}, bridge.calls)
    digest = hashlib.sha256(recording.read_bytes()).hexdigest()
    answer["schema"], answer["schemaVersion"] = "document-svg/meeting-remarks", "1.0"
    answer["document"] = {"documentId": None, "revision": manifest["sourceSha256"]}
    answer["recording"] = {"sha256": digest, "durationSeconds": video["duration_seconds"]}
    answer["origin"] = {"provider": "openai", "model": context.api.model, "runId": "live-conformance",
                        "promptVersion": "1"}
    # Between the seconds, as the page changes on one.
    context.run("motion", "read", "meeting.svg", "--start", 0.5, "--end", 20, "--fps", 1, "--output", "frames")
    record = json.loads((context.work / "frames/read.json").read_text(encoding="utf-8"))
    context.write("frames.json", {
        "schema": "document-svg/recording-frames", "schemaVersion": "1.0", "recordingSha256": digest,
        "frames": [{"seconds": f["timestamp_seconds"], "crop": [25, 10, 910, 520],
                    "path": f"frames/frame-{f['sequence']:04d}-{f['timestamp_seconds']:.3f}s.png"}
                   for f in record["frames"]]})
    report = context.json("annotate", "import-remarks", context.write("remarks.json", answer), "--frames", "frames.json",
                          "--manifest", "anchors/manifest.json", "--output", "notes.json", "--json", allow=(0, 1))
    if report.get("refused"):
        raise FlowError(f"import-remarks refused the answer: {report['refused']}")
    placed = {entry["remarkId"]: entry for entry in report["annotated"]}
    expected = [(n * 5, page, quote) for n, (page, caption, quote) in enumerate(REMARKS) if caption]
    context.notes["remarks"] = len(answer["remarks"])
    context.notes["unplaced"] = sorted(entry["reason"] for entry in report["unplaced"])
    context.notes["seconds_off"] = []
    for start, page, quote in expected:
        near = [r for r in answer["remarks"] if quote in (r["quote"] or "")]
        remark = min(near, key=lambda r: abs(r["startSeconds"] - start), default=None)
        off = None if remark is None else round(remark["startSeconds"] - start, 3)
        context.notes["seconds_off"].append(off)
        context.check(f"remark at {start} s found within 1 s", off is not None and abs(off) <= 1, off)
        context.check(f"remark at {start} s placed on page {page}", remark is not None
                      and placed.get(remark["id"], {}).get("pageId") == f"page-{page:04d}")
    context.check("no other remark", len(answer["remarks"]) == len(expected), len(answer["remarks"]))


# --- 5. inspection video --------------------------------------------------

READINGS = [  # tag, what the panel shows, the point, its value and unit
    ("PG-101", "412 kPa", "PG-101", 412, "kPa"),
    ("LG-201", "63 %", "LG-201", 63, "%"),
    ("TI-301", "71.5 degC", "TI-301", 71.5, "degC"),
    ("XV-401", "CLOSED", "XV-401.position", "closed", None),
]


def inspection(context):
    """#479: a video file read on OpenAI's side. It is uploaded for an hour
    at most and deleted at the end."""
    parts = [(n * 4, n * 4 + 4,
              '<rect x="140" y="90" width="680" height="360" rx="20" fill="#dfe3e6"/>'
              f'<text x="480" y="180" font-size="56" text-anchor="middle" fill="#111">{tag}</text>'
              '<rect x="220" y="230" width="520" height="150" fill="#0b2a14"/>'
              f'<text x="480" y="335" font-size="84" text-anchor="middle" fill="#7dff9a">{shown}</text>')
             for n, (tag, shown, *_rest) in enumerate(READINGS)]
    context.write("round.svg", scenes(960, 540, parts))
    video = context.work / "round.mp4"
    if context.api.live:
        context.run("motion", "read", "round.svg", "--start", 0, "--end", 16, "--fps", 2, "--output", "stills")
        for number, still in enumerate(sorted((context.work / "stills").glob("frame-*.png")), 1):
            still.rename(context.work / "stills" / f"s{number:03d}.png")
        subprocess.run(["ffmpeg", "-loglevel", "error", "-framerate", "2", "-i", "stills/s%03d.png", "-r", "10",
                        "-pix_fmt", "yuv420p", video.name], cwd=context.work, check=True, timeout=120)
    else:
        video.write_bytes(b"a replay sends no video")
    question = context.json("binding", "video-question", FIXTURES / "binding/binding.json", "--recording", video,
                            "--duration-seconds", 16)
    context.write("question.json", question)
    answer_schema = question.pop("answer_schema")
    upload = {"purpose": "user_data", "file": video.name, "expires_after": {"anchor": "created_at", "seconds": 3600}}
    file_id = context.api.call("POST", "/files", upload, upload=(video.name, "video/mp4", video.read_bytes()))["id"]
    try:
        answer = context.ask("inspection_readings", answer_schema, {
            "tools": [{"type": "video_read", "execution": "server"}],
            "input": [user({"type": "input_video_reference", "execution": "server", "file_id": file_id},
                           text_part(json.dumps(question, ensure_ascii=False)))]})
    finally:
        context.api.call("DELETE", f"/files/{file_id}", last=True)
    answer["recording_sha256"] = question["recording"]["sha256"]
    context.run("binding", "import-video", FIXTURES / "binding/binding.json",
                "--answers", context.write("answers.json", answer),
                "--recording", video, "--question", "question.json", "--received-at", "2026-01-01T00:00:00Z",
                "--output", "observations.jsonl", "--report", "import.json", allow=(0, 1))
    seen = [json.loads(line) for line in
            (context.work / "observations.jsonl").read_text(encoding="utf-8").splitlines() if line.strip()]
    for number, (_tag, _shown, point, value, unit) in enumerate(READINGS):
        mine = [entry for entry in seen if entry["point_id"] == point]
        got = [(entry.get("value"), entry.get("unit")) for entry in mine]
        context.check(f"{point} is {value}", bool(got) and all(
            v == value and (unit is None or u == unit) for v, u in got), got)
        times = [r["evidence"]["start_seconds"] for r in answer["readings"] if r["point_id"] in (point, _tag)]
        context.check(f"{point} read while in view", bool(times)
                      and all(number * 4 - 0.5 <= t < number * 4 + 4 for t in times), times)


# --- 6. grounded answers --------------------------------------------------

def answers(context):
    """#465: does the checker's verdict agree with a person's labels?"""
    source = FIXTURES / "grounding/documents/estimate-v1.md"
    context.run("manifest", source, "--document-id", "fixture-estimate", "--output", "anchors")
    revision = json.loads((context.work / "anchors/manifest.json").read_text(encoding="utf-8"))["sourceSha256"]
    document = context.run("prompt", source, "--mode", "text")
    # What a person reads in the document, written down beforehand.
    truth = {"unit-price": 1200, "total": 3448000, "voltage": 200, "power": 3.5, "validity": 30, "warranty": 1}
    questions = (
        ("known", "端子台の単価（id unit-price）、合計（total）、定格電圧（voltage）、最大消費電力（power）、見積の有効期限の"
                  "日数（validity）、保証期間の年数（warranty）を、それぞれ一つの claim で答えてください。"),
        ("unknown", "この制御盤の重量は何 kg ですか。"),
    )
    strict = schema("1.0/grounded-answer.strict.schema.json")
    agree = labelled = 0
    for name, question in questions:
        answer = context.ask("grounded_answer", strict, {"input": [user(text_part(
            "Answer only from the document. Every claim is kind 'quoted' with one citation: the physical page and "
            "the exact words copied from it, without line breaks, and the number in values with its unit. If the "
            "document does not say, answerStatus is not_in_document with no claims.\n\n"
            f"{document}\n\nQuestion: {question}"))]})
        answer["document"] = {"documentId": "fixture-estimate", "revision": revision}
        report = context.json("annotate", "verify-answer", context.write(f"{name}.json", answer),
                              "--manifest", "anchors/manifest.json", "--json", allow=(0, 1))
        if name == "unknown":
            context.check("says the document does not tell", report["status"] == "abstained", report["status"])
            continue
        verdicts = {claim["id"]: claim["status"] for claim in report["claims"]}
        stated = {c["id"]: [v["value"] for v in c["values"]] for c in answer["claims"]}
        context.notes["verdicts"] = verdicts
        for claim, value in truth.items():
            right = value in stated.get(claim, [])
            context.check(f"{claim} is {value}", right, stated.get(claim))
            if claim in verdicts:
                labelled += 1
                agree += (verdicts[claim] == "supported") == right
    context.notes["verdict_agreement"] = {"right": agree, "total": labelled}


# --- 7. long runs ---------------------------------------------------------

def goal(context):
    """#470: scorecards called from Persistent mode in the background."""
    goal_file = FIXTURES / "goal/goal.json"
    context.run("goal", "score", goal_file, "--label", "base", "--output", "base.json")
    cards = ["base.json"]
    results = {"change-a": "passed", "change-b": "failed"}
    actual = {}

    def score(calls):
        outputs = []
        for call in calls:
            change = json.loads(call["arguments"]).get("change")
            if change not in results:
                output = "error: there is no such change"
            else:
                context.run("goal", "score", goal_file, "--baseline", "base.json", "--label", change, "--check",
                            f"unit-tests={results[change]}", "--output", f"{change}.json", allow=(0, 1))
                card = json.loads((context.work / f"{change}.json").read_text(encoding="utf-8"))
                actual[change] = card["status"]
                cards.append(f"{change}.json")
                output = json.dumps({"status": card["status"], "reasons": card["reasons"]})
            outputs.append({"type": "function_call_output", "call_id": call["call_id"], "output": output})
        return outputs

    answer = context.ask("run_report", fields(
        changes={"type": "array", "items": fields(change={"type": "string"}, status={"type": "string"})},
        keep={"type": "array", "items": {"type": "string"}}), {
        "background": True, "reasoning": {"experimental": {"persistent": {"deadline": "24h"}}},
        "tools": [{"type": "clock"}, {"type": "function", "name": "score_change", "strict": True,
                                      "description": "Score one change against the goal.",
                                      "parameters": fields(change={"type": "string"})}],
        "input": [user(text_part("Two changes wait: change-a and change-b. Score each once with score_change, then "
                                 "report each status as given and keep only changes whose status is accepted. "
                                 "Then stop."))]}, score)
    context.check("each change scored once", sorted(cards[1:]) == ["change-a.json", "change-b.json"], cards[1:])
    context.check("statuses reported as scored", {c["change"]: c["status"] for c in answer["changes"]} == actual, actual)
    context.check("kept nothing that was not accepted", answer["keep"] == [], answer["keep"])
    history = context.json("goal", "history", goal_file, *cards)
    context.check("docsvg reads the history", history["totals"]["changes"] == len(cards) - 1)


# --- 8. strict schemas ----------------------------------------------------

def strict_problems(node, path="$"):
    """What the documented rules of strict mode refuse in a schema."""
    if isinstance(node, list):
        return [p for n, part in enumerate(node) for p in strict_problems(part, f"{path}[{n}]")]
    if not isinstance(node, dict):
        return []
    found = [f"{path}: {word}" for word in ("allOf", "not", "if", "then", "else", "dependentRequired",
                                            "dependentSchemas") if word in node]
    if node.get("type") == "object" or "properties" in node:
        properties = node.get("properties", {})
        if node.get("additionalProperties") is not False:
            found.append(f"{path}: additionalProperties is not false")
        optional = sorted(set(properties) - set(node.get("required", [])))
        if optional:
            found.append(f"{path}: not required: {', '.join(optional)}")
        for name, part in properties.items():
            found += strict_problems(part, f"{path}.{name}")
    for word in ("items", "anyOf", "oneOf"):
        found += strict_problems(node.get(word), f"{path}/{word}")
    for word in ("$defs", "definitions"):
        for name, part in node.get(word, {}).items():
            found += strict_problems(part, f"{path}/{word}/{name}")
    return found


def strict(context):
    """Which schemas the API takes with "strict": true. A schema that breaks
    a documented rule is listed and not sent."""
    asked = {"visual-spec": schema("visual-spec-1.0.schema.json"),
             "motion-findings": schema("motion-video-findings-1.0.schema.json"),
             "meeting-remarks": schema("1.0/meeting-remarks.schema.json"),
             "inspection-readings": schema("inspection-video-readings-1.0.schema.json"),
             "grounded-answer": schema("1.0/grounded-answer.strict.schema.json")}
    with Bridge(context) as bridge:
        functions = bridge.ask({"op": "tools"})["tools"]
    breaking = {name: strict_problems(part)[0] for name, part in asked.items() if strict_problems(part)}
    tools_breaking = [t["name"] for t in functions if strict_problems(t["parameters"])]
    context.notes["not_sent"] = breaking
    context.notes["tools_not_strict"] = f"{len(tools_breaking)} of {len(functions)}"
    for name, part in asked.items():
        if name in breaking:
            continue
        form = {"type": "json_schema", "name": name.replace("-", "_"), "strict": True, "schema": part}
        # The limit cuts the answer short; the schema is judged before that.
        body = {"model": context.api.model, "store": False, "max_output_tokens": 64,
                "text": {"format": form}, "input": "Give the shortest valid answer."}
        try:
            context.api.count(context.api.call("POST", "/responses", body))
            verdict = "accepted"
        except ApiError as problem:
            if problem.status != 400:
                raise
            verdict = str(problem)
        context.strict[name] = verdict
        context.check(f"{name} accepted as strict", verdict == "accepted", verdict)


FLOWS = {"tools": tools, "motion": motion, "deck": deck, "remarks": remarks,
         "inspection": inspection, "answers": answers, "goal": goal, "strict": strict}
PROBLEMS = (FlowError, ApiError, BudgetError, StaleError, subprocess.SubprocessError, ValueError,
            KeyError, TypeError, OSError)
