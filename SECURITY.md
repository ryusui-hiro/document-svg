# Security policy

Only the latest release receives security fixes.

Report vulnerabilities privately through [GitHub's vulnerability reporting](https://github.com/ryusui-hiro/document-svg/security/advisories/new) (the Security tab → Report a vulnerability). Do not post confidential documents, credentials, or exploit details in public issues.

Treat document input as untrusted. Use conversion limits and process isolation for public upload services. Besides the limits callers set, some readers have fixed bounds on nesting and expansion, listed in [docs/SUPPORT.md](docs/SUPPORT.md#fixed-bounds-for-malformed-input). Conversion warnings require review; they do not certify security or visual fidelity.

Changes require maintainer review. Packages are published only by workflows a maintainer starts by hand from `main`, in protected environments, with short-lived OIDC credentials from npm, PyPI and crates.io; no long-lived registry token is stored in the repository. Repository-side protections are configured on GitHub; CODEOWNERS alone does not enforce them (see [docs/REPOSITORY_SECURITY.md](docs/REPOSITORY_SECURITY.md)).

## Hidden programs in packages and pictures

Attacks on package registries hide programs in install scripts, in dependencies and, as the CryRaster campaign on npm did in December 2026, as encoded text inside an ordinary-looking SVG. These checks keep that out of this project:

- `scripts/check-payloads.py` searches every file of the repository on each pull request, and every archive of a release before it is published, for native programs, also base64-encoded or compressed ones, long encoded text, and SVG files with scripts, outside references or large metadata. A package may hold only the files it is meant to hold.
- `scripts/verify-release-build.py` compares the files of a release byte for byte with what the *Build release artifacts* workflow built from the tagged commit. Nothing is published to npm, PyPI or GitHub Packages when they differ.
- The npm package has no dependencies but its own native packages, and no install script. `scripts/check-npm-lock.py` refuses either in the build tools as well.
- Only the crates listed in `deny.toml` may run a build script, and no crate may carry a compiled program. New versions of dependencies wait a week before Dependabot offers them; security fixes do not wait.

They do not find malicious code written in plain sight; that is what review is for. How to check a package you installed: [Check what you installed](docs/guide/en/installation.md#verify).

## Dependency maintenance

The unmaintained font parser flagged by RUSTSEC-2026-0192 has been replaced with `skrifa 0.44.0`. The replacement shares the maintained Fontations stack already used by the SVG renderer. Run `cargo audit` against the current lockfile before releasing; historical audit results are not guarantees against undiscovered vulnerabilities.

The browser preview helpers perform conservative checks but are not a general-purpose SVG sanitizer. Display previews in an image element; never inject arbitrary SVG into the application DOM. Public document-upload services should isolate conversion in a restricted worker process with memory and time limits.
