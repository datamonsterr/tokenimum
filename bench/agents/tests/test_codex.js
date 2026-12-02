#!/usr/bin/env node
'use strict';
// Unit tests for Codex CLI on so-managed accounts, quota/disk guards, compaction metrics, and auth refresh.
// Run: node --test bench/agents/tests/test_codex.js

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');

const B = path.join(__dirname, '..');
const L = require(path.join(B, 'lib.js'));
const A = require(path.join(B, 'agy.js'));
const { render } = require(path.join(B, 'aggregate.js'));
const { resolveAccounts } = require(path.join(B, 'run.js'));
const FX = path.join(B, 'tests-fixture');

// ── 1. Accounts: so-managed TOML + ~ expansion + legacy JSON file ────────────
test('resolveAccounts reads so-managed codex TOML files and expands ~', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tkm-codex-accts-'));
  try {
    fs.writeFileSync(path.join(tmp, 'codex-1.toml'), 'name = "codex-1"\nharness = "codex"\nhome = "~/.codex-1"\n');
    fs.writeFileSync(path.join(tmp, 'codex-2.toml'), 'name = "codex-2"\nharness = "codex"\nhome = "/var/codex-2"\n');
    const accts = resolveAccounts({
      agent: 'codex',
      accountsArg: 'codex-1,codex-2',
      soAccountsDir: tmp,
      realHome: '/home/tester',
    });
    assert.deepEqual(accts, [
      { name: 'codex-1', codex_home: '/home/tester/.codex-1' },
      { name: 'codex-2', codex_home: '/var/codex-2' },
    ]);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('resolveAccounts keeps legacy .json file path working', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tkm-codex-json-'));
  try {
    const jsonPath = path.join(tmp, 'accounts.json');
    fs.writeFileSync(jsonPath, JSON.stringify([
      { name: 'a', codex_home: '/tmp/a' },
      { name: 'b', codex_home: '/tmp/b' },
    ]));
    const accts = resolveAccounts({
      agent: 'codex',
      accountsArg: jsonPath,
      accountsFile: jsonPath,
    });
    assert.deepEqual(accts, [
      { name: 'a', codex_home: '/tmp/a' },
      { name: 'b', codex_home: '/tmp/b' },
    ]);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

// ── 2. Codex headroom parsing & quota guard ──────────────────────────────────
test('parseHeadroom and accountSnapshot handle codex default pool and cooldown prefix', () => {
  assert.deepEqual(A.parseHeadroom('ok 5h 100% wk 87%'), { state: 'ok', five_h_pct: 100, weekly_pct: 87 });
  assert.deepEqual(A.parseHeadroom('default: cooldown until 2026-12-05T18:00:01+00:00'), { state: 'cooldown', five_h_pct: null, weekly_pct: null });

  const list = JSON.parse(fs.readFileSync(path.join(FX, 'sample-codex-so-accounts.json'), 'utf8'));
  const snap = A.accountSnapshot(list, ['codex-1', 'codex-2', 'codex-3'], 'default');
  assert.deepEqual(snap['codex-1'], { state: 'ok', five_h_pct: 100, weekly_pct: 87, active_runs: 0 });
  assert.deepEqual(snap['codex-2'], { state: 'cooldown', five_h_pct: null, weekly_pct: null, active_runs: 0 });
  assert.deepEqual(snap['codex-3'], { state: 'ok', five_h_pct: 92, weekly_pct: 18, active_runs: 1 });

  assert.equal(A.quotaGuard(snap, ['codex-1']).ok, true);
  assert.equal(A.quotaGuard(snap, ['codex-1', 'codex-2']).ok, false);
  assert.match(A.quotaGuard(snap, ['codex-2']).reasons[0], /codex-2: state cooldown/);
  assert.equal(A.quotaGuard(snap, ['codex-1', 'codex-3']).ok, false);
  assert.match(A.quotaGuard(snap, ['codex-3']).reasons[0], /weekly headroom 18% < 20%/);
});

// ── 3. Disk guard ────────────────────────────────────────────────────────────
test('diskGuard stops when free bytes are below minFreeGb', () => {
  const GiB = 1024 * 1024 * 1024;
  assert.deepEqual(L.diskGuard(10 * GiB, { minFreeGb: 8 }).ok, true);
  assert.deepEqual(L.diskGuard(8 * GiB, { minFreeGb: 8 }).ok, true);
  const low = L.diskGuard(7.5 * GiB, { minFreeGb: 8 });
  assert.equal(low.ok, false);
  assert.equal(low.reason, 'disk');
  assert.match(low.message, /7\.5/);
  assert.equal(L.diskGuard(null, { minFreeGb: 8 }).ok, false);
});

// ── 4. Codex compaction & config.toml parsing ────────────────────────────────
test('parseCodexCompaction counts compactions, post-compaction injections, and state_file_refs', () => {
  const jsonl = fs.readFileSync(path.join(FX, 'sample-codex-rollout.jsonl'), 'utf8');
  assert.deepEqual(L.parseCodexCompaction(jsonl), {
    compactions: 2,
    post_compaction_injected: 2,
    state_file_refs: 2,
  });
  assert.deepEqual(L.parseCodexCompaction(''), {
    compactions: 0,
    post_compaction_injected: 0,
    state_file_refs: 0,
  });
});

test('parseCodexConfigCompactLimit reads model_auto_compact_token_limit from config.toml', () => {
  const withLimit = 'model = "gpt-6.2"\nmodel_auto_compact_token_limit = 180000\n';
  assert.equal(L.parseCodexConfigCompactLimit(withLimit), 180000);
  assert.equal(L.parseCodexConfigCompactLimit('model = "gpt-6.2"\n'), null);
  assert.equal(L.parseCodexConfigCompactLimit(''), null);
});

// ── 5. Aggregate & RESULTS.md codex compactions column + N/A cost ────────────
test('aggregate and render include codex compactions column and N/A cost for codex', () => {
  const cells = [
    { arm: 'off', task: 't1', account: 'codex-1', pass: true, invalid: false, flaky: false, cost_total_usd: 0, usage: { input_tokens: 1200, cached_input_tokens: 500, output_tokens: 180, total_tokens: 1380 }, codex: { compactions: 1, post_compaction_injected: 0, state_file_refs: 0, auto_compact_limit: 180000 } },
    { arm: 'off', task: 't1', account: 'codex-2', pass: true, invalid: false, flaky: false, cost_total_usd: 0, usage: { input_tokens: 1400, cached_input_tokens: 600, output_tokens: 200, total_tokens: 1600 }, codex: { compactions: 2, post_compaction_injected: 0, state_file_refs: 0, auto_compact_limit: 180000 } },
    { arm: 'context_budget', task: 't1', account: 'codex-1', pass: true, invalid: false, flaky: false, cost_total_usd: 0, usage: { input_tokens: 1000, cached_input_tokens: 400, output_tokens: 150, total_tokens: 1150 }, codex: { compactions: 0, post_compaction_injected: 0, state_file_refs: 0, auto_compact_limit: 180000 } },
  ];
  const agg = L.aggregate(cells);
  assert.equal(agg.arms.off.codex_compactions_total, 3);
  assert.equal(agg.arms.context_budget.codex_compactions_total, 0);
  const md = render(agg, { agent: 'codex' });
  assert.match(md, /\| arm \| .* \| codex compactions \|/);
  assert.match(md, /\| off \| .* \| N\/A \| N\/A \| N\/A \| N\/A \| .* \| 3 \|$/m);
});

// ── 7. Credential refresh sync ───────────────────────────────────────────────
test('syncRefreshedAuth writes back only when cell changed and source is unchanged', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tkm-auth-sync-'));
  try {
    const srcAuth = path.join(tmp, 'src-auth.json');
    const dstAuth = path.join(tmp, 'dst-auth.json');
    const origBuf = Buffer.from('{"tokens":{"access_token":"orig-12345678"}}');

    // Case 1: cell unchanged -> no write
    fs.writeFileSync(srcAuth, origBuf, { mode: 0o600 });
    fs.writeFileSync(dstAuth, origBuf, { mode: 0o600 });
    assert.equal(L.syncRefreshedAuth({ srcAuth, dstAuth, origBuf }).action, 'unchanged');

    // Case 2: cell changed AND source unchanged -> atomically updated with mode 0600
    const refreshedBuf = Buffer.from('{"tokens":{"access_token":"new-87654321"}}');
    fs.writeFileSync(dstAuth, refreshedBuf, { mode: 0o600 });
    assert.equal(L.syncRefreshedAuth({ srcAuth, dstAuth, origBuf }).action, 'updated');
    assert.equal(fs.readFileSync(srcAuth, 'utf8'), refreshedBuf.toString('utf8'));
    assert.equal(fs.statSync(srcAuth).mode & 0o777, 0o600);

    // Case 3: cell changed BUT source was also modified externally -> leave source alone
    const externalBuf = Buffer.from('{"tokens":{"access_token":"ext-99999999"}}');
    fs.writeFileSync(srcAuth, externalBuf, { mode: 0o600 });
    fs.writeFileSync(dstAuth, Buffer.from('{"tokens":{"access_token":"cell-00000000"}}'), { mode: 0o600 });
    assert.equal(L.syncRefreshedAuth({ srcAuth, dstAuth, origBuf }).action, 'skipped_source_changed');
    assert.equal(fs.readFileSync(srcAuth, 'utf8'), externalBuf.toString('utf8'));
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

// ── 8. Per-arm tkm_config in run.js dry-run ──────────────────────────────────
test('run.js applies arm tkm_config before features/init, records cell.json + tkm-config.txt, and fails loudly on non-zero', () => {
  const { execFileSync } = require('child_process');
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tkm-cfg-dry-'));
  try {
    const binDir = path.join(tmp, 'bin');
    const outDir = path.join(tmp, 'out');
    const orderLog = path.join(tmp, 'order.log');
    fs.mkdirSync(binDir, { recursive: true });

    // Stub tkm that logs invocation order and writes model_auto_compact_token_limit on init
    const stubTkm = `#!/usr/bin/env node
const fs = require('fs');
const path = require('path');
const args = process.argv.slice(2);
fs.appendFileSync(${JSON.stringify(orderLog)}, args.join(' ') + '\\n');
if (args[0] === '--version') { console.log('tkm 0.1.6-stub'); process.exit(0); }
if (args[0] === 'config' && args[1] === 'set') {
  if (process.env.STUB_TKM_CONFIG_FAIL === '1') { console.error('bad config key'); process.exit(2); }
  const cfgDir = path.join(process.env.XDG_CONFIG_HOME, 'tokenimum');
  fs.mkdirSync(cfgDir, { recursive: true });
  fs.writeFileSync(path.join(cfgDir, 'threshold.txt'), args[4]);
  console.log('set ' + args[3] + '=' + args[4]);
  process.exit(0);
}
if (args[0] === 'features' && args[1] === 'list') { console.log('{}'); process.exit(0); }
if (args[0] === 'init') {
  const thFile = path.join(process.env.XDG_CONFIG_HOME, 'tokenimum', 'threshold.txt');
  if (fs.existsSync(thFile)) {
    const v = fs.readFileSync(thFile, 'utf8').trim();
    fs.writeFileSync(path.join(process.env.CODEX_HOME, 'config.toml'), 'model_auto_compact_token_limit = ' + v + '\\n');
  }
  console.log('init ok');
  process.exit(0);
}
process.exit(0);
`;
    fs.writeFileSync(path.join(binDir, 'tkm'), stubTkm, { mode: 0o755 });
    fs.writeFileSync(path.join(binDir, 'tkmd'), '#!/bin/sh\nsleep 30\n', { mode: 0o755 });
    fs.writeFileSync(path.join(binDir, 'tkm-hook'), '#!/bin/sh\nexit 0\n', { mode: 0o755 });

    execFileSync(process.execPath, [
      path.join(B, 'run.js'),
      '--agent', 'codex',
      '--dry-run',
      '--arm', 'off,context_budget',
      '--runs', '1',
      '--tkm-bin-dir', binDir,
      '--out', outDir,
    ], { encoding: 'utf8' });

    const offCell = JSON.parse(fs.readFileSync(path.join(outDir, 'off__toy__r1', 'cell.json'), 'utf8'));
    const cbCell = JSON.parse(fs.readFileSync(path.join(outDir, 'context_budget__toy__r1', 'cell.json'), 'utf8'));
    assert.deepEqual(offCell.tkm_config, {});
    assert.deepEqual(cbCell.tkm_config, { 'context_budget.threshold_tokens': 35000 });
    assert.equal(cbCell.codex.auto_compact_limit, 35000);
    assert.equal(offCell.codex.auto_compact_limit, null);
    assert.match(fs.readFileSync(path.join(outDir, 'context_budget__toy__r1', 'tkm-config.txt'), 'utf8'), /context_budget\.threshold_tokens 35000/);

    // Verify config set ran BEFORE features and init
    const calls = fs.readFileSync(orderLog, 'utf8').trim().split('\n');
    const setIdx = calls.findIndex((c) => c.startsWith('config set --global context_budget.threshold_tokens 35000'));
    const featIdx = calls.findIndex((c, i) => i > setIdx && c.startsWith('features '));
    const initIdx = calls.findIndex((c, i) => i > setIdx && c.startsWith('init '));
    assert.ok(setIdx >= 0, 'config set was called');
    assert.ok(featIdx > setIdx && initIdx > featIdx, 'config set ran before features and init');

    // Non-zero exit from tkm config set must fail loudly
    const failOut = path.join(tmp, 'out-fail');
    assert.throws(() => {
      execFileSync(process.execPath, [
        path.join(B, 'run.js'),
        '--agent', 'codex',
        '--dry-run',
        '--arm', 'context_budget',
        '--runs', '1',
        '--tkm-bin-dir', binDir,
        '--out', failOut,
      ], { encoding: 'utf8', env: { ...process.env, STUB_TKM_CONFIG_FAIL: '1' } });
    });
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
