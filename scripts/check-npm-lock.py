"""Check that npm can only install what the lock file names, and runs none of it.

npm runs a package's install scripts as soon as it is installed, which is how
most malicious packages act. The Node binding needs one build tool and none of
its packages has such a script; this check keeps it that way when Dependabot or
a person updates the lock file. Every package must come from the npm registry
with a SHA-512 checksum, so that what was reviewed is what is installed.
"""
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
REGISTRY = 'https://registry.npmjs.org/'
# What runs when somebody installs the package or its source.
LIFECYCLE = {'preinstall', 'install', 'postinstall', 'prepare', 'prepublish', 'preprepare', 'postprepare'}


def lock_problems(lock):
    problems = []
    if lock.get('lockfileVersion', 0) < 2:
        problems.append('the lock file is too old to say which packages run install scripts')
    for path, package in lock.get('packages', {}).items():
        if not path:
            continue
        if package.get('link') or not package.get('resolved', '').startswith(REGISTRY):
            problems.append(f'{path}: does not come from {REGISTRY}')
        if not package.get('integrity', '').startswith('sha512-'):
            problems.append(f'{path}: has no SHA-512 checksum')
        if package.get('hasInstallScript'):
            problems.append(f'{path}: runs a script when it is installed')
    return problems


def manifest_problems(manifest):
    problems = [f'package.json has the install script {name!r}'
                for name in sorted(LIFECYCLE & set(manifest.get('scripts', {})))]
    if manifest.get('dependencies'):
        problems.append('package.json has dependencies; the published package has only its own native packages')
    return problems


def main():
    folder = ROOT / 'bindings/node'
    lock = json.loads((folder / 'package-lock.json').read_text(encoding='utf-8'))
    manifest = json.loads((folder / 'package.json').read_text(encoding='utf-8'))
    problems = lock_problems(lock) + manifest_problems(manifest)
    for problem in problems:
        print(f'FAIL: {problem}')
    print(f'Checked {len(lock["packages"]) - 1} npm packages; {len(problems)} findings.')
    return bool(problems)


if __name__ == '__main__':
    sys.exit(main())
