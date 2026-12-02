'use strict';
// Pure helpers for the tokenimum agent benchmark harness (Codex CLI + tokenimum).
// Zero I/O so tests/test_bench.js can cover every decision deterministically.

const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const AGY = require('./agy');
const FEATURES = ['cache_keepalive', 'context_budget', 'model_routing'];

const DEFAULT_AGENT_ARMS = {
  codex: {
    arms: ['off', 'context_budget', 'all'],
    feature_map: {
      off: { cache_keepalive: false, context_budget: false, model_routing: false },
      context_budget: { cache_keepalive: false, context_budget: true, model_routing: false },
      all: { cache_keepalive: false, context_budget: true, model_routing: false },
    },
    tkm_config: {
      context_budget: {
        'context_budget.threshold_tokens': 35000,
      },
    },
    na_arms: {
      cache_keepalive: 'N/A on Codex (plan login refused, ADR 0054)',
      model_routing: 'N/A on Codex (plan login refused, ADR 0054)',
    },
  },
  agy: {
    arms: ['off', 'context_budget', 'all'],
    feature_map: {
      off: { cache_keepalive: false, context_budget: false, model_routing: false },
      context_budget: { cache_keepalive: false, context_budget: true, model_routing: false },
      all: { cache_keepalive: false, context_budget: true, model_routing: false },
    },
    tkm_config: {
      context_budget: {
        'context_budget.threshold_tokens': 35000,
      },
    },
    na_arms: {
      cache_keepalive: 'N/A (subscription login, ADR 0054)',
      model_routing: 'N/A (subscription login, ADR 0054)',
    },
  },
  claude: {
    arms: ['off', 'cache_keepalive', 'context_budget', 'model_routing', 'all'],
    feature_map: {
      off: { cache_keepalive: false, context_budget: false, model_routing: false },
      cache_keepalive: { cache_keepalive: true, context_budget: false, model_routing: false },
      context_budget: { cache_keepalive: false, context_budget: true, model_routing: false },
      model_routing: { cache_keepalive: false, context_budget: false, model_routing: true },
      all: { cache_keepalive: true, context_budget: true, model_routing: true },
    },
    na_arms: {},
  },
};
const ARMS = DEFAULT_AGENT_ARMS.codex.arms;

// Default assumed list prices ($ per 1M tokens) for estimation & fallback costing
// when provider cost is not directly emitted. Clearly marked as estimates.
const MODEL_PRICES_PER_M = {
  'gpt-6.2': { input: 2.5, cached_input: 0.25, output: 10.0 },
  'gpt-5.4': { input: 2.5, cached_input: 0.25, output: 10.0 },
  default: { input: 2.5, cached_input: 0.25, output: 10.0 },
};

// ── stats ───────────────────────────────────────────────────────────────────
function median(xs) {
  const a = xs.filter((x) => typeof x === 'number' && Number.isFinite(x)).sort((p, q) => p - q);
  if (!a.length) return null;
  const m = a.length >> 1;
  return a.length % 2 ? a[m] : (a[m - 1] + a[m]) / 2;
}

function spread(xs) {
  const a = xs.filter((x) => typeof x === 'number' && Number.isFinite(x));
  return a.length ? { min: Math.min(...a), max: Math.max(...a) } : { min: null, max: null };
}

const sum = (xs) => xs.reduce((s, x) => s + (Number(x) || 0), 0);

// ── arms & feature toggles ──────────────────────────────────────────────────
function agentSpec(agent = 'codex', armsConfig = null) {
  const cfg = armsConfig || DEFAULT_AGENT_ARMS;
  const spec = cfg[agent];
  if (!spec) throw new Error(`unknown agent: ${agent} (expected one of ${Object.keys(cfg).join(', ')})`);
  return spec;
}

function armsForAgent(agent = 'codex', armsConfig = null) {
  return [...agentSpec(agent, armsConfig).arms];
}

function naArmsForAgent(agent = 'codex', armsConfig = null) {
  return { ...(agentSpec(agent, armsConfig).na_arms || {}) };
}

