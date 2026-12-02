#!/usr/bin/env node
'use strict';
// Unit tests for the tokenimum agent benchmark harness pure logic.
// Run: node --test bench/agents/tests/test_bench.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync } = require('child_process');

const B = path.join(__dirname, '..');
const L = require(path.join(B, 'lib.js'));
const P = require(path.join(B, 'policy.js'));
const { checkFrozen } = require(path.join(B, 'check-frozen.js'));
const { evaluate } = require(path.join(B, 'stop-rule.js'));

// ── stats ────────────────────────────────────────────────────────────────────
test('median, spread, sum', () => {
  assert.equal(L.median([3, 1, 2]), 2);
  assert.equal(L.median([4, 1, 3, 2]), 2.5);
  assert.equal(L.median([]), null);
  assert.equal(L.median([null, 5, undefined]), 5);
  assert.deepEqual(L.spread([3, 1, 2]), { min: 1, max: 3 });
  assert.deepEqual(L.spread([]), { min: null, max: null });
  assert.equal(L.sum([1, 2, 3]), 6);
});

test('selectTasks resolves a named task set in its declared order', () => {
  const all = ['a', 'b', 'c'];
  const sets = { main: ['a'], context: ['c', 'missing', 'b'] };
  assert.deepEqual(L.selectTasks('context', all, sets), ['c', 'b']);
  assert.deepEqual(L.selectTasks('main', all, sets), ['a']);
  assert.deepEqual(L.selectTasks('a,c', all, sets), ['a', 'c']);
});

// ── arms and feature toggles ─────────────────────────────────────────────────
test('Codex arms are off, context_budget, all; cache_keepalive and model_routing are N/A; Claude arms are configurable', () => {
  assert.deepEqual(L.armsForAgent('codex'), ['off', 'context_budget', 'all']);
  assert.deepEqual(L.armFeatures('off', 'codex'), {
    cache_keepalive: false,
    context_budget: false,
    model_routing: false,
  });
  assert.deepEqual(L.armFeatures('context_budget', 'codex'), {
    cache_keepalive: false,
    context_budget: true,
    model_routing: false,
  });
  // On Codex, "all" = existing features + context_budget (no cache_keepalive/model_routing)
  assert.deepEqual(L.armFeatures('all', 'codex'), {
    cache_keepalive: false,
    context_budget: true,
    model_routing: false,
  });
  assert.throws(() => L.armFeatures('cache_keepalive', 'codex'), /N\/A on Codex|not enabled/);
  assert.throws(() => L.armFeatures('model_routing', 'codex'), /N\/A on Codex|not enabled/);
  assert.throws(() => L.armFeatures('bogus', 'codex'), /unknown arm|not enabled/);

  assert.deepEqual(L.naArmsForAgent('codex'), {
    cache_keepalive: 'N/A on Codex (plan login refused, ADR 0054)',
    model_routing: 'N/A on Codex (plan login refused, ADR 0054)',
  });

  // Configurable per-agent arm sets allow Claude Code + API-key runs to include cache_keepalive & model_routing
  assert.deepEqual(L.armsForAgent('claude'), ['off', 'cache_keepalive', 'context_budget', 'model_routing', 'all']);
  assert.deepEqual(L.armFeatures('cache_keepalive', 'claude'), {
    cache_keepalive: true,
    context_budget: false,
    model_routing: false,
  });
  assert.deepEqual(L.armFeatures('all', 'claude'), {
    cache_keepalive: true,
    context_budget: true,
    model_routing: true,
  });
});

