// Starts an installed GitTree on a CI machine and photographs its window:
//   node packaging/try-program.mjs <program> <picture.png>
import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { setTimeout as wait } from 'node:timers/promises';

// It writes in the real folder of the user, so never on somebody's computer.
if (process.env.CI !== 'true') throw new Error('Only for CI machines');

const DATA = {
  win32: () => path.join(process.env.APPDATA, 'gittree'),
  darwin: () => path.join(os.homedir(), 'Library', 'Application Support', 'gittree'),
  linux: () => path.join(os.homedir(), '.config', 'gittree')
};
const CAPTURE = {
  win32: file => execFileSync('powershell', ['-NoProfile', '-Command', `
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $image = New-Object System.Drawing.Bitmap $area.Width, $area.Height
    [System.Drawing.Graphics]::FromImage($image).CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $image.Save('${file}')`]),
  darwin: file => execFileSync('screencapture', ['-x', file]),
  linux: file => execFileSync('import', ['-window', 'root', file])
};

const [program, output] = process.argv.slice(2);
const picture = path.resolve(output);
const data = DATA[process.platform]();
fs.mkdirSync(data, { recursive: true });
fs.mkdirSync(path.dirname(picture), { recursive: true });
const repository = { path: process.cwd(), name: 'gittree', addedAt: new Date().toISOString() };
fs.writeFileSync(path.join(data, 'repos.json'), JSON.stringify({ repos: [repository], activeRepoIndex: 0 }));

const child = spawn(program, [], { stdio: ['ignore', 'inherit', 'inherit'] });
let failure = null;
child.on('error', error => { failure = error.message; });
child.on('exit', (code, signal) => { failure = `it ended with ${signal || code}`; });
await wait(15_000);
CAPTURE[process.platform](picture);
// An empty screen of 1440 × 900 takes 300 bytes.
if (fs.statSync(picture).size < 10_000) failure ??= 'nothing is on the screen';
const logs = path.join(data, 'logs');
for (const name of fs.existsSync(logs) ? fs.readdirSync(logs) : []) {
  const log = fs.readFileSync(path.join(logs, name), 'utf8');
  process.stdout.write(`--- ${name}\n${log}\n`);
  if (/failed to load font.*"DM Sans"/.test(log)) failure ??= 'its font is missing';
}
if (failure) throw new Error(`GitTree did not start: ${failure}`);
child.removeAllListeners('exit');
child.kill();
process.stdout.write('GitTree started and stayed open.\n');
