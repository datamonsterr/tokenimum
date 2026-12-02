#!/usr/bin/env node
'use strict';
// agy 1.5.21 hook payloads name the event `hookEventName`; tkm-hook 0.1.3 only reads `hook_event_name`
// (or --host-event), so agy events are dropped ("native event is missing"). This shim, installed in the
// cell's hooks.json only, adds `hook_event_name` from `hookEventName` and execs the real tkm-hook.
// Usage: node agy-hook-shim.js <tkm-hook> [tkm-hook args...]   (payload on stdin, reply on stdout)
const { spawnSync } = require('child_process');

function addEventName(raw) {
  let d;
  try { d = JSON.parse(raw); } catch (_) { return raw; }
  if (d && typeof d === 'object' && !d.hook_event_name && typeof d.hookEventName === 'string') d.hook_event_name = d.hookEventName;
  return JSON.stringify(d);
}

if (require.main === module) {
  const [bin, ...args] = process.argv.slice(2);
  let raw = '';
  process.stdin.setEncoding('utf8');
  process.stdin.on('data', (c) => { raw += c; });
  process.stdin.on('end', () => {
    const r = spawnSync(bin, args, { input: addEventName(raw), encoding: 'utf8', env: process.env });
    if (r.stdout) process.stdout.write(r.stdout);
    if (r.stderr) process.stderr.write(r.stderr);
    process.exit(r.status == null ? 0 : r.status);
  });
}
module.exports = { addEventName };
