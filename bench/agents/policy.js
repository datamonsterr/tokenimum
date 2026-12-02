'use strict';
// Invalid-run rules and comparison policy (kept outside frozen lib.js/run.js).

const UNAVAILABLE_PATTERNS = [
  [/\b429\b|too many requests|rate[_ ]limit/i, 'http_429'],
  [/\b401\b|unauthorized|invalid[_ ]api[_ ]key|authentication failed/i, 'http_401'],
  [/\b403\b|forbidden|quota[_ ]exceeded|insufficient[_ ]quota/i, 'http_403'],
  [/resource[_ ]exhausted/i, 'http_429'],
  [/token expired|re-?authenticate|login required/i, 'auth_expired'],
];

function detectUnavailability(text) {
  const hits = [];
  const s = String(text || '');
  for (const [re, code] of UNAVAILABLE_PATTERNS) {
    if (re.test(s)) hits.push(code);
  }
  return [...new Set(hits)];
}

// Marks a cell invalid if provider quota/auth errors occurred during the run.
function applyPolicy(cell, { stderr = '', stdout = '', exit_code = 0 } = {}) {
  const out = { ...cell, invalid_reasons: [...(cell.invalid_reasons || [])] };
  if (exit_code !== 0 || out.is_error) {
    const hits = detectUnavailability(`${stderr}\n${stdout}`);
    if (hits.length) {
      out.invalid = true;
      for (const h of hits) {
        const msg = `provider unavailable (${h})`;
        if (!out.invalid_reasons.includes(msg)) out.invalid_reasons.push(msg);
      }
    }
  }
  return out;
}

module.exports = { UNAVAILABLE_PATTERNS, detectUnavailability, applyPolicy };
