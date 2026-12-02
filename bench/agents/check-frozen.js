#!/usr/bin/env node
'use strict';
// Content-based freeze verification (squash-merge safe, needs no git).
// FROZEN holds a JSON manifest with:
//   - sha256: sha256 over the sorted (path, sha256) list of PATHS
//   - frozen_at: ISO date string
//   - files: { "<relPath>": "<sha256>", ... }
// Usage:
//   node bench/agents/check-frozen.js          exit 0 = frozen, 1 = not
//   node bench/agents/check-frozen.js --write  compute and write bench/agents/FROZEN
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const HERE = __dirname;
const PATHS = [
  'bench/agents/tasks',
  'bench/agents/run.js',
  'bench/agents/prepare.js',
  'bench/agents/lib.js',
  'bench/agents/agy.js',
  'bench/agents/agy-hook-shim.js',
  'bench/agents/arms.json',
  'bench/agents/policy.js',
  'bench/agents/tasks.sha256',
];

function sha256Bytes(buf) {
  return crypto.createHash('sha256').update(buf).digest('hex');
}

function walkFiles(root, relPath, out) {
  const full = path.join(root, relPath);
  if (!fs.existsSync(full)) return;
  const st = fs.statSync(full);
  if (st.isDirectory()) {
    for (const entry of fs.readdirSync(full).sort()) {
      walkFiles(root, path.posix.join(relPath, entry), out);
    }
  } else if (st.isFile()) {
    out.push(relPath);
  }
}

function computeManifest(root = path.join(HERE, '..', '..')) {
  const rels = [];
  for (const p of PATHS) walkFiles(root, p, rels);
  rels.sort();
  const files = {};
  const lines = [];
  for (const rel of rels) {
    const h = sha256Bytes(fs.readFileSync(path.join(root, rel)));
    files[rel] = h;
    lines.push(`${h}  ${rel}\n`);
  }
  const sha256 = sha256Bytes(Buffer.from(lines.join(''), 'utf8'));
  return { sha256, files };
}

function writeFrozen(root = path.join(HERE, '..', '..'), frozenAt = new Date().toISOString().slice(0, 10), frozenFile = path.join(root, 'bench/agents/FROZEN')) {
  const { sha256, files } = computeManifest(root);
  const payload = { sha256, frozen_at: frozenAt, files };
  fs.writeFileSync(frozenFile, JSON.stringify(payload, null, 2) + '\n');
  return payload;
}

function checkFrozen(root = path.join(HERE, '..', '..'), frozenFile = path.join(root, 'bench/agents/FROZEN')) {
  let parsed;
  try {
    parsed = JSON.parse(fs.readFileSync(frozenFile, 'utf8'));
  } catch (e) {
    return {
      ok: false,
      changed: [],
      added: [],
      removed: [],
      reason: fs.existsSync(frozenFile)
        ? `${path.relative(root, frozenFile)} is not valid JSON: ${e.message}`
        : `${path.relative(root, frozenFile)} missing: nothing has been frozen`,
    };
  }
  if (!parsed || !/^[0-9a-f]{64}$/i.test(String(parsed.sha256 || '')) || !parsed.frozen_at) {
    return {
      ok: false,
      changed: [],
      added: [],
      removed: [],
      reason: `${path.relative(root, frozenFile)} lacks valid sha256 or frozen_at`,
    };
  }

  const current = computeManifest(root);
  if (current.sha256 === parsed.sha256) {
    return { ok: true, sha256: parsed.sha256, frozen_at: parsed.frozen_at, changed: [], added: [], removed: [] };
  }

  const expected = parsed.files || {};
  const changed = [];
  const added = [];
  const removed = [];
  for (const f of Object.keys(current.files)) {
    if (!(f in expected)) added.push(f);
    else if (current.files[f] !== expected[f]) changed.push(f);
  }
  for (const f of Object.keys(expected)) {
    if (!(f in current.files)) removed.push(f);
  }
  const parts = [`frozen manifest mismatch (expected ${parsed.sha256.slice(0, 12)}, got ${current.sha256.slice(0, 12)})`];
  if (changed.length) parts.push(`changed: ${changed.join(', ')}`);
  if (added.length) parts.push(`added: ${added.join(', ')}`);
  if (removed.length) parts.push(`removed: ${removed.join(', ')}`);
  return { ok: false, sha256: current.sha256, changed, added, removed, reason: parts.join('\n') };
}

module.exports = { checkFrozen, writeFrozen, computeManifest, PATHS };

if (require.main === module) {
  if (process.argv.includes('--write')) {
    const res = writeFrozen();
    console.log(`wrote FROZEN sha256=${res.sha256} frozen_at=${res.frozen_at} (${Object.keys(res.files).length} files)`);
    process.exit(0);
  }
  const r = checkFrozen();
  if (r.ok) console.log(`frozen at ${r.sha256.slice(0, 12)} (${r.frozen_at})`);
  else console.error(`NOT FROZEN: ${r.reason}`);
  process.exit(r.ok ? 0 : 1);
}
