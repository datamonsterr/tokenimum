#!/usr/bin/env node
'use strict';
// Unit tests for the Antigravity (agy) adaptation of the benchmark harness.
// Run: node --test bench/agents/tests/

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const B = path.join(__dirname, '..');
const L = require(path.join(B, 'lib.js'));
const A = require(path.join(B, 'agy.js'));
const FX = path.join(B, 'tests-fixture', 'agy');
const read = (f) => fs.readFileSync(path.join(FX, f), 'utf8');
const ARMS_CFG = JSON.parse(fs.readFileSync(path.join(B, 'arms.json'), 'utf8'));

// ── usage parsing (captured `agy -p --output-format json` output) ────────────
test('parseAgyOutput reads the captured json result', () => {
  const p = A.parseAgyOutput(read('sample-output.json'));
  assert.equal(p.status, 'SUCCESS');
  assert.equal(p.is_error, false);
  assert.equal(p.num_turns, 1);
  assert.equal(p.conversation_id, '2d8fe61a-5ff9-4e0a-9483-2dabe5fd3d4d');
  assert.deepEqual(p.usage, { input: 13279, output: 226, thinking: 123, cache_read: 8652, total: 13505 });
});

test('parseAgyOutput tolerates noise lines and flags failures', () => {
  const noisy = 'warn: something\n' + read('sample-output.json') + '\n';
  assert.equal(A.parseAgyOutput(noisy).usage.output, 226);
  const bad = A.parseAgyOutput('{"status":"ERROR","response":"x","usage":{}}');
  assert.equal(bad.is_error, true);
  const none = A.parseAgyOutput('not json at all');
  assert.equal(none.is_error, true);
  assert.equal(none.usage, null);
});

test('agyUsage normalizes to the codex-shaped usage record', () => {
  const u = A.agyUsage(A.parseAgyOutput(read('sample-output.json')));
  // input_tokens includes cache reads so cached <= input like codex; total counts input+cache+output
  assert.deepEqual(u, { input_tokens: 21931, cached_input_tokens: 8652, output_tokens: 226, thinking_tokens: 123, total_tokens: 22157 });
  assert.deepEqual(A.agyUsage(null), { input_tokens: 0, cached_input_tokens: 0, output_tokens: 0, thinking_tokens: 0, total_tokens: 0 });
});

test('usageFromTranscript sums PLANNER_RESPONSE records as the fallback', () => {
  const u = A.usageFromTranscript(read('sample-transcript.jsonl'));
  assert.equal(u.output_tokens, 172 + 54);
  assert.equal(u.cached_input_tokens, 8652);
  assert.equal(u.input_tokens, 10701 + 2578 + 8652);
  assert.equal(u.total_tokens, u.input_tokens + u.output_tokens);
});

test('transcript segments feed the shared leak scan', () => {
  const segs = L.transcriptSegments(read('sample-transcript.jsonl'));
  const cmds = segs.filter((s) => s.kind === 'input').map((s) => s.command);
  assert.deepEqual(cmds, ['echo hi > a.txt && cat a.txt', 'curl -sS https://example.com']);
  assert.ok(segs.some((s) => s.kind === 'output' && /Example Domain/.test(s.text)));
  const task = { repo_url: 'https://example.com', leak_patterns: [] };
  const leak = L.scanLeaks(read('sample-transcript.jsonl'), task, {});
  assert.equal(leak.invalid, true, 'curl of the task repo url is a leak');
  const leakGit = L.scanLeaks(JSON.stringify({ type: 'PLANNER_RESPONSE', tool_calls: [{ name: 'run_command', args: { CommandLine: 'git fetch origin' } }] }), { repo_url: 'https://x.invalid/a/b' }, {});
  assert.equal(leakGit.invalid, true);
  const clean = L.scanLeaks(JSON.stringify({ type: 'PLANNER_RESPONSE', tool_calls: [{ name: 'run_command', args: { CommandLine: 'npm test' } }] }), { repo_url: 'https://x.invalid/a/b' }, {});
  assert.equal(clean.invalid, false);
});

test('web-style agy tools are scanned as WebFetch', () => {
  const rec = JSON.stringify({ type: 'PLANNER_RESPONSE', tool_calls: [{ name: 'read_url_content', args: { Url: 'https://github.com/tj/commander.js/pull/2637' } }] });
  const leak = L.scanLeaks(rec, { repo_url: 'https://github.com/tj/commander.js', leak_patterns: [] }, {});
  assert.equal(leak.invalid, true);
});

// ── headroom, quota guard ────────────────────────────────────────────────────
test('parseHeadroom parses so account list strings', () => {
  assert.deepEqual(A.parseHeadroom('ok 5h 99% wk 69%'), { state: 'ok', five_h_pct: 99, weekly_pct: 69 });
  assert.deepEqual(A.parseHeadroom('cooldown until 2026-12-05T18:00:01+00:00'), { state: 'cooldown', five_h_pct: null, weekly_pct: null });
  assert.equal(A.parseHeadroom('').state, 'unknown');
  assert.equal(A.parseHeadroom(undefined).state, 'unknown');
});

