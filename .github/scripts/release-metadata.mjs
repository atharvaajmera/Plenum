import { createHash } from 'node:crypto';
import { readFile, readdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export function releaseVersion(tag) {
  if (!/^v\d+\.\d+\.\d+$/.test(tag)) throw new Error(`Invalid stable release tag: ${tag}`);
  return tag.slice(1);
}

export async function validateVersions(tag, root = '.') {
  const version = releaseVersion(tag);
  const jsonFiles = ['desktop/package.json', 'desktop/src-tauri/tauri.conf.json'];
  for (const file of jsonFiles) {
    const metadata = JSON.parse(await readFile(path.join(root, file), 'utf8'));
    if (metadata.version !== version) throw new Error(`${file} version does not match ${tag}`);
  }
  for (const file of ['Cargo.toml', 'relay-server/Cargo.toml', 'desktop/src-tauri/Cargo.toml', 'desktop/src-tauri/nsis/firewall-helper/Cargo.toml', 'mobile/rust/Cargo.toml']) {
    const source = await readFile(path.join(root, file), 'utf8');
    if (source.match(/^version\s*=\s*"([^"]+)"/m)?.[1] !== version) {
      throw new Error(`${file} version does not match ${tag}`);
    }
  }
  const pubspec = await readFile(path.join(root, 'mobile/pubspec.yaml'), 'utf8');
  if (pubspec.match(/^version:\s*([^+\s]+)/m)?.[1] !== version) {
    throw new Error(`mobile/pubspec.yaml version does not match ${tag}`);
  }
}

export async function generateMetadata(directory, tag, repository, now = new Date()) {
  const version = releaseVersion(tag);
  if (!/^[\w.-]+\/[\w.-]+$/.test(repository)) throw new Error('Invalid GitHub repository');
  const files = await readdir(directory);
  const installers = files.filter(file => file.endsWith('.exe'));
  const msi = files.filter(file => file.endsWith('.msi'));
  if (installers.length !== 1 || msi.length !== 1) throw new Error('Expected one Windows EXE and one MSI');
  const required = [
    ...installers, ...msi, ...installers.map(file => `${file}.sig`), ...msi.map(file => `${file}.sig`),
    'Plenum-android-arm64-v8a.apk', 'Plenum-android-armeabi-v7a.apk',
    'Plenum-android-x86_64.apk', 'Plenum-android-universal.apk', 'Plenum-android.aab',
  ];
  // Reject unexpected files as well as missing artifacts (especially credentials).
  const allowed = new Set([...required, 'updater.json', 'SHA256SUMS.txt']);
  for (const file of files) {
    if (!allowed.has(file)) throw new Error(`Unexpected release artifact: ${file}`);
  }
  for (const file of required) {
    const data = await readFile(path.join(directory, file));
    if (!data.length) throw new Error(`Empty release artifact: ${file}`);
  }
  const signature = (await readFile(path.join(directory, `${installers[0]}.sig`), 'utf8')).trim();
  if (!signature) throw new Error('Empty updater signature');
  const updater = {
    version,
    notes: `Plenum ${tag}`,
    pub_date: now.toISOString(),
    platforms: {
      'windows-x86_64': {
        signature,
        url: `https://github.com/${repository}/releases/download/${tag}/${encodeURIComponent(installers[0])}`,
      },
    },
  };
  await writeFile(path.join(directory, 'updater.json'), `${JSON.stringify(updater, null, 2)}\n`);
  const checksums = [];
  for (const file of [...required, 'updater.json'].sort()) {
    const data = await readFile(path.join(directory, file));
    checksums.push(`${createHash('sha256').update(data).digest('hex')}  ${file}`);
  }
  await writeFile(path.join(directory, 'SHA256SUMS.txt'), `${checksums.join('\n')}\n`);
  return updater;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const [command, ...args] = process.argv.slice(2);
  if (command === 'validate') await validateVersions(args[0]);
  else if (command === 'generate') await generateMetadata(...args);
  else throw new Error('Usage: release-metadata.mjs validate TAG | generate DIRECTORY TAG OWNER/REPO');
}