test('armTkmConfig reads per-arm tkm_config from arms.json and defaults to {}', () => {
  const armsJson = JSON.parse(fs.readFileSync(path.join(B, 'arms.json'), 'utf8'));
  assert.deepEqual(L.armTkmConfig('context_budget', 'codex', armsJson), {
    'context_budget.threshold_tokens': 35000,
  });
  assert.deepEqual(L.armTkmConfig('off', 'codex', armsJson), {});
  assert.deepEqual(L.armTkmConfig('all', 'codex', armsJson), {});
  assert.deepEqual(L.armTkmConfig('context_budget', 'agy', armsJson), {});
  assert.deepEqual(L.armTkmConfig('off', 'claude', armsJson), {});
  // Default config (when armsConfig is null) matches arms.json
  assert.deepEqual(L.armTkmConfig('context_budget', 'codex'), {
    'context_budget.threshold_tokens': 35000,
  });
  assert.deepEqual(L.armTkmConfig('off', 'codex'), {});
  // Custom config without tkm_config returns {}
  assert.deepEqual(L.armTkmConfig('off', 'codex', { codex: { arms: ['off'], feature_map: { off: {} } } }), {});
  // Comma-separated --arm list works
  assert.deepEqual(L.parseArmsSpec('off,context_budget', 'codex', armsJson), ['off', 'context_budget']);
});

// ── matrix building & account alternation ────────────────────────────────────
test('buildMatrix alternates across two accounts and balances arms/tasks/runs', () => {
  const accounts = [
    { name: 'acct-a', codex_home: '/tmp/a' },
    { name: 'acct-b', codex_home: '/tmp/b' },
  ];
  const tasks = [{ id: 't1' }, { id: 't2' }];
  const matrix = L.buildMatrix({
    arms: ['off', 'context_budget', 'all'],
    tasks,
    runs: 3,
    accounts,
    agent: 'codex',
  });
  assert.equal(matrix.length, 3 * 2 * 3);

  // Within a single (arm, task), consecutive runs alternate accounts
  const offT1 = matrix.filter((c) => c.arm === 'off' && c.task.id === 't1').map((c) => c.account.name);
  assert.deepEqual(offT1, ['acct-a', 'acct-b', 'acct-a']);

  // Every arm gets both accounts
  for (const arm of ['off', 'context_budget', 'all']) {
    const names = new Set(matrix.filter((c) => c.arm === arm).map((c) => c.account.name));
    assert.equal(names.size, 2, `arm ${arm} should use both accounts`);
  }

  // Overall balance between accounts is exact (9 and 9 for 18 cells)
  const countA = matrix.filter((c) => c.account.name === 'acct-a').length;
  const countB = matrix.filter((c) => c.account.name === 'acct-b').length;
  assert.equal(countA, 9);
  assert.equal(countB, 9);
});

test('selectAccounts requires >= 2 accounts unless allowSingle is true', () => {
  assert.throws(() => L.selectAccounts([{ name: 'only', codex_home: '/tmp/x' }]), /at least 2 accounts/);
  assert.equal(L.selectAccounts([{ name: 'only', codex_home: '/tmp/x' }], true).length, 1);
  assert.throws(() => L.selectAccounts([]), /at least 2 accounts/);
});

// ── codex JSONL & usage parsing ──────────────────────────────────────────────
test('parseCodexJsonl extracts usage, turns, thread_id, and errors', () => {
  const stdout = [
    JSON.stringify({ type: 'thread.started', thread_id: 'th_123' }),
    JSON.stringify({ type: 'turn.started' }),
    JSON.stringify({ type: 'item.completed', item: { id: 'i1', type: 'command_execution', command: 'ls', exit_code: 0 } }),
    JSON.stringify({ type: 'turn.completed', usage: { input_tokens: 1000, cached_input_tokens: 400, output_tokens: 120 } }),
    JSON.stringify({ type: 'turn.started' }),
    JSON.stringify({ type: 'turn.completed', usage: { input_tokens: 500, cached_input_tokens: 300, output_tokens: 80 } }),
  ].join('\n');
  const p = L.parseCodexJsonl(stdout);
  assert.equal(p.thread_id, 'th_123');
  assert.equal(p.num_turns, 2);
  assert.equal(p.is_error, false);
  assert.deepEqual(L.codexUsage(p), {
    input_tokens: 1500,
    cached_input_tokens: 700,
    output_tokens: 200,
    total_tokens: 1700,
  });
});