test('accountSnapshot picks the named accounts from so account list --json', () => {
  const snap = A.accountSnapshot(JSON.parse(read('sample-so-accounts.json')), ['agy-1', 'agy-2']);
  assert.deepEqual(Object.keys(snap), ['agy-1', 'agy-2']);
  assert.equal(snap['agy-1'].state, 'ok');
  assert.equal(typeof snap['agy-1'].weekly_pct, 'number');
  assert.equal(snap['agy-2'].active_runs, 1);
  const missing = A.accountSnapshot([], ['agy-9']);
  assert.equal(missing['agy-9'].state, 'missing');
});

test('quotaGuard stops below 20% weekly headroom or when not ok', () => {
  const snap = {
    a: { state: 'ok', five_h_pct: 100, weekly_pct: 66 },
    b: { state: 'ok', five_h_pct: 100, weekly_pct: 20 },
    c: { state: 'ok', five_h_pct: 100, weekly_pct: 19 },
    d: { state: 'cooldown', five_h_pct: null, weekly_pct: null },
    e: { state: 'ok', five_h_pct: 100, weekly_pct: null },
    f: { state: 'missing', five_h_pct: null, weekly_pct: null },
  };
  assert.deepEqual(A.quotaGuard(snap, ['a', 'b']), { ok: true, reasons: [] });
  const c = A.quotaGuard(snap, ['a', 'c']);
  assert.equal(c.ok, false);
  assert.match(c.reasons[0], /c: weekly headroom 19% < 20%/);
  assert.match(A.quotaGuard(snap, ['d']).reasons[0], /d: state cooldown/);
  assert.equal(A.quotaGuard(snap, ['e']).ok, false, 'unknown weekly headroom must stop the run');
  assert.equal(A.quotaGuard(snap, ['f']).ok, false);
  assert.equal(A.quotaGuard(snap, ['c'], { minWeeklyPct: 10 }).ok, true, 'threshold is configurable');
  assert.equal(A.quotaGuard(snap, ['a', 'z']).ok, false, 'an account absent from the snapshot stops the run');
});

test('quotaDelta reports percentage points used per account', () => {
  const before = { a: { state: 'ok', five_h_pct: 100, weekly_pct: 66 }, b: { state: 'ok', five_h_pct: 99, weekly_pct: 69 } };
  const after = { a: { state: 'ok', five_h_pct: 97, weekly_pct: 65 }, b: { state: 'ok', five_h_pct: 99, weekly_pct: null } };
  assert.deepEqual(A.quotaDelta(before, after), {
    a: { weekly_used_pct: 1, five_h_used_pct: 3 },
    b: { weekly_used_pct: null, five_h_used_pct: 0 },
  });
});

// ── account alternation, arms, batches ───────────────────────────────────────
test('arm set for agy is off, context_budget, all; keepalive and routing are N/A', () => {
  assert.deepEqual(L.armsForAgent('agy', ARMS_CFG), ['off', 'context_budget', 'all']);
  assert.deepEqual(L.armFeatures('all', 'agy', ARMS_CFG), { cache_keepalive: false, context_budget: true, model_routing: false });
  assert.deepEqual(L.armFeatures('off', 'agy', ARMS_CFG), { cache_keepalive: false, context_budget: false, model_routing: false });
  const na = L.naArmsForAgent('agy', ARMS_CFG);
  assert.equal(na.cache_keepalive, 'N/A (subscription login, ADR 0054)');
  assert.equal(na.model_routing, 'N/A (subscription login, ADR 0054)');
  assert.throws(() => L.armFeatures('cache_keepalive', 'agy', ARMS_CFG), /not enabled for agy/);
});

test('four-account alternation is balanced per arm, per task and overall', () => {
  const accounts = ['agy-1', 'agy-2', 'agy-3', 'agy-4'].map((name) => ({ name, home: '/h/' + name }));
  const tasks = ['t1', 't2', 't3', 't4', 't5', 't6', 't7', 't8'].map((id) => ({ id }));
  const arms = L.armsForAgent('agy', ARMS_CFG);
  const m = L.buildMatrix({ arms, tasks, runs: 3, accounts, agent: 'agy', armsConfig: ARMS_CFG });
  assert.equal(m.length, 72);
  const count = (pred) => { const c = {}; for (const x of m.filter(pred)) c[x.account.name] = (c[x.account.name] || 0) + 1; return c; };
  assert.deepEqual(count(() => true), { 'agy-1': 18, 'agy-2': 18, 'agy-3': 18, 'agy-4': 18 });
  for (const arm of arms) assert.deepEqual(count((x) => x.arm === arm), { 'agy-1': 6, 'agy-2': 6, 'agy-3': 6, 'agy-4': 6 });
  // runs of one (arm, task) never share an account
  for (const arm of arms) for (const t of tasks) {
    const names = m.filter((x) => x.arm === arm && x.task.id === t.id).map((x) => x.account.name);
    assert.equal(new Set(names).size, names.length);
  }
  assert.doesNotThrow(() => L.selectAccounts(accounts));
});

