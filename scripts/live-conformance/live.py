#!/usr/bin/env python3
"""Try docsvg's GPT-6.3 Astra flows on the real API, and replay the recordings.

  live.py run --yes [FLOW ...]   calls the API with OPENAI_API_KEY; costs money
  live.py replay [FLOW ...]      no key, no network: what CI runs
  live.py shapes [--accept]      how recorded answers differ from the shapes
  live.py status                 which flows have a real recording

See docs/LIVE_CONFORMANCE.md. docsvg itself never calls a model.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
import datetime
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import api as api_module  # noqa: E402
import cassette  # noqa: E402
import flows  # noqa: E402

ROOT = HERE.parents[1]
FOLDER = ROOT / "tests/fixtures/live"
MODEL = "gpt-6.3-astra"


def outcome(context, api, seconds):
    right = sum(check["right"] for check in context.checks)
    usage = dict(api.usage)
    if usage["usd"] is not None:
        usage["usd"] = round(usage["usd"], 4)
    return {"score": {"right": right, "total": len(context.checks)}, "checks": context.checks,
            "strict": context.strict, "notes": context.notes, "usage": usage,
            "seconds": round(seconds, 1)}


def find_docsvg(given):
    path = given or os.environ.get("DOCSVG") or shutil.which("docsvg")
    if not path or not Path(path).is_file():
        raise SystemExit("docsvg was not found; build it and give --docsvg target/debug/docsvg")
    return Path(path).resolve()


def contract(folder):
    return json.loads((folder / "shapes.json").read_text(encoding="utf-8"))


def bodies(recording):
    return [entry["response"]["body"] for entry in recording["exchanges"]]


def run_flow(name, api, docsvg):
    with tempfile.TemporaryDirectory(prefix="docsvg-live-") as work:
        work = Path(work).resolve()
        if api.live:
            api.scrubber.folders = [str(work), str(ROOT)]
        context = flows.Context(api, docsvg, work)
        started = time.monotonic()
        problem = None
        try:
            flows.FLOWS[name](context)
        except flows.PROBLEMS as error:
            problem = f"{type(error).__name__}: {error}"
        return outcome(context, api, time.monotonic() - started), problem


def run(arguments):
    key = os.environ.get("OPENAI_API_KEY")
    if not key:
        raise SystemExit("OPENAI_API_KEY is not set; `live.py replay` needs no key")
    if not arguments.yes:
        raise SystemExit("this sends the kit's made-up inputs to the API and costs money "
                         f"(at most about ${arguments.max_usd:g} by the kit's estimate); add --yes")
    docsvg = find_docsvg(arguments.docsvg)
    version = subprocess.run([docsvg, "--version"], capture_output=True, text=True, check=True).stdout.strip()
    budget = api_module.Budget(arguments.max_requests, arguments.max_usd)
    today = datetime.date.today().isoformat()
    measured = {"format": "document-svg/live-measurement", "version": "1.0", "date": today,
                "model": arguments.model, "docsvg": version, "flows": {}}
    failed = False
    for name in arguments.flows or list(flows.FLOWS):
        if name == "inspection" and not shutil.which("ffmpeg"):
            print(f"{name}: skipped, ffmpeg is needed to make its video")
            measured["flows"][name] = {"problem": "skipped: no ffmpeg"}
            failed = True
            continue
        api = api_module.LiveApi(arguments.model, key, arguments.base_url, budget, arguments.max_seconds)
        result, problem = run_flow(name, api, docsvg)
        result["answered_by"] = sorted(model for model in api.answered_by if model)
        measured["flows"][name] = {**result, **({"problem": problem} if problem else {})}
        report(name, result, problem)
        failed |= problem is not None
        if not problem:
            path = arguments.output / f"{name}.json"
            cassette.save(path, {
                "format": cassette.FORMAT, "version": "1.0", "origin": "recorded", "date": today,
                "model": arguments.model, "docsvg": version, "flow": name,
                "score": result["score"], "exchanges": api.exchanges})
        for line in cassette.compare_shapes(contract(arguments.folder)["objects"],
                                            [e["response"]["body"] for e in api.exchanges]):
            print(f"  shape: {line}")
    arguments.output.mkdir(parents=True, exist_ok=True)
    target = arguments.output / "measurement.json"
    text = json.dumps(cassette.Scrubber([ROOT]).value(measured), ensure_ascii=False, indent=1) + "\n"
    target.write_text(text, encoding="utf-8")
    print(f"about ${budget.spent:.2f} by the kit's estimate; recordings and {target.name} are in {arguments.output}")
    return failed


def report(name, result, problem):
    score, usage = result["score"], result["usage"]
    dollars = "" if not usage["usd"] else f", about ${usage['usd']:.4f}"
    print(f"{name}: {score['right']} of {score['total']} right, {usage['requests']} request(s), "
          f"{usage['input_tokens']} + {usage['output_tokens']} tokens{dollars}, {result['seconds']} s")
    for check in result["checks"]:
        if not check["right"]:
            print(f"  not right: {check['name']} ({check.get('detail')})")
    if problem:
        print(f"  stopped: {problem}")


def recordings(folder, names=None):
    for origin in cassette.ORIGINS:
        for path in sorted((folder / origin).glob("*.json")):
            if path.stem in (names or flows.FLOWS):
                yield path


def replay(arguments):
    docsvg = find_docsvg(arguments.docsvg)
    shapes = contract(arguments.folder)["objects"]
    paths = list(recordings(arguments.folder, arguments.flows))
    if not paths:
        raise SystemExit("no recording to replay")

    def one(path):
        recording = cassette.load(path)
        problems = []
        if path.parent.name != recording["origin"]:
            problems.append(f"its origin is {recording['origin']}")
        problems += [f"secret at {found}" for found in cassette.secrets(recording)]
        problems += [f"shape: {line}" for line in cassette.compare_shapes(shapes, bodies(recording))]
        update = arguments.update_requests and recording["origin"] == "documented"
        api = api_module.ReplayApi(recording, update)
        result, problem = run_flow(recording["flow"], api, docsvg)
        if problem is None:
            try:
                api.finish()
            except api_module.StaleError as stale:
                problem = str(stale)
        if problem:
            problems.append(problem)
        elif update:
            recording["exchanges"], recording["score"] = api.exchanges, result["score"]
            cassette.save(path, recording)
        elif result["score"] != recording["score"]:
            wrong = [f"{c['name']} ({c.get('detail')})" for c in result["checks"] if not c["right"]]
            problems.append(f"score {result['score']}, recorded {recording['score']}; not right: {wrong}")
        return recording, result, problems

    failed = False
    with ThreadPoolExecutor(4) as pool:
        for path, (recording, result, problems) in zip(paths, pool.map(one, paths)):
            state = "FAILED" if problems else "ok"
            print(f"{state} {path.relative_to(arguments.folder)}: {result['score']['right']} of "
                  f"{result['score']['total']} right ({recording['origin']})")
            for problem in problems:
                print(f"  {problem}")
            failed |= bool(problems)
    return failed


def shapes_command(arguments):
    known = contract(arguments.folder)
    seen = [body for path in recordings(arguments.folder, arguments.flows) for body in bodies(cassette.load(path))]
    lines = cassette.compare_shapes(known["objects"], seen)
    print("\n".join(lines) or "every recorded answer has the known shape")
    if arguments.accept and lines:
        known["objects"] = cassette.learn_shapes(known["objects"], seen)
        (arguments.folder / "shapes.json").write_text(json.dumps(known, indent=1) + "\n", encoding="utf-8")
        print("shapes.json now takes these too; check the adapters read them")
        return False
    return bool(lines)


def status(arguments):
    for name in flows.FLOWS:
        path = arguments.folder / "recorded" / f"{name}.json"
        if path.exists():
            recording = cassette.load(path)
            print(f"{name}: recorded {recording['date']}, {recording['model']}, {recording['score']['right']} of "
                  f"{recording['score']['total']} right")
        else:
            print(f"{name}: not run on the real API; only written from the documentation")
    return False


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--folder", type=Path, default=FOLDER, help=argparse.SUPPRESS)
    commands = parser.add_subparsers(dest="command", required=True)
    live = commands.add_parser("run", help="call the real API")
    live.add_argument("--yes", action="store_true", help="agree to send the inputs and to the cost")
    live.add_argument("--model", default=MODEL)
    live.add_argument("--base-url", default="https://api.openai.com/v1")
    live.add_argument("--output", type=Path, default=FOLDER / "recorded")
    live.add_argument("--max-requests", type=int, default=80, help="for all flows together")
    live.add_argument("--max-usd", type=float, default=5.0, help="for all flows together, by the kit's estimate")
    live.add_argument("--max-seconds", type=float, default=900, help="for each flow")
    again = commands.add_parser("replay", help="replay the recordings through docsvg")
    again.add_argument("--update-requests", action="store_true",
                       help="write today's requests into the documented recordings")
    for command in (live, again):
        command.add_argument("--docsvg", help="the docsvg to use (default: $DOCSVG or the one on PATH)")
    form = commands.add_parser("shapes", help="compare recorded answers with shapes.json")
    form.add_argument("--accept", action="store_true", help="widen shapes.json to take them")
    for command in (live, again, form):
        command.add_argument("flows", nargs="*", metavar="FLOW", help=", ".join(flows.FLOWS))
    commands.add_parser("status", help="which flows have a real recording")
    arguments = parser.parse_args(argv)
    unknown = set(getattr(arguments, "flows", [])) - set(flows.FLOWS)
    if unknown:
        parser.error(f"no such flow: {', '.join(sorted(unknown))}")
    chosen = {"run": run, "replay": replay, "shapes": shapes_command, "status": status}[arguments.command]
    return 1 if chosen(arguments) else 0


if __name__ == "__main__":
    sys.exit(main())
