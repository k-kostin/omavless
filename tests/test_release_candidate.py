# SPDX-License-Identifier: MIT
"""Offline release-assembly and sandboxed installer tests, never a live install."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import unittest
from unittest.mock import patch
from tests.warm_qml import warm_engine

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location('release_candidate', ROOT / 'packaging/release/build-candidate.py')
RELEASE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(RELEASE)


class ReleaseCandidateTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='omavless-release-')
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.repo = self.base / 'source'
        self.repo.mkdir()
        members = (*RELEASE.FILES, 'Cargo.toml', 'packaging/arch/', 'packaging/systemd/')
        for name in members:
            source, destination = ROOT / name, self.repo / name
            if destination.exists():
                continue
            destination.parent.mkdir(parents=True, exist_ok=True)
            if source.is_dir():
                shutil.copytree(source, destination)
            else:
                shutil.copyfile(source, destination)
        (self.repo / '.gitignore').write_text('private-local.txt\n')
        # Historical RC assembly remains independently tested after version bumps.
        (self.repo / 'Cargo.toml').write_text('[workspace.package]\nversion = "0.8.0-rc.1"\n')
        (self.repo / 'private-local.txt').write_text('synthetic-private-canary')
        self.git('init', '-q')
        self.commit()
        self.output = self.base / 'output'
        self.output.mkdir()

    def git(self, *args):
        # Keep temporary repository writes synchronous without host config edits.
        return subprocess.check_output(['git', '-c', 'maintenance.auto=false',
            '-c', 'gc.auto=0', '-c', 'maintenance.autoDetach=false',
            '-c', 'gc.autoDetach=false', '-C', str(self.repo), *args], stderr=subprocess.DEVNULL)

    def commit(self):
        self.git('add', '.')
        self.git('-c', 'user.name=Synthetic', '-c', 'user.email=synthetic@example.invalid',
                 'commit', '-qm', 'fixture')
        self.sha = self.git('rev-parse', 'HEAD').decode().strip()

    def archive(self, name='frontend.tar.xz', stable=False):
        target = self.output / name
        RELEASE.frontend(self.repo, target, self.sha, RELEASE.version(self.repo, stable), 1)
        return target

    def test_native_source_manifest_version_and_lock_are_coherent(self):
        # Exact owner-selected NONPUBLIC assembly; this is not publication.
        self.assertEqual(RELEASE.version(ROOT, stable=True), '0.9.9')
        lock = tomllib.loads((ROOT / 'Cargo.lock').read_text())
        versions = {p['version'] for p in lock['package'] if p['name'].startswith('omavless-')}
        self.assertEqual(versions, {RELEASE.version(ROOT, stable=True)})
        self.assertEqual(json.loads((ROOT / 'manifest.json').read_text())['version'], RELEASE.version(ROOT, stable=True))
        with self.assertRaises(ValueError):
            RELEASE.version(ROOT)  # Stable cannot masquerade as a prerelease.
        for invalid in ('0.8.0', '0.8.0-rc.0', '0.8.0-rc.1;false', '0.8.0-beta.0'):
            (self.repo / 'Cargo.toml').write_text(f'[workspace.package]\nversion = "{invalid}"\n')
            with self.assertRaises(ValueError):
                RELEASE.version(self.repo)

    def test_archive_is_deterministic_native_only_and_pins_frontend_version(self):
        first, second = self.archive(), self.archive('second.tar.xz')
        self.assertEqual(RELEASE.digest(first), RELEASE.digest(second))
        with tarfile.open(first) as archive:
            names = archive.getnames()
            self.assertTrue(all(m.isfile() and m.uid == m.gid == 0 and m.mtime == 1 for m in archive))
            self.assertFalse(any(name.endswith('.py') or '/skills/' in name or '/tests/' in name
                                 or 'private-local' in name
                                 or name == 'omavless-frontend/uninstall.sh' for name in names))
            self.assertEqual([n for n in names if n.startswith('omavless-frontend/tools/')],
                             ['omavless-frontend/tools/uninstall.sh'])
            self.assertEqual(archive.extractfile('omavless-frontend/tools/uninstall.sh').read(),
                             (ROOT / 'tools/uninstall.sh').read_bytes())
            manifest = json.load(archive.extractfile('omavless-frontend/manifest.json'))
            self.assertEqual(manifest['version'], RELEASE.version(self.repo))
            for name in ('install.sh', 'install-frontend.sh', 'backend.sh'):
                self.assertEqual(archive.getmember('omavless-frontend/' + name).mode, 0o755)
            self.assertRegex(manifest['entryPoints']['barWidget'], r'^qml-[0-9a-f]{64}/Panel\.qml$')
            self.assertEqual(archive.extractfile('omavless-frontend/' + manifest['entryPoints']['barWidget']).read(),
                             (self.repo / 'plugin/Panel.qml').read_bytes())
            self.assertFalse(any(n.startswith('omavless-frontend/plugin/') and n.endswith(('.qml', '.js'))
                                 for n in names))
            self.assertEqual(archive.extractfile('omavless-frontend/install-frontend.sh').read(),
                             (ROOT / 'install.sh').read_bytes())
            self.assertIn('omavless-frontend/docs/user/USER_AGENT_GUIDE.md', names)
            self.assertNotIn('omavless-frontend/AGENTS.md', names)

    def test_beta_version_is_explicit_and_agrees_with_arch_projection(self):
        for value in ('0.9.5-beta.1', '0.9.5-beta.12', '0.9.5-rc.1', '0.9.5'):
            projected = RELEASE.arch_version(value)
            result = subprocess.run(['bash', str(ROOT / 'packaging/release/version-mode.sh'), value],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0)
            self.assertEqual(result.stdout.split('\t')[1].strip(), projected)
            (self.repo / 'Cargo.toml').write_text(f'[workspace.package]\nversion = "{value}"\n')
            self.assertEqual(RELEASE.version(self.repo, stable='-' not in value), value)
        for value in ('0.9.5-beta.0', '0.9.5-beta.01', '0.9.5-beta', '0.9.5-alpha.1',
                      '0.9.5-beta.1+build', '0.9.5-beta.1\n', '0.9.5-beta.1;false',
                      '1' * 33 + '.0.0', None):
            with self.assertRaises(ValueError):
                RELEASE.arch_version(value)

    def test_stable_mode_requires_exact_bounded_stable_version(self):
        for valid in ('0.8.0', '0.8.1', '1.2.34'):
            (self.repo / 'Cargo.toml').write_text(f'[workspace.package]\nversion = "{valid}"\n')
            self.assertEqual(RELEASE.version(self.repo, stable=True), valid)
            with self.assertRaises(ValueError):
                RELEASE.version(self.repo)
        for invalid in ('0.8.0-rc.1', '0.8.0-beta.1', '0.8.0+private', '0.8.0;false',
                        'v0.8.0', '0.8', '1' * 33 + '.0.0'):
            (self.repo / 'Cargo.toml').write_text(f'[workspace.package]\nversion = "{invalid}"\n')
            with self.assertRaises(ValueError):
                RELEASE.version(self.repo, stable=True)

    def test_ci_projects_only_stable_and_explicit_prerelease_versions(self):
        script=ROOT/'packaging/release/version-mode.sh'
        for value, expected in [('0.8.2','stable\t0.8.2\n'),
                                ('0.9.0-rc.1','candidate\t0.9.0rc1\n'),
                                ('0.9.0-rc.12','candidate\t0.9.0rc12\n'),
                                ('0.9.5-beta.1','candidate\t0.9.5beta1\n'),
                                ('0.9.5-beta.12','candidate\t0.9.5beta12\n')]:
            result=subprocess.run(['bash',str(script),value],capture_output=True,text=True,check=False)
            self.assertEqual(result.returncode,0)
            self.assertEqual(result.stdout,expected)
        for arguments in ([],['0.9.0','extra'],['latest'],['0.9.0-rc.0'],['0.9.5-beta.0'],
                          ['0.9.5-beta.01'],['0.9.5-beta.1+build'],['0.9.5-alpha.1'],
                          ['0.9.0;false'],['0.9.0\n'],['1'*33+'.0.0']):
            result=subprocess.run(['bash',str(script),*arguments],capture_output=True,text=True,check=False)
            self.assertEqual(result.returncode,2)
            self.assertEqual(result.stdout,'')
        ci=(ROOT/'packaging/release/build-native-ci.sh').read_text()
        self.assertIn('bash packaging/release/version-mode.sh "$product_version"',ci)
        self.assertIn('"${assembly_flags[@]}"',ci)
        self.assertIn('omavless-$arch_version-1-$architecture.pkg.tar.zst',ci)

    def test_stable_mode_refuses_rc_before_packaging(self):
        with patch.object(RELEASE.subprocess, 'run', wraps=subprocess.run) as effects:
            with self.assertRaises(ValueError):
                RELEASE.assemble(self.repo, self.output, Path('/usr/bin/true'), self.sha, stable=True)
            self.assertTrue(effects.called)
            self.assertTrue(all(call.args[0][0] == 'git' for call in effects.call_args_list))
        self.assertEqual(list(self.output.iterdir()), [])

    def test_symlink_inside_allowed_tree_is_rejected(self):
        (self.repo / 'plugin/unsafe.qml').symlink_to('/etc/passwd')
        self.commit()
        with self.assertRaises(ValueError):
            self.archive()

    def test_missing_helper_rejects_incomplete_frontend(self):
        (self.repo / 'tools/uninstall.sh').unlink()
        self.commit()
        with self.assertRaises(ValueError):
            self.archive()

    def test_helper_symlink_rejected_and_other_tools_not_exported(self):
        self.write_tool_canary()
        self.commit()
        with tarfile.open(self.archive()) as archive:
            self.assertFalse(any('developer-canary' in n for n in archive.getnames()))
            self.assertFalse(any('clean-reinstall-098.sh' in n or n.endswith('/GLOSSARY.md')
                                 for n in archive.getnames()))
        (self.repo / 'tools/uninstall.sh').unlink()
        (self.repo / 'tools/uninstall.sh').symlink_to('../backend.sh')
        self.commit()
        with self.assertRaises(ValueError):
            self.archive('symlink.tar.xz')

    def write_tool_canary(self):
        (self.repo / 'tools/developer-canary.sh').write_text('never export this developer tool')
        (self.repo / 'tools/clean-reinstall-098.sh').write_text('historical remover, not the product helper')
        (self.repo / 'GLOSSARY.md').write_text('developer editorial authority, not shipped')

    def test_exact_source_dirty_and_output_refusals_before_packaging(self):
        RELEASE.checked_source(self.repo, self.sha)
        for wrong in ('0' * 40, ';false', ''):
            with self.assertRaises(ValueError):
                RELEASE.assemble(self.repo, self.output, Path('/usr/bin/true'), wrong)
        (self.repo / 'uncommitted').write_text('synthetic')
        with self.assertRaises(ValueError):
            RELEASE.assemble(self.repo, self.output, Path('/usr/bin/true'), self.sha)
        (self.repo / 'uncommitted').unlink()
        link = self.base / 'output-link'
        link.symlink_to(self.output)
        for unsafe in (self.repo, link, Path('relative')):
            with self.assertRaises(ValueError):
                RELEASE.assemble(self.repo, unsafe, Path('/usr/bin/true'), self.sha)
        sentinel = self.output / 'sentinel'
        sentinel.write_text('preserved')
        with self.assertRaises(ValueError):
            RELEASE.assemble(self.repo, self.output, Path('/usr/bin/true'), self.sha)
        self.assertEqual(list(self.output.iterdir()), [sentinel])

    def installer_env(self, stable=False):
        with tarfile.open(self.archive(stable=stable)) as archive:
            archive.extractall(self.output, filter='data')
        self.frontend = self.output / 'omavless-frontend'
        self.bin = self.base / 'bin'
        self.bin.mkdir()
        self.home = self.base / 'home with spaces'
        self.home.mkdir()
        self.trace = self.base / 'trace'
        env = {'HOME': str(self.home), 'PATH': str(self.bin), 'TEST_TRACE': str(self.trace),
               'TEST_OWNER': 'rust', 'LC_ALL': 'C'}
        for tool in ('dirname', 'mkdir', 'mktemp', 'cp', 'chmod', 'mv', 'rm', 'sleep', 'jq',
                     'find', 'sort', 'stat', 'sha256sum'):
            (self.bin / tool).symlink_to('/usr/bin/' + tool)
        self.stub('omavless', '''
[ "$#" = 2 ] && [ "$1" = plugin ] && [ "$2" = target ] || exit 99
printf 'owner-read\n' >> "$TEST_TRACE"
printf '%s\n' "$TEST_OWNER"
''')
        self.stub('omarchy', '''
[ "$LC_ALL" = C.UTF-8 ] || exit 98
printf '%s:%s\n' "$1" "$2" >> "$TEST_TRACE"
case "$1:$2" in
 plugin:validate) exit 0 ;;
 plugin:list) printf '[{"id":"kdk.omavless"}]\n' ;;
 plugin:enable) exit 0 ;;
 *) exit 99 ;;
esac
''')
        return env

    def stub(self, name, code):
        path = self.bin / name
        if path.is_symlink():
            path.unlink()
        path.write_text('#!/bin/sh\n' + code)
        path.chmod(0o700)

    def invoke_installer(self, env, *args):
        return subprocess.run(['/bin/bash', str(self.frontend / 'install.sh'), *args],
                              env=env, capture_output=True, text=True, timeout=15)

    def test_fresh_and_existing_frontend_install_have_no_python_or_activation(self):
        self.check_frontend_install(stable=False)

    def test_namespace_tracks_the_whole_import_graph_not_version_or_helper_data(self):
        entries = {'manifest.json': (b'{"version":"0.9.9","entryPoints":{"barWidget":"plugin/Panel.qml"}}', 0o644),
                   'plugin/Panel.qml': (b'import "State.js" as State\n', 0o644),
                   'plugin/State.js': (b'var generation = 1;\n', 0o644),
                   'plugin/Child.qml': (b'QtObject {}\n', 0o644),
                   'plugin/setup-entry.sh': (b'fixed helper\n', 0o755)}
        def entry(source):
            return json.loads(RELEASE.project_frontend(source)['manifest.json'][0])['entryPoints']['barWidget']
        before = dict(entries)
        original = entry(entries)
        self.assertRegex(original, r'^qml-[0-9a-f]{64}/Panel\.qml$')
        for member in ('plugin/Panel.qml', 'plugin/State.js', 'plugin/Child.qml'):
            changed = dict(entries)
            changed[member] = (changed[member][0] + b'// changed\n', 0o644)
            self.assertNotEqual(entry(changed), original)
        changed = dict(entries)
        changed['plugin/setup-entry.sh'] = (b'new fixed helper\n', 0o755)
        self.assertEqual(entry(changed), original)
        projected = RELEASE.project_frontend(entries)
        self.assertEqual(entries, before, 'projection must not mutate source records')
        self.assertEqual(projected['plugin/setup-entry.sh'], entries['plugin/setup-entry.sh'])
        self.assertFalse(any(n.startswith('plugin/') and n.endswith(('.qml', '.js')) for n in projected))
        changed['plugin/qmldir'] = (b'singleton State 1.0 State.js\n', 0o644)
        with self.assertRaises(ValueError):
            RELEASE.project_frontend(changed)

    def test_python_free_source_installer_uses_the_exporter_digest_and_one_namespace(self):
        env = self.installer_env()
        result = subprocess.run(['/bin/bash', str(ROOT / 'install.sh')], env=env,
                                capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)
        source = {'manifest.json': ((ROOT / 'manifest.json').read_bytes(), 0o644)}
        for path in (ROOT / 'plugin').rglob('*'):
            if path.is_file() and path.suffix in ('.qml', '.js'):
                source[path.relative_to(ROOT).as_posix()] = (path.read_bytes(), 0o755 if path.stat().st_mode & 0o111 else 0o644)
        expected = json.loads(RELEASE.project_frontend(source)['manifest.json'][0])['entryPoints']['barWidget']
        installed = self.home / '.config/omarchy/plugins/kdk.omavless'
        actual = json.loads((installed / 'manifest.json').read_text())['entryPoints']['barWidget']
        self.assertEqual(actual, expected)
        self.assertEqual(len(list(installed.glob('qml-*'))), 1)
        self.assertTrue((installed / 'plugin/setup-entry.sh').is_file())
        self.assertFalse((installed / 'plugin/Panel.qml').exists())

    def test_tampered_or_unframed_namespace_refuses_before_existing_frontend_replacement(self):
        env = self.installer_env()
        installed = self.home / '.config/omarchy/plugins/kdk.omavless'
        installed.mkdir(parents=True)
        (installed / 'sentinel').write_bytes(b'OLD frontend unchanged')
        namespace = self.frontend / Path(json.loads((self.frontend / 'manifest.json').read_text())['entryPoints']['barWidget']).parent
        for name, kind in [('qmldir', 'file'), ('extra.txt', 'file'), ('fifo.qml', 'fifo'),
                           ('redirect.js', 'symlink'), ('tampered.js', 'file')]:
            path = namespace / name
            if kind == 'fifo':
                os.mkfifo(path)
            elif kind == 'symlink':
                path.symlink_to('/usr/bin/true')
            else:
                path.write_bytes(b'not in the selected UI namespace')
            try:
                result = self.invoke_installer(env)
                self.assertNotEqual(result.returncode, 0, name)
                self.assertEqual((installed / 'sentinel').read_bytes(), b'OLD frontend unchanged')
                self.assertEqual([p.name for p in installed.iterdir()], ['sentinel'])
            finally:
                path.unlink()

    @unittest.skipUnless(shutil.which('qs'), 'real Quickshell required for warm-engine regression')
    def test_warm_engine_update_loads_new_sibling_javascript_without_shell_restart(self):
        # A cold compile/rescan marker misses the actual failure: OLD imported
        # JavaScript is still alive in the same Qt engine during replacement.
        panel = self.repo / 'plugin/Panel.qml'
        panel.write_text('import QtQml\nimport "ReloadSentinel.js" as State\n'
                         'QtObject { property string generation: State.generation }\n')
        sentinel = self.repo / 'plugin/ReloadSentinel.js'
        sentinel.write_text('var generation = "OLD";\n')
        self.commit()
        env = self.installer_env()
        self.assertEqual(self.invoke_installer(env).returncode, 0)
        installed = self.home / '.config/omarchy/plugins/kdk.omavless'

        def entry():
            return installed / json.loads((installed / 'manifest.json').read_text())['entryPoints']['barWidget']

        with warm_engine(self.base) as generation:
            old_entry = entry()
            self.assertEqual(generation(old_entry), (0, 'OLD'))
            # Sensitive negative control: mutate the *actual loaded sibling*
            # on disk, without moving its URL. Recreating the component still
            # sees OLD. The product update must solve this, not assume a rescan.
            (old_entry.parent / sentinel.name).write_text('var generation = "NEW";\n')
            self.assertEqual(generation(old_entry), (0, 'OLD'))

            sentinel.write_text('var generation = "NEW";\n')
            self.commit()
            updated = self.archive('updated.tar.xz')
            shutil.rmtree(self.frontend)
            with tarfile.open(updated) as archive:
                archive.extractall(self.output, filter='data')
            result = self.invoke_installer(env)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(generation(entry()), (0, 'NEW'),
                             'successful installer left OLD JavaScript loaded in the same engine')
            self.assertEqual(len(list(installed.glob('qml-*'))), 1)
            self.assertTrue((installed / 'plugin/setup-entry.sh').is_file())
            self.assertTrue((installed / 'plugin/remove-entry.sh').is_file())

    def test_stable_fresh_and_existing_frontend_install_without_python(self):
        (self.repo / 'Cargo.toml').write_text('[workspace.package]\nversion = "0.8.0"\n')
        self.commit()
        self.check_frontend_install(stable=True)

    def check_frontend_install(self, stable):
        env = self.installer_env(stable)
        target = self.home / '.config/omarchy/plugins/kdk.omavless'
        for fresh in (True, False):
            if not fresh:
                (target / 'backend.py').write_text('synthetic legacy remnant')
                (target / 'uninstall.sh').write_text('synthetic legacy remnant')
                self.trace.unlink()
            result = self.invoke_installer(env)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(list(target.rglob('*.py')), [])
            self.assertFalse((target / 'uninstall.sh').exists())
            self.assertEqual((target / 'tools/uninstall.sh').read_bytes(),
                             (ROOT / 'tools/uninstall.sh').read_bytes())
            ui = Path(json.loads((target / 'manifest.json').read_text())['entryPoints']['barWidget']).parent
            prompt = (target / ui / 'I18n.js').read_text()
            self.assertIn('~/.config/omarchy/plugins/kdk.omavless/docs/user/USER_AGENT_GUIDE.md', prompt)
            self.assertTrue((target / 'docs/user/USER_AGENT_GUIDE.md').is_file())
            self.assertIn('Help a user operate OmaVLESS',
                          (target / 'docs/user/USER_AGENT_GUIDE.md').read_text())
            self.assertFalse((target / 'AGENTS.md').exists(), 'do not ship developer instructions')
            self.assertEqual(json.loads((target / 'manifest.json').read_text())['version'], RELEASE.version(self.repo, stable))
            calls = self.trace.read_text().splitlines()
            self.assertEqual(calls.count('owner-read'), 2)
            self.assertEqual('plugin:enable' in calls, fresh)
            self.assertNotIn('cutover', '\n'.join(calls))
            self.assertIn('file picker missing', result.stdout)

    def test_frontend_missing_legacy_unknown_owner_and_extra_args_do_not_install(self):
        env = self.installer_env()
        target = self.home / '.config/omarchy/plugins/kdk.omavless'
        for owner in ('legacy', 'unknown', 'rust\nlegacy'):
            env['TEST_OWNER'] = owner
            self.assertNotEqual(self.invoke_installer(env).returncode, 0)
            self.assertFalse(target.exists())
        (self.bin / 'omavless').unlink()
        self.assertNotEqual(self.invoke_installer(env).returncode, 0)
        self.assertFalse(target.exists())
        for args in [('--legacy',), ('--native-only',), (';false',)]:
            self.assertEqual(self.invoke_installer(env, *args).returncode, 2)
            self.assertFalse(target.exists())

    def test_fresh_discovery_fallback_preserves_utf8_for_rescan_and_enable(self):
        env = self.installer_env()
        self.stub('sleep', 'exit 0\n')
        self.stub('omarchy', '''
[ "$LC_ALL" = C.UTF-8 ] || exit 98
printf '%s:%s\n' "$1" "$2" >> "$TEST_TRACE"
case "$1:$2" in
 plugin:validate) exit 0 ;;
 plugin:list)
   if [ -f "$TEST_TRACE.rescanned" ]; then
     printf '[{"id":"kdk.omavless"}]\n'
   else printf '[]\n'; fi ;;
 plugin:enable) [ "$3" = kdk.omavless ] && [ "$4" = right ] ;;
 *) exit 99 ;;
esac
''')
        self.stub('omarchy-shell', '''
[ "$LC_ALL" = C.UTF-8 ] && [ "$*" = 'shell rescanPlugins' ] || exit 98
printf 'shell:rescan\n' >> "$TEST_TRACE"
: > "$TEST_TRACE.rescanned"
''')
        result = self.invoke_installer(env)
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.trace.read_text().splitlines()
        self.assertEqual(calls.count('plugin:list'), 31)
        self.assertEqual(calls.count('shell:rescan'), 1)
        self.assertEqual(calls.count('plugin:enable'), 1)
        target = self.home / '.config/omarchy/plugins/kdk.omavless'
        self.assertEqual((target / 'tools/uninstall.sh').read_bytes(),
                         (ROOT / 'tools/uninstall.sh').read_bytes())

    def test_real_offline_pair_integrity_and_provenance(self):
        self.check_offline_pair(stable=False)

    def test_real_stable_pair_integrity_and_inspector(self):
        (self.repo / 'Cargo.toml').write_text('[workspace.package]\nversion = "0.8.0"\n')
        self.commit()
        self.check_offline_pair(stable=True)

    def check_offline_pair(self, stable):
        if os.geteuid() == 0 or not all(shutil.which(t) for t in ('makepkg', 'fakeroot', 'bsdtar', 'readelf', 'zstd')):
            self.skipTest('non-root Arch packaging tools required')
        RELEASE.assemble(self.repo, self.output, Path('/usr/bin/true'), self.sha, stable=stable)
        result = subprocess.run(['sha256sum', '--check', 'SHA256SUMS'], cwd=self.output,
                                capture_output=True, timeout=10)
        self.assertEqual(result.returncode, 0)
        identity = json.loads((self.output / 'release-candidate.json').read_text())
        self.assertEqual(identity['sourceCommit'], self.sha)
        self.assertEqual(identity['provenance'], 'caller-supplied-prebuilt')
        self.assertEqual(identity['publication'], 'unpublished-candidate')
        self.assertEqual(identity['version'], '0.8.0' if stable else '0.8.0-rc.1')
        self.assertEqual(identity['binarySha256'], hashlib.sha256(Path('/usr/bin/true').read_bytes()).hexdigest())
        self.assertEqual(len(identity['artifacts']), 2)
        for name, sha in identity['artifacts'].items():
            self.assertEqual(RELEASE.digest(self.output / name), sha)
        spec = importlib.util.spec_from_file_location('candidate_package_gate', ROOT / 'tests/installed_native_package.py')
        gate = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(gate)
        archive, = self.output.glob('*.pkg.tar.zst')
        # Temporary test roots live below /tmp; production archive inspection
        # retains its stricter trusted-parent rule. No install method is called.
        with patch.object(gate, 'safe_parents'):
            checked = gate.inspect_archive(archive)
        self.assertEqual(checked['source'], self.sha)
        self.assertEqual(checked['binary'], identity['binarySha256'])
        self.assertEqual(checked['version'], '0.8.0-1' if stable else '0.8.0rc1-1')
        frontend, = self.output.glob('*-frontend.tar.xz')
        with tarfile.open(frontend) as payload:
            self.assertEqual(json.load(payload.extractfile('omavless-frontend/manifest.json'))['version'],
                             identity['version'])
            self.assertFalse(any(n.endswith('.py') or '/skills/' in n or '/tests/' in n
                                 for n in payload.getnames()))
        self.assertEqual(self.git('status', '--porcelain'), b'')


if __name__ == '__main__':
    unittest.main()
