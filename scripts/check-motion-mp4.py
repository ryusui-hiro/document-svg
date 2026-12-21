#!/usr/bin/env python3
"""Check timed review against one synthetic MP4 (issue #423).

`docsvg motion review` reads observations in frame-index sample seconds,
never video PTS, so a tool that lets a person (or a model) watch a video and
note what is wrong has to carry each video time back to the index itself.
This script checks, with one synthetic MP4, that this adapter step is exact
and that review keeps its promises once it is done:

1. `docsvg motion frames --fps 10 --index` draws the fixture caption.
2. ffmpeg encodes the frames, in index order, as a constant-rate MP4 with a
   lossless codec; ffprobe reads back every frame's presentation time.
3. Each frame's time is its index sample's `seconds`, and each decoded
   frame has the pixels of the PNG of that sample (compared as RGB, since
   the MP4 has no alpha): a time seen in the video names that sample.
4. Observations written in video time are carried to index seconds by the
   frame shown at each end of the interval, and `docsvg motion review`
   links a known element to exactly those samples, holds an element the
   asset does not have as unresolved, and refuses everything as stale once
   the asset is a new revision.

ffmpeg and ffprobe are needed only here, never by docsvg. The MP4 is made
fresh in a temporary folder and not kept.

Usage: python3 scripts/check-motion-mp4.py [--docsvg target/debug/docsvg]
"""

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from fractions import Fraction
from pathlib import Path

REPOSITORY = Path(__file__).resolve().parent.parent
FIXTURES = REPOSITORY / "tests" / "fixtures" / "motion"
FPS = 10

failures = []


def check(ok, message):
    print(("ok   " if ok else "FAIL ") + message)
    if not ok:
        failures.append(message)


def run(command, **kwargs):
    return subprocess.run(command, check=False, capture_output=True, text=True, **kwargs)


def must(command, **kwargs):
    result = run(command, **kwargs)
    if result.returncode != 0:
        sys.exit(f"{' '.join(map(str, command))} failed:\n{result.stderr}")
    return result.stdout


def frame_md5s(arguments):
    """The MD5 of every decoded frame as RGB24, in order."""
    out = must(["ffmpeg", "-v", "error", *arguments, "-pix_fmt", "rgb24", "-f", "framemd5", "-"])
    return [line.split(",")[-1].strip() for line in out.splitlines() if line and not line.startswith("#")]


