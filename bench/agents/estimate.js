#!/usr/bin/env node
'use strict';
// Cost and quota estimator for the tokenimum agent benchmark.
// Usage:
//   node bench/agents/estimate.js [--tasks main|all|id1,id2] [--arms all-arms|off,all] [--runs 3] [--accounts 2] [--model gpt-6.2] [--prices '{"input":2.5,"cached_input":0.25,"output":10}'] [--prices-file path.json] [--json]
const fs = require('fs');
const path = require('path');
const L = require('./lib');

function parseArgs(argv) {
  const o = {
    agent: 'codex',
    tasks: 'main',
    arms: 'all-arms',
    armsFile: fs.existsSync(path.join(__dirname, 'arms.json')) ? path.join(__dirname, 'arms.json') : null,
    runs: 3,
    accountsCount: 2,
    accountsFile: null,
    model: 'gpt-6.2',
    prices: null,
    pricesFile: fs.existsSync(path.join(__dirname, 'prices.json')) ? path.join(__dirname, 'prices.json') : null,
    tasksDir: path.join(__dirname, 'tasks'),
    json: false,
  };
  const need = (i) => {
    if (argv[i + 1] === undefined) { console.error(`${argv[i]} needs a value`); process.exit(2); }
    return argv[i + 1];
  };
  for (let i = 0; i < argv.length; i++) {
    switch (argv[i]) {
      case '--agent': o.agent = need(i++); break;
      case '--tasks': o.tasks = need(i++); break;
      case '--arms': o.arms = need(i++); break;
      case '--arms-config': o.armsFile = path.resolve(need(i++)); break;
      case '--runs': o.runs = Number(need(i++)); break;
      case '--accounts': {
        const v = need(i++);
        if (/^\d+$/.test(v)) o.accountsCount = Number(v);
        else o.accountsFile = path.resolve(v);
        break;
      }
      case '--model': o.model = need(i++); break;
      case '--prices': o.prices = JSON.parse(need(i++)); break;
      case '--prices-file': o.pricesFile = path.resolve(need(i++)); break;
      case '--tasks-dir': o.tasksDir = path.resolve(need(i++)); break;
      case '--json': o.json = true; break;
      default: console.error(`unknown arg: ${argv[i]}`); process.exit(2);
    }
  }
  if (!o.prices && o.pricesFile) {
    const raw = JSON.parse(fs.readFileSync(o.pricesFile, 'utf8'));
    o.prices = raw[o.model] || raw.default || raw;
  }
  return o;
}

function loadTasks(tasksDir, spec) {
  const all = fs.readdirSync(tasksDir, { withFileTypes: true })
    .filter((e) => e.isDirectory() && fs.existsSync(path.join(tasksDir, e.name, 'task.json')))
    .map((e) => e.name)
    .sort();
  let sets = {};
  try { sets = JSON.parse(fs.readFileSync(path.join(tasksDir, 'sets.json'), 'utf8')); } catch (_) {}
  const ids = L.selectTasks(spec, all, sets);
  return ids.map((id) => JSON.parse(fs.readFileSync(path.join(tasksDir, id, 'task.json'), 'utf8')));
}

function renderEstimate(est) {
  const fmtInt = (n) => Math.round(n).toLocaleString('en-US');
  const p = est.prices || L.MODEL_PRICES_PER_M.default;
  const priceLabel = est.prices_assumed
    ? `Assumed placeholder prices (override via --prices or --prices-file): $${p.input}/M in, $${p.cached_input}/M cached, $${p.output}/M out`
    : `Configured prices: $${p.input}/M in, $${p.cached_input}/M cached, $${p.output}/M out`;
  const lines = [
    `## Benchmark Spend & Quota Estimate (${est.model})`,
    '',
    `- Arms (${est.arms.length}): ${est.arms.join(', ')}`,
    `- Runs per arm x task: ${est.runs_per_arm_task}`,
    `- Total agent runs: **${est.total_runs}**`,
    `- Total estimated tokens (input + output): **${fmtInt(est.total_tokens)}**`,
    `- ${priceLabel}`,
    `- Estimated cost: **$${est.estimated_cost_usd.toFixed(2)}**`,
    '',
    '### Per account',
    '| account | runs | est. tokens |',
    '| --- | --- | --- |',
  ];
  for (const name of Object.keys(est.runs_per_account).sort()) {
    lines.push(`| ${name} | ${est.runs_per_account[name]} | ${fmtInt(est.tokens_per_account[name])} |`);
  }
  lines.push('', '### Per task (across all arms)', '| task | total runs | tokens/run | total tokens | est. cost |', '| --- | --- | --- | --- | --- |');
  for (const [id, t] of Object.entries(est.per_task)) {
    lines.push(`| ${id} | ${t.runs} | ${fmtInt(t.tokens_per_run)} | ${fmtInt(t.total_tokens)} | $${t.estimated_cost_usd.toFixed(2)} |`);
  }
  return lines.join('\n');
}

if (require.main === module) {
  const o = parseArgs(process.argv.slice(2));
  const armsConfig = o.armsFile ? JSON.parse(fs.readFileSync(o.armsFile, 'utf8')) : null;
  const tasks = loadTasks(o.tasksDir, o.tasks);
  const arms = L.parseArmsSpec(o.arms, o.agent, armsConfig);
  const accounts = o.accountsFile
    ? JSON.parse(fs.readFileSync(o.accountsFile, 'utf8'))
    : Array.from({ length: o.accountsCount }, (_, i) => ({ name: `account-${String.fromCharCode(97 + i)}`, codex_home: `/placeholder/${i}` }));
  const est = L.estimateRun({ tasks, arms, agent: o.agent, armsConfig, runs: o.runs, accounts, model: o.model, prices: o.prices });
  console.log(o.json ? JSON.stringify(est, null, 2) : renderEstimate(est));
}

module.exports = { renderEstimate, loadTasks };