test('nextBatch takes at most one cell per account, in matrix order', () => {
  const mk = (account, id) => ({ account: { name: account }, id });
  const todo = [mk('a', 1), mk('a', 2), mk('b', 3), mk('c', 4), mk('b', 5), mk('d', 6), mk('e', 7)];
  const batch = A.nextBatch(todo, 4);
  assert.deepEqual(batch.map((c) => c.id), [1, 3, 4, 6]);
  assert.deepEqual(A.nextBatch(todo, 2).map((c) => c.id), [1, 3]);
  assert.deepEqual(A.nextBatch([], 4), []);
});

// ── accounts config and invocation ───────────────────────────────────────────
test('parseAccountToml extracts home and binary', () => {
  const t = 'name = "agy-1"\nharness = "agy"\nhome = "/home/agent/.agy-1"\nbinary = "/home/agent/.local/bin/agy-warp"\ncap = 1\npools = ["gemini"]\n';
  assert.deepEqual(A.parseAccountToml(t), { name: 'agy-1', harness: 'agy', home: '/home/agent/.agy-1', binary: '/home/agent/.local/bin/agy-warp' });
});

test('agy invocation and auth file list', () => {
  assert.deepEqual(A.agyArgs({ prompt: 'fix it', model: 'gemini-4-hydrogen-high', timeoutMin: 30 }), [
    '-p', 'fix it', '--output-format', 'json', '--dangerously-skip-permissions', '--model', 'gemini-4-hydrogen-high', '--print-timeout', '30m',
  ]);
  assert.deepEqual(A.AGY_AUTH_FILES, [
    '.gemini/antigravity-cli/antigravity-oauth-token',
    '.gemini/antigravity-cli/installation_id',
    '.config/antigravity/credential-user-scope',
  ]);
  assert.deepEqual(A.AGY_SECRET_FILES, ['.gemini/antigravity-cli/antigravity-oauth-token']);
});

test('agy transcripts are located under brain/*/.system_generated/logs', () => {
  assert.equal(A.transcriptRel('abc'), '.gemini/antigravity-cli/brain/abc/.system_generated/logs/transcript_full.jsonl');
});

// ── wall-time estimate ───────────────────────────────────────────────────────
test('estimateWall simulates rounds where each round lasts as long as its slowest cell', () => {
  const accounts = ['a', 'b'].map((name) => ({ name }));
  const tasks = [{ id: 's', session_kind: 'short' }, { id: 'l', session_kind: 'long_1h', idle_wait_s: 3700 }];
  const w = A.estimateWall({ tasks, arms: ['off'], runs: 2, accounts, parallel: 2, agent: 'agy', armsConfig: ARMS_CFG, minutes: { short: 10, long_5m: 20, long_1h: 70 } });
  // matrix: s/r1->a, s/r2->b, l/r1->b, l/r2->a  => round1 {s1,s2}=10, round2 {l1,l2}=70
  assert.equal(w.cells, 4);
  assert.equal(w.rounds, 2);
  assert.equal(w.wall_min, 80);
  assert.equal(w.serial_min, 160);
});

// ── hook shim (agy payloads carry hookEventName; tkm-hook 0.1.3 reads hook_event_name) ──
test('hook shim copies hookEventName to hook_event_name and keeps everything else', () => {
  const { addEventName } = require(path.join(B, 'agy-hook-shim.js'));
  const out = JSON.parse(addEventName(JSON.stringify({ hookEventName: 'PreInvocation', conversationId: 'c', invocationNum: 0 })));
  assert.equal(out.hook_event_name, 'PreInvocation');
  assert.equal(out.conversationId, 'c');
  assert.equal(addEventName('not json'), 'not json');
  const keep = JSON.parse(addEventName(JSON.stringify({ hookEventName: 'Stop', hook_event_name: 'Custom' })));
  assert.equal(keep.hook_event_name, 'Custom');
});

test('rewriteHooks points every tokenimum hook command at the shim and the release tkm-hook', () => {
  const cfg = { tokenimum: { Stop: [{ type: 'command', command: 'tkm-hook --host agy --event turn_end', timeout: 1 }] }, other: { Stop: [{ command: 'keep-me' }] } };
  const out = A.rewriteHooks(cfg, { node: '/n/node', shim: '/s/agy-hook-shim.js', tkmHook: '/b/tkm-hook' });
  assert.equal(out.tokenimum.Stop[0].command, '/n/node /s/agy-hook-shim.js /b/tkm-hook --host agy --event turn_end');
  assert.equal(out.tokenimum.Stop[0].timeout, 1);
  assert.equal(out.other.Stop[0].command, 'keep-me');
});