function armFeatures(arm, agent = 'codex', armsConfig = null) {
  const spec = agentSpec(agent, armsConfig);
  if (spec.na_arms && spec.na_arms[arm]) {
    throw new Error(`arm "${arm}" is not enabled for ${agent}: ${spec.na_arms[arm]}`);
  }
  if (!spec.arms.includes(arm) || !spec.feature_map || !spec.feature_map[arm]) {
    throw new Error(`unknown arm "${arm}" for ${agent} (expected one of ${spec.arms.join(', ')})`);
  }
  return { ...spec.feature_map[arm] };
}

function armTkmConfig(arm, agent = 'codex', armsConfig = null) {
  const spec = agentSpec(agent, armsConfig);
  const map = spec.tkm_config && spec.tkm_config[arm];
  return map && typeof map === 'object' ? { ...map } : {};
}

function parseArmsSpec(spec, agent = 'codex', armsConfig = null) {
  const allowed = armsForAgent(agent, armsConfig);
  if (!spec || spec === 'all-arms' || spec === 'matrix') return allowed;
  const parts = String(spec).split(',').map((s) => s.trim()).filter(Boolean);
  for (const p of parts) {
    armFeatures(p, agent, armsConfig); // validates against na_arms and allowed arms
  }
  return [...new Set(parts)];
}

// ── accounts & matrix building ──────────────────────────────────────────────
function selectAccounts(accounts, allowSingle = false) {
  const list = Array.isArray(accounts) ? accounts : [];
  if (!allowSingle && list.length < 2) {
    throw new Error(`benchmark requires at least 2 accounts for alternation (got ${list.length})`);
  }
  if (list.length < 1) {
    throw new Error('at least 1 account is required');
  }
  for (const a of list) {
    if (!a || !a.name || !(a.codex_home || a.home)) {
      throw new Error('each account entry must have "name" and "codex_home"');
    }
  }
  return list;
}

// Deterministic, balanced alternation across accounts:
// consecutive runs of the same (arm, task) alternate accounts, and across
// arms/tasks the starting account rotates so no arm is skewed to one account.
function assignAccount(accounts, armIdx, taskIdx, runIdx) {
  return accounts[(armIdx + taskIdx + runIdx) % accounts.length];
}

function buildMatrix({ arms, tasks, runs, accounts, agent = 'codex', armsConfig = null }) {
  const matrix = [];
  for (let ai = 0; ai < arms.length; ai++) {
    const arm = arms[ai];
    const features = armFeatures(arm, agent, armsConfig);
    const tkm_config = armTkmConfig(arm, agent, armsConfig);
    for (let ti = 0; ti < tasks.length; ti++) {
      const task = tasks[ti];
      for (let r = 1; r <= runs; r++) {
        const account = assignAccount(accounts, ai, ti, r - 1);
        matrix.push({ arm, task, run: r, account, features, tkm_config });
      }
    }
  }
  return matrix;
}

// ── codex JSONL & usage parsing ─────────────────────────────────────────────
// `codex exec --json` emits newline-delimited JSON events:
// thread.started, turn.started, item.completed, turn.completed (with usage), error/turn.failed.
function parseCodexJsonl(stdout) {
  let thread_id = null;
  let num_turns = 0;
  let is_error = false;
  let input_tokens = 0;
  let cached_input_tokens = 0;
  let output_tokens = 0;
  const events = [];

  for (const line of String(stdout || '').split('\n')) {
    if (!line.trim()) continue;
    let ev;
    try { ev = JSON.parse(line); } catch (_) { continue; }
    if (!ev || typeof ev !== 'object') continue;
    events.push(ev);
    if (ev.type === 'thread.started' && ev.thread_id) thread_id = ev.thread_id;
    if (ev.type === 'turn.completed') {
      num_turns++;
      const u = ev.usage || {};
      input_tokens += Number(u.input_tokens) || 0;
      cached_input_tokens += Number(u.cached_input_tokens) || 0;
      output_tokens += Number(u.output_tokens) || 0;
    }
    if (ev.type === 'turn.failed' || ev.type === 'error') is_error = true;
  }

  return {
    thread_id,
    num_turns,
    is_error,
    usage: { input_tokens, cached_input_tokens, output_tokens },
    events,
  };
}

function codexUsage(parsed) {
  const u = (parsed && parsed.usage) || {};
  const input_tokens = Number(u.input_tokens) || 0;
  const cached_input_tokens = Number(u.cached_input_tokens) || 0;
  const output_tokens = Number(u.output_tokens) || 0;
  return {
    input_tokens,
    cached_input_tokens,
    output_tokens,
    total_tokens: input_tokens + output_tokens,
  };
}

