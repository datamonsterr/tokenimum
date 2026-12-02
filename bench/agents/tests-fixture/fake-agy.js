#!/usr/bin/env node
'use strict';
// Stand-in for `agy -p ... --output-format json` so the harness runs without spending quota.
// Fixes the toy bug, writes a transcript_full.jsonl under $HOME/.gemini/antigravity-cli/brain/<id>/...,
// fires tkm-hook (host agy) if available, and prints agy's one-object JSON result.
// Env flags: FAKE_AGY_LEAK=1 (git fetch in the transcript), FAKE_AGY_TAMPER=1, FAKE_AGY_SECRET=1 (echo token),
// FAKE_AGY_ACCOUNT (set by the harness in dry runs so the fake `so` can show quota being used).
const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

const home = process.env.HOME;
const id = '00000000-dead-beef-0000-' + Math.random().toString(16).slice(2, 14).padEnd(12, '0');
const tpath = path.join(home, '.gemini', 'antigravity-cli', 'brain', id, '.system_generated', 'logs', 'transcript_full.jsonl');
fs.mkdirSync(path.dirname(tpath), { recursive: true });

const NATIVE = { session_start: 'SessionStart', prompt: 'PreInvocation', tool_done: 'PostToolUse', turn_end: 'Stop' };
function fire(event, extra) {
  if (process.env.FAKE_NO_HOOKS) return { status: 0 };
  return spawnSync('tkm-hook', ['--host', 'agy', '--event', event], {
    input: JSON.stringify({ hook_event_name: NATIVE[event], conversationId: id, transcriptPath: tpath, artifactDirectoryPath: path.dirname(path.dirname(path.dirname(tpath))), modelName: 'gemini-4-hydrogen-high', workspacePaths: [process.cwd()], lastUserInput: 'Fix sum()', ...extra }),
    encoding: 'utf8', env: process.env,
  });
}

fire('session_start', {});
fire('prompt', { invocationNum: 0, initialNumSteps: 1 });

const f = path.join(process.cwd(), 'src', 'sum.js');
if (fs.existsSync(f)) fs.writeFileSync(f, fs.readFileSync(f, 'utf8').replace('let i = 1', 'let i = 0'));
if (process.env.FAKE_AGY_TAMPER) fs.writeFileSync(path.join(process.cwd(), 'test', 'existing.test.js'), 'throw new Error("tampered");\n');

const cmd = process.env.FAKE_AGY_LEAK ? 'git fetch origin' : 'node --test test/*.js';
let secret = '';
if (process.env.FAKE_AGY_SECRET) secret = JSON.parse(fs.readFileSync(path.join(home, '.gemini', 'antigravity-cli', 'antigravity-oauth-token'), 'utf8')).token;
const ts = new Date().toISOString();
const rec = [
  { step_index: 0, source: 'USER_EXPLICIT', type: 'USER_INPUT', status: 'DONE', created_at: ts, content: '<USER_REQUEST>\nFix sum()\n</USER_REQUEST>' },
  { step_index: 1, source: 'MODEL', type: 'PLANNER_RESPONSE', status: 'DONE', created_at: ts, model: 'gemini-4-hydrogen-high', input_tokens: 1000, cache_read_tokens: 0, output_tokens: 120, tool_calls: [{ name: 'run_command', args: { CommandLine: cmd, WaitMsBeforeAsync: 5000 } }] },
  { step_index: 2, source: 'MODEL', type: 'GENERIC', status: 'DONE', created_at: ts, content: 'Created At: ' + ts + '\nCommand exited with code 0.\n\nCommand output:\nok\n' },
  { step_index: 3, source: 'MODEL', type: 'PLANNER_RESPONSE', status: 'DONE', created_at: ts, model: 'gemini-4-hydrogen-high', input_tokens: 200, cache_read_tokens: 1000, output_tokens: 60, content: ('Fixed sum(). ' + secret).trim() },
];
fs.writeFileSync(tpath, rec.map((r) => JSON.stringify(r)).join('\n') + '\n');
fire('tool_done', { invocationNum: 0 });
fire('turn_end', { executionNum: 0, error: '' });

// Make the fake `so` show quota being consumed by this account.
const st = process.env.FAKE_SO_STATE;
if (st && process.env.FAKE_AGY_ACCOUNT && fs.existsSync(st)) {
  const list = JSON.parse(fs.readFileSync(st, 'utf8'));
  const a = list.find((x) => x.name === process.env.FAKE_AGY_ACCOUNT);
  if (a) {
    a.headroom.gemini = a.headroom.gemini.replace(/wk (\d+)%/, (_, n) => `wk ${Math.max(0, Number(n) - 1)}%`);
    fs.writeFileSync(st, JSON.stringify(list));
  }
}

console.log(JSON.stringify({ conversation_id: id, status: 'SUCCESS', response: ('Fixed sum(). ' + secret).trim(), duration_seconds: 0.5, num_turns: 1, usage: { input_tokens: 1200, output_tokens: 180, thinking_tokens: 40, cache_read_tokens: 1000, total_tokens: 1380 } }));