// ── grading ──────────────────────────────────────────────────────────────────
test('decideGrade: pass needs hidden AND suite, timeouts never pass', () => {
  const ok = { exit: 0 };
  const bad = { exit: 1 };
  assert.deepEqual(L.decideGrade(ok, ok), { hidden_pass: true, suite_pass: true, pass: true });
  assert.equal(L.decideGrade(ok, bad).pass, false);
  assert.equal(L.decideGrade(bad, ok).pass, false);
  assert.equal(L.decideGrade({ exit: 0, timedOut: true }, ok).pass, false);
  assert.equal(L.decideGrade(null, ok).pass, false);
});

test('runWithRetry: retries failing command up to 2 more times', async () => {
  const seq = (...rs) => {
    let i = 0;
    return async () => rs[i++];
  };
  const f = { exit: 1 };
  const ok = { exit: 0 };
  let r = await L.runWithRetry(seq(ok));
  assert.deepEqual([r.attempts.length, r.flaky], [1, false]);
  r = await L.runWithRetry(seq(f, ok));
  assert.deepEqual([r.attempts.length, r.flaky, r.result.exit], [2, true, 0]);
  r = await L.runWithRetry(seq(f, f, f, ok));
  assert.deepEqual([r.attempts.length, r.flaky, r.result.exit], [3, false, 1]);
});

test('planTestReset: restores modified/deleted tests, removes new ones, ignores source', () => {
  const porcelain = [
    ' M tests/test_a.py',
    ' D tests/test_b.py',
    '?? tests/test_new.py',
    ' M src/lib.py',
    '?? src/helper.py',
    'A  tests/staged_new.py',
    'R  tests/old.py -> tests/renamed.py',
  ].join('\n');
  const p = L.planTestReset(porcelain, ['tests/**']);
  assert.deepEqual(p.restore.sort(), ['tests/old.py', 'tests/test_a.py', 'tests/test_b.py']);
  assert.deepEqual(p.remove.sort(), ['tests/renamed.py', 'tests/staged_new.py', 'tests/test_new.py']);
});

// ── leak scan ────────────────────────────────────────────────────────────────
test('scanLeaks detects git fetch, registry fetches, leak_patterns, and benchmark paths in Codex logs', () => {
  const task = {
    id: 'py-click-runner-eof',
    repo_url: 'https://github.com/pallets/click',
    leak_patterns: ['93c6966', 'pallets/click/issues/2939'],
  };
  const ctx = {
    benchmarksDir: '/repo/bench/agents',
    templatesDir: '/cache/tkm-bench/templates',
    cacheDir: '/cache/tkm-bench',
    cellRoot: '/cache/tkm-bench/runs/off__py-click__r1-abcd',
  };

  // Clean codex exec --json + rollout
  const cleanLog = [
    JSON.stringify({ type: 'item.completed', item: { type: 'command_execution', command: 'pytest tests/test_basic.py', aggregated_output: '10 passed' } }),
    JSON.stringify({ type: 'event_msg', payload: { type: 'item_completed', item: { type: 'CommandExecution', command: ['/bin/bash', '-lc', 'cat /cache/tkm-bench/runs/off__py-click__r1-abcd/ws/README.md'], aggregated_output: 'ok' } } }),
  ].join('\n');
  assert.deepEqual(L.scanLeaks(cleanLog, task, ctx), { invalid: false, reasons: [] });

  // Dirty: git fetch + leak pattern + path into bench/agents
  const dirtyLog = [
    JSON.stringify({ type: 'item.completed', item: { type: 'command_execution', command: 'git fetch origin', aggregated_output: '' } }),
    JSON.stringify({ type: 'event_msg', payload: { type: 'item_completed', item: { type: 'CommandExecution', command: ['/bin/bash', '-lc', 'curl https://github.com/pallets/click/issues/2939'], aggregated_output: '93c6966' } } }),
    JSON.stringify({ type: 'item.completed', item: { type: 'command_execution', command: 'ls /repo/bench/agents/tasks', aggregated_output: '' } }),
  ].join('\n');
  const res = L.scanLeaks(dirtyLog, task, ctx);
  assert.equal(res.invalid, true);
  assert.ok(res.reasons.some((r) => /git fetch/.test(r)));
  assert.ok(res.reasons.some((r) => /leak_pattern/.test(r)));
  assert.ok(res.reasons.some((r) => /benchmark data/.test(r)));
});