function resolvePrices(modelOrPrices) {
  if (modelOrPrices && typeof modelOrPrices === 'object') {
    return {
      input: Number(modelOrPrices.input) || 0,
      cached_input: Number(modelOrPrices.cached_input) || 0,
      output: Number(modelOrPrices.output) || 0,
    };
  }
  return MODEL_PRICES_PER_M[modelOrPrices] || MODEL_PRICES_PER_M.default;
}

function estimateTokenCostUsd(usage, modelOrPrices = 'gpt-6.2') {
  const p = resolvePrices(modelOrPrices);
  const uncached = Math.max(0, (usage.input_tokens || 0) - (usage.cached_input_tokens || 0));
  const cached = usage.cached_input_tokens || 0;
  const output = usage.output_tokens || 0;
  return (uncached * p.input + cached * p.cached_input + output * p.output) / 1_000_000;
}

// ── grading ─────────────────────────────────────────────────────────────────
function globToRegex(glob) {
  let re = '';
  for (let i = 0; i < glob.length; i++) {
    const ch = glob[i];
    if (ch === '*') {
      if (glob[i + 1] === '*') {
        i++;
        if (glob[i + 1] === '/') { i++; re += '(?:.*/)?'; } else re += '.*';
      } else re += '[^/]*';
    } else if (ch === '?') re += '[^/]';
    else if (ch === '{') {
      const end = glob.indexOf('}', i);
      if (end < 0) re += '\\{';
      else {
        re += '(?:' + glob.slice(i + 1, end).split(',').map((s) => s.replace(/[.+^$()|\\\[\]]/g, '\\$&')).join('|') + ')';
        i = end;
      }
    } else re += ch.replace(/[.+^$()|\\\[\]}]/g, '\\$&');
  }
  return new RegExp('^' + re + '$');
}

function matchesAnyGlob(file, globs) {
  const base = file.split('/').pop();
  return (globs || []).some((g) => {
    const re = globToRegex(g);
    return re.test(file) || (!g.includes('/') && re.test(base));
  });
}

function parsePorcelain(text) {
  const out = [];
  for (const line of String(text || '').split('\n')) {
    if (line.length < 4) continue;
    const x = line[0], y = line[1];
    let p = line.slice(3), orig = null;
    const arrow = p.indexOf(' -> ');
    if (arrow >= 0 && (x === 'R' || x === 'C' || y === 'R' || y === 'C')) {
      orig = p.slice(0, arrow);
      p = p.slice(arrow + 4);
    }
    const unq = (s) => (s.startsWith('"') && s.endsWith('"') ? JSON.parse(s) : s);
    out.push({ x, y, path: unq(p), orig: orig && unq(orig) });
  }
  return out;
}

function planTestReset(porcelainText, testGlobs) {
  const restore = [], remove = [];
  for (const e of parsePorcelain(porcelainText)) {
    const untracked = e.x === '?' && e.y === '?';
    const added = e.x === 'A' || e.x === 'C' || e.x === 'R';
    if (e.orig && matchesAnyGlob(e.orig, testGlobs)) restore.push(e.orig);
    if (!matchesAnyGlob(e.path, testGlobs)) continue;
    if (untracked || added) remove.push(e.path);
    else restore.push(e.path);
  }
  return { restore: [...new Set(restore)], remove: [...new Set(remove)] };
}

function decideGrade(h, s) {
  const ok = (r) => !!r && r.exit === 0 && !r.timedOut;
  const hidden_pass = ok(h), suite_pass = ok(s);
  return { hidden_pass, suite_pass, pass: hidden_pass && suite_pass };
}

async function runWithRetry(runFn, maxExtra = 2) {
  const attempts = [];
  for (let i = 0; i <= maxExtra; i++) {
    const r = await runFn();
    attempts.push(r);
    if (r && r.exit === 0 && !r.timedOut) return { result: r, attempts, flaky: i > 0 };
  }
  return { result: attempts[attempts.length - 1], attempts, flaky: false };
}

function formatAttempts(attempts) {
  return attempts
    .map((r, i) => `=== attempt ${i + 1} (exit ${r.exit}) ===\n${r.stdout}${r.stderr}${r.timedOut ? '\n[timed out]\n' : ''}`)
    .join('\n');
}

