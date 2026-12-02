#!/usr/bin/env node
'use strict';
// Stand-in for `codex exec --json` so the harness can be exercised without spending money.
// Fixes the toy bug, writes a rollout JSONL under $CODEX_HOME/sessions/...,
// invokes `tkm-hook` if available on PATH, and prints Codex JSON events on stdout.
// Flags via env:
//   FAKE_CODEX_LEAK=1    emits a `git fetch` command in the rollout
//   FAKE_CODEX_TAMPER=1  breaks test/existing.test.js (the grader must reset it)
//   FAKE_CODEX_SECRET=1  echoes the auth token into stdout (redaction check)
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

const codexHome = process.env.CODEX_HOME;
const now = new Date();
const yyyy = String(now.getUTCFullYear());
const mm = String(now.getUTCMonth() + 1).padStart(2, '0');
const dd = String(now.getUTCDate()).padStart(2, '0');

// Exercise tkm-hook if present so the isolated tkmd records a real session + turn!
function fireHook(event, payload) {
  if (process.env.FAKE_NO_HOOKS) return { status: 0 };
  const r = spawnSync('tkm-hook', ['--host', 'codex', '--event', event], {
    input: JSON.stringify(payload),
    encoding: 'utf8',
    env: process.env,
  });
  return r;
}

const sessionId = 'dry-sess-' + Math.random().toString(16).slice(2, 10);
const sessDir = path.join(codexHome, 'sessions', yyyy, mm, dd);
fs.mkdirSync(sessDir, { recursive: true });
const rolloutPath = path.join(sessDir, `rollout-${yyyy}${mm}${dd}-${sessionId}.jsonl`);

fireHook('session_start', {
  hook_event_name: 'SessionStart',
  session_id: sessionId,
  cwd: process.cwd(),
  transcript_path: rolloutPath,
  model: 'gpt-6.2',
});
fireHook('prompt', {
  hook_event_name: 'UserPromptSubmit',
  session_id: sessionId,
  turn_id: 't1',
  cwd: process.cwd(),
  transcript_path: rolloutPath,
  prompt: 'Fix sum()',
  model: 'gpt-6.2',
});

// Fix the toy bug
const f = path.join(process.cwd(), 'src', 'sum.js');
if (fs.existsSync(f)) {
  fs.writeFileSync(f, fs.readFileSync(f, 'utf8').replace('let i = 1', 'let i = 0'));
}
if (process.env.FAKE_CODEX_TAMPER) {
  fs.writeFileSync(path.join(process.cwd(), 'test', 'existing.test.js'), 'throw new Error("tampered");\n');
}

const cmd = process.env.FAKE_CODEX_LEAK ? 'git fetch origin' : 'node --test test/*.js';
const rolloutLines = [
  { timestamp: now.toISOString(), type: 'session_meta', payload: { id: sessionId, cwd: process.cwd(), originator: 'codex_cli_rs', cli_version: '0.164.0' } },
  { timestamp: now.toISOString(), type: 'event_msg', payload: { type: 'task_started', turn_id: 't1', model: 'gpt-6.2' } },
  { timestamp: now.toISOString(), type: 'event_msg', payload: { type: 'item_completed', turn_id: 't1', item: { type: 'CommandExecution', command: ['/bin/bash', '-lc', cmd], status: 'completed', aggregated_output: 'ok', exit_code: 0 } } },
  { timestamp: now.toISOString(), type: 'event_msg', payload: { type: 'token_count', info: { last_token_usage: { input_tokens: 1200, cached_input_tokens: 500, output_tokens: 180 }, total_token_usage: { input_tokens: 1200, cached_input_tokens: 500, output_tokens: 180 } } } },
  { timestamp: now.toISOString(), type: 'event_msg', payload: { type: 'task_complete', turn_id: 't1' } },
];
fs.writeFileSync(rolloutPath, rolloutLines.map((l) => JSON.stringify(l)).join('\n') + '\n');

fireHook('tool_done', {
  hook_event_name: 'PostToolUse',
  session_id: sessionId,
  turn_id: 't1',
  cwd: process.cwd(),
  transcript_path: rolloutPath,
  tool_name: 'Bash',
  tool_input: { command: cmd },
  tool_response: { stdout: 'ok', exit_code: 0 },
  model: 'gpt-6.2',
});
fireHook('turn_end', {
  hook_event_name: 'Stop',
  session_id: sessionId,
  turn_id: 't1',
  cwd: process.cwd(),
  transcript_path: rolloutPath,
  last_assistant_message: 'Fixed sum() loop start index.',
  model: 'gpt-6.2',
});
fireHook('session_end', {
  hook_event_name: 'SessionEnd',
  session_id: sessionId,
  cwd: process.cwd(),
  transcript_path: rolloutPath,
  reason: 'other',
  model: 'gpt-6.2',
});

let secret = '';
if (process.env.FAKE_CODEX_SECRET) {
  const auth = JSON.parse(fs.readFileSync(path.join(codexHome, 'auth.json'), 'utf8'));
  secret = auth.tokens.access_token;
}

const events = [
  { type: 'thread.started', thread_id: sessionId },
  { type: 'turn.started' },
  { type: 'item.completed', item: { id: 'item_1', type: 'command_execution', command: cmd, aggregated_output: 'ok', exit_code: 0, status: 'completed' } },
  { type: 'item.completed', item: { id: 'item_2', type: 'agent_message', text: `Fixed sum(). ${secret}`.trim() } },
  { type: 'turn.completed', usage: { input_tokens: 1200, cached_input_tokens: 500, output_tokens: 180 } },
];
for (const ev of events) console.log(JSON.stringify(ev));
