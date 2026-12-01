#!/usr/bin/env node
'use strict';
// Stop rule for iterative benchmark optimization.
// Exit 0 = continue, 3 = stop.
const fs = require('fs');
const path = require('path');

const RULES = { maxIterations: 15, budgetUsd: 150, staleLimit: 4, improvement: 0.98 };

function evaluate(iterations, baselinePassRate, rules = RULES) {
  const its = [...iterations].sort((a, b) => a.iter - b.iter);
  const fired = [];
  if (!its.length) return { decision: 'continue', rules: [], revert: false, best: null, stale: 0, detail: ['no iterations yet'] };

  const cost = (i) => (typeof i.cost_per_task === 'number' && Number.isFinite(i.cost_per_task) ? i.cost_per_task : null);
  let best = null, stale = 0;
  for (const i of its) {
    const c = cost(i);
    const better = c !== null && (best === null || (c <= rules.improvement * cost(best) && (i.pass_rate || 0) >= (best.pass_rate || 0)));
    if (better) { best = i; stale = 0; } else stale++;
  }

  const spend = its.reduce((s, i) => s + (Number(i.spend_usd) || 0), 0);
  if (stale >= rules.staleLimit) fired.push({ rule: 'stale', why: `${stale} consecutive iterations without a >= 2% cost/task improvement at equal-or-better pass rate` });
  if (its.length >= rules.maxIterations) fired.push({ rule: 'max-iterations', why: `${its.length} iterations done (max ${rules.maxIterations})` });
  if (spend > rules.budgetUsd) fired.push({ rule: 'budget', why: `cumulative spend $${spend.toFixed(2)} > $${rules.budgetUsd}` });

  const last = its[its.length - 1];
  const revert = typeof baselinePassRate === 'number' && typeof last.pass_rate === 'number' && last.pass_rate < baselinePassRate;
  return {
    decision: fired.length ? 'stop' : 'continue',
    rules: fired,
    revert,
    best,
    stale,
    detail: [`iterations ${its.length}`, `stale ${stale}/${rules.staleLimit}`, `spend $${spend.toFixed(2)}`, `last pass_rate ${last.pass_rate} vs baseline ${baselinePassRate}`],
  };
}

module.exports = { evaluate, RULES };

if (require.main === module) {
  const a = process.argv.slice(2);
  const arg = (n, d) => { const i = a.indexOf(n); return i >= 0 ? a[i + 1] : d; };
  const log = path.resolve(arg('--log', path.join(__dirname, 'iterations.json')));
  const base = arg('--baseline-pass-rate');
  if (base === undefined) { console.error('usage: stop-rule.js --baseline-pass-rate <0..1> [--log iterations.json]'); process.exit(2); }
  const r = evaluate(JSON.parse(fs.readFileSync(log, 'utf8')), Number(base));
  console.log(`decision: ${r.decision}`);
  for (const f of r.rules) console.log(`rule: ${f.rule} (${f.why})`);
  if (r.best) console.log(`best iteration: ${r.best.iter} (${r.best.commit}) cost/task ${r.best.cost_per_task} pass ${r.best.pass_rate}`);
  if (r.revert) console.log('flag: REVERT, pass rate is below baseline');
  console.log(r.detail.join('; '));
  process.exit(r.decision === 'stop' ? 3 : 0);
}
