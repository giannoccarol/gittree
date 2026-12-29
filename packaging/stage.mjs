// Prepares the folder that electron-builder wraps:
//   node packaging/stage.mjs <rust-target> <output-folder>
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';
import { collectLicenses } from './licenses.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const { version } = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));

// Distributions install these only with some desktops.
const CARRIED_LIBRARIES = ['libxkbcommon-x11.so.0', 'libxcb-xkb.so.1'];

function copy(from, to, mode) {
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.copyFileSync(from, to);
  if (mode) fs.chmodSync(to, mode);
}

function addNotices(folder, target) {
  copy(path.join(root, 'LICENSE'), path.join(folder, 'LICENSE'));
  fs.writeFileSync(path.join(folder, 'THIRD-PARTY-LICENSES.txt'), collectLicenses(root, target));
}

function stageLinux(program, folder, target) {
  copy(program, path.join(folder, 'gittree'), 0o755);
  const known = execFileSync('/sbin/ldconfig', ['-p'], { encoding: 'utf8' });
  for (const name of CARRIED_LIBRARIES) {
    const line = known.split('\n').find(it => it.trim().startsWith(`${name} `) && it.includes('x86-64'));
    if (!line) throw new Error(`${name} is not installed on this computer`);
    copy(fs.realpathSync(line.split('=>')[1].trim()), path.join(folder, 'lib', name), 0o644);
  }
  // electron-builder writes the kind of package here, and the updater reads it.
  fs.mkdirSync(path.join(folder, 'resources'));
  addNotices(folder, target);
}

function stageWindows(program, folder, target) {
  copy(program, path.join(folder, 'GitTree.exe'));
  fs.mkdirSync(path.join(folder, 'resources'));
  addNotices(folder, target);
}

function stageMac(program, folder, target) {
  const contents = path.join(folder, 'GitTree.app', 'Contents');
  copy(program, path.join(contents, 'MacOS', 'GitTree'), 0o755);
  const plist = fs.readFileSync(path.join(root, 'packaging', 'Info.plist'), 'utf8');
  fs.writeFileSync(path.join(contents, 'Info.plist'), plist.replaceAll('@VERSION@', version));
  const resources = path.join(contents, 'Resources');
  fs.mkdirSync(resources, { recursive: true });
  addNotices(resources, target);
  const icons = path.join(folder, 'GitTree.iconset');
  fs.mkdirSync(icons);
  const sizes = [[16, ''], [32, '16@2x'], [32, ''], [64, '32@2x'], [128, ''], [256, '128@2x'], [256, ''], [512, '256@2x'], [512, ''], [1024, '512@2x']];
  for (const [size, name] of sizes) {
    const [points, scale = ''] = (name || `${size}`).split('@');
    const file = `icon_${points}x${points}${scale ? `@${scale}` : ''}.png`;
    copy(path.join(root, 'build', 'icons', `${size}x${size}.png`), path.join(icons, file));
  }
  execFileSync('iconutil', ['-c', 'icns', icons, '-o', path.join(resources, 'GitTree.icns')]);
  fs.rmSync(icons, { recursive: true });
}

const [target, output] = process.argv.slice(2);
if (!target || !output) throw new Error('Usage: node packaging/stage.mjs <rust-target> <output-folder>');
const folder = path.resolve(output);
fs.rmSync(folder, { recursive: true, force: true });
fs.mkdirSync(folder, { recursive: true });
const windows = target.includes('windows');
const file = windows ? 'gittree.exe' : 'gittree';
// Cargo uses the shorter path when it builds without `--target`.
const program = [path.join('target', target), 'target']
  .map(place => path.join(root, place, 'release', file))
  .find(place => fs.existsSync(place));
if (!program) throw new Error(`Build it first: cargo build --release --target ${target}`);
if (windows) stageWindows(program, folder, target);
else if (target.includes('apple')) stageMac(program, folder, target);
else stageLinux(program, folder, target);
process.stdout.write(`Prepared ${folder}\n`);
