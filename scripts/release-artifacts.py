"""Stage and verify versioned release files; never publishes to a registry."""
import argparse
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
import native_requirements  # noqa: E402
from npm_loader import published_only  # noqa: E402

TARGETS = json.loads((ROOT / 'scripts/release-targets.json').read_text())
LICENSES = ['LICENSE', 'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md', 'THIRD_PARTY_LICENSES.txt']
NODE_FILES = ['index.js', 'native.js', 'load-error.js', 'index.d.ts', 'preview-ui.js', 'preview-ui.d.ts', 'README.md']
# The wheels are tagged manylinux_2_28; their glibc limit is that tag's, not
# the lower one of the Node.js package.
WHEEL_GLIBC = '2.28'


def sha256(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def version():
    rust = tomllib.loads((ROOT / 'Cargo.toml').read_text())['package']['version']
    node = json.loads((ROOT / 'bindings/node/package.json').read_text())['version']
    python = tomllib.loads((ROOT / 'bindings/python/pyproject.toml').read_text())['project']['version']
    if not rust == node == python:
        raise ValueError('release versions do not agree')
    for path in ('bindings/node/Cargo.toml', 'bindings/python/Cargo.toml'):
        if tomllib.loads((ROOT / path).read_text())['package']['version'] != rust:
            raise ValueError(f'{path}: release version mismatch')
    for path in ('plugins/document-svg/.codex-plugin/plugin.json', 'plugins/document-svg/.claude-plugin/plugin.json'):
        if json.loads((ROOT / path).read_text())['version'].split('+')[0] != rust:
            raise ValueError(f'{path}: release version mismatch')
    return rust


def check_wheel(path, expected, target=None):
    """Check identity, notices and bundled libraries; with a target, what it needs from the system."""
    with zipfile.ZipFile(path) as archive:
        names = archive.namelist()
        metadata = archive.read(next(name for name in names if name.endswith('.dist-info/METADATA'))).decode()
        wheel = archive.read(next(name for name in names if name.endswith('.dist-info/WHEEL'))).decode()
        if ('Name: document-svg\n' not in metadata or f'Version: {expected}\n' not in metadata
                or 'License-Expression: MIT OR Apache-2.0' not in metadata or 'Tag: cp310-abi3-' not in wheel):
            raise ValueError(f'{path.name}: unexpected wheel metadata')
        for name in ('LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_LICENSES.txt'):
            if not any(entry.endswith('/' + name) for entry in names):
                raise ValueError(f'{path.name}: missing {name}')
        extra_libraries = [entry for entry in names if re.search(r'\.(?:so(?:\.[0-9]+)*|pyd|dll)$', entry) and '/_native' not in entry]
        if extra_libraries:
            raise ValueError(f'{path.name}: review bundled native library licenses: {extra_libraries}')
        if target:
            native = [entry for entry in names if '/_native' in entry]
            if len(native) != 1:
                raise ValueError(f'{path.name}: expected one native module, got {native}')
            native_requirements.check(archive.read(native[0]), path.name, target, glibc=WHEEL_GLIBC)


def npm_command():
    # On Windows npm is a .cmd file, which subprocess finds only by its full name.
    return shutil.which('npm') or 'npm'


def npm_pack(package, output):
    subprocess.run([npm_command(), 'pack', '--ignore-scripts', '--pack-destination', str(output.resolve())],
                   cwd=package, check=True)


def stage_target(tag):
    target = next(item for item in TARGETS if item['tag'] == tag)
    release_version = version()
    destination = ROOT / 'dist/artifacts' / tag
    destination.mkdir(parents=True, exist_ok=False)
    binding = ROOT / 'bindings/node' / f'document-svg.{tag}.node'
    if not binding.is_file():
        raise ValueError(f'missing native binding for {tag}')
    native_requirements.check(binding.read_bytes(), binding.name, target)
    shutil.copy2(binding, destination / binding.name)
    wheels = list((ROOT / 'dist/wheels').glob('*.whl'))
    if len(wheels) != 1:
        raise ValueError(f'expected one ABI3 wheel for {tag}, got {len(wheels)}')
    for wheel in wheels:
        check_wheel(wheel, release_version, target)
        shutil.copy2(wheel, destination / wheel.name)
    if target.get('libc') != 'glibc':
        executable = 'docsvg.exe' if target['os'] == 'win32' else 'docsvg'
        binary = ROOT / 'target' / target['target'] / 'release' / executable
        output = subprocess.check_output([str(binary), '--version'], text=True).strip()
        if output != f'docsvg {release_version}':
            raise ValueError(f'unexpected CLI version: {output}')
        native_requirements.check(binary.read_bytes(), executable, target)
        archive_path = destination / f'docsvg-{release_version}-{target["target"]}.zip'
        with zipfile.ZipFile(archive_path, 'w', zipfile.ZIP_DEFLATED) as archive:
            archive.write(binary, executable)
            for filename in LICENSES:
                archive.write(ROOT / filename, filename)
    info = dict(version=release_version, target=target['target'], tag=tag,
                commit=os.environ.get('GITHUB_SHA', subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()),
                files={path.name: sha256(path) for path in sorted(destination.iterdir())})
    (destination / 'build-info.json').write_text(json.dumps(info, indent=2) + '\n')
    print(f'Staged {tag}: {len(info["files"])} checked artifacts')


def copy_licenses(destination):
    for filename in LICENSES:
        shutil.copy2(ROOT / filename, destination / filename)


def native_package(target, binary, package, release_version, source_config):
    """Write the npm package that holds the binding of one target."""
    name = f'document-svg-{target["tag"]}'
    binary_name = f'document-svg.{target["tag"]}.node'
    package.mkdir()
    shutil.copy2(binary, package / binary_name)
    copy_licenses(package)
    config = dict(name=name, version=release_version, description=f'Native document-svg binding for {target["tag"]}',
                  license='MIT OR Apache-2.0', main=binary_name, os=[target['os']], cpu=[target['cpu']],
                  files=[binary_name] + LICENSES, engines={'node': '>=18'},
                  repository=source_config['repository'], publishConfig={'access': 'public'})
    if target.get('libc'):
        config['libc'] = [target['libc']]
    (package / 'package.json').write_text(json.dumps(config, indent=2) + '\n')
    return name


def loader_package(package, optional, source_config):
    """Write the document-svg npm package, which picks one of `optional`."""
    package.mkdir()
    for name in NODE_FILES:
        shutil.copy2(ROOT / 'bindings/node' / name, package / name)
    native = package / 'native.js'
    native.write_text(published_only(native.read_text(), {target['tag'] for target in TARGETS}))
    for name in ['docs', 'examples']:
        shutil.copytree(ROOT / 'bindings/node' / name, package / name)
    copy_licenses(package)
    config = dict(source_config)
    config.pop('devDependencies', None)
    config.pop('scripts', None)
    config['optionalDependencies'] = optional
    config['publishConfig'] = {'access': 'public'}
    config['files'] = [name for name in config['files'] if not name.endswith('.node')]
    (package / 'package.json').write_text(json.dumps(config, indent=2) + '\n')


def install_target(tag, project):
    """Install the packages of one staged target into a new project, as npm would after a release."""
    target = next(item for item in TARGETS if item['tag'] == tag)
    release_version = version()
    source_config = json.loads((ROOT / 'bindings/node/package.json').read_text())
    project.mkdir(parents=True, exist_ok=False)
    (project / 'package.json').write_text('{"name": "install-test", "version": "0.0.0", "private": true}\n')
    with tempfile.TemporaryDirectory() as work:
        work = Path(work)
        binary = ROOT / 'dist/artifacts' / tag / f'document-svg.{tag}.node'
        name = native_package(target, binary, work / 'native', release_version, source_config)
        loader_package(work / 'loader', {name: release_version}, source_config)
        for package in ('native', 'loader'):
            npm_pack(work / package, work)
        tarballs = [str(path) for path in sorted(work.glob('*.tgz'))]
        # The musl packages are installed on a glibc system, for the containers
        # that try them. npm goes by these options for optional packages only,
        # and leaves one out without an error when it does not fit.
        platform = [f'--os={target["os"]}', f'--cpu={target["cpu"]}']
        if target.get('libc'):
            platform.append(f'--libc={target["libc"]}')
        subprocess.run([npm_command(), 'install', '--ignore-scripts', '--no-audit', '--no-fund',
                        '--save-optional', *platform, *tarballs], cwd=project, check=True)
    for package in ('document-svg', name):
        if not (project / 'node_modules' / package / 'package.json').is_file():
            raise ValueError(f'npm did not install {package}')
    print(f'Installed document-svg {release_version} for {tag} into {project}')


def browser_archive(release_version):
    # Not document-svg-*.tgz: the npm workflow publishes the files of that
    # name, and this package is not on the registry.
    return f'docsvg-browser-{release_version}.tgz'


def stage_browser():
    """Pack the built WebAssembly package as a file for the GitHub release."""
    release_version = version()
    source = ROOT / 'bindings/wasm'
    if not (source / 'web/pkg/document_svg_wasm_bg.wasm').is_file():
        raise ValueError('run npm run build:wasm in bindings/wasm first')
    destination = ROOT / 'dist/artifacts/browser'
    destination.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory() as work:
        package = Path(work) / 'package'
        shutil.copytree(source, package, ignore=shutil.ignore_patterns('node_modules', 'src', 'scripts', '.gitignore'))
        for name in ('LICENSE', 'LICENSE-MIT', 'LICENSE-APACHE'):
            shutil.copy2(ROOT / name, package / name)
        # They build and test the package in the repository only.
        config = json.loads((package / 'package.json').read_text())
        config.pop('scripts', None)
        (package / 'package.json').write_text(json.dumps(config, indent=2) + '\n')
        npm_pack(package, Path(work))
        packed, = Path(work).glob('*.tgz')
        check_browser(packed, release_version)
        shutil.copy2(packed, destination / browser_archive(release_version))
    print(f'Staged {browser_archive(release_version)}')


def check_browser(path, release_version):
    with tarfile.open(path) as archive:
        names = archive.getnames()
        config = json.loads(archive.extractfile('package/package.json').read())
    if config['name'] != 'document-svg-browser' or config['version'] != release_version:
        raise ValueError(f'{path.name}: unexpected package identity')
    for name in ('LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_LICENSES.txt', 'web/node.js',
                 'web/pkg/document_svg_wasm.js', 'web/pkg/document_svg_wasm_bg.wasm'):
        if f'package/{name}' not in names:
            raise ValueError(f'{path.name}: missing {name}')


def assemble(artifacts, output, commit):
    release_version = version()
    output.mkdir(parents=True, exist_ok=False)
    packages = output / 'npm-packages'
    packages.mkdir()
    source_config = json.loads((ROOT / 'bindings/node/package.json').read_text())
    optional = {}
    for target in TARGETS:
        tag = target['tag']
        candidates = [path for path in artifacts.rglob('build-info.json')
                      if json.loads(path.read_text()).get('tag') == tag]
        if len(candidates) != 1:
            raise ValueError(f'missing or duplicate artifact manifest: {tag}')
        info_path = candidates[0]
        info = json.loads(info_path.read_text())
        if info['version'] != release_version or info['commit'] != commit:
            raise ValueError(f'{tag}: source revision/version mismatch')
        for filename, expected in info['files'].items():
            if Path(filename).name != filename:
                raise ValueError('unsafe artifact filename')
            path = info_path.parent / filename
            if sha256(path) != expected:
                raise ValueError(f'checksum mismatch: {filename}')
            if path.suffix == '.whl':
                check_wheel(path, release_version, target)
                shutil.copy2(path, output / filename)
            elif path.suffix == '.zip':
                shutil.copy2(path, output / filename)
        package = packages / f'document-svg-{tag}'
        name = native_package(target, info_path.parent / f'document-svg.{tag}.node', package, release_version, source_config)
        optional[name] = release_version
        npm_pack(package, output)

    loader_package(packages / 'document-svg', optional, source_config)
    npm_pack(packages / 'document-svg', output)

    # GitHub Packages requires an owner scope. Build a separate authenticated
    # mirror, including scoped native dependencies and matching loader names.
    mirrors = output / 'github-packages'
    mirrors.mkdir()
    for source in sorted(packages.iterdir()):
        mirror = mirrors / source.name
        shutil.copytree(source, mirror)
        config = json.loads((mirror / 'package.json').read_text())
        config['name'] = '@ryusui-hiro/' + config['name']
        config['publishConfig'] = {'access': 'public', 'registry': 'https://npm.pkg.github.com'}
        if 'optionalDependencies' in config:
            config['optionalDependencies'] = {'@ryusui-hiro/' + name: value for name, value in config['optionalDependencies'].items()}
            index = (mirror / 'native.js').read_text()
            index = re.sub(r"require\((['\"])(document-svg-[^'\"]+)(['\"])\)", r"require(\1@ryusui-hiro/\2\3)", index)
            (mirror / 'native.js').write_text(index)
        (mirror / 'package.json').write_text(json.dumps(config, indent=2) + '\n')
        npm_pack(mirror, output)

    for pattern in ('*.crate', '*.tar.gz'):
        sources = list(artifacts.rglob(pattern))
        if len(sources) != 1:
            raise ValueError(f'expected one source artifact for {pattern}')
        shutil.copy2(sources[0], output / sources[0].name)
    browser = list(artifacts.rglob(browser_archive(release_version)))
    if len(browser) != 1:
        raise ValueError('expected one browser package')
    check_browser(browser[0], release_version)
    shutil.copy2(browser[0], output / browser[0].name)
    for filename in ('THIRD_PARTY_LICENSES.txt',):
        shutil.copy2(ROOT / filename, output / filename)
    shutil.copy2(ROOT / 'docs/DEPENDENCY_LICENSES.json', output / 'DEPENDENCY_LICENSES.json')
    manifest = dict(version=release_version, commit=commit,
                    files={path.name: sha256(path) for path in sorted(output.iterdir()) if path.is_file()})
    (output / 'release-manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    (output / 'SHA256SUMS').write_text(''.join(f'{digest}  {name}\n' for name, digest in manifest['files'].items()))
    print(f'Assembled {release_version}: {len(manifest["files"])} files')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    stage = commands.add_parser('stage-target')
    stage.add_argument('--tag', required=True, choices=[item['tag'] for item in TARGETS])
    install = commands.add_parser('install-target')
    install.add_argument('--tag', required=True, choices=[item['tag'] for item in TARGETS])
    install.add_argument('--project', type=Path, required=True)
    commands.add_parser('stage-browser')
    collect = commands.add_parser('assemble')
    collect.add_argument('--artifacts', type=Path, required=True)
    collect.add_argument('--output', type=Path, required=True)
    collect.add_argument('--commit', required=True)
    args = parser.parse_args()
    if args.command == 'stage-target':
        stage_target(args.tag)
    elif args.command == 'install-target':
        install_target(args.tag, args.project)
    elif args.command == 'stage-browser':
        stage_browser()
    else:
        assemble(args.artifacts, args.output, args.commit)


if __name__ == '__main__':
    main()
