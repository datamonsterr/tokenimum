#!/usr/bin/env python3
"""Focused shell and YAML fixture tests for orca.yaml worktree lifecycle."""

import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest

try:
    import yaml
except ImportError:  # pragma: no cover
    yaml = None


ORCA_YAML = Path(__file__).resolve().parents[2] / 'orca.yaml'


def load_orca_scripts():
    text = ORCA_YAML.read_text(encoding='utf-8')
    if yaml is not None:
        data = yaml.safe_load(text)
        return data['scripts']['setup'], data['scripts']['archive']

    scripts, current, lines = {}, None, []
    for raw in text.splitlines():
        if raw in ('  setup: |', '  archive: |'):
            if current is not None:
                scripts[current] = '\n'.join(lines) + '\n'
            current, lines = raw.strip().split(':', 1)[0], []
        elif current is not None:
            if raw and not raw.startswith('    '):
                scripts[current] = '\n'.join(lines) + '\n'
                current = None
            else:
                lines.append(raw[4:] if len(raw) >= 4 else '')
    if current is not None:
        scripts[current] = '\n'.join(lines) + '\n'
    return scripts['setup'], scripts['archive']


def git(cwd, *args):
    env = {
        **os.environ,
        'GIT_AUTHOR_NAME': 'Test',
        'GIT_AUTHOR_EMAIL': 'test@example.com',
        'GIT_COMMITTER_NAME': 'Test',
        'GIT_COMMITTER_EMAIL': 'test@example.com',
    }
    return subprocess.run(['git', *args], cwd=cwd, env=env, check=True, capture_output=True, text=True)


class OrcaYamlTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name).resolve()
        self.home = self.base / 'home'
        self.home.mkdir()
        self.bin_dir = self.base / 'bin'
        self.bin_dir.mkdir()
        self.setup_script, self.archive_script = load_orca_scripts()

    def make_repo(self, name='repo', cargo_config=None, track_cargo_config=False):
        repo = self.base / name
        repo.mkdir(parents=True, exist_ok=True)
        git(repo, 'init', '-b', 'main')
        (repo / '.gitignore').write_text('/.cargo/config.toml\n/target/\n.env\n', encoding='utf-8')
        (repo / 'Cargo.toml').write_text('[package]\nname = "fixture"\nversion = "0.1.0"\n', encoding='utf-8')
        git(repo, 'add', '.gitignore', 'Cargo.toml')
        if cargo_config is not None:
            (repo / '.cargo').mkdir(exist_ok=True)
            (repo / '.cargo/config.toml').write_text(cargo_config, encoding='utf-8')
            if track_cargo_config:
                git(repo, 'add', '-f', '.cargo/config.toml')
        git(repo, 'commit', '-m', 'init')
        return repo

    def add_worktree(self, repo, name):
        wt = self.base / 'worktrees' / f'{repo.name}-{name}'
        wt.parent.mkdir(parents=True, exist_ok=True)
        git(repo, 'worktree', 'add', '-b', f'branch-{repo.name}-{name}', str(wt))
        return wt

    def run_hook(self, script, root_path=None, wt_path=None, ws_name=None, home=None, extra_path=None):
        env = {
            'PATH': f'{extra_path}:{os.environ["PATH"]}' if extra_path else os.environ['PATH'],
            'HOME': str(self.home if home is None else home),
        }
        if root_path is not None:
            env['ORCA_ROOT_PATH'] = str(root_path)
        if wt_path is not None:
            env['ORCA_WORKTREE_PATH'] = str(wt_path)
        if ws_name is not None:
            env['ORCA_WORKSPACE_NAME'] = ws_name
        return subprocess.run(['bash', '-c', script], env=env, cwd=self.base, capture_output=True, text=True, check=False)

    def spawn_cwd_process(self, cwd):
        proc = subprocess.Popen(['sleep', '60'], cwd=cwd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(lambda: (proc.kill(), proc.wait(timeout=5)) if proc.poll() is None else None)
        return proc

    def install_mise_stub(self):
        log = self.base / 'mise.log'
        stub = self.bin_dir / 'mise'
        stub.write_text(f'#!/bin/sh\nprintf "%s|%s\\n" "$PWD" "$*" >> "{log}"\n', encoding='utf-8')
        stub.chmod(0o755)
        return log

    def test_yaml_bash_syntax_and_no_docker_or_cargo_builds(self):
        for name, script in (('setup', self.setup_script), ('archive', self.archive_script)):
            res = subprocess.run(['bash', '-n', '-c', script], capture_output=True, text=True, check=False)
            self.assertEqual(res.returncode, 0, f'{name} bash -n failed: {res.stderr}')
            self.assertNotIn('docker', script.lower())
            self.assertNotIn('cargo-target/wt', script)
            for cmd in ('cargo build', 'cargo test', 'cargo check', 'cargo clippy'):
                self.assertNotIn(cmd, script)

    def test_git_admin_target_setup_archive_and_worktree_remove_reclaim(self):
        repo = self.make_repo('app')
        wt1 = self.add_worktree(repo, 'feat-1')
        wt2 = self.add_worktree(repo, 'feat-2')
        (repo / '.env').write_text('SECRET=1\n', encoding='utf-8')
        (repo / '.env.example').write_text('SECRET=example\n', encoding='utf-8')
        mise_log = self.install_mise_stub()

        legacy = self.home / '.cache/cargo-target/wt/feat-1'
        legacy.mkdir(parents=True)
        (legacy / 'keep').write_text('legacy', encoding='utf-8')

        res = self.run_hook(self.setup_script, repo, wt1, 'feat-1', extra_path=self.bin_dir)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual((wt1 / '.env').read_text(encoding='utf-8'), 'SECRET=1\n')

        git_dir1 = Path(git(wt1, 'rev-parse', '--absolute-git-dir').stdout.strip()).resolve()
        expected_target1 = git_dir1 / 'orca-cargo-target'
        self.assertEqual(
            (wt1 / '.cargo/config.toml').read_text(encoding='utf-8'),
            f'[build]\ntarget-dir = "{expected_target1}"\n',
        )
        self.assertTrue(expected_target1.is_dir())
        self.assertEqual(git(wt1, 'status', '--short').stdout.strip(), '')

        # Idempotent re-run keeps config; archive runs hooks without deleting legacy dir
        self.assertEqual(self.run_hook(self.setup_script, repo, wt1, 'feat-1').returncode, 0)
        proc = self.spawn_cwd_process(wt1)
        arch = self.run_hook(self.archive_script, repo, wt1, 'feat-1', extra_path=self.bin_dir)
        self.assertEqual(arch.returncode, 0, arch.stderr)
        for _ in range(20):
            if proc.poll() is not None:
                break
            time.sleep(0.05)
        self.assertIsNotNone(proc.poll())
        self.assertIn('trust --untrust --quiet', mise_log.read_text(encoding='utf-8'))
        self.assertTrue((legacy / 'keep').exists())

        # Git worktree remove reclaims target even if archive never ran (wt2)
        self.assertEqual(self.run_hook(self.setup_script, repo, wt2, 'feat-2').returncode, 0)
        git_dir2 = Path(git(wt2, 'rev-parse', '--absolute-git-dir').stdout.strip()).resolve()
        artifact = git_dir2 / 'orca-cargo-target/debug/bin'
        artifact.parent.mkdir(parents=True)
        artifact.write_text('x', encoding='utf-8')
        git(repo, 'worktree', 'remove', str(wt2))
        self.assertFalse(git_dir2.exists(), 'git worktree remove must reclaim admin dir and Cargo target')

    def test_preserves_custom_and_checked_in_cargo_configs(self):
        custom_dir = self.base / 'custom-target'
        custom_dir.mkdir()
        custom_cfg = f'[build]\ntarget-dir = "{custom_dir}"\n'
        repo = self.make_repo('checked-in', cargo_config=custom_cfg, track_cargo_config=True)
        wt = self.add_worktree(repo, 'existing')
        wt_legacy = self.home / '.cache/cargo-target/wt/existing'
        wt_legacy.mkdir(parents=True)

        self.assertEqual(self.run_hook(self.setup_script, repo, wt, 'existing').returncode, 0)
        git_dir = Path(git(wt, 'rev-parse', '--absolute-git-dir').stdout.strip()).resolve()
        self.assertFalse((git_dir / 'orca-cargo-target').exists())
        self.assertEqual((wt / '.cargo/config.toml').read_text(encoding='utf-8'), custom_cfg)

        self.assertEqual(self.run_hook(self.archive_script, repo, wt, 'existing').returncode, 0)
        self.assertTrue(wt_legacy.exists())
        self.assertTrue(custom_dir.exists())

        wt2 = self.add_worktree(repo, 'legacy-cfg')
        (wt2 / '.cargo/config.toml').unlink()
        (wt2 / '.cargo/config').write_text(custom_cfg, encoding='utf-8')
        self.assertEqual(self.run_hook(self.setup_script, repo, wt2, 'legacy-cfg').returncode, 0)
        self.assertFalse((wt2 / '.cargo/config.toml').exists())

    def test_main_checkout_and_non_worktree_guards(self):
        repo = self.make_repo('main-guard')
        legacy = self.home / '.cache/cargo-target/wt/main-guard'
        legacy.mkdir(parents=True)
        mise_log = self.install_mise_stub()
        proc = self.spawn_cwd_process(repo)

        self.assertEqual(self.run_hook(self.setup_script, repo, repo, 'main-guard').returncode, 0)
        self.assertFalse((repo / '.cargo/config.toml').exists())
        self.assertFalse((repo / '.git/orca-cargo-target').exists())

        self.assertEqual(self.run_hook(self.archive_script, repo, repo, 'main-guard', extra_path=self.bin_dir).returncode, 0)
        self.assertTrue(legacy.exists())
        self.assertIsNone(proc.poll())
        self.assertFalse(mise_log.exists())

        plain = self.base / 'plain'
        plain.mkdir()
        (plain / 'Cargo.toml').write_text('[package]\nname = "p"\nversion = "0.1.0"\n', encoding='utf-8')
        self.assertEqual(self.run_hook(self.setup_script, repo, plain, 'plain-ws').returncode, 0)
        self.assertFalse((plain / '.cargo/config.toml').exists())

    def test_name_path_and_linked_identity_guards(self):
        repo = self.make_repo('guards')
        wt = self.add_worktree(repo, 'valid')
        fresh = self.add_worktree(repo, 'fresh')
        mise_log = self.install_mise_stub()
        sentinel = self.home / '.cache/cargo-target/sentinel'
        sentinel.parent.mkdir(parents=True)
        sentinel.write_text('keep', encoding='utf-8')

        for bad_name in ('', '.', '..', 'a/b', '../x', 'bad name', 'a;id'):
            with self.subTest(bad_name=bad_name):
                self.assertNotEqual(self.run_hook(self.setup_script, repo, fresh, bad_name).returncode, 0)
                self.assertFalse((fresh / '.cargo/config.toml').exists())
                proc = self.spawn_cwd_process(wt)
                self.assertEqual(self.run_hook(self.archive_script, repo, wt, bad_name, extra_path=self.bin_dir).returncode, 0)
                self.assertIsNone(proc.poll())
                self.assertTrue(sentinel.exists())
                self.assertFalse(mise_log.exists())

        sym_home = self.base / 'sym-home'
        sym_home.symlink_to(self.home)
        sym_root = self.base / 'sym-root'
        sym_root.symlink_to('/')
        for bad_path in ('', '/', str(self.home), str(self.base / 'missing'), str(sym_home), str(sym_root)):
            with self.subTest(bad_path=bad_path):
                self.assertNotEqual(self.run_hook(self.setup_script, repo, bad_path, 'valid').returncode, 0)
                self.assertNotEqual(self.run_hook(self.setup_script, bad_path, wt, 'valid').returncode, 0)
                self.assertEqual(self.run_hook(self.archive_script, repo, bad_path, 'valid', extra_path=self.bin_dir).returncode, 0)
                self.assertFalse(mise_log.exists())

        self.assertNotEqual(self.run_hook(self.setup_script, repo, wt, 'valid', home='/').returncode, 0)
        self.assertNotEqual(self.run_hook(self.setup_script, repo, wt, 'valid', home='').returncode, 0)

        # Cross-repo worktree mismatch is refused
        other_repo = self.make_repo('other')
        other_wt = self.add_worktree(other_repo, 'other-wt')
        self.assertNotEqual(self.run_hook(self.setup_script, repo, other_wt, 'other-wt').returncode, 0)
        proc = self.spawn_cwd_process(wt)
        self.assertEqual(self.run_hook(self.archive_script, other_repo, wt, 'valid', extra_path=self.bin_dir).returncode, 0)
        self.assertIsNone(proc.poll())
        self.assertFalse(mise_log.exists())

        # Spoofed linked .git pointing to a fake admin dir outside common/worktrees/ fails identity check
        spoof_repo = self.make_repo('spoof')
        spoof_wt = self.add_worktree(spoof_repo, 'real')
        spoof_git_dir = Path(git(spoof_wt, 'rev-parse', '--absolute-git-dir').stdout.strip()).resolve()
        fake_admin = self.base / 'fake-admin'
        fake_admin.mkdir()
        for item in spoof_git_dir.iterdir():
            dest = fake_admin / item.name
            if item.is_file():
                dest.write_bytes(item.read_bytes())
        (fake_admin / 'commondir').write_text(f'{spoof_repo / ".git"}\n', encoding='utf-8')
        (spoof_wt / '.git').write_text(f'gitdir: {fake_admin}\n', encoding='utf-8')
        self.assertEqual(self.run_hook(self.setup_script, spoof_repo, spoof_wt, 'real').returncode, 0)
        self.assertFalse((spoof_wt / '.cargo/config.toml').exists())
        self.assertFalse((fake_admin / 'orca-cargo-target').exists())

        # Symlinked .cargo or symlinked admin orca-cargo-target must be refused
        sym_cargo_wt = self.add_worktree(repo, 'sym-cargo')
        outside_cargo = self.base / 'outside-cargo'
        outside_cargo.mkdir()
        (sym_cargo_wt / '.cargo').symlink_to(outside_cargo)
        self.assertNotEqual(self.run_hook(self.setup_script, repo, sym_cargo_wt, 'sym-cargo').returncode, 0)
        self.assertFalse((outside_cargo / 'config.toml').exists())

        sym_target_wt = self.add_worktree(repo, 'sym-target')
        sym_git_dir = Path(git(sym_target_wt, 'rev-parse', '--absolute-git-dir').stdout.strip()).resolve()
        outside_target = self.base / 'outside-target'
        outside_target.mkdir()
        (sym_git_dir / 'orca-cargo-target').symlink_to(outside_target)
        self.assertNotEqual(self.run_hook(self.setup_script, repo, sym_target_wt, 'sym-target').returncode, 0)
        self.assertFalse((sym_target_wt / '.cargo/config.toml').exists())


if __name__ == '__main__':
    unittest.main()
