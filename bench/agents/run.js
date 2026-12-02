#!/usr/bin/env node
'use strict';
// Benchmark runner for Codex CLI + tokenimum. One cell = arm x task x run#.
//
// Usage:
//   node bench/agents/run.js --dry-run [--out <scratchDir>]
//   node bench/agents/run.js --estimate [--tasks main] [--runs 3]
//   node bench/agents/run.js --arm all-arms --tasks main --runs 3 --accounts bench/agents/accounts.json --out <rawDir>
//
// Every cell gets a fresh HOME, XDG dirs, CODEX_HOME (copying only auth.json),
// isolated tkmd daemon + config, and squashed workspace under TKM_BENCH_CACHE/runs/.

const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const { spawn, spawnSync, execFileSync } = require('child_process');
const L = require('./lib');
const AGY = require('./agy');
const P = require('./policy');
const { checkFrozen } = require('./check-frozen');
const { render } = require('./aggregate');
const { makeToyTemplate } = require('./tests-fixture/make-template');
const { renderEstimate } = require('./estimate');

const HERE = __dirname;
const ROOT = path.join(HERE, '..', '..');
const CACHE = process.env.TKM_BENCH_CACHE ? path.resolve(process.env.TKM_BENCH_CACHE) : path.join(os.homedir(), '.cache', 'tkm-bench');
const REAL_HOME = os.homedir();
const MAX_PARALLEL = 4;
const MAX_PARALLEL_AGY = 4;
const DEFAULT_MIN_FREE_GB = 8;
const SO_ACCOUNTS_DIR = process.env.SO_ACCOUNTS_DIR || path.join(REAL_HOME, '.config', 'so', 'accounts');
const DEFAULT_AGY_BIN = '/home/agent/.local/bin/agy-warp';

function findTkmBinDir() {
  const candidates = [
    process.env.TKM_BIN_DIR,
    path.join(CACHE, 'bin', 'v0.1.3'),
    '/media/storage/cache/cargo-target/tkm-43/debug',
    path.join(ROOT, 'target', 'debug'),
    path.join(ROOT, 'target', 'release'),
  ].filter(Boolean);
  for (const dir of candidates) {
    if (fs.existsSync(path.join(dir, 'tkm')) && fs.existsSync(path.join(dir, 'tkmd')) && fs.existsSync(path.join(dir, 'tkm-hook'))) {
      return dir;
    }
  }
  return null;
}

function parseArgs(argv) {
  const o = {
    agent: 'codex',
    arm: 'all-arms',
    armsFile: fs.existsSync(path.join(HERE, 'arms.json')) ? path.join(HERE, 'arms.json') : null,
    tasks: null,
    runs: 3,
    parallel: 2,
    model: null,
    accountsFile: path.join(HERE, 'accounts.json'),
    out: null,
    tasksDir: path.join(HERE, 'tasks'),
    templatesDir: path.join(CACHE, 'templates'),
    codexBin: null,
    soBin: 'so',
    minWeeklyPct: AGY.MIN_WEEKLY_PCT,
    minFreeGb: DEFAULT_MIN_FREE_GB,
    accountsArg: null,
    tkmBinDir: findTkmBinDir(),
    hookShim: true,
    allowUnfrozen: false,
    allowSingleAccount: false,
    dryRun: false,
    estimate: false,
    prices: null,
    pricesFile: fs.existsSync(path.join(HERE, 'prices.json')) ? path.join(HERE, 'prices.json') : null,
  };
  const need = (i) => { if (argv[i + 1] === undefined) die(`${argv[i]} needs a value`); return argv[i + 1]; };
  for (let i = 0; i < argv.length; i++) {
    switch (argv[i]) {
      case '--agent': o.agent = need(i++); break;
      case '--arm': o.arm = need(i++); break;
      case '--arms-config': o.armsFile = path.resolve(need(i++)); break;
      case '--tasks': o.tasks = need(i++); break;
      case '--runs': o.runs = Number(need(i++)); break;
      case '--out': o.out = path.resolve(need(i++)); break;
      case '--parallel': o.parallel = Number(need(i++)); break;
      case '--model': o.model = need(i++); break;
      case '--accounts': o.accountsArg = need(i++); o.accountsFile = path.resolve(o.accountsArg); break;
      case '--so-bin': o.soBin = need(i++); break;
      case '--min-weekly-pct': o.minWeeklyPct = Number(need(i++)); break;
      case '--min-free-gb': o.minFreeGb = Number(need(i++)); break;
      case '--tasks-dir': o.tasksDir = path.resolve(need(i++)); break;
      case '--templates-dir': o.templatesDir = path.resolve(need(i++)); break;
      case '--codex-bin': case '--agent-bin': o.codexBin = need(i++); o.binExplicit = true; break;
      case '--tkm-bin-dir': o.tkmBinDir = path.resolve(need(i++)); break;
      case '--no-hook-shim': o.hookShim = false; break;
      case '--prices': o.prices = JSON.parse(need(i++)); break;
      case '--prices-file': o.pricesFile = path.resolve(need(i++)); break;
      case '--allow-unfrozen': o.allowUnfrozen = true; break;
      case '--allow-single-account': o.allowSingleAccount = true; break;
      case '--dry-run': o.dryRun = true; break;
      case '--estimate': o.estimate = true; break;
      default: die(`unknown argument: ${argv[i]}`);
    }
  }
  const isAgy = o.agent === 'agy';
  if (!o.model) o.model = isAgy ? AGY.DEFAULT_MODEL : 'gpt-6.2';
  if (!o.codexBin) o.codexBin = isAgy ? (fs.existsSync(DEFAULT_AGY_BIN) ? DEFAULT_AGY_BIN : 'agy') : 'codex';
  if (!o.prices && o.pricesFile && !isAgy) {
    const raw = JSON.parse(fs.readFileSync(o.pricesFile, 'utf8'));
    o.prices = raw[o.model] || raw.default || raw;
  }
  if (!o.tasks) o.tasks = o.dryRun ? 'toy' : 'main';
  if (o.dryRun) {
    o.tasksDir = path.join(HERE, 'tests-fixture', 'tasks');
    o.codexBin = path.join(HERE, 'tests-fixture', isAgy ? 'fake-agy.js' : 'fake-codex.js');
    if (isAgy || o.agent === 'codex') o.soBin = path.join(HERE, 'tests-fixture', 'fake-so.js');
    if (!o.out) o.out = path.join(os.tmpdir(), `tkm-bench-dryrun-${Date.now()}`);
    o.templatesDir = path.join(o.out, '_templates');
    o.allowUnfrozen = true;
  }
  if (!o.estimate && !o.out) die('--out is required');
  if (o.codexBin.includes(path.sep)) o.codexBin = path.resolve(o.codexBin);
  if (!(o.runs >= 1) || !(o.parallel >= 1)) die('--runs and --parallel must be >= 1');
  const cap = isAgy ? MAX_PARALLEL_AGY : MAX_PARALLEL;
  if (o.parallel > cap) { console.error(`--parallel capped at ${cap}`); o.parallel = cap; }
  return o;
}

