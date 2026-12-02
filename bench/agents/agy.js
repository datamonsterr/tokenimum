'use strict';
// Pure helpers for running the benchmark on Antigravity CLI (`agy`) subscription accounts.
// No I/O except nothing: tests cover every decision (usage parsing, quota guard, batching).

const AGY_AUTH_FILES = [
  '.gemini/antigravity-cli/antigravity-oauth-token',
  '.gemini/antigravity-cli/installation_id',
  '.config/antigravity/credential-user-scope',
];
// Files whose string values are redacted from every saved artifact.
const AGY_SECRET_FILES = ['.gemini/antigravity-cli/antigravity-oauth-token'];
const DEFAULT_MODEL = 'gemini-4-hydrogen-high';
const MIN_WEEKLY_PCT = 20;

const ZERO_USAGE = { input_tokens: 0, cached_input_tokens: 0, output_tokens: 0, thinking_tokens: 0, total_tokens: 0 };

// `agy -p ... --output-format json` prints one JSON object:
// { conversation_id, status, response, duration_seconds, num_turns, usage: { input_tokens, output_tokens,
//   thinking_tokens, cache_read_tokens, total_tokens } }. input_tokens excludes cache reads.
function parseAgyOutput(stdout) {
  const lines = String(stdout || '').split('\n').map((l) => l.trim()).filter(Boolean);
  for (let i = lines.length - 1; i >= 0; i--) {
    let o;
    try { o = JSON.parse(lines[i]); } catch (_) { continue; }
    if (!o || typeof o !== 'object' || Array.isArray(o) || !('status' in o)) continue;
    const u = o.usage || {};
    const n = (x) => Number(x) || 0;
    return {
      status: String(o.status),
      is_error: String(o.status).toUpperCase() !== 'SUCCESS',
      conversation_id: o.conversation_id || null,
      duration_s: typeof o.duration_seconds === 'number' ? o.duration_seconds : null,
      num_turns: n(o.num_turns),
      response: typeof o.response === 'string' ? o.response : '',
      usage: { input: n(u.input_tokens), output: n(u.output_tokens), thinking: n(u.thinking_tokens), cache_read: n(u.cache_read_tokens), total: n(u.total_tokens) },
    };
  }
  return { status: 'NO_OUTPUT', is_error: true, conversation_id: null, duration_s: null, num_turns: 0, response: '', usage: null };
}

// Codex-shaped record: input_tokens includes cache reads so cached <= input; total = input + cache + output.
function normalizeUsage({ input = 0, cache_read = 0, output = 0, thinking = 0 }) {
  return {
    input_tokens: input + cache_read,
    cached_input_tokens: cache_read,
    output_tokens: output,
    thinking_tokens: thinking,
    total_tokens: input + cache_read + output,
  };
}

function agyUsage(parsed) {
  if (!parsed || !parsed.usage) return { ...ZERO_USAGE };
  return normalizeUsage(parsed.usage);
}

function eachRecord(jsonl, fn) {
  for (const line of String(jsonl || '').split('\n')) {
    if (!line.trim()) continue;
    let r;
    try { r = JSON.parse(line); } catch (_) { continue; }
    if (r && typeof r === 'object') fn(r);
  }
}

// Fallback when the json result is missing (timeout, crash): sum the session transcript.
function usageFromTranscript(jsonl) {
  const t = { input: 0, cache_read: 0, output: 0, thinking: 0 };
  eachRecord(jsonl, (r) => {
    if (r.type !== 'PLANNER_RESPONSE') return;
    t.input += Number(r.input_tokens) || 0;
    t.cache_read += Number(r.cache_read_tokens) || 0;
    t.output += Number(r.output_tokens) || 0;
  });
  return normalizeUsage(t);
}

const WEB_TOOLS = /read_url|search_web|web_search|browser|fetch/i;
const SHELL_TOOLS = /run_command|shell|bash|terminal/i;

// Appends leak-scan segments for one agy transcript record. `state.queue` pairs GENERIC results with calls.
function agySegments(r, segs, state) {
  if (r.type === 'PLANNER_RESPONSE' && Array.isArray(r.tool_calls)) {
    for (const tc of r.tool_calls) {
      const name = String((tc && tc.name) || '');
      const args = (tc && tc.args) || {};
      let tool = name, command = '';
      if (SHELL_TOOLS.test(name)) { tool = 'Bash'; command = String(args.CommandLine || args.command || ''); }
      else if (WEB_TOOLS.test(name)) tool = /search/i.test(name) ? 'WebSearch' : 'WebFetch';
      state.queue.push(tool);
      segs.push({ kind: 'input', tool, command, text: command || JSON.stringify(args) });
    }
    return true;
  }
  if (r.type === 'GENERIC') {
    const tool = state.queue.shift() || '?';
    segs.push({ kind: 'output', tool, command: '', text: String(r.content || '') });
    return true;
  }
  return false;
}

// ── so account list ──────────────────────────────────────────────────────────
function parseHeadroom(s) {
  const str = String(s || '').trim().replace(/^[a-z0-9_-]+:\s*/i, '');
  if (!str) return { state: 'unknown', five_h_pct: null, weekly_pct: null };
  const state = str.split(/\s+/)[0];
  const f = /\b5h\s+(\d+(?:\.\d+)?)%/.exec(str);
  const w = /\bwk\s+(\d+(?:\.\d+)?)%/.exec(str);
  return { state, five_h_pct: f ? Number(f[1]) : null, weekly_pct: w ? Number(w[1]) : null };
}