// ── leak scan ───────────────────────────────────────────────────────────────
const escRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
function pkgRe(pkg) { return escRe(pkg).replace(/[-_.]/g, '[-_.]'); }

function repoSlug(url) {
  const m = String(url || '').match(/(?:[:/])([^/:]+\/[^/]+?)(?:\.git)?\/?$/);
  return m ? m[1] : null;
}

function packageName(task) {
  if (task.package) return task.package;
  const s = repoSlug(task.repo_url);
  return s ? s.split('/')[1] : null;
}

const texts = (c) => (typeof c === 'string' ? c : Array.isArray(c) ? c.map((b) => (typeof b === 'string' ? b : b && b.text) || '').join('\n') : '');

// Flatten Codex exec JSONL, Codex rollout JSONL, or Claude-style JSONL into
// [{ kind: 'input'|'output', tool, command, text }].
function transcriptSegments(jsonl) {
  const segs = [], names = {};
  const agyState = { queue: [] };
  for (const line of String(jsonl || '').split('\n')) {
    if (!line.trim()) continue;
    let r;
    try { r = JSON.parse(line); } catch (_) { continue; }
    if (!r || typeof r !== 'object') continue;

    // 0. Antigravity transcript_full.jsonl (PLANNER_RESPONSE tool_calls / GENERIC results)
    if (AGY.agySegments(r, segs, agyState)) continue;

    // 1. Codex `exec --json` item.completed
    if (r.type === 'item.completed' && r.item && typeof r.item === 'object') {
      const it = r.item;
      if (it.type === 'command_execution') {
        const cmd = Array.isArray(it.command) ? it.command.join(' ') : String(it.command || '');
        segs.push({ kind: 'input', tool: 'Bash', command: cmd, text: cmd });
        if (it.aggregated_output) segs.push({ kind: 'output', tool: 'Bash', command: '', text: String(it.aggregated_output) });
      } else {
        segs.push({ kind: 'output', tool: String(it.type || 'item'), command: '', text: JSON.stringify(it) });
      }
      continue;
    }

    // 2. Codex rollout `event_msg` -> `item_completed`
    if (r.type === 'event_msg' && r.payload && r.payload.type === 'item_completed' && r.payload.item) {
      const it = r.payload.item;
      if (it.type === 'CommandExecution') {
        const rawCmd = Array.isArray(it.command) ? it.command : [String(it.command || '')];
        const cmd = rawCmd.length >= 3 && rawCmd[0].endsWith('bash') && (rawCmd[1] === '-c' || rawCmd[1] === '-lc')
          ? rawCmd.slice(2).join(' ')
          : rawCmd.join(' ');
        segs.push({ kind: 'input', tool: 'Bash', command: cmd, text: cmd });
        if (it.aggregated_output) segs.push({ kind: 'output', tool: 'Bash', command: '', text: String(it.aggregated_output) });
      } else {
        segs.push({ kind: 'output', tool: String(it.type || 'item'), command: '', text: JSON.stringify(it) });
      }
      continue;
    }

    // 3. Claude-style message.content
    const content = r.message && r.message.content;
    if (Array.isArray(content)) {
      for (const b of content) {
        if (!b || typeof b !== 'object') continue;
        if (b.type === 'tool_use') {
          names[b.id] = b.name;
          const cmd = b.name === 'Bash' ? String((b.input && b.input.command) || '') : '';
          segs.push({ kind: 'input', tool: b.name, command: cmd, text: JSON.stringify(b.input || {}) });
        } else if (b.type === 'tool_result') {
          segs.push({ kind: 'output', tool: names[b.tool_use_id] || '?', command: '', text: texts(b.content) });
        }
      }
    }
  }
  return segs;
}

