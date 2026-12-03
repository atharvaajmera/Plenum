import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { generateMetadata, releaseVersion, validateVersions } from '../scripts/release-metadata.mjs';

async function fixture(t) {
  const directory = await mkdtemp(path.join(os.tmpdir(), 'plenum-release-test-'));
  t.after(() => rm(directory, { recursive: true, force: true }));
  for (const file of [
    'Plenum_0.3.0_x64-setup.exe', 'Plenum_0.3.0_x64-setup.exe.sig',
    'Plenum_0.3.0_x64_en-US.msi', 'Plenum_0.3.0_x64_en-US.msi.sig',
    'Plenum-android-arm64-v8a.apk', 'Plenum-android-armeabi-v7a.apk',
    'Plenum-android-x86_64.apk', 'Plenum-android-universal.apk', 'Plenum-android.aab',
  ]) await writeFile(path.join(directory, file), `fixture for ${file}`);
  return directory;
}

test('only stable version tags are accepted', () => {
  assert.equal(releaseVersion('v0.3.0'), '0.3.0');
  for (const tag of ['main', 'v0.3', 'v0.3.0-beta', 'v0.3.0;echo bad']) {
    assert.throws(() => releaseVersion(tag), /Invalid stable release tag/);
  }
});

test('version validation rejects mismatched source versions', async () => {
  await assert.rejects(validateVersions('v999.0.0'), /version does not match/);
});

test('complete release includes correct updater URL, signature, and checksums for every asset', async t => {
  const directory = await fixture(t);
  const now = new Date('2026-11-07T00:00:00Z');
  const updater = await generateMetadata(directory, 'v0.3.0', 'atharvaajmera/Plenum', now);
  assert.equal(updater.version, '0.3.0');
  assert.equal(updater.pub_date, now.toISOString());
  const platform = updater.platforms['windows-x86_64'];
  assert.equal(platform.signature, 'fixture for Plenum_0.3.0_x64-setup.exe.sig');
  assert.match(platform.url, /\/v0\.3\.0\/Plenum_0\.3\.0_x64-setup\.exe$/);
  const sums = (await readFile(path.join(directory, 'SHA256SUMS.txt'), 'utf8')).trim().split('\n');
  assert.equal(sums.length, 10);
  for (const line of sums) {
    const [checksum, file] = line.split('  ');
    assert.equal(checksum, createHash('sha256').update(await readFile(path.join(directory, file))).digest('hex'));
  }
});

test('a missing platform artifact prevents metadata generation', async t => {
  const directory = await fixture(t);
  await rm(path.join(directory, 'Plenum-android-x86_64.apk'));
  await assert.rejects(generateMetadata(directory, 'v0.3.0', 'owner/repo'), /ENOENT/);
});

test('empty signatures and unexpected files fail closed', async t => {
  const directory = await fixture(t);
  await writeFile(path.join(directory, 'Plenum_0.3.0_x64-setup.exe.sig'), '');
  await assert.rejects(generateMetadata(directory, 'v0.3.0', 'owner/repo'), /Empty release artifact/);
  await writeFile(path.join(directory, 'upload-keystore.jks'), 'never publish this');
  await assert.rejects(generateMetadata(directory, 'v0.3.0', 'owner/repo'), /Unexpected release artifact/);
});