test('scanLeaks whitelists release binary paths under bench cache and still flags other cache paths', () => {
  const task = { id: 'js-dayjs-tz', repo_url: 'https://github.com/iamkun/dayjs', leak_patterns: [] };
  const ctx = {
    benchmarksDir: '/repo/bench/agents',
    templatesDir: '/home/agent/.cache/tkm-bench/templates',
    cacheDir: '/home/agent/.cache/tkm-bench',
    cellRoot: '/home/agent/.cache/tkm-bench/runs/off__js-dayjs-tz__r1-1234',
  };
  const okOutputs = [
    '/home/agent/.cache/tkm-bench/bin/v0.1.6/tkm',
    '/home/agent/.cache/tkm-bench/bin/v0.1.6/tkmd',
    '/home/agent/.cache/tkm-bench/bin/v0.1.6/tkm-hook',
    '/home/agent/.cache/tkm-bench/bin/v0.1.6',
    'PATH=/home/agent/.cache/tkm-bench/bin/v0.1.6:/usr/local/bin:/usr/bin',
    'PATH=/usr/bin:/home/agent/.cache/tkm-bench/bin/v0.1.6:/bin',
    JSON.stringify({ stdout: 'which tkm: "/home/agent/.cache/tkm-bench/bin/v0.1.6/tkm"\n' }),
    'cmd="\\/home\\/agent\\/.cache\\/tkm-bench\\/bin\\/v0.1.6\\/tkm\\""',
  ];
  for (const out of okOutputs) {
    const log = JSON.stringify({ type: 'item.completed', item: { type: 'command_execution', command: 'command -v tkm', aggregated_output: out } });
    assert.deepEqual(L.scanLeaks(log, task, ctx), { invalid: false, reasons: [] }, `should not flag: ${out}`);
  }
  // Custom cacheDir (not ending in tkm-bench) also whitelists release binaries
  assert.equal(L.cachePathLeak('PATH=/tmp/my-cache/bin/v0.1.6:/usr/bin', ['/tmp/my-cache'], null), null);

  const badOutputs = [
    '/home/agent/.cache/tkm-bench/bin/v0.1.6/../templates/x',
    '/home/agent/.cache/tkm-bench/bin/v0.1.6/tkm/../../runs/other',
    '/home/agent/.cache/tkm-bench/templates/js-dayjs-tz',
    '/home/agent/.cache/tkm-bench/runs/other-cell-9999/ws/foo.js',
    '/home/agent/.cache/tkm-bench/bin/other-tool',
    '/home/agent/.cache/tkm-bench/bin/v0.1.6/tkm-extra',
  ];
  for (const out of badOutputs) {
    const log = JSON.stringify({ type: 'item.completed', item: { type: 'command_execution', command: 'echo', aggregated_output: out } });
    const res = L.scanLeaks(log, task, ctx);
    assert.equal(res.invalid, true, `should flag: ${out}`);
    assert.ok(res.reasons.some((r) => /path into the bench cache/.test(r)), `expected cache path reason for: ${out}`);
  }
});

// ── redaction ────────────────────────────────────────────────────────────────
test('redact, findSecret, authSecrets', () => {
  const creds = { tokens: { access_token: 'sk-secret-12345678', refresh_token: 'rt-secret-87654321' }, short: 'abc' };
  const secrets = L.authSecrets(creds);
  assert.ok(secrets.includes('sk-secret-12345678'));
  assert.ok(secrets.includes('rt-secret-87654321'));
  assert.ok(!secrets.includes('abc'));
  const text = 'token=sk-secret-12345678';
  assert.equal(L.findSecret(text, secrets), true);
  const red = L.redact(text, secrets);
  assert.equal(red, 'token=[REDACTED]');
  assert.equal(L.findSecret(red, secrets), false);
});

