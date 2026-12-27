# Third-party notices

Complete Rust dependency and font-metric copyright/license texts are included in
`THIRD_PARTY_LICENSES.txt`. Retain that file when redistributing this native package.
This software is based in part on the work of the Independent JPEG Group.

The Python package embeds the `document-svg` Rust core and its permissively
licensed dependencies. Direct binding dependency:

| crate | version | license |
|---|---:|---|
| pyo3 | 0.29.2 | MIT OR Apache-2.0 |

The core's draw.io conversion follows the source of mxGraph and draw.io (Apache-2.0)
and rough.js (MIT) closely in places, and carries outlines converted from draw.io's
stencil libraries, for which draw.io states separate terms that restrict use in
Atlassian products and their marketplace. The license texts and those terms are in
`THIRD_PARTY_LICENSES.txt`; the files concerned are listed in the repository root
`THIRD_PARTY_NOTICES.md`.

The complete dependency audit and license-selection policy is maintained in
the repository root `THIRD_PARTY_NOTICES.md`. Re-run that audit from the lock
file before publishing release wheels.
