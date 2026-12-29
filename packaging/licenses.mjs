// Collects the licences of every crate that ends up in the program.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

function linkedPackages(metadata) {
  const nodes = new Map(metadata.resolve.nodes.map(node => [node.id, node]));
  const found = new Set();
  const waiting = metadata.packages.filter(it => it.name === 'gittree-app').map(it => it.id);
  while (waiting.length) {
    const id = waiting.pop();
    if (found.has(id)) continue;
    found.add(id);
    for (const dependency of nodes.get(id).deps) {
      // Tools used only while building or testing are not distributed.
      if (dependency.dep_kinds.some(kind => kind.kind === null)) waiting.push(dependency.pkg);
    }
  }
  return metadata.packages.filter(it => found.has(it.id) && it.source);
}

export function collectLicenses(root, target) {
  const metadata = JSON.parse(execFileSync(
    'cargo',
    ['metadata', '--format-version', '1', '--locked', '--filter-platform', target],
    { cwd: root, encoding: 'utf8', maxBuffer: 256 * 1024 * 1024 }
  ));
  // Many crates share the same text: it is written once.
  const texts = new Map();
  for (const it of linkedPackages(metadata)) {
    const folder = path.dirname(it.manifest_path);
    const files = fs.readdirSync(folder)
      .filter(name => /^(?:licen[cs]e|copying|copyright|notice|unlicense)/i.test(name))
      .filter(name => fs.statSync(path.join(folder, name)).isFile());
    const label = `${it.name} ${it.version} (${it.license || 'see below'})`;
    const contents = files.map(name => fs.readFileSync(path.join(folder, name), 'utf8').trim());
    const text = contents.join('\n\n') || `Licence: ${it.license}. ${it.repository || ''}`.trim();
    texts.set(text, [...(texts.get(text) || []), label]);
  }
  const parts = [...texts].map(([text, names]) => `${names.sort().join('\n')}\n\n${text}`);
  const asset = file => fs.readFileSync(path.join(root, 'crates', 'gittree-app', 'assets', file), 'utf8').trim();
  parts.push(`DM Sans\n\n${asset('fonts/OFL.txt')}`, `Phosphor Icons\n\n${asset('icons/LICENSE')}`);
  return `GitTree includes the work of these projects.\n\n${'='.repeat(78)}\n\n`
    + `${parts.sort().join(`\n\n${'='.repeat(78)}\n\n`)}\n`;
}