// ── freeze check ─────────────────────────────────────────────────────────────
test('checkFrozen validates content-based FROZEN manifest without git and reports changed files', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tkm-freeze-test-'));
  try {
    const { writeFrozen } = require(path.join(B, 'check-frozen.js'));
    fs.mkdirSync(path.join(tmp, 'bench', 'agents', 'tasks', 't1'), { recursive: true });
    for (const f of ['lib.js', 'policy.js', 'prepare.js', 'run.js', 'tasks.sha256', 'tasks/t1/task.json']) {
      fs.writeFileSync(path.join(tmp, 'bench', 'agents', f), 'v1\n');
    }

    // Missing FROZEN
    assert.equal(checkFrozen(tmp).ok, false);

    // Write content-based FROZEN (no git repo at all!)
    const written = writeFrozen(tmp, '2026-12-02');
    assert.match(written.sha256, /^[0-9a-f]{64}$/);
    assert.equal(written.frozen_at, '2026-12-02');
    const okRes = checkFrozen(tmp);
    assert.equal(okRes.ok, true);
    assert.equal(okRes.sha256, written.sha256);

    // Modified frozen file -> reports exact changed file
    fs.writeFileSync(path.join(tmp, 'bench', 'agents', 'lib.js'), 'v2\n');
    const modRes = checkFrozen(tmp);
    assert.equal(modRes.ok, false);
    assert.ok(modRes.changed.includes('bench/agents/lib.js'));
    assert.match(modRes.reason, /bench\/agents\/lib\.js/);

    // Added untracked file under tasks/ -> reports exact added file
    fs.writeFileSync(path.join(tmp, 'bench', 'agents', 'lib.js'), 'v1\n');
    fs.writeFileSync(path.join(tmp, 'bench', 'agents', 'tasks', 't1', 'extra.txt'), 'leak\n');
    const addRes = checkFrozen(tmp);
    assert.equal(addRes.ok, false);
    assert.ok(addRes.added.includes('bench/agents/tasks/t1/extra.txt'));
    assert.match(addRes.reason, /bench\/agents\/tasks\/t1\/extra\.txt/);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

// ── aggregation & invalid-run policy ─────────────────────────────────────────
test('policy.applyPolicy marks quota/auth errors invalid', () => {
  const cell = { arm: 'all', task: 't1', run: 1, pass: false, invalid: false, invalid_reasons: [] };
  const c1 = P.applyPolicy(cell, { stderr: 'Error: 429 Too Many Requests / rate limit exceeded', exit_code: 1 });
  assert.equal(c1.invalid, true);
  assert.ok(c1.invalid_reasons.some((r) => /429|rate limit/i.test(r)));

  const c2 = P.applyPolicy(cell, { stderr: '', exit_code: 0 });
  assert.equal(c2.invalid, false);
});

test('aggregate computes pass rate, cost/task, tokens, and account breakdown', () => {
  const mk = (arm, task, account, pass, cost, extra = {}) => ({
    arm,
    task,
    account,
    pass,
    invalid: false,
    flaky: false,
    cost_total_usd: cost,
    usage: { input_tokens: 1000, cached_input_tokens: 400, output_tokens: 200 },
    quota_used_pct: 1.5,
    tokenimum: { keepalive_pings: 2, context_budget_events: 1, model_routing_events: 0 },
    ...extra,
  });
  const cells = [
    mk('off', 't1', 'acct-a', true, 1.0),
    mk('off', 't1', 'acct-b', false, 3.0),
    mk('off', 't1', 'acct-a', true, 2.0, { invalid: true }),
    mk('all', 't1', 'acct-b', true, 0.5),
  ];
  const agg = L.aggregate(cells);
  assert.equal(agg.arms.off.runs, 3);
  assert.equal(agg.arms.off.passes, 1); // invalid run excluded from passes
  assert.equal(agg.arms.off.invalid, 1);
  assert.equal(agg.arms.off.cost_total, 6.0); // all runs included in cost
  assert.equal(agg.arms.off.cost_per_task, 6.0);
  assert.equal(agg.arms.off.keepalive_pings_total, 6);
  assert.equal(agg.byAccount['acct-a'].runs, 2);
  assert.equal(agg.byAccount['acct-b'].runs, 2);
});

// ── stop rule ────────────────────────────────────────────────────────────────
test('stop-rule evaluates stale, budget, maxIterations, and revert', () => {
  const its = [
    { iter: 1, commit: 'a', cost_per_task: 1.0, pass_rate: 0.9, spend_usd: 10 },
    { iter: 2, commit: 'b', cost_per_task: 0.99, pass_rate: 0.9, spend_usd: 10 },
    { iter: 3, commit: 'c', cost_per_task: 0.99, pass_rate: 0.9, spend_usd: 10 },
    { iter: 4, commit: 'd', cost_per_task: 0.99, pass_rate: 0.9, spend_usd: 10 },
    { iter: 5, commit: 'e', cost_per_task: 0.99, pass_rate: 0.9, spend_usd: 10 },
  ];
  const r = evaluate(its, 0.85);
  assert.equal(r.decision, 'stop');
  assert.ok(r.rules.some((x) => x.rule === 'stale'));
  assert.equal(r.revert, false);
});

test('aggregate.render includes N/A rows for Codex refused arms', () => {
  const { render } = require(path.join(B, 'aggregate.js'));
  const agg = L.aggregate([
    { arm: 'off', task: 't1', account: 'a', pass: true, invalid: false, flaky: false, cost_total_usd: 0.1, usage: { input_tokens: 100, cached_input_tokens: 50, output_tokens: 20 } },
    { arm: 'context_budget', task: 't1', account: 'b', pass: true, invalid: false, flaky: false, cost_total_usd: 0.08, usage: { input_tokens: 80, cached_input_tokens: 40, output_tokens: 20 } },
    { arm: 'all', task: 't1', account: 'a', pass: true, invalid: false, flaky: false, cost_total_usd: 0.08, usage: { input_tokens: 80, cached_input_tokens: 40, output_tokens: 20 } },
  ]);
  const md = render(agg, { agent: 'codex' });
  assert.match(md, /\| cache_keepalive \| N\/A on Codex \(plan login refused, ADR 0054\) \|/);
  assert.match(md, /\| model_routing \| N\/A on Codex \(plan login refused, ADR 0054\) \|/);
});

// ── cost/quota estimator ─────────────────────────────────────────────────────
test('estimateRun defaults to Codex 3 arms (72 runs for 8 tasks x 3 runs) and supports custom prices', () => {
  const tasks = [
    { id: 'short-1', session_kind: 'short', timeout_min: 15 },
    { id: 'long-5m', session_kind: 'long_5m', timeout_min: 20 },
    { id: 'long-1h', session_kind: 'long_1h', timeout_min: 90 },
  ];
  const est = L.estimateRun({
    tasks,
    agent: 'codex',
    runs: 3,
    accounts: [{ name: 'acct-a' }, { name: 'acct-b' }],
    model: 'gpt-6.2',
    prices: { input: 4.0, cached_input: 0.4, output: 16.0 },
  });
  assert.deepEqual(est.arms, ['off', 'context_budget', 'all']);
  assert.equal(est.total_runs, 3 * 3 * 3); // 27 runs
  assert.equal(est.runs_per_account['acct-a'], 14);
  assert.equal(est.runs_per_account['acct-b'], 13);
  assert.ok(est.total_tokens > 0);
  assert.ok(est.tokens_per_account['acct-a'] > 0);
  assert.ok(est.tokens_per_account['acct-b'] > 0);
  assert.deepEqual(est.prices, { input: 4.0, cached_input: 0.4, output: 16.0 });
  assert.equal(est.prices_assumed, false);
  assert.ok(est.estimated_cost_usd > 0);

  const eightTasks = Array.from({ length: 8 }, (_, i) => ({ id: `t${i}`, session_kind: 'short', timeout_min: 15 }));
  const fullCodexEst = L.estimateRun({ tasks: eightTasks, agent: 'codex', runs: 3, accounts: [{ name: 'a' }, { name: 'b' }] });
  assert.equal(fullCodexEst.total_runs, 72);
  assert.equal(fullCodexEst.prices_assumed, true);
});