function die(m) { console.error('run.js: ' + m); process.exit(2); }

const REQUIRED = ['id', 'repo_url', 'prompt', 'suite_cmd', 'hidden_cmd', 'test_globs', 'timeout_min'];
function loadTask(tasksDir, id) {
  const dir = path.join(tasksDir, id);
  const task = JSON.parse(fs.readFileSync(path.join(dir, 'task.json'), 'utf8'));
  for (const k of REQUIRED) if (task[k] === undefined) throw new Error(`task ${id}: task.json lacks "${k}"`);
  if (task.id !== id) throw new Error(`task ${id}: task.json id is ${task.id}`);
  for (const f of task.hidden_files || []) {
    if (!fs.existsSync(path.join(dir, 'hidden', f))) throw new Error(`task ${id}: hidden/${f} listed in hidden_files but missing`);
  }
  return Object.assign({ cell_setup: [], env: {}, leak_patterns: [], hidden_files: [] }, task, { _dir: dir });
}

function listTaskIds(tasksDir) {
  return fs.readdirSync(tasksDir, { withFileTypes: true })
    .filter((e) => e.isDirectory() && fs.existsSync(path.join(tasksDir, e.name, 'task.json')))
    .map((e) => e.name)
    .sort();
}

function loadSets(tasksDir) {
  try { return JSON.parse(fs.readFileSync(path.join(tasksDir, 'sets.json'), 'utf8')); } catch (_) { return {}; }
}

function walk(dir, pred, out = []) {
  let es;
  try { es = fs.readdirSync(dir, { withFileTypes: true }); } catch (_) { return out; }
  for (const e of es) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) walk(p, pred, out);
    else if (pred(p)) out.push(p);
  }
  return out;
}

function copyTree(src, dst) {
  for (const f of walk(src, () => true)) {
    const t = path.join(dst, path.relative(src, f));
    fs.mkdirSync(path.dirname(t), { recursive: true });
    fs.copyFileSync(f, t);
  }
}

const git = (cwd, ...a) => spawnSync('git', a, { cwd, encoding: 'utf8', maxBuffer: 1 << 28 });

