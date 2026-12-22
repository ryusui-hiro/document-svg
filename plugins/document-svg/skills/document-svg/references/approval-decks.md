# Approval slides and their revision

Details for the `document-svg` skill. You write the pages or the changes;
docsvg checks them and calls no model. In the lines below `compose`, `annotate`
and `manifest` are run through `scripts/run-docsvg.sh`.

## Write a deck

When the user wants approval (稟議) slides whose numbers must match their data,
write a deck file (`scripts/run-docsvg.sh compose deck --schema`) with the
pages and data fields, write each page as a visual spec whose every number is a
`{{field}}` binding, and check it with `scripts/run-docsvg.sh compose deck
deck.json --data data.json --page ID --check page.json --png page.png`; fix
what it sends back (numbers typed into text, overflow, overlap, margins,
alignment, glyphs no font draws) and look at the PNG. Save the passing answers
as `{"pages": {"ID": [spec, ...]}}` and run with `--answers FILE --output DIR`
for `deck.pptx`, `deck.pdf` and `deck.report.json`. Report what the report says
stayed editable and became a picture, and its `known_limits` (PPTX connectors
are not glued). Details: `docs/guide/en/approval-decks.md`.

## Revise a finished deck

To change a finished deck after a review, do not compose it again: revise it.

1. `annotate revision-requests NOTES.json --manifest MANIFEST --deck out
   --output requests.json` turns the annotations people accepted on
   `out/deck.pptx` into requests. Never accept one or fill in `accepted_by`
   yourself; report every one left and why.
2. `compose deck deck.json --data data.json --revise requests.json --from out
   --page ID` prints what to change on a page. Answer `{"changes": [...]}` for
   the listed elements only and check it with `--check FILE --png page.png`.
3. The same with `--answers FILE --output out-2` writes the new deck and
   `deck.revision.md`: report each remark, its change and who accepted it.
4. `annotate reanchor NOTES.json --from OLD --to NEW --revised out-2 --output
   NEW-NOTES.json` carries over the annotations that were not applied.

`base-changed` means the data, the deck file or docsvg changed since: ask before
composing the whole deck again.
