// Windows-only smoke tests of the packaged native helper. Check never elevates
// or writes; Install is exercised only with a nonexistent executable.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const exe = fileURLToPath(new URL('../src-tauri/nsis/bin/plenum-firewall.exe', import.meta.url));
const windowsOnly = { skip: process.platform !== 'win32' };

function run(args) {
  const result = spawnSync(exe, args, { encoding: 'utf8', timeout: 15_000, windowsHide: true });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  return result;
}

test('staged helper is a GUI/no-console PE with an asInvoker manifest', windowsOnly, async () => {
  const binary = await readFile(exe);
  assert.equal(binary.toString('ascii', 0, 2), 'MZ');
  const pe = binary.readUInt32LE(0x3c);
  assert.equal(binary.toString('ascii', pe, pe + 4), 'PE\0\0');
  const optional = pe + 24;
  assert.equal(binary.readUInt16LE(optional + 68), 2, 'IMAGE_SUBSYSTEM_WINDOWS_GUI');
  const arch = process.env.TAURI_ENV_ARCH ?? { x64: 'x86_64', arm64: 'aarch64', ia32: 'i686' }[process.arch];
  assert.equal(binary.readUInt16LE(pe + 4), { x86_64: 0x8664, aarch64: 0xaa64, i686: 0x014c }[arch]);
  assert.ok(binary.includes(Buffer.from('requestedExecutionLevel level="asInvoker"')));
  assert.ok(binary.includes(Buffer.from('Plenum LAN firewall setup')));
});

test('native Check reports missing rules without elevation or writes', windowsOnly, () => {
  const program = path.join(process.env.LOCALAPPDATA, 'Plenum-no-write-smoke', `absent-${process.pid}.exe`);
  const result = run(['Check', program]);
  assert.equal(result.status, 2, `${result.stdout}\n${result.stderr}`);
});

test('invalid arguments and missing installed executables fail before UAC', windowsOnly, () => {
  assert.equal(run([]).status, 4);
  assert.equal(run(['Invalid', 'absent.exe']).status, 4);
  assert.equal(run(['Install', 'absent-plenum-smoke.exe']).status, 4);
  assert.equal(run(['Check', 'absent.exe', '--unknown']).status, 4);
});

test('native Check accepts spaces, apostrophes, Unicode and normalized paths', windowsOnly, () => {
  const program = path.join(process.env.LOCALAPPDATA, "Plénum Test User's account", 'nested', '..', `absent-${process.pid}.exe`);
  const result = run(['Check', program]);
  assert.equal(result.status, 2, `${result.stdout}\n${result.stderr}`);
});
