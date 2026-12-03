import { spawnSync } from 'node:child_process';
import { copyFile, mkdir } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const platform = process.env.TAURI_ENV_PLATFORM ?? process.platform;
if (platform !== 'windows' && platform !== 'win32') {
  console.log('Skipping Windows firewall helper for this platform.');
  process.exit(0);
}
const root = fileURLToPath(new URL('../../', import.meta.url));
const arch = process.env.TAURI_ENV_ARCH ?? { x64: 'x86_64', arm64: 'aarch64', ia32: 'i686' }[process.arch];
if (!['x86_64', 'aarch64', 'i686'].includes(arch)) {
  throw new Error(`Unsupported Windows firewall helper architecture: ${arch}`);
}
const target = `${arch}-pc-windows-msvc`;
// Build just this small crate; do not link the Tauri app or network stack.
// Always release/no-console, even when bundling a debug app. A fixed target dir
// makes staging reliable with Tauri --target and CARGO_TARGET_DIR overrides.
const targetDir = path.join(root, 'target', 'firewall-helper');
const build = spawnSync('cargo', [
  'build', '--locked', '--release', '-p', 'plenum-firewall', '--target', target,
  '--target-dir', targetDir,
], { cwd: root, stdio: 'inherit' });
if (build.error) throw build.error;
if (build.status !== 0) process.exit(build.status ?? 1);
const staged = path.join(root, 'desktop', 'src-tauri', 'nsis', 'bin');
await mkdir(staged, { recursive: true });
await copyFile(path.join(targetDir, target, 'release', 'plenum-firewall.exe'), path.join(staged, 'plenum-firewall.exe'));
console.log(`Staged native Plenum firewall helper (${arch}).`);
