"""Check that release files are the ones GitHub Actions built from the tag.

    python3 scripts/verify-release-build.py --tag v2.4.0 --files DIRECTORY \
        [--source CHECKOUT_OF_THE_TAG]

The checksums beside a release only say that a file was not damaged after
somebody uploaded it: whoever can replace a file can replace its checksum. The
native programs of a release are built by the workflow "Build release
artifacts", and a person puts the release together from that run. This script
goes back to the run itself, downloads what it built for the tagged commit,
and compares it byte for byte with the files about to be published:

* command archives, wheels, the crate, the Python source distribution and the
  WebAssembly package must be the run's own files;
* the native library in each npm package must be the run's own file;
* with --source, the JavaScript, type declarations and documents of the npm
  package must be the files of the tagged commit.

It needs a GitHub token that may read this repository's Actions (`actions:
read`) and publishes nothing. GitHub keeps the files of a run for 14 days, so
a release is published within that time or built again.
"""
import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
from npm_loader import published_only  # noqa: E402

TAGS = {target['tag'] for target in json.loads((ROOT / 'scripts/release-targets.json').read_text(encoding='utf-8'))}
REPOSITORY = 'ryusui-hiro/document-svg'
WORKFLOW = 'build-release.yml'
# Written while the release is put together, and checked by check-payloads.py.
GENERATED = {'package.json'}
# Copied from the top of the repository, not from bindings/node.
LICENSES = {'LICENSE', 'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md', 'THIRD_PARTY_LICENSES.txt'}


def api(path):
    return json.loads(subprocess.check_output(['gh', 'api', f'repos/{REPOSITORY}/{path}']))


def tagged_commit(tag):
    reference = api(f'git/ref/tags/{tag}')['object']
    while reference['type'] == 'tag':
        reference = api(f'git/tags/{reference["sha"]}')['object']
    return reference['sha']


def build_run(commit, runs):
    """The newest successful run a maintainer started from main for this commit."""
    fitting = [run for run in runs
               if run['head_sha'] == commit and run['head_branch'] == 'main'
               and run['event'] == 'workflow_dispatch' and run['conclusion'] == 'success'
               and run['head_repository']['full_name'] == REPOSITORY]
    if not fitting:
        raise SystemExit(f'no successful "Build release artifacts" run from main for {commit}')
    return max(fitting, key=lambda run: run['run_number'])


def built_files(archives):
    """{file name: sha256} of everything a run built, from its artifact archives."""
    built = {}
    for archive in archives:
        with zipfile.ZipFile(io.BytesIO(archive)) as contents:
            for name in contents.namelist():
                if not name.endswith('/'):
                    base = PurePosixPath(name).name
                    if base != 'build-info.json':
                        built[base] = hashlib.sha256(contents.read(name)).hexdigest()
    return built


def download_run(run):
    listed = api(f'actions/runs/{run["id"]}/artifacts?per_page=100')['artifacts']
    expired = [item['name'] for item in listed if item['expired']]
    if expired or not listed:
        raise SystemExit(f'the files of run {run["id"]} are no longer kept; build the release again')
    for item in listed:
        yield subprocess.check_output(['gh', 'api', f'repos/{REPOSITORY}/actions/artifacts/{item["id"]}/zip'])


def compare(directory, built, source=None):
    """What differs between the release files and what the run built."""
    problems, compared = [], 0
    for path in sorted(directory.iterdir()):
        if path.name.endswith(('.zip', '.whl', '.crate', '.tar.gz')) or path.name.startswith('docsvg-browser-'):
            compared += 1
            if built.get(path.name) != hashlib.sha256(path.read_bytes()).hexdigest():
                problems.append(f'{path.name} is not the file the workflow built')
        elif path.name.endswith('.tgz'):
            compared += 1
            problems += compare_npm(path, built, source)
    if not compared:
        problems.append(f'{directory}: nothing to compare')
    return problems, compared


def compare_npm(path, built, source):
    problems = []
    with tarfile.open(path) as archive:
        for member in archive:
            name = member.name.removeprefix('package/')
            if not member.isfile() or name in GENERATED:
                continue
            data = archive.extractfile(member).read()
            if name.endswith('.node'):
                if built.get(name) != hashlib.sha256(data).hexdigest():
                    problems.append(f'{path.name}: {name} is not the file the workflow built')
            elif source:
                original = (source if name in LICENSES else source / 'bindings/node') / name
                expected = original.read_bytes() if original.is_file() else None
                if name == 'native.js' and expected is not None:
                    # The loader of the generated file, asking only for this
                    # project's packages; on GitHub Packages under its scope.
                    data = data.replace(b'@ryusui-hiro/document-svg-', b'document-svg-')
                    expected = published_only(expected.decode(), TAGS).encode()
                if expected != data:
                    problems.append(f'{path.name}: {name} differs from the tagged commit')
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--tag', required=True)
    parser.add_argument('--files', type=Path, required=True)
    parser.add_argument('--source', type=Path)
    args = parser.parse_args()
    if not re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+', args.tag):
        raise SystemExit('expected a version tag such as v2.4.0')
    commit = tagged_commit(args.tag)
    if args.source:
        checked_out = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=args.source, text=True).strip()
        if checked_out != commit:
            raise SystemExit(f'{args.source} is not a checkout of {args.tag}')
    run = build_run(commit, api(f'actions/workflows/{WORKFLOW}/runs?head_sha={commit}&per_page=100')['workflow_runs'])
    problems, compared = compare(args.files, built_files(download_run(run)), args.source)
    for problem in problems:
        print(f'FAIL: {problem}')
    print(f'Compared {compared} release files with run {run["id"]} of {commit}; {len(problems)} differences.')
    return bool(problems)


if __name__ == '__main__':
    sys.exit(main())
