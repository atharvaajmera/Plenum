"""Exercise the EC2 script with fake Docker/HTTP commands, never a real server."""

import gzip
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import unittest


MOCK = r'''#!/usr/bin/env python3
import json, os, pathlib, sys

root = pathlib.Path(os.environ['MOCK_ROOT'])
scenario = os.environ['MOCK_SCENARIO']
command = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
with (root / 'commands.jsonl').open('a') as log:
    log.write(json.dumps([command, *args]) + '\n')
state_file = root / 'state'
state = state_file.read_text() if state_file.exists() else 'previous'

if command == 'sleep':
    pass
elif command == 'curl':
    print('BAD' if scenario == 'bad-baseline' and state == 'previous' else 'OK')
elif command == 'docker':
    if args[0] == 'compose':
        if 'up' in args:
            override = pathlib.Path(args[args.index('up') - 1]).read_text()
            new_state = 'rollback' if 'rollback-' in override else 'new'
            state_file.write_text(new_state)
            if scenario == 'activation-failure' and new_state == 'new':
                sys.exit(1)
        elif 'ps' in args:
            print('relay-container')
        elif 'config' not in args:
            raise RuntimeError(f'Unexpected Compose command: {args}')
    elif args[0] == 'inspect':
        if args[2] == '{{.Image}}':
            print('sha256:previous-image')
        elif state == 'new' and scenario in ('unhealthy', 'rollback-failure'):
            print('unhealthy')
        elif state == 'rollback' and scenario == 'rollback-failure':
            print('unhealthy')
        else:
            print('running' if state in ('previous', 'rollback') else 'healthy')
    elif args[:2] == ['image', 'inspect']:
        print('arm64' if scenario == 'wrong-architecture' else 'amd64')
    elif args[0] == 'info':
        print('x86_64')
    elif args[0] == 'load':
        sys.stdin.buffer.read()
    elif args[0] in ('tag', 'logs'):
        pass
    else:
        raise RuntimeError(f'Unexpected Docker command: {args}')
else:
    raise RuntimeError(f'Unexpected mock command: {command}')
'''


@unittest.skipUnless(os.name == 'posix' and Path('/var/tmp').is_dir(), 'EC2 script tests require a POSIX host')
class DeployRelayTests(unittest.TestCase):
    def run_scenario(self, scenario, corrupt_archive=False):
        with tempfile.TemporaryDirectory(prefix='plenum-deploy-test-') as directory:
            root = Path(directory)
            project = root / 'existing project'
            project.mkdir()
            (project / 'docker-compose.yml').write_text('services: {}\n')
            (project / '.env').write_text('UNCHANGED=yes\n')
            bin_dir = root / 'bin'
            bin_dir.mkdir()
            for command in ('docker', 'curl', 'sleep'):
                executable = bin_dir / command
                executable.write_text(MOCK)
                executable.chmod(0o755)
            staging = Path('/var/tmp') / f'plenum-deploy.{secrets.token_hex(8)}'
            staging.mkdir()
            try:
                archive = gzip.compress(b'fake tested image')
                (staging / 'relay-image.tar.gz').write_bytes(archive)
                checksum = hashlib.sha256(archive).hexdigest()
                (staging / 'relay-image.tar.gz.sha256').write_text(f'{checksum}  relay-image.tar.gz\n')
                if corrupt_archive:
                    (staging / 'relay-image.tar.gz').write_bytes(b'corrupt')
                env = dict(os.environ, MOCK_ROOT=str(root), MOCK_SCENARIO=scenario)
                env['PATH'] = f'{bin_dir}{os.pathsep}{env["PATH"]}'
                result = subprocess.run(
                    ['bash', '.github/scripts/deploy-relay.sh', str(project), 'a' * 40,
                     'https://relay.example.com/healthz', str(staging)],
                    env=env, text=True, capture_output=True, timeout=20,
                )
                commands = [json.loads(line) for line in (root / 'commands.jsonl').read_text().splitlines()]
                self.assertEqual((project / '.env').read_text(), 'UNCHANGED=yes\n')
                self.assertEqual((project / 'docker-compose.yml').read_text(), 'services: {}\n')
                self.assertFalse(staging.exists(), result.stderr)
                restarts = [cmd for cmd in commands if cmd[:2] == ['docker', 'compose'] and 'up' in cmd]
                for command in restarts:
                    self.assertIn('--no-deps', command)
                    self.assertIn('--no-build', command)
                    self.assertEqual(command[command.index('--pull') + 1], 'never')
                    self.assertEqual(command[-1], 'relay-server')
                return result, restarts
            finally:
                shutil.rmtree(staging, ignore_errors=True)

    def test_success_updates_only_relay(self):
        result, restarts = self.run_scenario('success')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(restarts), 1)

    def test_unhealthy_image_restores_previous_image_and_fails_job(self):
        result, restarts = self.run_scenario('unhealthy')
        self.assertEqual(result.returncode, 1)
        self.assertEqual(len(restarts), 2)
        self.assertIn('Previous relay image restored and healthy', result.stderr)

    def test_compose_failure_also_rolls_back(self):
        result, restarts = self.run_scenario('activation-failure')
        self.assertEqual(result.returncode, 1)
        self.assertEqual(len(restarts), 2)

    def test_rollback_failure_is_explicit(self):
        result, restarts = self.run_scenario('rollback-failure')
        self.assertEqual(result.returncode, 1)
        self.assertEqual(len(restarts), 2)
        self.assertIn('CRITICAL: rollback failed', result.stderr)

    def test_bad_baseline_or_architecture_never_restarts(self):
        for scenario in ('bad-baseline', 'wrong-architecture'):
            with self.subTest(scenario=scenario):
                result, restarts = self.run_scenario(scenario)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(restarts, [])

    def test_corrupt_archive_never_restarts(self):
        result, restarts = self.run_scenario('success', corrupt_archive=True)
        self.assertEqual(result.returncode, 1)
        self.assertEqual(restarts, [])


if __name__ == '__main__':
    unittest.main()
