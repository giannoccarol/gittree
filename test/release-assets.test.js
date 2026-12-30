const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const assert = require('node:assert/strict');
const { collectReleaseAssets, run } = require('../scripts/release-assets');

test('Windows release assets include the installer, updater metadata and blockmap only', t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'gittree-release-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  [
    'GitTree-1.2.3-win-x64.exe',
    'GitTree-1.2.3-win-x64.exe.blockmap',
    'latest.yml',
    'builder-debug.yml',
    'notes.txt'
  ].forEach(name => fs.writeFileSync(path.join(directory, name), name));

  const assets = collectReleaseAssets('win', directory);

  assert.deepEqual(assets.map(asset => path.basename(asset)), [
    'GitTree-1.2.3-win-x64.exe',
    'GitTree-1.2.3-win-x64.exe.blockmap',
    'latest.yml'
  ]);
});

test('macOS release assets require ZIP update payloads and include DMG installers', t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'gittree-release-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  [
    'GitTree-1.2.3-mac-x64.dmg',
    'GitTree-1.2.3-mac-x64.zip',
    'GitTree-1.2.3-mac-x64.zip.blockmap',
    'latest-mac.yml'
  ].forEach(name => fs.writeFileSync(path.join(directory, name), name));

  const assets = collectReleaseAssets('mac', directory);

  assert.deepEqual(assets.map(asset => path.basename(asset)), [
    'GitTree-1.2.3-mac-x64.dmg',
    'GitTree-1.2.3-mac-x64.zip',
    'GitTree-1.2.3-mac-x64.zip.blockmap',
    'latest-mac.yml'
  ]);
});

test('Linux release assets include AppImage OTA payload, DEB and Pacman installers, and metadata', t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'gittree-release-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  [
    'GitTree-1.2.3-linux-x64.AppImage',
    'GitTree-1.2.3-linux-x64.AppImage.blockmap',
    'GitTree-1.2.3-linux-x64.deb',
    'GitTree-1.2.3-linux-x64.pacman',
    'latest-linux.yml'
  ].forEach(name => fs.writeFileSync(path.join(directory, name), name));

  const assets = collectReleaseAssets('linux', directory);

  assert.deepEqual(assets.map(asset => path.basename(asset)), [
    'GitTree-1.2.3-linux-x64.AppImage',
    'GitTree-1.2.3-linux-x64.AppImage.blockmap',
    'GitTree-1.2.3-linux-x64.deb',
    'GitTree-1.2.3-linux-x64.pacman',
    'latest-linux.yml'
  ]);
});

test('unsigned macOS releases expose DMG downloads without publishing a broken OTA feed', t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'gittree-release-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  [
    'GitTree-1.2.3-mac-x64.dmg',
    'GitTree-1.2.3-mac-x64.zip',
    'latest-mac.yml'
  ].forEach(name => fs.writeFileSync(path.join(directory, name), name));

  const assets = collectReleaseAssets('mac-manual', directory);

  assert.deepEqual(assets.map(asset => path.basename(asset)), [
    'GitTree-1.2.3-mac-x64.dmg'
  ]);
});

function publish(t, platform, tag, names, { isDraft }) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'gittree-release-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  names.forEach(name => fs.writeFileSync(path.join(directory, name), name));
  const calls = [];
  run(['--platform', platform, '--directory', directory, '--tag', tag], args => {
    calls.push(args.map(value => path.basename(value)).join(' '));
    return args[1] === 'view' ? String(isDraft) : '';
  });
  return calls;
}

test('the packages are uploaded before their manifest, then the draft becomes public', t => {
  const names = ['GitTree-1.2.3-win-x64.exe', 'GitTree-1.2.3-win-x64.exe.blockmap', 'latest.yml'];
  assert.deepEqual(publish(t, 'win', 'v1.2.3', names, { isDraft: true }), [
    'release upload v1.2.3 GitTree-1.2.3-win-x64.exe GitTree-1.2.3-win-x64.exe.blockmap --clobber',
    'release upload v1.2.3 latest.yml --clobber',
    'release view v1.2.3 --json isDraft --jq .isDraft',
    'release edit v1.2.3 --draft=false --latest'
  ]);
});

test('a late platform adds its files without marking the release as the latest again', t => {
  const names = ['GitTree-1.2.3-mac-arm64.dmg', 'GitTree-1.2.3-mac-x64.dmg'];
  assert.deepEqual(publish(t, 'mac-manual', 'v1.2.3', names, { isDraft: false }), [
    'release upload v1.2.3 GitTree-1.2.3-mac-arm64.dmg GitTree-1.2.3-mac-x64.dmg --clobber',
    'release view v1.2.3 --json isDraft --jq .isDraft'
  ]);
});

test('a preview comes out as a prerelease', t => {
  const calls = publish(t, 'mac-manual', 'v1.2.3-beta.1', ['GitTree-1.2.3-beta.1-mac-x64.dmg'], { isDraft: true });
  assert.equal(calls.at(-1), 'release edit v1.2.3-beta.1 --draft=false --prerelease');
});

test('a failed upload publishes nothing', t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'gittree-release-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  fs.writeFileSync(path.join(directory, 'GitTree-1.2.3-mac-x64.dmg'), 'dmg');
  const calls = [];
  assert.throws(() => run(
    ['--platform', 'mac-manual', '--directory', directory, '--tag', 'v1.2.3'],
    args => {
      calls.push(args[1]);
      throw new Error('upload failed');
    }
  ), /upload failed/);
  assert.deepEqual(calls, ['upload']);
});