// `so account list --json` -> { name: { state, five_h_pct, weekly_pct, active_runs } } for the named accounts.
function accountSnapshot(list, names, pool = 'gemini') {
  const byName = new Map((Array.isArray(list) ? list : []).map((a) => [a.name, a]));
  const snap = {};
  for (const n of names) {
    const a = byName.get(n);
    if (!a) { snap[n] = { state: 'missing', five_h_pct: null, weekly_pct: null, active_runs: null }; continue; }
    const h = a.headroom || {};
    const s = typeof h === 'string' ? h : (h[pool] !== undefined ? h[pool] : Object.values(h)[0]);
    snap[n] = { ...parseHeadroom(s), active_runs: a.active_runs == null ? null : a.active_runs };
  }
  return snap;
}

function quotaGuard(snapshot, names, { minWeeklyPct = MIN_WEEKLY_PCT } = {}) {
  const reasons = [];
  for (const n of names) {
    const s = snapshot[n];
    if (!s) { reasons.push(`${n}: not in the account snapshot`); continue; }
    if (s.state !== 'ok') { reasons.push(`${n}: state ${s.state} (need ok)`); continue; }
    if (s.weekly_pct == null) { reasons.push(`${n}: weekly headroom unknown`); continue; }
    if (s.weekly_pct < minWeeklyPct) reasons.push(`${n}: weekly headroom ${s.weekly_pct}% < ${minWeeklyPct}%`);
  }
  return { ok: reasons.length === 0, reasons };
}

function quotaDelta(before, after) {
  const d = (a, b) => (typeof a === 'number' && typeof b === 'number' ? Math.round((a - b) * 100) / 100 : null);
  const out = {};
  for (const n of Object.keys(before || {})) {
    const b = before[n] || {}, a = (after || {})[n] || {};
    out[n] = { weekly_used_pct: d(b.weekly_pct, a.weekly_pct), five_h_used_pct: d(b.five_h_pct, a.five_h_pct) };
  }
  return out;
}

// One round: up to `parallel` cells, at most one per account (so cap = 1), in matrix order.
function nextBatch(todo, parallel) {
  const used = new Set();
  const batch = [];
  for (const c of todo) {
    if (batch.length >= parallel) break;
    if (used.has(c.account.name)) continue;
    used.add(c.account.name);
    batch.push(c);
  }
  return batch;
}

// ── accounts and invocation ──────────────────────────────────────────────────
function parseAccountToml(text) {
  const out = {};
  for (const line of String(text || '').split('\n')) {
    const m = /^\s*(name|harness|home|binary)\s*=\s*"([^"]*)"\s*$/.exec(line);
    if (m) out[m[1]] = m[2];
  }
  return out;
}

function agyArgs({ prompt, model = DEFAULT_MODEL, timeoutMin }) {
  const a = ['-p', prompt, '--output-format', 'json', '--dangerously-skip-permissions', '--model', model];
  if (timeoutMin) a.push('--print-timeout', `${timeoutMin}m`);
  return a;
}

// Expected minutes per cell by session kind (agent work + grading). Idle waits are inside the long kinds.
const DEFAULT_MINUTES = { short: 8, long_5m: 14, long_1h: 72 };
// Token profile per cell (input includes cache reads). `short` is calibrated on three real pilot cells
// (1.21M-1.57M total, ~88% cache reads); the long kinds are scaled guesses until measured.
const TOKEN_PROFILE = {
  short: { input_tokens: 1_330_000, cached_input_tokens: 1_200_000, output_tokens: 24_000 },
  long_5m: { input_tokens: 2_000_000, cached_input_tokens: 1_800_000, output_tokens: 36_000 },
  long_1h: { input_tokens: 3_400_000, cached_input_tokens: 3_100_000, output_tokens: 60_000 },
};

function estimateWall({ tasks, arms, runs, accounts, parallel, agent = 'agy', armsConfig = null, minutes = DEFAULT_MINUTES }) {
  const L = require('./lib');
  const kind = (t) => t.session_kind || (t.timeout_min >= 60 ? 'long_1h' : 'short');
  const matrix = L.buildMatrix({ arms, tasks, runs, accounts, agent, armsConfig });
  const queue = matrix.slice();
  let wall = 0, rounds = 0;
  while (queue.length) {
    const batch = nextBatch(queue, parallel);
    for (const c of batch) queue.splice(queue.indexOf(c), 1);
    wall += Math.max(...batch.map((c) => minutes[kind(c.task)] || minutes.short));
    rounds++;
  }
  const serial = matrix.reduce((s, c) => s + (minutes[kind(c.task)] || minutes.short), 0);
  return { cells: matrix.length, rounds, wall_min: wall, serial_min: serial, minutes };
}

// Points tokenimum's hook commands at the shim and an absolute tkm-hook (agy's hook PATH is not the cell PATH).
function rewriteHooks(cfg, { node, shim, tkmHook }) {
  const out = JSON.parse(JSON.stringify(cfg));
  const section = out.tokenimum || {};
  for (const hooks of Object.values(section)) {
    for (const h of Array.isArray(hooks) ? hooks : []) {
      if (typeof h.command === 'string' && /^tkm-hook\s/.test(h.command)) h.command = `${node} ${shim} ${tkmHook} ${h.command.replace(/^tkm-hook\s+/, '')}`;
    }
  }
  return out;
}

const transcriptRel = (id) => `.gemini/antigravity-cli/brain/${id}/.system_generated/logs/transcript_full.jsonl`;

module.exports = {
  AGY_AUTH_FILES, AGY_SECRET_FILES, DEFAULT_MODEL, MIN_WEEKLY_PCT,
  parseAgyOutput, agyUsage, normalizeUsage, usageFromTranscript, agySegments,
  parseHeadroom, accountSnapshot, quotaGuard, quotaDelta, nextBatch,
  parseAccountToml, agyArgs, transcriptRel, estimateWall, DEFAULT_MINUTES, TOKEN_PROFILE, rewriteHooks,
};
