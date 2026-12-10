"""Checks for the Codex/Claude Code plugin, its wrappers and the installers.

The wrappers run against a stand-in docsvg, and the installers against
stand-in codex/claude/gh/cargo commands with a throwaway HOME, so nothing here
installs anything or needs the real CLIs.
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest

ROOT = Path(__file__).resolve().parents[1]
PLUGIN = ROOT / 'plugins/document-svg'
SKILL_DIR = PLUGIN / 'skills/document-svg'
SCRIPTS = SKILL_DIR / 'scripts'
COMMANDS = PLUGIN / 'commands'


def frontmatter(path):
    text = path.read_text(encoding='utf-8')
    match = re.match(r'---\n(.*?)\n---\n', text, re.S)
    if not match:
        raise AssertionError(f'{path} has no frontmatter')
    fields = {}
    for line in match.group(1).splitlines():
        key, _, value = line.partition(':')
        fields[key.strip()] = value.strip()
    return fields, text[match.end():]


def cargo_version():
    for line in (ROOT / 'Cargo.toml').read_text(encoding='utf-8').splitlines():
        if line.startswith('version'):
            return line.split('"')[1]
    raise AssertionError('no version in Cargo.toml')


class ManifestTests(unittest.TestCase):
    def test_versions_and_names_agree(self):
        claude = json.loads((PLUGIN / '.claude-plugin/plugin.json').read_text())
        codex = json.loads((PLUGIN / '.codex-plugin/plugin.json').read_text())
        self.assertEqual(claude['version'], cargo_version())
        self.assertEqual(codex['version'], cargo_version())
        self.assertEqual(claude['name'], 'document-svg')
        self.assertEqual(codex['name'], 'document-svg')
        self.assertTrue((PLUGIN / codex['skills']).is_dir())
        self.assertLessEqual(len(codex['interface']['defaultPrompt']), 3)

    def test_marketplaces_point_at_the_plugin(self):
        claude = json.loads((ROOT / '.claude-plugin/marketplace.json').read_text())
        codex = json.loads((ROOT / '.agents/plugins/marketplace.json').read_text())
        self.assertEqual((ROOT / claude['plugins'][0]['source']).resolve(), PLUGIN)
        self.assertEqual((ROOT / codex['plugins'][0]['source']['path']).resolve(), PLUGIN)

    def test_descriptions_state_the_reverse_limit(self):
        for path in (PLUGIN / '.claude-plugin/plugin.json', PLUGIN / '.codex-plugin/plugin.json'):
            self.assertIn('does not rebuild', json.loads(path.read_text())['description'], path)


class SkillTests(unittest.TestCase):
    def setUp(self):
        self.fields, self.body = frontmatter(SKILL_DIR / 'SKILL.md')

    def test_frontmatter(self):
        self.assertEqual(self.fields['name'], 'document-svg')
        # Codex and the Agent Skills format cap descriptions at 1,024 characters.
        self.assertLessEqual(len(self.fields['description']), 1024)
        self.assertIn('placeholder', self.fields['description'])

    def test_stays_small_enough_to_load_on_every_use(self):
        text = (SKILL_DIR / 'SKILL.md').read_text(encoding='utf-8')
        self.assertLess(len(text.splitlines()), 500)
        self.assertLess(len(text.encode()), 20_000)

    def test_every_referenced_script_and_file_exists(self):
        for name in set(re.findall(r'scripts/([\w.-]+\.(?:sh|py))', self.body)):
            self.assertTrue((SCRIPTS / name).is_file(), name)
        for name in set(re.findall(r'\]\((references/[\w./-]+)\)', self.body)):
            self.assertTrue((SKILL_DIR / name).is_file(), name)

    def test_covers_each_operation_and_its_limits(self):
        for phrase in ['--stencils', '--embed-drawio-source', '--raster-tones', 'reverse-document.sh',
                       'transform-document.sh', 'render-preview.sh', 'formats', 'not reconstructed',
                       'authoring/cloud_icons.py', 'BUSINESS_ARCHITECTURE.md', 'exit code 69'.lower(),
                       'library find', 'library add', 'library export', 'prompt input --mode text',
                       '--max-tokens', 'check file.svg --png', 'docsvg mcp']:
            self.assertIn(phrase.lower(), self.body.lower(), phrase)


class CommandTests(unittest.TestCase):
    def test_commands_use_whole_argument_string(self):
        # Claude Code numbers positional arguments from 0, so "$1" is the
        # second argument; the commands read $ARGUMENTS instead.
        for path in COMMANDS.glob('*.md'):
            fields, body = frontmatter(path)
            self.assertTrue(fields.get('description'), path)
            self.assertIsNone(re.search(r'\$\d', body), f'{path.name} uses a positional placeholder')
            if path.name != 'setup.md':
                self.assertIn('$ARGUMENTS', body, path.name)

    def test_allowed_tools_cover_quoted_plugin_paths(self):
        # A plugin loaded from a path with a space is run as "<path>/script",
        # which only a rule starting with a quote matches.
        for path in COMMANDS.glob('*.md'):
            fields, _ = frontmatter(path)
            rules = fields['allowed-tools']
            self.assertIn('Bash(${CLAUDE_PLUGIN_ROOT}/', rules, path.name)
            self.assertIn('Bash("${CLAUDE_PLUGIN_ROOT}/', rules, path.name)

    def test_library_command_covers_each_operation(self):
        _, body = frontmatter(COMMANDS / 'library.md')
        for operation in ['add', 'list', 'find', 'show', 'path', 'export', 'edit', 'remove']:
            self.assertIn(f'`{operation} ', body, operation)
        self.assertIn('Confirm with the user before `remove`', body)
        self.assertIn('warning_count', body)

    def test_ai_commands_bound_their_work(self):
        _, prompt = frontmatter(COMMANDS / 'prompt.md')
        for phrase in ['--mode text', '--mode both', '--max-tokens', '<warnings>', 'estimates']:
            self.assertIn(phrase, prompt, phrase)
        _, check = frontmatter(COMMANDS / 'check.md')
        for phrase in ['--png', 'Exit status 0', 'three rounds', 'look at it']:
            self.assertIn(phrase, check, phrase)

    def test_mcp_server_runs_through_the_resolver(self):
        servers = json.loads((PLUGIN / '.mcp.json').read_text())['mcpServers']
        self.assertEqual(list(servers), ['docsvg'])
        server = servers['docsvg']
        self.assertEqual(server['args'], ['mcp'])
        relative = server['command'].removeprefix('${CLAUDE_PLUGIN_ROOT}/')
        self.assertEqual(relative, 'skills/document-svg/scripts/run-docsvg.sh')
        self.assertTrue((PLUGIN / relative).is_file())
        self.assertNotIn('--install', json.dumps(server))

    def test_referenced_plugin_paths_exist(self):
        for path in COMMANDS.glob('*.md'):
            text = path.read_text(encoding='utf-8')
            for relative in set(re.findall(r'\$\{CLAUDE_PLUGIN_ROOT\}/([\w./-]+\.(?:sh|py|md))', text)):
                self.assertTrue((PLUGIN / relative).is_file(), f'{path.name}: {relative}')


FAKE_DOCSVG = textwrap.dedent('''\
    #!/bin/sh
    # Stand-in for docsvg: record the arguments and write what the real one would.
    printf '%s\\n' "$*" >> "$FAKE_LOG"
    case "$1" in
      --version) echo "docsvg 0.0.0"; exit 0 ;;
      library|prompt|check|mcp) exit 0 ;;
      transform|reverse)
        mode=$1; shift; input=$1; shift
        while [ "$#" -gt 0 ]; do
          [ "$1" = --output ] && { cp "$input" "$2" 2>/dev/null || : > "$2"; }
          shift
        done
        exit 0 ;;
    esac
    input=$1; shift
    while [ "$#" -gt 0 ]; do
      if [ "$1" = --output ]; then
        printf '<svg xmlns="http://www.w3.org/2000/svg"/>' > "$2/page-0001.svg"
        printf '{"page_count":1,"warnings":[]}' > "$2/conversion.json"
      fi
      shift
    done
''')


@unittest.skipIf(sys.platform == 'win32', 'the wrappers are POSIX shell scripts')
class WrapperTests(unittest.TestCase):
    def setUp(self):
        self.work = Path(tempfile.mkdtemp(prefix='docsvg wrapper '))
        self.addCleanup(shutil.rmtree, self.work)
        self.fake = self.work / 'bin/docsvg'
        self.fake.parent.mkdir()
        self.fake.write_text(FAKE_DOCSVG)
        self.fake.chmod(0o755)
        self.log = self.work / 'calls.log'
        self.env = dict(os.environ, DOCSVG_BIN=str(self.fake), FAKE_LOG=str(self.log))

    def run_script(self, name, *args, env=None):
        return subprocess.run([str(SCRIPTS / name), *map(str, args)], env=env or self.env,
                              capture_output=True, text=True)

    def calls(self):
        return self.log.read_text().splitlines() if self.log.exists() else []

    def test_convert_defaults_beside_input_and_refuses_reuse(self):
        source = self.work / 'my report.pdf'
        source.write_bytes(b'%PDF')
        first = self.run_script('convert-document.sh', source, '--stencils', 'lib.xml')
        self.assertEqual(first.returncode, 0, first.stderr)
        output = self.work / 'my report-svg'
        self.assertTrue((output / 'conversion.json').is_file())
        self.assertIn('--stencils lib.xml', self.calls()[0])
        again = self.run_script('convert-document.sh', source)
        self.assertEqual(again.returncode, 73)
        self.assertIn('not empty', again.stderr)

    def test_prompt_arguments_pass_through_unchanged(self):
        result = self.run_script('run-docsvg.sh', 'prompt', self.work / 'my report.pdf', '--mode', 'text')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls(), [f'prompt {self.work}/my report.pdf --mode text'])

    def test_library_arguments_pass_through_unchanged(self):
        result = self.run_script('run-docsvg.sh', 'library', 'find', self.work / 'my report.pdf', '--json')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls(), [f'library find {self.work}/my report.pdf --json'])

    def test_convert_reports_missing_input(self):
        result = self.run_script('convert-document.sh', self.work / 'absent.pdf')
        self.assertEqual(result.returncode, 66)

    def test_transform_inside_page_directory_writes_beside_it(self):
        pages = self.work / 'deck-svg'
        pages.mkdir()
        (pages / 'conversion.json').write_text('{}')
        (pages / 'page-0001.svg').write_text('<svg/>')
        result = self.run_script('transform-document.sh', pages / 'page-0001.svg', '--minify')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.work / 'deck-svg-transformed/page-0001.svg').is_file())
        self.assertEqual(sorted(p.name for p in pages.iterdir()), ['conversion.json', 'page-0001.svg'])

    def test_transform_loose_file_defaults_beside_it(self):
        loose = self.work / 'icon.svg'
        loose.write_text('<svg/>')
        result = self.run_script('transform-document.sh', loose, '--minify')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.work / 'icon.transformed.svg').is_file())

    def test_transform_directory_keeps_page_names(self):
        pages = self.work / 'pages'
        pages.mkdir()
        for name in ['page-0002.svg', 'page-0001.svgz', 'notes.txt']:
            (pages / name).write_text('<svg/>')
        result = self.run_script('transform-document.sh', pages, '--clean-paths')
        self.assertEqual(result.returncode, 0, result.stderr)
        out = self.work / 'pages-transformed'
        self.assertEqual(sorted(p.name for p in out.iterdir()), ['page-0001.svgz', 'page-0002.svg'])
        self.assertIn('transformed 2 page(s)', result.stdout)
        self.assertTrue(all('--clean-paths' in call for call in self.calls()))
        self.assertEqual(self.run_script('transform-document.sh', pages).returncode, 73)

    def test_reverse_names_stray_files_and_refuses_existing_output(self):
        pages = self.work / 'pages'
        pages.mkdir()
        (pages / 'page-0001.svg').write_text('<svg/>')
        (pages / 'page-0001.transformed.svg').write_text('<svg/>')
        result = self.run_script('reverse-document.sh', pages, self.work / 'out.pptx')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('page-0001.transformed.svg is not named page-NNNN.svg', result.stderr)
        self.assertEqual(self.run_script('reverse-document.sh', pages, self.work / 'out.pptx').returncode, 73)
        self.assertEqual(self.run_script('reverse-document.sh', pages, '--json').returncode, 64)

    def test_missing_cli_exits_69_with_install_options(self):
        bare = self.work / 'bare-bin'
        bare.mkdir()
        for tool in ['sh', 'dirname', 'python3']:
            found = shutil.which(tool)
            if found:
                (bare / tool).symlink_to(found)
        home = self.work / 'home'
        home.mkdir()
        env = {'PATH': str(bare), 'HOME': str(home), 'DOCSVG_CACHE_DIR': str(home / 'cache'),
               'DOCUMENT_SVG_REPO': str(self.work)}
        result = subprocess.run([str(SCRIPTS / 'ensure-docsvg.sh'), '--allow-cargo-run'], env=env,
                                capture_output=True, text=True, cwd=self.work)
        self.assertEqual(result.returncode, 69, result.stderr)
        self.assertIn('--install', result.stderr)
        self.assertIn('cargo install document-svg --locked', result.stderr)

    def test_unusable_docsvg_bin_is_reported(self):
        env = dict(self.env, DOCSVG_BIN=str(self.work / 'missing'))
        result = subprocess.run([str(SCRIPTS / 'ensure-docsvg.sh')], env=env, capture_output=True, text=True)
        self.assertIn('DOCSVG_BIN is set but is not an executable file', result.stderr)


STUB = textwrap.dedent('''\
    #!/bin/sh
    printf '%s %s\\n' "$(basename "$0")" "$*" >> "$STUB_LOG"
    case "$(basename "$0") $1 $2 $3" in
      "codex plugin marketplace list") printf 'MARKETPLACE   ROOT\\n'; [ -n "$CODEX_ROOT" ] && printf 'document-svg  %s\\n' "$CODEX_ROOT" ;;
      "claude plugin marketplace list") printf '%s\\n' "${CLAUDE_LIST:-[]}" ;;
      "gh extension install .") [ -n "$GH_ALREADY" ] && { echo 'there is already an installed extension that provides the "docsvg" command' >&2; exit 1; } ;;
    esac
    exit 0
''')


@unittest.skipIf(sys.platform == 'win32', 'the installers are POSIX shell scripts')
class InstallerTests(unittest.TestCase):
    def setUp(self):
        self.work = Path(tempfile.mkdtemp(prefix='docsvg installer '))
        self.addCleanup(shutil.rmtree, self.work)
        stubs = self.work / 'bin'
        stubs.mkdir()
        for name in ['codex', 'claude', 'gh', 'cargo']:
            (stubs / name).write_text(STUB)
            (stubs / name).chmod(0o755)
        self.log = self.work / 'calls.log'
        self.log.write_text('')
        self.env = {'PATH': f'{stubs}:/usr/bin:/bin', 'HOME': str(self.work / 'home'),
                    'STUB_LOG': str(self.log)}
        python = shutil.which('python3')
        if python and Path(python).parent not in (Path('/usr/bin'), Path('/bin')):
            (stubs / 'python3').symlink_to(python)
        # The gh installer stages a symlink inside the checkout; keep the test's
        # copy of the repository separate from the real one.
        self.repo = self.work / 'repo with space'
        shutil.copytree(ROOT / 'scripts', self.repo / 'scripts')
        shutil.copytree(ROOT / 'plugins', self.repo / 'plugins')
        shutil.copy(ROOT / 'Cargo.toml', self.repo / 'Cargo.toml')
        self.root = str(self.repo.resolve())

    def install(self, script, **extra):
        env = dict(self.env, **extra)
        return subprocess.run([str(self.repo / 'scripts' / script)], env=env, capture_output=True, text=True)

    def test_codex_adds_marketplace_once(self):
        fresh = self.install('install-codex-plugin.sh')
        self.assertEqual(fresh.returncode, 0, fresh.stderr)
        self.assertIn(f'codex plugin marketplace add {self.root}', self.log.read_text())
        self.log.write_text('')
        again = self.install('install-codex-plugin.sh', CODEX_ROOT=self.root)
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assertNotIn('marketplace add', self.log.read_text())
        self.assertIn('plugin add document-svg@document-svg', self.log.read_text())

    def test_codex_refuses_a_marketplace_from_another_checkout(self):
        other = self.work / 'other checkout'
        other.mkdir()
        result = self.install('install-codex-plugin.sh', CODEX_ROOT=str(other))
        self.assertEqual(result.returncode, 73)
        self.assertIn('already points to', result.stderr)

    def test_claude_reuses_or_refuses_existing_marketplaces(self):
        fresh = self.install('install-claude-plugin.sh')
        self.assertEqual(fresh.returncode, 0, fresh.stderr)
        self.assertIn('marketplace add', self.log.read_text())
        self.assertIn('/document-svg:convert', fresh.stdout)

        entry = {'name': 'document-svg', 'source': 'directory', 'path': self.root}
        self.log.write_text('')
        same = self.install('install-claude-plugin.sh', CLAUDE_LIST=json.dumps([entry]))
        self.assertEqual(same.returncode, 0, same.stderr)
        self.assertNotIn('marketplace add', self.log.read_text())

        remote = {'name': 'document-svg', 'source': 'github', 'repo': 'ryusui-hiro/document-svg'}
        github = self.install('install-claude-plugin.sh', CLAUDE_LIST=json.dumps([remote]))
        self.assertEqual(github.returncode, 0, github.stderr)

        elsewhere = dict(entry, path=str(self.work))
        other = self.install('install-claude-plugin.sh', CLAUDE_LIST=json.dumps([elsewhere]))
        self.assertEqual(other.returncode, 73)
        self.assertIn('already points to', other.stderr)

    def test_gh_extension_rerun_does_not_need_gh_auth(self):
        fresh = self.install('install-gh-extension.sh')
        self.assertEqual(fresh.returncode, 0, fresh.stderr)
        again = self.install('install-gh-extension.sh', GH_ALREADY='1')
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assertIn('already installed', again.stdout)
        self.assertNotIn('gh extension list', self.log.read_text())

    def test_ensure_cli_builds_with_cargo_when_present(self):
        result = self.install('install-codex-plugin.sh')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertRegex(self.log.read_text(), r'cargo install --path \S.*/repo with space --locked --force')


if __name__ == '__main__':
    unittest.main()
