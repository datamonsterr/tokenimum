#!/usr/bin/env node
'use strict';
// Stand-in for `so account list --json`. Reads $FAKE_SO_STATE (a JSON list) and prints it;
// when unset, prints four healthy agy accounts (and writes nothing).
const fs = require('fs');
const st = process.env.FAKE_SO_STATE;
const def = [
  ...['agy-d1', 'agy-d2', 'agy-d3', 'agy-d4'].map((name) => ({ name, harness: 'agy', signed_in: 'yes', enabled: true, cap: 1, active_runs: 0, headroom: { gemini: 'ok 5h 100% wk 80%' } })),
  ...['dry-acct-a', 'dry-acct-b', 'codex-d1', 'codex-d2', 'codex-d3', 'codex-d4'].map((name) => ({ name, harness: 'codex', signed_in: 'yes', enabled: true, cap: 1, active_runs: 0, headroom: { default: 'ok 5h 100% wk 87%' } })),
];
if (process.argv.slice(2).join(' ') !== 'account list --json') { console.error('fake-so: only "account list --json"'); process.exit(2); }
const body = st && fs.existsSync(st) ? fs.readFileSync(st, 'utf8').trim() : '';
console.log(body || JSON.stringify(def));
