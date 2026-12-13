# Recordings read by a model

Details for the `document-svg` skill. docsvg never decodes, uploads or embeds
a recording: it is named by its SHA-256 and the seconds a statement rests on.
Send a recording to a model outside only when the user explicitly says to;
whether a site's or a meeting's recording may leave is their organisation's
rule.

## Remarks from a meeting recording

When the user has a model's remark candidates from a recorded review of a deck
(`docsvg annotate import-remarks --schema` prints their shape) and stills of
the recording listed with their seconds, run `scripts/run-docsvg.sh annotate
import-remarks REMARKS.json --frames FRAMES.json --input DECK --output
NOTES.json --report REPORT.json`. The page is decided by the frames and the
place by the quote; the model's page numbers are only compared. Report every
`unplaced` remark with its reason, every `page_claim_mismatch` flag, and that
every annotation is `needs_review`: it does not say the remark is right.
Guide: `docs/guide/en/meeting-remarks.md`.

## Gauge readings from an inspection video

1. `scripts/run-docsvg.sh binding video-question BINDING.json --recording
   VIDEO [--duration-seconds S] [--requests state/requests.json] --output
   QUESTION.json` writes the question: per point the tag printed on the
   drawing, the equipment, the unit and the possible states, never the normal
   range, and the answer's schema (`binding schema --readings`, strict
   Structured Outputs). `--recording` is only hashed.
2. The user's app asks the model with the video; docsvg calls no model.
3. `scripts/run-docsvg.sh binding import-video BINDING.json --answers
   ANSWERS.json --recording VIDEO --question QUESTION.json --started-at TIME
   --clock synced|unsynced|unknown --received-at TIME --model NAME --run-id ID
   --output obs.jsonl --report IMPORT.json` writes observation JSON Lines:
   every value `provenance: "inferred"`, evidence `kind: "video"` with the
   recording's SHA-256 and `start_seconds`/`end_seconds`, `observed_at` the
   start time plus those seconds (an `unsynced` clock is not used for
   ordering; without `--started-at` arrival orders them).
4. `binding evaluate` as for any observations; the overlay labels a value
   `estimated` with its video time.
5. `binding video-requests BINDING.json --state state/state.json` lists what
   to film on the next round with where each instrument was last read.

Report each value as an estimate with its video time; every `dropped`
reading and why (`unknown_point`, `ambiguous_point`, `invalid_time_range`,
`outside_recording`, `heard_only`); the points `not_answered` (they show as
missing or their last reading); dropped values and unknown statuses noted on
observations; and sounds as notes, never values. Requests ask for an
observation only: never present them as commands to equipment or robots.
Reading accuracy on real footage (shake, reflections) is not verified.
Guide: `docs/guide/en/bindings.md#video`.