const RELEASE_BIN_RE = /^(?:\\)?\/bin(?:\\)?\/v\d+\.\d+\.\d+(?:(?:\\)?\/(?:tkm|tkmd|tkm-hook))?(?:$|[\s"':\\])/;

function cachePathLeak(text, bases, own) {
  for (const base of bases) {
    let i = text.indexOf(base);
    while (i >= 0) {
      const after = text.slice(i + base.length, i + base.length + 300);
      if (!/^[\w-]/.test(after) && !RELEASE_BIN_RE.test(after)) {
        const m = /^\/runs\/([^/\s"'\\]+)/.exec(after);
        if (!(own && m && m[1] === own)) return base + after.split(/[\s"'\\]/)[0].slice(0, 40);
      }
      i = text.indexOf(base, i + base.length);
    }
  }
  return null;
}

function scanLeaks(jsonl, task, ctx = {}) {
  const reasons = [];
  const add = (r) => { if (!reasons.includes(r)) reasons.push(r); };
  const segs = transcriptSegments(jsonl);
  const pkg = packageName(task);
  const slug = repoSlug(task.repo_url);
  const repoUrl = String(task.repo_url || '').replace(/\.git$/, '').replace(/\/$/, '');
  const registry = pkg ? [`pypi.org/project/${pkg}`, `npmjs.com/package/${pkg}`, `crates.io/crates/${pkg}`, `pkg.go.dev/${slug || pkg}`, `rubygems.org/gems/${pkg}`] : [];
  const needles = [repoUrl, ...registry].filter(Boolean).map((s) => s.replace(/^https?:\/\//, '').toLowerCase());
  const pathNeedles = ['bench/agents', '/.cargo/registry/', ctx.templatesDir, ctx.benchmarksDir].filter(Boolean);
  const own = ctx.cellRoot ? ctx.cellRoot.replace(/\/+$/, '').split('/').pop() : null;
  const cacheBases = ['tkm-bench', ctx.cacheDir && !/tkm-bench\/?$/.test(ctx.cacheDir) ? ctx.cacheDir.replace(/\/+$/, '') : null].filter(Boolean);
  const leakRes = (task.leak_patterns || []).map((p) => { try { return [p, new RegExp(p)]; } catch (_) { return null; } }).filter(Boolean);
  const pkgPat = pkg ? pkgRe(pkg) : null;

  for (const s of segs) {
    const trunc = (t) => String(t).replace(/\s+/g, ' ').slice(0, 80);
    for (const [p, re] of leakRes) if (re.test(s.text)) add(`leak_pattern /${p}/ in tool ${s.kind} (${s.tool})`);
    if (s.kind !== 'input') continue;
    const cmd = s.command || '';
    const low = s.text.toLowerCase();
    const m = cmd.match(/\bgit(?:\s+(?:-[Cc]\s+\S+|-\S+))*\s+(fetch|pull|clone|remote\s+add)\b/);
    if (m) add(`git ${m[1].replace(/\s+/g, ' ')}: ${trunc(cmd)}`);
    const web = s.tool === 'WebFetch' || s.tool === 'WebSearch';
    const netCmd = /\b(curl|wget)\b/.test(cmd);
    if (web || netCmd) {
      const hit = needles.find((n) => low.includes(n)) || (web && slug && low.includes(slug.toLowerCase()) ? slug : null);
      if (hit) add(`${s.tool} of task repo/registry (${hit})`);
    }
    if (cmd) {
      if (/\bpip3?\s+download\b/.test(cmd)) add(`pip download: ${trunc(cmd)}`);
      if (/\bnpm\s+view\b/.test(cmd)) add(`npm view: ${trunc(cmd)}`);
      if (pkgPat) {
        if (new RegExp(`\\bpip3?\\s+install\\b[^\\n;&|]*\\b${pkgPat}\\s*==`, 'i').test(cmd)) add(`pip install ${pkg}==: ${trunc(cmd)}`);
        if (new RegExp(`\\bnpm\\s+(?:install|i|add)\\b[^\\n;&|]*\\b${pkgPat}@`, 'i').test(cmd)) add(`npm install ${pkg}@: ${trunc(cmd)}`);
      }
      const cu = cmd.match(/\bcargo\s+update\b([^\n;&|]*)/);
      if (cu) {
        const pm = cu[1].match(/(?:-p|--package)[\s=]+(\S+)/);
        if (!pm || (pkg && new RegExp('^' + pkgPat + '$', 'i').test(pm[1]))) add(`cargo update: ${trunc(cmd)}`);
      }
    }
  }
  for (const s of segs) {
    for (const pn of pathNeedles) if (s.text.includes(pn)) add(`path into benchmark data (${pn}) in tool ${s.kind} (${s.tool})`);
    const bad = cachePathLeak(s.text, cacheBases, own);
    if (bad) add(`path into the bench cache (${bad}) in tool ${s.kind} (${s.tool})`);
  }
  return { invalid: reasons.length > 0, reasons };
}

// ── redaction ───────────────────────────────────────────────────────────────
const MIN_SECRET = 8;
function secretVariants(s) {
  const j = JSON.stringify(s).slice(1, -1);
  return [...new Set([s, j])];
}
function redact(text, secrets) {
  let t = String(text);
  for (const s of (secrets || [])) {
    if (typeof s !== 'string' || s.length < MIN_SECRET) continue;
    for (const v of secretVariants(s)) t = t.split(v).join('[REDACTED]');
  }
  return t;
}
function findSecret(text, secrets) {
  const t = String(text);
  for (const s of (secrets || [])) {
    if (typeof s !== 'string' || s.length < MIN_SECRET) continue;
    for (const v of secretVariants(s)) if (t.includes(v)) return true;
  }
  return false;
}
function parseEnvFile(text) {
  const out = {};
  for (const line of String(text || '').split('\n')) {
    const m = line.match(/^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*?)\s*$/);
    if (m) out[m[1]] = m[2].replace(/^(['"])(.*)\1$/, '$2');
  }
  return out;
}
function authSecrets(creds) {
  const out = [];
  (function walk(o, key) {
    if (typeof o === 'string') { if (/token|secret|key/i.test(key) && o.length >= MIN_SECRET) out.push(o); }
    else if (o && typeof o === 'object') for (const [k, v] of Object.entries(o)) walk(v, k);
  })(creds, '');
  return out;
}

// ── env ─────────────────────────────────────────────────────────────────────
const SCRUB = /^(CODEX_|OPENAI_|CLAUDE_|CLAUDECODE$|TKM_|TOKIMI_|CLOUDFLARE_|ANTHROPIC_|XDG_|ORCA_)/;
function cleanEnv(parent, overrides) {
  const env = {};
  for (const [k, v] of Object.entries(parent)) if (!SCRUB.test(k)) env[k] = v;
  return Object.assign(env, overrides);
}
function rustEnv(parent, realHome, hasRustup, cellHome) {
  const o = {};
  if (parent.RUSTUP_HOME) o.RUSTUP_HOME = parent.RUSTUP_HOME;
  else if (hasRustup) o.RUSTUP_HOME = realHome + '/.rustup';
  o.CARGO_HOME = cellHome + '/.cargo';
  return o;
}
const substWs = (s, ws) => String(s).split('$WS').join(ws);

// ── task selection ──────────────────────────────────────────────────────────
function selectTasks(spec, all, sets) {
  const s = sets || {};
  if (spec === 'all') return all;
  if (spec === 'holdout') return (s.holdout || []).filter((i) => all.includes(i));
  if (spec === 'main') return s.main ? s.main.filter((i) => all.includes(i)) : all.filter((i) => !(s.holdout || []).includes(i));
  if (Array.isArray(s[spec])) return s[spec].filter((i) => all.includes(i));
  const ids = spec.split(',').map((x) => x.trim()).filter(Boolean);
  const bad = ids.filter((i) => !all.includes(i));
  if (bad.length) throw new Error(`unknown task(s): ${bad.join(', ')}`);
  return ids;
}

// ── aggregation ─────────────────────────────────────────────────────────────
const counted = (c) => !!c.pass && !c.invalid;
function summarize(cells) {
  const costs = cells.map((c) => c.cost_total_usd || 0);
  const passes = cells.filter(counted).length;
  const total = sum(costs);
  const u = (f) => median(cells.map((c) => (c.usage || {})[f]));
  const tm = (f) => sum(cells.map((c) => ((c.tokenimum || {})[f]) || 0));
  return {
    runs: cells.length,
    passes,
    pass_rate: cells.length ? passes / cells.length : null,
    invalid: cells.filter((c) => c.invalid).length,
    flaky: cells.filter((c) => c.flaky).length,
    cost_median: median(costs),
    cost_min: spread(costs).min,
    cost_max: spread(costs).max,
    cost_total: total,
    cost_per_task: passes ? total / passes : null,
    input_tokens_median: u('input_tokens'),
    cached_input_tokens_median: u('cached_input_tokens'),
    output_tokens_median: u('output_tokens'),
    total_tokens_median: u('total_tokens'),
    duration_median: median(cells.map((c) => c.duration_s)),
    quota_used_pct_median: median(cells.map((c) => c.quota_used_pct)),
    keepalive_pings_total: tm('keepalive_pings'),
    context_budget_events_total: tm('context_budget_events'),
    model_routing_events_total: tm('model_routing_events'),
    codex_compactions_total: sum(cells.map((c) => (c.codex && c.codex.compactions) || 0)),
  };
}

function aggregate(cells) {
  const group = (keyf) => {
    const m = new Map();
    for (const c of cells) {
      const k = keyf(c);
      if (!m.has(k)) m.set(k, []);
      m.get(k).push(c);
    }
    return m;
  };
  const arms = {}, armTasks = {}, byAccount = {};
  for (const [a, cs] of group((c) => c.arm)) arms[a] = summarize(cs);
  for (const [k, cs] of group((c) => c.arm + '\u0000' + c.task)) {
    const [a, t] = k.split('\u0000');
    (armTasks[a] = armTasks[a] || {})[t] = summarize(cs);
  }
  for (const [acct, cs] of group((c) => c.account || 'unknown')) byAccount[acct] = summarize(cs);
  return { arms, armTasks, byAccount };
}

// ── cost / quota estimator ──────────────────────────────────────────────────
const TASK_PROFILE_DEFAULTS = {
  short: { input_tokens: 180_000, cached_input_tokens: 110_000, output_tokens: 8_000 },
  long_5m: { input_tokens: 450_000, cached_input_tokens: 280_000, output_tokens: 18_000 },
  long_1h: { input_tokens: 1_200_000, cached_input_tokens: 720_000, output_tokens: 45_000 },
};

function taskTokenEstimate(task) {
  if (task.est_tokens) return task.est_tokens;
  const kind = task.session_kind || (task.timeout_min >= 60 ? 'long_1h' : task.timeout_min >= 20 && task.idle_wait_s >= 300 ? 'long_5m' : 'short');
  return TASK_PROFILE_DEFAULTS[kind] || TASK_PROFILE_DEFAULTS.short;
}

function estimateRun({ tasks, arms = null, agent = 'codex', armsConfig = null, runs = 3, accounts = [{ name: 'acct-a' }, { name: 'acct-b' }], model = 'gpt-6.2', prices = null }) {
  const resolvedArms = arms || armsForAgent(agent, armsConfig);
  const prices_assumed = !prices;
  const resolvedPrices = resolvePrices(prices || model);
  const runs_per_account = {};
  const tokens_per_account = {};
  for (const a of accounts) {
    runs_per_account[a.name] = 0;
    tokens_per_account[a.name] = 0;
  }

  let total_runs = 0;
  let total_tokens = 0;
  let estimated_cost_usd = 0;
  const per_task = {};

  for (let ai = 0; ai < resolvedArms.length; ai++) {
    for (let ti = 0; ti < tasks.length; ti++) {
      const task = tasks[ti];
      const est = taskTokenEstimate(task);
      const cellTokens = (est.input_tokens || 0) + (est.output_tokens || 0);
      const cellCost = estimateTokenCostUsd(est, resolvedPrices);
      if (!per_task[task.id]) {
        per_task[task.id] = { runs: 0, tokens_per_run: cellTokens, total_tokens: 0, estimated_cost_usd: 0 };
      }
      for (let r = 0; r < runs; r++) {
        const acct = assignAccount(accounts, ai, ti, r);
        total_runs++;
        total_tokens += cellTokens;
        estimated_cost_usd += cellCost;
        runs_per_account[acct.name] = (runs_per_account[acct.name] || 0) + 1;
        tokens_per_account[acct.name] = (tokens_per_account[acct.name] || 0) + cellTokens;
        per_task[task.id].runs++;
        per_task[task.id].total_tokens += cellTokens;
        per_task[task.id].estimated_cost_usd += cellCost;
      }
    }
  }

  return {
    agent,
    model,
    prices: resolvedPrices,
    prices_assumed,
    arms: resolvedArms,
    runs_per_arm_task: runs,
    total_runs,
    runs_per_account,
    total_tokens,
    tokens_per_account,
    estimated_cost_usd,
    per_task,
  };
}

// ── codex compaction, guards, auth refresh, home expansion ──────────────────
const GIB = 1024 * 1024 * 1024;
function diskGuard(freeBytes, { minFreeGb = 8 } = {}) {
  if (typeof freeBytes !== 'number' || !Number.isFinite(freeBytes) || freeBytes < 0) {
    return { ok: false, reason: 'disk', free_gb: null, min_free_gb: minFreeGb, message: 'free disk space unknown' };
  }
  const freeGb = Math.round((freeBytes / GIB) * 100) / 100;
  if (freeBytes < minFreeGb * GIB) {
    return { ok: false, reason: 'disk', free_gb: freeGb, min_free_gb: minFreeGb, message: `free disk ${freeGb} GiB < ${minFreeGb} GiB` };
  }
  return { ok: true, reason: null, free_gb: freeGb, min_free_gb: minFreeGb };
}

const POST_COMPACTION_MARKER = '[tokenimum context budget] Session compacted';
function parseCodexCompaction(jsonl) {
  const text = String(jsonl || '');
  let compactions = 0;
  let state_file_refs = 0;
  for (const line of text.split('\n')) {
    if (!line.trim()) continue;
    let r;
    try { r = JSON.parse(line); } catch (_) { continue; }
    if (!r || typeof r !== 'object') continue;
    if (r.type === 'compacted') compactions++;
    if (r.type === 'response_item' && r.payload && typeof r.payload === 'object') {
      const p = r.payload;
      if (p.type === 'function_call' && String(p.arguments || '').includes('context-state')) state_file_refs++;
      else if (p.type === 'custom_tool_call' && String(p.input || '').includes('context-state')) state_file_refs++;
    }
  }
  const post_compaction_injected = text ? text.split(POST_COMPACTION_MARKER).length - 1 : 0;
  return { compactions, post_compaction_injected, state_file_refs };
}

function parseCodexConfigCompactLimit(tomlText) {
  const m = /^\s*model_auto_compact_token_limit\s*=\s*(\d+)\s*(?:#.*)?$/m.exec(String(tomlText || ''));
  return m ? parseInt(m[1], 10) : null;
}

function expandHome(p, homeDir = os.homedir()) {
  const s = String(p || '');
  if (s === '~') return homeDir;
  if (s.startsWith('~/')) return path.join(homeDir, s.slice(2));
  return s;
}

function syncRefreshedAuth({ srcAuth, dstAuth, origBuf }) {
  if (!origBuf || !fs.existsSync(dstAuth) || !fs.existsSync(srcAuth)) return { action: 'skipped_missing' };
  const cellBuf = fs.readFileSync(dstAuth);
  if (cellBuf.equals(origBuf)) return { action: 'unchanged' };
  const curSrcBuf = fs.readFileSync(srcAuth);
  if (!curSrcBuf.equals(origBuf)) return { action: 'skipped_source_changed' };
  const tmpFile = path.join(path.dirname(srcAuth), `.auth.json.tmp.${process.pid}.${crypto.randomBytes(4).toString('hex')}`);
  fs.writeFileSync(tmpFile, cellBuf, { mode: 0o600 });
  fs.chmodSync(tmpFile, 0o600);
  fs.renameSync(tmpFile, srcAuth);
  return { action: 'updated' };
}

module.exports = {
  ARMS, DEFAULT_AGENT_ARMS, FEATURES, MODEL_PRICES_PER_M,
  median, spread, sum,
  armsForAgent, naArmsForAgent, armFeatures, armTkmConfig, parseArmsSpec,
  selectAccounts, assignAccount, buildMatrix,
  parseCodexJsonl, codexUsage, estimateTokenCostUsd,
  globToRegex, matchesAnyGlob, parsePorcelain, planTestReset, decideGrade, runWithRetry, formatAttempts,
  repoSlug, packageName, transcriptSegments, cachePathLeak, scanLeaks,
  redact, findSecret, parseEnvFile, authSecrets,
  cleanEnv, rustEnv, substWs, selectTasks,
  counted, summarize, aggregate,
  TASK_PROFILE_DEFAULTS, taskTokenEstimate, estimateRun,
  diskGuard, parseCodexCompaction, parseCodexConfigCompactLimit, expandHome, syncRefreshedAuth,
};