def review(docsvg, work, observations, asset):
    template = json.loads(
        must([docsvg, "motion", "review", asset, work / "caption.motion.json", work / "frames" / "frames.index.json", "--template"])
    )
    template["observations"] = observations
    path = work / "review.json"
    path.write_text(json.dumps(template), encoding="utf-8")
    result = run([docsvg, "motion", "review", asset, work / "caption.motion.json", work / "frames" / "frames.index.json", path])
    return result.returncode, json.loads(result.stdout) if result.stdout.strip() else None


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--docsvg", default=str(REPOSITORY / "target" / "debug" / "docsvg"))
    args = parser.parse_args()
    for tool in ("ffmpeg", "ffprobe"):
        if shutil.which(tool) is None:
            sys.exit(f"{tool} is needed for this check and was not found")
    docsvg = args.docsvg

    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        for name in ("caption.svg", "caption.motion.json"):
            shutil.copy(FIXTURES / name, work / name)
        must([docsvg, "motion", "frames", work / "caption.svg", work / "caption.motion.json", "--state", "in",
              "--fps", str(FPS), "--index", "--output", work / "frames"])
        index = json.loads((work / "frames" / "frames.index.json").read_text(encoding="utf-8"))
        frames = index["frames"]
        seconds = [frame["seconds"] for frame in frames]
        check(index["sampling"] == {"mode": "fps", "fps": FPS, "source": "override"}, f"index sampled at {FPS} fps")

        # Encode in index order (by sequence, not by file name).
        ordered = work / "ordered"
        ordered.mkdir()
        for frame in sorted(frames, key=lambda frame: frame["sequence"]):
            shutil.copy(work / "frames" / frame["png"], ordered / f"{frame['sequence']:04d}.png")
        video = work / "synthetic.mp4"
        must(["ffmpeg", "-v", "error", "-framerate", str(FPS), "-i", ordered / "%04d.png",
              "-c:v", "libx264rgb", "-crf", "0", "-preset", "veryslow", "-r", str(FPS), "-fps_mode", "cfr", video])

        probe = json.loads(must(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_frames",
                                 "-show_entries", "frame=pts,best_effort_timestamp", "-show_entries",
                                 "stream=time_base", "-of", "json", video]))
        time_base = Fraction(probe["streams"][0]["time_base"]) if probe.get("streams") else None
        if time_base is None:
            stream = json.loads(must(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                                      "stream=time_base", "-of", "json", video]))
            time_base = Fraction(stream["streams"][0]["time_base"])
        pts = [Fraction(frame.get("pts", frame.get("best_effort_timestamp"))) * time_base for frame in probe["frames"]]
        check(len(pts) == len(frames), f"{len(pts)} frames in the MP4, {len(frames)} in the index")
        mismatched = [(i + 1, float(p), s) for i, (p, s) in enumerate(zip(pts, seconds)) if Fraction(s).limit_denominator(10**6) != p]
        check(not mismatched, f"every frame's presentation time is its sample's seconds {mismatched[:3]}")

        decoded = frame_md5s(["-i", video])
        drawn = frame_md5s(["-framerate", str(FPS), "-i", ordered / "%04d.png"])
        same = [i + 1 for i, (a, b) in enumerate(zip(decoded, drawn)) if a == b]
        check(len(decoded) == len(drawn) and len(same) == len(drawn), f"{len(same)} of {len(drawn)} decoded frames have their PNG's pixels")

        def shown(t):
            """The index sample of the frame the video shows at time t."""
            t = Fraction(t)
            at = max(i for i, p in enumerate(pts) if p <= t)
            return frames[at]

        def to_index(start, end):
            """[start, end) in video time as [start, end) in index seconds:
            from the sample shown at start to the first sample shown at or
            after end."""
            first = shown(start)
            after = [frames[i] for i, p in enumerate(pts) if p >= Fraction(end)]
            last = after[0]["seconds"] if after else index["state_duration_seconds"]
            return first["seconds"], last

        # A reviewer watching the MP4 notes the label from 0.45 s to 0.7 s:
        # frames shown at 0.4, 0.5 and 0.6 s.
        start, end = to_index("0.45", "0.7")
        wanted = (frames[4]["seconds"], frames[7]["seconds"])
        check((start, end) == wanted, f"video [0.45, 0.7) is index [{start}, {end}), the seconds of samples 5 and 8")
        observation = {"start_seconds": start, "end_seconds": end, "element_id": "label",
                       "evidence": "the name rises through the plate", "review_state": "pending"}
        status, answer = review(docsvg, work, [observation], work / "caption.svg")
        sequences = answer["results"][0].get("sequences") if answer else None
        expected = [frame["sequence"] for frame in frames if start <= frame["seconds"] < end]
        check(status == 0 and answer["status"] == "matched" and sequences == expected,
              f"the label is linked to samples {sequences}, expected {expected}")

        # An element the asset does not have is held, not moved to another.
        wrong = dict(observation, element_id="lable")
        status, answer = review(docsvg, work, [observation, wrong], work / "caption.svg")
        held = answer["results"][1] if answer else {}
        check(status == 1 and held.get("status") == "unresolved" and held.get("reason") == "unknown_id"
              and "sequences" not in held, "a misspelt element id is held as unresolved")

        # Another revision of the asset: the notes link nothing.
        template = json.loads(must([docsvg, "motion", "review", work / "caption.svg", work / "caption.motion.json",
                                    work / "frames" / "frames.index.json", "--template"]))
        edited = work / "caption-v2.svg"
        edited.write_text((work / "caption.svg").read_text(encoding="utf-8").replace("</svg>", "<!-- v2 --></svg>"),
                          encoding="utf-8")
        template["observations"] = [observation]
        notes = work / "notes.json"
        notes.write_text(json.dumps(template), encoding="utf-8")
        result = run([docsvg, "motion", "review", edited, work / "caption.motion.json",
                      work / "frames" / "frames.index.json", notes])
        answer = json.loads(result.stdout) if result.stdout.strip() else {}
        check(result.returncode == 1 and answer.get("status") == "stale" and answer.get("results") == [],
              "notes made on the first revision link nothing on the second")

    print(f"{len(failures)} failure(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
