import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import ts from 'typescript';

const source = await readFile(new URL('../src/utils/format.ts', import.meta.url), 'utf8');
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022 },
});
const { formatSelectedPath, formatTransferMode } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString('base64')}`
);

test('completed modes describe transport without claiming internet routing', () => {
  assert.equal(formatTransferMode('Lan'), 'LAN (TCP)');
  assert.equal(formatTransferMode('Direct'), 'WebRTC (direct)');
  assert.equal(formatTransferMode('Relay'), 'WebRTC (relay)');
  assert.equal(formatTransferMode(undefined), null);
  assert.equal(formatTransferMode('Unknown'), null);
});

test('selection stays provisional until ICE/connection classification', () => {
  assert.equal(formatSelectedPath({ Local: { address: '192.168.1.7:1234' } }), 'LAN (TCP)');
  assert.equal(formatSelectedPath({ Internet: { is_relayed: false } }), 'WebRTC (connecting)');
  assert.equal(formatSelectedPath({ Internet: { is_relayed: true } }), 'WebRTC (relay)');
  assert.equal(formatSelectedPath({ Internet: { connection_type: 'P2P' } }), 'WebRTC (connecting)');
  assert.equal(formatSelectedPath(null), null);
  assert.equal(formatSelectedPath({ Unexpected: {} }), null);
});

test('both shipping Windows bundles wire scoped firewall setup', async () => {
  const config = JSON.parse(await readFile(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'));
  assert.equal(config.bundle.windows.nsis.installerHooks, 'nsis/installer.nsi');
  assert.equal(config.bundle.windows.nsis.installMode ?? 'currentUser', 'currentUser');
  assert.equal(config.build.beforeBundleCommand, 'npm run build:firewall');
  assert.ok(config.bundle.windows.wix.fragmentPaths.includes('wix/firewall.wxs'));
  assert.ok(config.bundle.windows.wix.componentRefs.includes('PlenumPrivateFirewall'));
  const hooks = await readFile(new URL('../src-tauri/nsis/installer.nsi', import.meta.url), 'utf8');
  assert.match(hooks, /!macro NSIS_HOOK_POSTINSTALL/);
  assert.match(hooks, /!macro NSIS_HOOK_POSTUNINSTALL/);
  assert.doesNotMatch(hooks, /!macro NSIS_HOOK_PREUNINSTALL/);
  assert.match(hooks, /\$UpdateMode != 1/);
  assert.match(hooks, /plenum-firewall\.exe/);
  assert.doesNotMatch(hooks, /powershell|\.ps1|EncodedCommand/i);
  const native = await readFile(new URL('../src-tauri/nsis/firewall-helper/src/main.rs', import.meta.url), 'utf8');
  assert.match(native, /windows_subsystem = "windows"/);
  const wix = await readFile(new URL('../src-tauri/wix/firewall.wxs', import.meta.url), 'utf8');
  const exceptions = wix.match(/<firewall:FirewallException[^>]+\/>/g);
  assert.equal(exceptions?.length, 2);
  for (const rule of exceptions) {
    assert.match(rule, /File="Path"/);
    assert.match(rule, /Profile="private"/);
    assert.match(rule, /Scope="localSubnet"/);
  }
});