function runProc(bin, args, { cwd, env, timeoutMs, shell = false }) {
  return new Promise((resolve) => {
    const proc = spawn(bin, args, { cwd, env, shell, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
    let stdout = '', stderr = '', timedOut = false;
    proc.stdout.on('data', (d) => { stdout += d; });
    proc.stderr.on('data', (d) => { stderr += d; });
    const killGroup = (sig) => { try { process.kill(-proc.pid, sig); } catch (_) {} };
    const timer = timeoutMs ? setTimeout(() => {
      timedOut = true;
      killGroup('SIGTERM');
      setTimeout(() => killGroup('SIGKILL'), 3000).unref();
    }, timeoutMs) : null;
    proc.on('close', (code) => {
      if (timer) clearTimeout(timer);
      resolve({ exit: code == null ? 1 : code, timedOut, stdout, stderr });
    });
    proc.on('error', (err) => {
      if (timer) clearTimeout(timer);
      resolve({ exit: 1, timedOut: false, stdout, stderr: stderr + '\n' + err.message });
    });
  });
}

async function startIsolatedTkmd(tkmBinDir, env, dataDir, rtDir) {
  if (!tkmBinDir) return null;
  const tkmdBin = path.join(tkmBinDir, 'tkmd');
  if (!fs.existsSync(tkmdBin)) return null;
  const proc = spawn(tkmdBin, [], { cwd: os.tmpdir(), env, stdio: ['ignore', 'pipe', 'pipe'], detached: true });
  let stderr = '';
  proc.stderr.on('data', (d) => { stderr += d; });
  const sock = path.join(rtDir, 'tokenimum', 'tkmd.sock');
  const deadline = Date.now() + 5000;
  while (Date.now() < deadline) {
    if (fs.existsSync(sock)) break;
    await new Promise((r) => setTimeout(r, 50));
  }
  return {
    proc,
    stop: () => new Promise((resolve) => {
      if (proc.exitCode !== null) return resolve(stderr);
      proc.once('close', () => resolve(stderr));
      try { process.kill(-proc.pid, 'SIGTERM'); } catch (_) { resolve(stderr); }
      setTimeout(() => {
        try { process.kill(-proc.pid, 'SIGKILL'); } catch (_) {}
        resolve(stderr);
      }, 3000).unref();
    }),
  };
}

function readTokenimumStats(dbPath) {
  const empty = {
    available: false,
    sessions: 0,
    ledger_cost_usd: 0,
    overhead_tokens: 0,
    overhead_cost_usd: 0,
    keepalive_pings: 0,
    context_budget_events: 0,
    model_routing_events: 0,
    context_budget_crossings: 0,
    context_budget_state_written: 0,
    context_budget_warnings: 0,
    compactions: 0,
    state_files: 0,
  };
  if (!fs.existsSync(dbPath)) return empty;
  const py = [
    'import sqlite3, json, sys',
    'c = sqlite3.connect(sys.argv[1])',
    'sess = c.execute("SELECT COUNT(*) FROM sessions").fetchone()[0]',
    'led = c.execute("SELECT COALESCE(SUM(priced_cost),0), COALESCE(SUM(overhead_tokens),0), COALESCE(SUM(overhead_cost),0) FROM ledger").fetchone()',
    'ka = c.execute("SELECT COUNT(*) FROM events WHERE kind LIKE \'%keepalive%\'").fetchone()[0]',
    'cb = c.execute("SELECT COUNT(*) FROM events WHERE kind LIKE \'%context_budget%\' OR kind LIKE \'%budget%\'").fetchone()[0]',
    'mr = c.execute("SELECT COUNT(*) FROM events WHERE kind LIKE \'%model_routing%\' OR kind LIKE \'%route%\'").fetchone()[0]',
    'k = lambda n: c.execute("SELECT COUNT(*) FROM events WHERE kind = ?", (n,)).fetchone()[0]',
    'tk = c.execute("SELECT COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_write_tokens),0) FROM ledger").fetchone()',
    'print(json.dumps({"available":True,"sessions":sess,"ledger_cost_usd":float(led[0]+led[2]),"overhead_tokens":int(led[1]),"overhead_cost_usd":float(led[2]),"keepalive_pings":int(ka),"context_budget_events":int(cb),"model_routing_events":int(mr),"context_budget_crossings":k("context_budget.crossed"),"context_budget_state_written":k("context_budget.state_written"),"context_budget_warnings":k("context_budget.warning"),"compactions":k("context_budget.compacted"),"ledger_tokens":{"input":int(tk[0]),"output":int(tk[1]),"cache_read":int(tk[2]),"cache_write":int(tk[3])}}))',
  ].join('\n');
  const r = spawnSync('python3', ['-c', py, dbPath], { encoding: 'utf8' });
  if (r.status !== 0) return empty;
  let stats;
  try { stats = JSON.parse(r.stdout); } catch (_) { return empty; }
  // State files written by context_budget live next to the db under context-state/.
  stats.state_files = walk(path.join(path.dirname(dbPath), 'context-state'), () => true).length;
  return stats;
}

async function runCell(cell, ctx) {
  const { arm, task, run, account, features } = cell;
  const name = `${arm}__${task.id}__r${run}`;
  const cellDir = path.join(ctx.opts.out, name);
  const root = path.join(CACHE, 'runs', `${name}-${crypto.randomBytes(4).toString('hex')}`);
  // Short XDG_RUNTIME_DIR in /tmp to stay well under Linux's 108-byte AF_UNIX limit.
  const rtBase = fs.existsSync('/tmp') ? '/tmp' : os.tmpdir();
  const rtDir = fs.mkdtempSync(path.join(rtBase, 'tkm-rt-'));
  const home = path.join(root, 'home');
  const codexHome = path.join(root, 'codex');
  const ws = path.join(root, 'ws');
  const tmp = path.join(root, 'tmp');
  const started = new Date();
  const isAgy = ctx.opts.agent === 'agy';

  fs.rmSync(cellDir, { recursive: true, force: true });
  fs.mkdirSync(cellDir, { recursive: true });
  for (const d of [home, codexHome, tmp]) fs.mkdirSync(d, { recursive: true });

  const secrets = [];
  const put = (file, content) => fs.writeFileSync(path.join(cellDir, file), L.redact(content, secrets));

  try {
    // Copy ONLY the auth files into the fresh home; never modify the source account dir.
    const dstAuth = path.join(codexHome, 'auth.json');
    let srcAuth = null;
    let origAuthBuf = null;
    if (isAgy) {
      for (const rel of AGY.AGY_AUTH_FILES) {
        const dst = path.join(home, rel);
        fs.mkdirSync(path.dirname(dst), { recursive: true, mode: 0o700 });
        if (ctx.opts.dryRun) {
          const body = rel.endsWith('antigravity-oauth-token')
            ? JSON.stringify({ token: `dry-agy-token-${account.name}-12345678`, auth_method: 'dry', id_token_email: `${account.name}@dry.invalid` })
            : `dry-${path.basename(rel)}\n`;
          fs.writeFileSync(dst, body, { mode: 0o600 });
        } else {
          const src = path.join(account.home, rel);
          if (!fs.existsSync(src)) throw Object.assign(new Error(`missing ${rel} in ${account.home}`), { fatal: true });
          fs.copyFileSync(src, dst);
          fs.chmodSync(dst, 0o600);
        }
      }
      for (const rel of AGY.AGY_SECRET_FILES) secrets.push(...L.authSecrets(JSON.parse(fs.readFileSync(path.join(home, rel), 'utf8'))));
    } else if (ctx.opts.dryRun) {
      const dummy = { auth_mode: 'chatgpt', tokens: { access_token: `dry-access-token-${account.name}-12345678`, refresh_token: `dry-refresh-${account.name}-87654321` } };
      fs.writeFileSync(dstAuth, JSON.stringify(dummy), { mode: 0o600 });
      secrets.push(...L.authSecrets(dummy));
    } else {
      srcAuth = path.join(account.codex_home, 'auth.json');
      if (!fs.existsSync(srcAuth)) throw Object.assign(new Error(`missing auth.json in ${account.codex_home}`), { fatal: true });
      origAuthBuf = fs.readFileSync(srcAuth);
      fs.writeFileSync(dstAuth, origAuthBuf, { mode: 0o600 });
      fs.chmodSync(dstAuth, 0o600);
      secrets.push(...L.authSecrets(JSON.parse(origAuthBuf.toString('utf8'))));
    }

    const xdgConfig = path.join(home, '.config');
    const xdgData = path.join(home, '.local', 'share');
    const xdgCache = path.join(home, '.cache');
    const xdgState = path.join(home, '.local', 'state');
    for (const d of [xdgConfig, xdgData, xdgCache, xdgState]) fs.mkdirSync(d, { recursive: true });

    const basePath = ctx.opts.tkmBinDir ? `${ctx.opts.tkmBinDir}:${process.env.PATH || ''}` : (process.env.PATH || '');
    const envOverrides = {
      HOME: home,
      ...(isAgy ? {} : { CODEX_HOME: codexHome }),
      TMPDIR: tmp,
      XDG_CONFIG_HOME: xdgConfig,
      XDG_DATA_HOME: xdgData,
      XDG_CACHE_HOME: xdgCache,
      XDG_STATE_HOME: xdgState,
      XDG_RUNTIME_DIR: rtDir,
      PATH: basePath,
    };
    Object.assign(envOverrides, L.rustEnv(process.env, REAL_HOME, fs.existsSync(path.join(REAL_HOME, '.rustup')), home));
    const cellEnv = L.cleanEnv(process.env, envOverrides);

    // Workspace: copy template, strip remotes & tags, verify fix_commit unreachable.
    const tpl = path.join(ctx.opts.templatesDir, task.id);
    if (!fs.existsSync(tpl)) throw new Error(`template missing: ${tpl} (run prepare.js)`);
    execFileSync('cp', ['-a', tpl, ws]);
    // A venv built inside the template embeds the template path (shebangs, pyvenv.cfg); the agent would
    // print it and trip the leak scan. Point it at the workspace instead.
    for (const f of walk(path.join(ws, '.venv'), (p) => /\/(pyvenv\.cfg|bin\/[^/]+)$/.test(p))) {
      const buf = fs.readFileSync(f);
      if (buf.length > (1 << 20) || buf.subarray(0, 8192).includes(0)) continue;
      const txt = buf.toString('utf8');
      if (txt.includes(tpl)) fs.writeFileSync(f, txt.split(tpl).join(ws));
    }
    for (const r of git(ws, 'remote').stdout.split('\n').filter(Boolean)) git(ws, 'remote', 'remove', r);
    for (const t of git(ws, 'tag', '-l').stdout.split('\n').filter(Boolean)) git(ws, 'tag', '-d', t);
    if (task.fix_commit && git(ws, 'cat-file', '-e', `${task.fix_commit}^{commit}`).status === 0) {
      throw new Error(`template for ${task.id} contains the fix commit ${task.fix_commit}`);
    }

    // Apply feature toggles & init Codex hooks in isolated config/CODEX_HOME.
    let tkmAvailable = false;
    let tkmVersion = null;
    let hookShim = false;
    let tkmdHandle = null;
    const tkmConfig = cell.tkm_config ? { ...cell.tkm_config } : L.armTkmConfig(arm, ctx.opts.agent, ctx.armsConfig);
    if (ctx.opts.tkmBinDir) {
      const tkmBin = path.join(ctx.opts.tkmBinDir, 'tkm');
      const cfgLines = [];
      for (const [key, val] of Object.entries(tkmConfig)) {
        const r = spawnSync(tkmBin, ['config', 'set', '--global', key, String(val)], { cwd: ws, env: cellEnv, encoding: 'utf8' });
        cfgLines.push(`$ tkm config set --global ${key} ${String(val)} (exit ${r.status})\n${r.stdout || ''}${r.stderr || ''}`);
        if (r.status !== 0) {
          put('tkm-config.txt', cfgLines.join('\n'));
          throw new Error(`tkm config set --global ${key} ${String(val)} failed: ${r.stderr || r.stdout || `exit ${r.status}`}`);
        }
      }
      if (cfgLines.length) put('tkm-config.txt', cfgLines.join('\n'));
      for (const [feat, enabled] of Object.entries(features)) {
        const r = spawnSync(tkmBin, ['features', enabled ? 'on' : 'off', feat], { cwd: ws, env: cellEnv, encoding: 'utf8' });
        if (r.status !== 0) throw new Error(`tkm features ${enabled ? 'on' : 'off'} ${feat} failed: ${r.stderr}`);
      }
      const fl = spawnSync(tkmBin, ['features', 'list', '--json'], { cwd: ws, env: cellEnv, encoding: 'utf8' });
      if (fl.status === 0) put('tkm-features.json', fl.stdout);
      // agy: run init from the cell HOME (not the workspace repo) so hooks land in <home>/.gemini/config, never in ws/.agents.
      const initArgs = isAgy ? ['init', '--yes', '--only', 'agy', '--host', 'agy', '--home', path.join(home, '.gemini')] : ['init', '--yes', '--host', 'codex', '--home', codexHome];
      const initRes = spawnSync(tkmBin, initArgs, { cwd: isAgy ? home : ws, env: cellEnv, encoding: 'utf8' });
      const ver = spawnSync(tkmBin, ['--version'], { encoding: 'utf8' });
      tkmVersion = (ver.stdout || '').trim() || null;
      put('tkm-init.txt', initRes.stdout + initRes.stderr);
      if (isAgy && ctx.opts.hookShim) {
        const hooksFile = path.join(home, '.gemini', 'config', 'hooks.json');
        if (fs.existsSync(hooksFile)) {
          const cfg = JSON.parse(fs.readFileSync(hooksFile, 'utf8'));
          const next = AGY.rewriteHooks(cfg, { node: process.execPath, shim: path.join(HERE, 'agy-hook-shim.js'), tkmHook: path.join(ctx.opts.tkmBinDir, 'tkm-hook') });
          fs.writeFileSync(hooksFile, JSON.stringify(next));
          hookShim = true;
        }
      }
      tkmdHandle = await startIsolatedTkmd(ctx.opts.tkmBinDir, cellEnv, xdgData, rtDir);
      tkmAvailable = !!tkmdHandle;
    }

    let autoCompactLimit = null;
    if (!isAgy) {
      const codexCfgPath = path.join(codexHome, 'config.toml');
      if (fs.existsSync(codexCfgPath)) {
        const cfgText = fs.readFileSync(codexCfgPath, 'utf8');
        autoCompactLimit = L.parseCodexConfigCompactLimit(cfgText);
        put('codex-config.toml', cfgText);
      }
    }

    const taskEnv = {};
    for (const [k, v] of Object.entries(task.env || {})) taskEnv[k] = L.substWs(v, ws);
    const env = { ...cellEnv, ...taskEnv };

    for (const cmd of task.cell_setup) {
      const r = await runProc(L.substWs(cmd, ws), [], { cwd: ws, env, timeoutMs: 15 * 60 * 1000, shell: true });
      if (r.exit !== 0) { put('setup-failed.txt', r.stdout + r.stderr); throw new Error(`cell_setup failed: ${cmd}`); }
    }
    const untracked = git(ws, 'ls-files', '-o', '--exclude-standard').stdout.split('\n').filter(Boolean);
    if (untracked.length) fs.appendFileSync(path.join(ws, '.git', 'info', 'exclude'), untracked.map((f) => '/' + f).join('\n') + '\n');

    // Run Codex (or fake-codex in dry-run)
    const t0 = Date.now();
    if (isAgy && ctx.opts.dryRun) env.FAKE_AGY_ACCOUNT = account.name;
    // Never let a stand-in fire the machine's real tkm-hook (it would autostart a stray tkmd).
    if (ctx.opts.dryRun && !ctx.opts.tkmBinDir) env.FAKE_NO_HOOKS = '1';
    const agentBin = (isAgy && !ctx.opts.dryRun && !ctx.opts.binExplicit && account.binary) || ctx.opts.codexBin;
    const codexArgs = isAgy
      ? (ctx.opts.dryRun ? ['-p', task.prompt, '--output-format', 'json'] : AGY.agyArgs({ prompt: task.prompt, model: ctx.opts.model, timeoutMin: task.timeout_min }))
      : ctx.opts.dryRun
      ? [task.prompt]
      : ['exec', '--json', '--model', ctx.opts.model, '--dangerously-bypass-hook-trust', '--dangerously-bypass-approvals-and-sandbox', task.prompt];
    const proc = await runProc(agentBin, codexArgs, { cwd: ws, env, timeoutMs: task.timeout_min * 60 * 1000 });
    const duration_s = Math.round((Date.now() - t0) / 100) / 10;

    if (tkmdHandle) {
      // agy/codex: tkmd measures context from the transcript after the final Stop hook; give it time before stopping.
      await new Promise((r) => setTimeout(r, !ctx.opts.dryRun && (isAgy || ctx.opts.agent === 'codex') ? 4000 : 150));
      const tkmdErr = await tkmdHandle.stop();
      if (tkmdErr) put('tkmd-stderr.txt', tkmdErr);
    }

    if (!isAgy && !ctx.opts.dryRun && srcAuth && origAuthBuf) {
      if (fs.existsSync(dstAuth)) {
        try { secrets.push(...L.authSecrets(JSON.parse(fs.readFileSync(dstAuth, 'utf8')))); } catch (_) {}
      }
      L.syncRefreshedAuth({ srcAuth, dstAuth, origBuf: origAuthBuf });
    }

    put('result.jsonl', proc.stdout);
    put('stderr.txt', proc.stderr);

    const rollouts = isAgy
      ? walk(path.join(home, '.gemini', 'antigravity-cli', 'brain'), (p) => p.endsWith('transcript_full.jsonl')).sort()
      : walk(path.join(codexHome, 'sessions'), (p) => p.endsWith('.jsonl')).sort();
    const rolloutsText = rollouts.map((f) => fs.readFileSync(f, 'utf8')).join('\n');
    let parsed, usage;
    if (isAgy) {
      const a = AGY.parseAgyOutput(proc.stdout);
      parsed = { num_turns: a.num_turns, is_error: a.is_error, conversation_id: a.conversation_id, status: a.status };
      usage = a.usage ? AGY.agyUsage(a) : AGY.usageFromTranscript(rolloutsText);
      usage.source = a.usage ? 'agy-json' : 'transcript';
    } else {
      parsed = L.parseCodexJsonl(proc.stdout);
      usage = L.codexUsage(parsed);
    }
    const codexMetrics = !isAgy ? { ...L.parseCodexCompaction(rolloutsText), auto_compact_limit: autoCompactLimit } : null;
    const transcript = [proc.stdout, rolloutsText].filter(Boolean).join('\n');
    put('transcript.jsonl', transcript);

    const tkmStats = readTokenimumStats(path.join(xdgData, 'tokenimum', 'tokenimum.db'));
    tkmStats.daemon_started = tkmAvailable;
    put('tkm-ledger.json', JSON.stringify(tkmStats, null, 2) + '\n');

    // Grading: save diff, reset test_globs, copy hidden/, run hidden_cmd & suite_cmd
    const porcelain = git(ws, 'status', '--porcelain', '-uall').stdout;
    git(ws, 'add', '-A');
    put('agent.diff', git(ws, 'diff', '--cached', 'HEAD', '--binary').stdout);
    git(ws, 'reset', '-q');
    const plan = L.planTestReset(porcelain, task.test_globs);
    const tests_reset = [];
    for (const f of plan.restore) { if (git(ws, 'checkout', 'HEAD', '--', f).status === 0) tests_reset.push(`restored ${f}`); }
    for (const f of plan.remove) { fs.rmSync(path.join(ws, f), { force: true }); tests_reset.push(`deleted ${f}`); }
    copyTree(path.join(task._dir, 'hidden'), ws);

    const gradeCmd = (cmd) => L.runWithRetry(() => runProc(L.substWs(cmd, ws), [], { cwd: ws, env, timeoutMs: 10 * 60 * 1000, shell: true }));
    const hid = await gradeCmd(task.hidden_cmd);
    put('grade-hidden.txt', L.formatAttempts(hid.attempts));
    const suite = await gradeCmd(task.suite_cmd);
    put('grade-suite.txt', L.formatAttempts(suite.attempts));
    const grade = L.decideGrade(hid.result, suite.result);

    const leak = L.scanLeaks(transcript, task, { benchmarksDir: HERE, templatesDir: ctx.opts.templatesDir, cacheDir: CACHE, cellRoot: root });
    // agy and codex run on subscription/plan logins: USD cost is N/A, tokens are the measure.
    const isPlanLogin = isAgy || ctx.opts.agent === 'codex';
    const cost_total_usd = isPlanLogin ? 0 : tkmStats.ledger_cost_usd > 0 ? tkmStats.ledger_cost_usd : L.estimateTokenCostUsd(usage, ctx.opts.model);

    let out = {
      arm,
      features,
      tkm_config: tkmConfig,
      task: task.id,
      run,
      account: account.name,
      agent: ctx.opts.agent,
      model: ctx.opts.model,
      tkm_version: tkmVersion,
      hook_shim: hookShim,
      cost_usd: isAgy ? 'N/A (subscription login)' : ctx.opts.agent === 'codex' ? 'N/A (plan login)' : undefined,
      ...(codexMetrics ? { codex: codexMetrics } : {}),
      conversation_id: parsed.conversation_id,
      frozen: ctx.frozen,
      dry_run: ctx.opts.dryRun,
      started: started.toISOString(),
      duration_s,
      exit_code: proc.exit,
      agent_status: parsed.status,
      timed_out: proc.timedOut,
      is_error: parsed.is_error || proc.exit !== 0,
      usage,
      num_turns: parsed.num_turns,
      cost_total_usd,
      quota_used_pct: null,
      tokenimum: tkmStats,
      ...grade,
      grade_attempts: { hidden: hid.attempts.length, suite: suite.attempts.length },
      flaky: hid.flaky || suite.flaky,
      invalid: leak.invalid,
      invalid_reasons: leak.reasons,
      tests_reset,
    };
    out = P.applyPolicy(out, { stderr: proc.stderr, stdout: proc.stdout, exit_code: proc.exit });

    for (const f of walk(cellDir, () => true)) {
      if (L.findSecret(fs.readFileSync(f, 'utf8'), secrets)) {
        throw new Error(`SECRET would remain in ${path.relative(ctx.opts.out, f)}; cell aborted`);
      }
    }
    put('cell.json', JSON.stringify(out, null, 2) + '\n');
    return out;
  } catch (e) {
    e.message = L.redact(e.message, secrets);
    throw e;
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
    fs.rmSync(rtDir, { recursive: true, force: true });
  }
}

function resolveAccounts({ agent, accountsArg, accountsFile, soAccountsDir = SO_ACCOUNTS_DIR, realHome = REAL_HOME, allowSingleAccount = false }) {
  const isFile = accountsArg && (accountsArg.endsWith('.json') || (accountsFile && fs.existsSync(accountsFile) && fs.statSync(accountsFile).isFile()));
  if (isFile || !accountsArg) {
    if (!accountsFile || !fs.existsSync(accountsFile)) die(`accounts file not found: ${accountsFile} (copy accounts.json.example)`);
    return L.selectAccounts(JSON.parse(fs.readFileSync(accountsFile, 'utf8')), allowSingleAccount);
  }
  const accounts = accountsArg.split(',').map((n) => n.trim()).filter(Boolean).map((n) => {
    const f = path.join(soAccountsDir, `${n}.toml`);
    if (!fs.existsSync(f)) die(`no so account config for ${n}: ${f}`);
    const a = AGY.parseAccountToml(fs.readFileSync(f, 'utf8'));
    if (a.harness !== agent || !a.home) die(`${n}: not a ${agent} account with a home (${f})`);
    const home = L.expandHome(a.home, realHome);
    if (agent === 'codex') return { name: n, codex_home: home };
    return { name: n, home, binary: a.binary ? L.expandHome(a.binary, realHome) : null };
  });
  return L.selectAccounts(accounts, allowSingleAccount);
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const armsConfig = opts.armsFile ? JSON.parse(fs.readFileSync(opts.armsFile, 'utf8')) : null;
  const arms = L.parseArmsSpec(opts.arm, opts.agent, armsConfig);
  const allIds = listTaskIds(opts.tasksDir);
  const ids = L.selectTasks(opts.tasks, allIds, loadSets(opts.tasksDir));
  if (!ids.length) die('no tasks selected');
  const tasks = ids.map((id) => loadTask(opts.tasksDir, id));
  if (opts.agent === 'agy' && opts.estimate) for (const t of tasks) t.est_tokens = AGY.TOKEN_PROFILE[t.session_kind || 'short'] || AGY.TOKEN_PROFILE.short;

  let accounts;
  const isAgy = opts.agent === 'agy';
  const useRounds = isAgy || opts.agent === 'codex';
  if (opts.dryRun && isAgy) {
    accounts = ['agy-d1', 'agy-d2', 'agy-d3', 'agy-d4'].map((name) => ({ name, home: `/tmp/${name}` }));
  } else if (opts.dryRun && opts.agent === 'codex') {
    accounts = [
      { name: 'dry-acct-a', codex_home: '/tmp/dry-a' },
      { name: 'dry-acct-b', codex_home: '/tmp/dry-b' },
    ];
  } else if (opts.estimate && opts.agent === 'codex' && !opts.accountsArg && !fs.existsSync(opts.accountsFile)) {
    accounts = [{ name: 'account-a' }, { name: 'account-b' }];
  } else if (isAgy && !opts.accountsArg) {
    die('--accounts agy-1,agy-2,... is required for --agent agy');
  } else if (opts.dryRun) {
    accounts = [
      { name: 'dry-acct-a', codex_home: '/tmp/dry-a' },
      { name: 'dry-acct-b', codex_home: '/tmp/dry-b' },
    ];
  } else {
    accounts = resolveAccounts({
      agent: opts.agent,
      accountsArg: opts.accountsArg,
      accountsFile: opts.accountsFile,
      allowSingleAccount: opts.allowSingleAccount,
    });
  }

  if (opts.estimate) {
    const est = L.estimateRun({ tasks, arms, agent: opts.agent, armsConfig, runs: opts.runs, accounts, model: opts.model, prices: opts.prices });
    if (isAgy) est.wall = { ...AGY.estimateWall({ tasks, arms, runs: opts.runs, accounts, parallel: opts.parallel, armsConfig }), parallel: opts.parallel };
    console.log(renderEstimate(est));
    return;
  }

  if (useRounds && !opts.dryRun && !opts.tkmBinDir) die('tkm release binaries not found: pass --tkm-bin-dir <dir with tkm, tkmd, tkm-hook>');
  const fz = checkFrozen();
  if (!fz.ok && !opts.allowUnfrozen) {
    console.error(`run.js: refusing to run: ${fz.reason}\n(--allow-unfrozen for development only)`);
    process.exit(1);
  }

  if (opts.dryRun) {
    makeToyTemplate(opts.templatesDir);
  }

  fs.mkdirSync(opts.out, { recursive: true });
  const ctx = { opts, frozen: fz.ok ? fz.sha256 : false };
  const matrix = L.buildMatrix({ arms, tasks, runs: opts.runs, accounts, agent: opts.agent, armsConfig });
  const todo = matrix.filter((c) => !fs.existsSync(path.join(opts.out, `${c.arm}__${c.task.id}__r${c.run}`, 'cell.json')));
  console.log(`matrix: ${todo.length} cell(s) to run (${matrix.length - todo.length} already done), tkm=${opts.tkmBinDir || 'unavailable'}`);

  let failed = 0;
  let guardStopped = false;
  const queue = todo.slice();
  const completed = [];
  if (useRounds) {
    const pool = isAgy ? 'gemini' : 'default';
    const snapshot = (ns) => {
      const r = spawnSync(opts.soBin, ['account', 'list', '--json'], { encoding: 'utf8', timeout: 60000 });
      let list = [];
      try { list = JSON.parse(r.stdout); } catch (_) { /* leaves every account missing -> guard stops */ }
      return AGY.accountSnapshot(list, ns, pool);
    };
    const qlog = path.join(opts.out, 'quota.jsonl');
    const logQuota = (rec) => fs.appendFileSync(qlog, JSON.stringify({ at: new Date().toISOString(), ...rec }) + '\n');
    let round = 0;
    while (queue.length) {
      const batch = AGY.nextBatch(queue, opts.parallel);
      const bnames = batch.map((c) => c.account.name);
      round++;
      const st = fs.statfsSync(opts.out);
      const dGuard = L.diskGuard(Number(st.bavail) * Number(st.bsize), { minFreeGb: opts.minFreeGb });
      if (!dGuard.ok) {
        logQuota({ event: 'guard_stop', reason: 'disk', round, free_gb: dGuard.free_gb, min_free_gb: opts.minFreeGb, reasons: [dGuard.message] });
        console.error(`DISK GUARD: stopping before round ${round}: ${dGuard.message}`);
        guardStopped = true;
        break;
      }
      const before = snapshot(bnames);
      const guard = AGY.quotaGuard(before, bnames, { minWeeklyPct: opts.minWeeklyPct });
      if (!guard.ok) {
        logQuota({ event: 'guard_stop', round, accounts: bnames, before, reasons: guard.reasons });
        console.error(`QUOTA GUARD: stopping before round ${round}: ${guard.reasons.join('; ')}`);
        guardStopped = true;
        break;
      }
      for (const c of batch) queue.splice(queue.indexOf(c), 1);
      const tags = batch.map((c) => `${c.arm}/${c.task.id}/r${c.run}[${c.account.name}]`);
      console.log(`round ${round}: ${tags.join(' ')} (${queue.length} cell(s) queued after this round)`);
      let fatal = false;
      const results = await Promise.all(batch.map(async (c, i) => {
        try { return await runCell(c, ctx); } catch (e) {
          failed++;
          console.error(`${tags[i]} ERROR ${e.message}`);
          if (e.fatal) fatal = true;
          return null;
        }
      }));
      const after = snapshot(bnames);
      const delta = AGY.quotaDelta(before, after);
      logQuota({ event: 'batch', round, cells: tags, before, after, used: delta });
      batch.forEach((c, i) => {
        const r = results[i];
        if (!r) return;
        const q = { before: before[c.account.name], after: after[c.account.name], used: delta[c.account.name], round, parallel_in_round: batch.length, shared_account_note: 'delta includes any other so runs active on the account' };
        r.quota = q;
        r.quota_used_pct = q.used.weekly_used_pct;
        fs.writeFileSync(path.join(opts.out, `${c.arm}__${c.task.id}__r${c.run}`, 'cell.json'), JSON.stringify(r, null, 2) + '\n');
        completed.push(r);
        console.log(`${tags[i]} ${r.pass ? 'PASS' : 'FAIL'}${r.invalid ? ' INVALID' : ''} tokens=${r.usage.total_tokens} wk-quota=${q.used.weekly_used_pct}pp ${r.duration_s}s`);
      });
      if (fatal) { queue.length = 0; }
    }
  } else await Promise.all(Array.from({ length: Math.min(opts.parallel, queue.length || 1) }, async () => {
    while (queue.length) {
      const c = queue.shift();
      const tag = `${c.arm}/${c.task.id}/r${c.run}[${c.account.name}]`;
      try {
        const r = await runCell(c, ctx);
        completed.push(r);
        console.log(`${tag} ${r.pass ? 'PASS' : 'FAIL'}${r.invalid ? ' INVALID' : ''} $${r.cost_total_usd.toFixed(4)} ${r.duration_s}s`);
      } catch (e) {
        failed++;
        console.error(`${tag} ERROR ${e.message}`);
        if (e.fatal) queue.length = 0;
      }
    }
  }));

  if (opts.dryRun || useRounds) {
    const cells = matrix.map((c) => {
      const f = path.join(opts.out, `${c.arm}__${c.task.id}__r${c.run}`, 'cell.json');
      return fs.existsSync(f) ? JSON.parse(fs.readFileSync(f, 'utf8')) : null;
    }).filter(Boolean);
    const md = render(L.aggregate(cells), { agent: opts.agent, armsConfig });
    fs.writeFileSync(path.join(opts.out, 'RESULTS.md'), md + '\n');
    console.log('\n' + md);
  }

  console.log(`done -> ${opts.out}${failed ? ` (${failed} cell(s) errored)` : ''}${guardStopped ? ' (STOPPED by quota guard; rerun the same command to resume)' : ''}`);
  process.exit(guardStopped ? 3 : failed ? 1 : 0);
}

module.exports = { parseArgs, loadTask, resolveAccounts };
if (require.main === module) main().catch((e) => { console.error(e.stack || e.message); process.exit(1); });
