#!/usr/bin/env node
'use strict';
// Aggregate raw cell.json results into Markdown or JSON tables.
// Usage: node bench/agents/aggregate.js <rawDir...> [--agent codex|claude] [--arms-config arms.json] [--json]
const fs = require('fs');
const path = require('path');
const { aggregate, naArmsForAgent } = require('./lib');

function loadCells(dirs) {
  const cells = [];
  for (const d of dirs) {
    if (!fs.existsSync(d)) { console.error(`no such dir: ${d}`); process.exit(2); }
    for (const e of fs.readdirSync(d, { withFileTypes: true })) {
      const f = path.join(d, e.name, 'cell.json');
      if (!e.isDirectory() || !fs.existsSync(f)) continue;
      cells.push(JSON.parse(fs.readFileSync(f, 'utf8')));
    }
  }
  return cells;
}

const usd = (x) => (x == null ? '-' : '$' + x.toFixed(4));
const num = (x) => (x == null ? '-' : String(Math.round(x)));
const pct = (x) => (x == null ? '-' : (x * 100).toFixed(0) + '%');
const qpct = (x) => (x == null ? '-' : x.toFixed(2) + '%');

const HEAD = ['runs', 'pass', 'pass rate', 'invalid', 'flaky', 'cost median', 'min-max', 'total', 'cost/task', 'in tok (med)', 'cached tok (med)', 'out tok (med)', 'total tok (med)', 'wall s (med)', 'quota (med)', 'keepalive pings', 'ctx budget ev', 'routing ev', 'codex compactions'];
const COSTNA = 'N/A';
// cost columns (cost median, min-max, total, cost/task) are N/A on subscription/plan logins (agy, codex).
const COST_COLS = [5, 6, 7, 8];
const rowFor = (na) => (s) => {
  const r = [
    s.runs, s.passes, pct(s.pass_rate), s.invalid, s.flaky,
    usd(s.cost_median), `${usd(s.cost_min)}-${usd(s.cost_max)}`, usd(s.cost_total), usd(s.cost_per_task),
    num(s.input_tokens_median), num(s.cached_input_tokens_median), num(s.output_tokens_median), num(s.total_tokens_median), num(s.duration_median),
    qpct(s.quota_used_pct_median), s.keepalive_pings_total, s.context_budget_events_total, s.model_routing_events_total, s.codex_compactions_total || 0,
  ];
  if (na) for (const i of COST_COLS) r[i] = 'N/A';
  return r;
};

const tbl = (first, head, rows, fn) => [
  `| ${[first, ...head].join(' | ')} |`,
  `|${' --- |'.repeat(head.length + 1)}`,
  ...rows.map(([k, s]) => `| ${[k, ...fn(s)].join(' | ')} |`),
].join('\n');

function render(agg, opts = {}) {
  const agent = opts.agent || 'codex';
  const row = rowFor(agent === 'agy' || agent === 'codex');
  const naArms = opts.naArms || naArmsForAgent(agent, opts.armsConfig || null);
  const arms = Object.entries(agg.arms).sort();
  const naRows = Object.entries(naArms)
    .filter(([a]) => !agg.arms[a])
    .sort()
    .map(([a, reason]) => `| ${a} | ${reason} | ${Array(HEAD.length - 1).fill('-').join(' | ')} |`);
  const armTable = [tbl('arm', HEAD, arms, row), ...naRows].join('\n');

  const rows = [];
  for (const a of Object.keys(agg.armTasks).sort()) {
    for (const t of Object.keys(agg.armTasks[a]).sort()) {
      rows.push([`${a} / ${t}`, agg.armTasks[a][t]]);
    }
  }
  const accts = Object.entries(agg.byAccount || {}).sort();
  return [
    '### Per arm', '', armTable, '',
    '### Per arm x task', '', tbl('arm / task', HEAD, rows, row), '',
    '### Per account', '', tbl('account', HEAD, accts, row), '',
    'pass = hidden tests and suite pass and run not invalid. cost/task = total cost of all runs (failed and invalid included) / passed runs. Token and quota columns are medians per run.',
  ].join('\n');
}

module.exports = { loadCells, render };

if (require.main === module) {
  const args = process.argv.slice(2);
  let json = false;
  let agent = 'codex';
  let armsConfig = fs.existsSync(path.join(__dirname, 'arms.json')) ? JSON.parse(fs.readFileSync(path.join(__dirname, 'arms.json'), 'utf8')) : null;
  const dirs = [];
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--json') json = true;
    else if (args[i] === '--agent') agent = args[++i];
    else if (args[i] === '--arms-config') armsConfig = JSON.parse(fs.readFileSync(path.resolve(args[++i]), 'utf8'));
    else dirs.push(args[i]);
  }
  if (!dirs.length) { console.error('usage: aggregate.js <rawDir...> [--agent codex|claude] [--arms-config arms.json] [--json]'); process.exit(2); }
  const agg = aggregate(loadCells(dirs));
  console.log(json ? JSON.stringify(agg, null, 2) : render(agg, { agent, armsConfig }));
}
