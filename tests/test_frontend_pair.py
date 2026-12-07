# SPDX-License-Identifier: MIT
"""Offline pairing contracts. Package inspection is separately tested unchanged."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
import textwrap
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location('frontend_pair', ROOT / 'packaging/release/pair-frontend.py')
PAIR = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PAIR)


class ProducerWorkflowDispatchTests(unittest.TestCase):
    # The original execution digests protect the build and archive contracts.
    WORKFLOWS = {
        'native-package.yml': (
            'package', 'package-arm64', 'Install isolated build dependencies',
            'rustup python nodejs libcap',
            '3fa416a1f7ebea2c178b9e8732ff82a47046e362747c5b4e9f3efd586475dd3c',
        ),
        'dns-pair-native-arm64.yml': (
            'native-x86_64', 'native-arm64', 'Install disposable native build dependencies',
            'go rustup python',
            '4c9397ff8fd990f2a4ba0b6cae9b6ce5b37f9ce8c9fbbc53d1d09205e6c8f7fa',
        ),
    }
    ARCH_FILTERS = {
        'x86_64': "inputs.architecture != 'aarch64'",
        'aarch64': "inputs.architecture == 'both' || inputs.architecture == 'aarch64'",
    }
    REQUEST = 'Confirm requested native source'
    CHECKOUT = 'Confirm exact native checkout'

    def workflow(self, name):
        return (ROOT / '.github/workflows' / name).read_bytes().decode()

    def job(self, workflow, name):
        marker = f'\n  {name}:\n'
        self.assertEqual(workflow.count(marker), 1)
        return re.split(r'\n  [a-z][a-z0-9_-]*:\n', workflow.split(marker, 1)[1], maxsplit=1)[0]

    def step(self, job, name):
        marker = f'      - name: {name}\n'
        self.assertEqual(job.count(marker), 1)
        tail = job.split(marker, 1)[1].split('\n      - ', 1)[0]
        return marker + tail + '\n'

    def guard_result(self, job, step, architecture, expected, event, *,
                     workspace=ROOT, different_owner=False):
        prefix = f'      - name: {step}\n        shell: bash\n        run: |\n'
        block = self.step(job, step)
        self.assertTrue(block.startswith(prefix))
        body = block[len(prefix):]
        self.assertTrue(all(not line.strip() or line.startswith(' ' * 10) for line in body.splitlines()))
        script = textwrap.dedent(body)
        env = {'NATIVE_ARCHITECTURE': architecture, 'NATIVE_SOURCE_SHA': expected,
               'GITHUB_SHA': event, 'GITHUB_WORKSPACE': str(workspace)}
        if different_owner:
            env.update(GIT_TEST_ASSUME_DIFFERENT_OWNER='1',
                       GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1')
        result = subprocess.run(
            ['bash', '-c', script], cwd=ROOT, timeout=5, capture_output=True, env=env,
        )
        return result.returncode

    def test_only_explicit_dispatch_selects_the_requested_architectures(self):
        for workflow, (x86, arm, _, _, _) in self.WORKFLOWS.items():
            with self.subTest(workflow=workflow):
                text = self.workflow(workflow)
                events, env = text.split('\non:\n', 1)[1].split('\nenv:\n', 1)
                self.assertEqual(re.findall(r'^  ([a-z_]+):$', events, re.M), ['workflow_dispatch'])
                source, selector = events.split('      architecture:\n', 1)
                self.assertIn('      source_sha:\n', source)
                self.assertIn('        type: string\n        required: true\n', source)
                self.assertIn('        type: choice\n        required: true\n'
                              '        default: both\n        options:\n'
                              '          - both\n          - x86_64\n          - aarch64\n', selector)
                self.assertIn('  NATIVE_SOURCE_SHA: ${{ inputs.source_sha }}\n', env)
                self.assertIn('  NATIVE_ARCHITECTURE: ${{ inputs.architecture }}\n', env)
                for arch, name in (('x86_64', x86), ('aarch64', arm)):
                    job = self.job(text, name)
                    self.assertTrue(job.startswith(f'    if: {self.ARCH_FILTERS[arch]}\n'))
                    self.assertTrue(job.split('    steps:\n', 1)[1].startswith(
                        f'      - name: {self.REQUEST}\n'))
                    self.assertIn('          ref: ${{ github.sha }}\n', job)

    def test_dispatch_and_checkout_guards_fail_on_moved_or_invalid_source(self):
        source = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT).decode().strip()
        other = ('a' if source[0] != 'a' else 'b') + source[1:]
        for workflow, (x86, arm, _, _, _) in self.WORKFLOWS.items():
            for arch, name in (('x86_64', x86), ('aarch64', arm)):
                job = self.job(self.workflow(workflow), name)
                with self.subTest(workflow=workflow, arch=arch):
                    opposite = 'aarch64' if arch == 'x86_64' else 'x86_64'
                    for selector in ('both', arch):
                        self.assertEqual(self.guard_result(job, self.REQUEST, selector, source, source), 0)
                    for selector, expected, event in (
                        ('', source, source), ('invalid', source, source), (opposite, source, source),
                        (arch, '', source), (arch, source[:7], source), (arch, 'Z' * 40, 'Z' * 40),
                        (arch, source + '\nexit 0', source), (arch, source, other),
                    ):
                        self.assertEqual(self.guard_result(job, self.REQUEST, selector, expected, event), 1)
                    self.assertEqual(self.guard_result(job, self.CHECKOUT, arch, source, source), 0)
                    self.assertEqual(self.guard_result(job, self.CHECKOUT, arch, other, other), 1)
                    self.assertEqual(self.guard_result(job, self.CHECKOUT, arch, source, other), 1)

    def test_container_checkout_trusts_only_the_runner_workspace_for_the_exact_sha(self):
        source = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT).decode().strip()
        other = ('a' if source[0] != 'a' else 'b') + source[1:]
        for workflow, (x86, _, _, _, _) in self.WORKFLOWS.items():
            job = self.job(self.workflow(workflow), x86)
            with self.subTest(workflow=workflow):
                self.assertEqual(self.guard_result(
                    job, self.CHECKOUT, 'x86_64', source, source, different_owner=True), 0)
                self.assertNotEqual(self.guard_result(
                    job, self.CHECKOUT, 'x86_64', source, source,
                    workspace=ROOT / 'docs', different_owner=True), 0)
                self.assertEqual(self.guard_result(
                    job, self.CHECKOUT, 'x86_64', other, other, different_owner=True), 1)
                self.assertEqual(self.guard_result(
                    job, self.CHECKOUT, 'x86_64', source, other, different_owner=True), 1)

    def test_execution_permissions_jobs_pins_and_deadlines_remain_exact(self):
        for workflow, (x86, arm, install, packages, expected) in self.WORKFLOWS.items():
            with self.subTest(workflow=workflow):
                text = self.workflow(workflow)
                execution = text.split('permissions:\n', 1)[1]
                for arch, name in (('x86_64', x86), ('aarch64', arm)):
                    job = self.job(text, name)
                    request = self.step(job, self.REQUEST)
                    checkout = self.step(job, self.CHECKOUT)
                    executor = job.index('      - uses: actions/checkout@')
                    self.assertLess(job.index(request), executor)
                    self.assertLess(executor, job.index(checkout))
                    execution = execution.replace(f'    if: {self.ARCH_FILTERS[arch]}\n', '', 1)
                    execution = execution.replace(request, '', 1).replace(checkout, '', 1)
                    if arch == 'x86_64':
                        git = self.step(job, 'Install Git for source checkout')
                        dependencies = self.step(job, install)
                        self.assertEqual(git, '      - name: Install Git for source checkout\n'
                                         '        run: pacman -Syu --noconfirm --needed git\n')
                        self.assertEqual(dependencies, f'      - name: {install}\n'
                                         f'        run: pacman -S --noconfirm --needed {packages}\n')
                        self.assertLess(job.index(request), job.index(git))
                        self.assertLess(job.index(git), executor)
                        self.assertLess(job.index(checkout), job.index(dependencies))
                        # Checkout needs Git. The same signed DB and complete package set
                        # are used, with non-checkout dependencies deferred until identity passes.
                        original = f'      - name: {install}\n' \
                                   f'        run: pacman -Syu --noconfirm --needed git {packages}\n'
                        execution = execution.replace(git, original, 1).replace(dependencies, '', 1)
                    else:
                        self.assertLess(job.index(checkout), job.index('        run: |\n', job.index(checkout) + len(checkout)))
                execution = execution.replace(
                    'ref: ${{ github.sha }}',
                    'ref: ${{ github.event.pull_request.head.sha || github.sha }}',
                )
                self.assertEqual(hashlib.sha256(execution.encode()).hexdigest(), expected)


class FrontendPairTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='omavless-pair-')
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.repo = self.base / 'repo'
        self.repo.mkdir()
        for name, value in {
            'Cargo.toml':'[workspace.package]\nversion = "0.8.0"\n', 'Cargo.lock':'locked',
            'crates/runtime.rs':'accepted runtime', 'templates/default.yaml':'accepted template',
            'LICENSE':'MIT', 'THIRD_PARTY_NOTICES.md':'notices', 'README.md':'intro',
            'manifest.json':'{"version":"0.8.0","entryPoints":{"barWidget":"plugin/Panel.qml"}}', 'backend.sh':'exit 0', 'install.sh':'exit 0',
            'plugin/Panel.qml':'accepted UI', 'packaging/release/install-frontend.sh':'exit 0',
            'tools/uninstall.sh':'reviewed standalone removal helper',
            'packaging/release/FRONTEND_README.md':'candidate', 'packaging/arch/README.md':'payload docs',
            'packaging/systemd/omavless-runtime.service':'unit',
        }.items():
            self.write(name, value)
        self.git('init', '-q')
        self.git('config', 'user.name', 'Fixture')
        self.git('config', 'user.email', 'fixture@example.invalid')
        self.git('config', 'commit.gpgsign', 'false')
        self.old = self.commit()
        self.output = self.base / 'output'
        self.output.mkdir()
        self.package = self.base / 'accepted.pkg.tar.zst'
        self.package.write_bytes(b'synthetic accepted archive bytes')
        self.sha = hashlib.sha256(self.package.read_bytes()).hexdigest()

    def write(self, name, value):
        file = self.repo / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(value)

    def git(self, *args):
        # Fixture-only: command completion must not leave a detached Git writer
        # racing TemporaryDirectory cleanup. Never change the user's Git config.
        return subprocess.check_output(['git', '-c', 'maintenance.auto=false',
            '-c', 'gc.auto=0', '-c', 'maintenance.autoDetach=false',
            '-c', 'gc.autoDetach=false', '-C', str(self.repo), *args], stderr=subprocess.DEVNULL)

    def commit(self):
        self.git('add', '.')
        self.git('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture')
        return self.git('rev-parse', 'HEAD').decode().strip()

    def pin(self, value):
        self.write('plugin/runtime-release.json', json.dumps(value))
        return self.commit()

    def metadata(self, packages):
        return {'schemaVersion':1, 'version':'0.8.0', 'packages':packages}

    def inspect_pins(self, commit):
        return PAIR.bootstrap_pins(self.repo, commit, '0.8.0', os.uname().machine, self.sha, self.old)

    def test_frontend_only_change_keeps_inputs(self):
        self.write('plugin/Panel.qml', 'new UI')
        self.write('CONTRIBUTING.md', 'developer entry point, not a runtime input')
        self.write('.github/workflows/native-package.yml', 'offline artifact assembly workflow')
        self.write('docs/user/INSTALL.md', 'updated instructions')
        new = self.commit()
        self.assertRegex(PAIR.equivalent_inputs(self.repo, self.old, new), r'^[0-9a-f]{64}$')

    def test_fixture_commit_and_revert_do_not_spawn_automatic_maintenance(self):
        trace = self.base / 'git-trace.json'
        with patch.dict(os.environ, {'GIT_TRACE2_EVENT': str(trace)}):
            self.write('README.md', 'trace-only fixture change')
            changed = self.commit()
            self.git('revert', '--no-edit', 'HEAD')
        self.assertNotEqual(changed, self.old)
        events = [json.loads(line) for line in trace.read_text().splitlines()]
        self.assertTrue(any(e.get('event') == 'start' for e in events))
        for event in events:
            if event.get('event') == 'child_start':
                argv = event.get('argv', [])
                self.assertFalse('--auto' in argv and ('maintenance' in argv or 'gc' in argv),
                                 'temporary repository must not launch auto-maintenance')

    def test_release_notes_are_non_executable_documentation_only(self):
        self.write('CHANGELOG.md', 'release notes')
        self.assertRegex(PAIR.equivalent_inputs(self.repo, self.old, self.commit()), r'^[0-9a-f]{64}$')
        (self.repo / 'CHANGELOG.md').chmod(0o755)
        with self.assertRaises(ValueError):
            PAIR.equivalent_inputs(self.repo, self.old, self.commit())
        (self.repo / 'CHANGELOG.md').unlink()
        (self.repo / 'CHANGELOG.md').symlink_to('crates/runtime.rs')
        with self.assertRaises(ValueError):
            PAIR.equivalent_inputs(self.repo, self.old, self.commit())

    def test_only_reviewed_standalone_remover_is_frontend_not_compiled_input(self):
        self.write('tools/uninstall.sh', 'updated standalone remover')
        self.assertRegex(PAIR.equivalent_inputs(self.repo, self.old, self.commit()), r'^[0-9a-f]{64}$')
        self.write('tools/new-build-step.sh', 'unclassified input')
        with self.assertRaises(ValueError):
            PAIR.equivalent_inputs(self.repo, self.old, self.commit())

    def test_remover_symlink_is_not_ignored_by_runtime_projection(self):
        (self.repo / 'tools/uninstall.sh').unlink()
        (self.repo / 'tools/uninstall.sh').symlink_to('../crates/runtime.rs')
        with self.assertRaises(ValueError):
            PAIR.equivalent_inputs(self.repo, self.old, self.commit())

    def test_exact_metadata_and_historical_helper_are_not_native_inputs(self):
        for path in ('GLOSSARY.md', '.github/workflows/test.yml', 'tools/clean-reinstall-098.sh'):
            with self.subTest(path=path):
                self.write(path, 'reviewed nonnative change')
                self.assertRegex(PAIR.equivalent_inputs(self.repo, self.old, self.commit()), r'^[0-9a-f]{64}$')
                self.git('revert', '--no-edit', 'HEAD')

    def test_new_metadata_and_historical_helper_reject_nonregular_blobs(self):
        for path in ('GLOSSARY.md', '.github/workflows/test.yml', 'tools/clean-reinstall-098.sh'):
            with self.subTest(path=path):
                file = self.repo / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.symlink_to('/synthetic/unavailable')
                with self.assertRaises(ValueError):
                    PAIR.equivalent_inputs(self.repo, self.old, self.commit())
                self.git('revert', '--no-edit', 'HEAD')

    def test_compiled_admission_data_is_not_frontend_only(self):
        for path in ('plugin/published-pairs.json', 'plugin/install-package-pair.sh', 'tests/dns_broker_host/package/package-guard',
                     'tests/dns_broker_host/omavless-dns-broker.service',
                     'packaging/release/client-features.sh'):
            with self.subTest(path=path):
                self.write(path, 'compiled admission bytes')
                with self.assertRaises(ValueError):
                    PAIR.equivalent_inputs(self.repo, self.old, self.commit())
                self.git('revert', '--no-edit', 'HEAD')
        self.write('plugin/component-updates.json', 'frontend-only target delivery identity')
        self.assertRegex(PAIR.equivalent_inputs(self.repo, self.old, self.commit()), r'^[0-9a-f]{64}$')
    def test_runtime_changes_new_files_deletions_and_modes_refuse(self):
        for path in ['Cargo.lock', 'crates/runtime.rs', 'templates/default.yaml',
                     'packaging/arch/README.md', 'packaging/arch/USER_README.md',
                     'packaging/systemd/omavless-runtime.service',
                     'LICENSE', 'THIRD_PARTY_NOTICES.md', '.cargo/config.toml', 'new-build-input',
                     '.github/workflows/unclassified-build.yml']:
            with self.subTest(path=path):
                self.write(path, 'changed')
                with self.assertRaises(ValueError):
                    PAIR.equivalent_inputs(self.repo, self.old, self.commit())
                self.git('revert', '--no-edit', 'HEAD')
        (self.repo / 'crates/runtime.rs').chmod(0o755)
        with self.assertRaises(ValueError):
            PAIR.equivalent_inputs(self.repo, self.old, self.commit())
        self.git('revert', '--no-edit', 'HEAD')
        (self.repo / 'templates/default.yaml').unlink()
        with self.assertRaises(ValueError):
            PAIR.equivalent_inputs(self.repo, self.old, self.commit())

    def test_reverse_ancestry_refuses_even_identical_runtime(self):
        self.write('README.md', 'new')
        new = self.commit()
        with self.assertRaises(subprocess.CalledProcessError):
            PAIR.equivalent_inputs(self.repo, new, self.old)

    def test_invalid_commit_never_reaches_git(self):
        with patch.object(PAIR.release, 'git') as git:
            with self.assertRaises(ValueError):
                PAIR.runtime_tree(self.repo, '--help')
            git.assert_not_called()

    def test_missing_and_empty_pins_are_not_verified(self):
        self.assertEqual(self.inspect_pins(self.old), 'absent')
        self.assertEqual(self.inspect_pins(self.pin(self.metadata({}))), 'empty')

    def test_matching_pin(self):
        head = self.pin(self.metadata({os.uname().machine:{'sha256':self.sha, 'sourceCommit':self.old}}))
        self.assertEqual(self.inspect_pins(head), 'matched')

    def test_malformed_mismatched_or_other_architecture_pins_refuse(self):
        other = 'aarch64' if os.uname().machine == 'x86_64' else 'x86_64'
        for packages in [[], {'unknown':{}}, {other:{'sha256':self.sha, 'sourceCommit':self.old}},
                         {os.uname().machine:{'sha256':'0' * 64, 'sourceCommit':self.old}},
                         {os.uname().machine:{'sha256':self.sha, 'sourceCommit':'0' * 40}},
                         {os.uname().machine:{'sha256':self.sha, 'sourceCommit':self.old, 'url':'untrusted'}}]:
            with self.assertRaises(ValueError):
                self.inspect_pins(self.pin(self.metadata(packages)))

    def test_duplicate_oversized_and_wrong_version_pins_refuse(self):
        for value in ['{"schemaVersion":1,"schemaVersion":1,"version":"0.8.0","packages":{}}',
                      ' ' * 8193, json.dumps(dict(self.metadata({}), version='0.9.0')),
                      json.dumps(dict(self.metadata({}), schemaVersion=True))]:
            self.write('plugin/runtime-release.json', value)
            with self.assertRaises(ValueError):
                self.inspect_pins(self.commit())

    def assembly(self, expected, sha=None, version='0.8.0-1'):
        mark = (self.sha, 0o600, os.getuid())
        info = {'version':version, 'source':self.old, 'binary':'1' * 64}
        with patch.object(PAIR.inspection, 'fingerprint', return_value=mark), \
             patch.object(PAIR.inspection, 'safe_parents'), \
             patch.object(PAIR.inspection, 'inspect_archive', return_value=info):
            return PAIR.assemble(self.repo, self.output, self.package, expected, sha or self.sha)

    def test_assembly_reuses_exact_package_and_records_both_sources(self):
        self.write('README.md', 'updated')
        new = self.commit()
        result = self.assembly(new)
        self.assertEqual(result['runtimeSourceCommit'], self.old)
        self.assertEqual(result['frontendSourceCommit'], new)
        self.assertEqual(result['bootstrapPins'], 'absent')
        self.assertFalse(result['publishedDownloadVerified'])
        self.assertEqual(result['publication'], 'unpublished-candidate')
        self.assertEqual(next(self.output.glob('*.zst')).read_bytes(), self.package.read_bytes())
        self.assertTrue((self.output / 'SHA256SUMS').is_file())

    def test_remover_update_changes_frontend_not_reused_native_bytes(self):
        self.write('tools/uninstall.sh', 'reviewed new standalone remover')
        new = self.commit()
        result = self.assembly(new)
        self.assertEqual(result['runtimeSourceCommit'], self.old)
        self.assertEqual(result['frontendSourceCommit'], new)
        self.assertEqual(next(self.output.glob('*.zst')).read_bytes(), self.package.read_bytes())
        with tarfile.open(next(self.output.glob('*-frontend.tar.xz'))) as archive:
            self.assertEqual(archive.extractfile('omavless-frontend/tools/uninstall.sh').read(),
                             b'reviewed new standalone remover')

    def test_hash_mismatch_refuses_before_archive_parsing_or_output(self):
        with patch.object(PAIR.inspection, 'fingerprint', return_value=(self.sha, 0o600, os.getuid())), \
             patch.object(PAIR.inspection, 'inspect_archive') as inspect:
            with self.assertRaises(ValueError):
                PAIR.assemble(self.repo, self.output, self.package, self.old, '0' * 64)
            inspect.assert_not_called()
        self.assertEqual(list(self.output.iterdir()), [])

    def test_wrong_version_dirty_source_and_occupied_output_refuse(self):
        with self.assertRaises(ValueError):
            self.assembly(self.old, version='0.9.0-1')
        self.write('README.md', 'dirty')
        with self.assertRaises(ValueError):
            self.assembly(self.old)
        new = self.commit()
        (self.output / 'keep').write_text('preserve')
        with self.assertRaises(ValueError):
            self.assembly(new)
        self.assertEqual((self.output / 'keep').read_text(), 'preserve')

    def test_output_symlink_and_checkout_output_refuse(self):
        original = self.output
        link = self.base / 'output-link'
        link.symlink_to(original, target_is_directory=True)
        self.output = link
        with self.assertRaises(ValueError):
            self.assembly(self.old)
        self.output = self.repo
        with self.assertRaises(ValueError):
            self.assembly(self.old)
        self.assertEqual(list(original.iterdir()), [])

    def test_runtime_change_and_wrong_pin_refuse_before_output(self):
        self.write('templates/default.yaml', 'changed')
        with self.assertRaises(ValueError):
            self.assembly(self.commit())
        self.assertEqual(list(self.output.iterdir()), [])
        self.git('revert', '--no-edit', 'HEAD')
        head = self.pin(self.metadata({os.uname().machine:{'sha256':'0' * 64, 'sourceCommit':self.old}}))
        with self.assertRaises(ValueError):
            self.assembly(head)
        self.assertEqual(list(self.output.iterdir()), [])

    def test_copy_bound_is_enforced(self):
        with patch.object(PAIR.inspection, 'ARCHIVE_LIMIT', 8):
            with self.assertRaises(ValueError):
                self.assembly(self.old)
        self.assertFalse((self.output / 'SHA256SUMS').exists())


if __name__ == '__main__':
    unittest.main()
