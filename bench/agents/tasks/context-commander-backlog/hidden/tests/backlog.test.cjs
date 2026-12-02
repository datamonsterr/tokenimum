const assert = require('node:assert/strict');
const childProcess = require('node:child_process');
const path = require('node:path');
const { test } = require('node:test');
const { Argument, Command, CommanderError, Option, createArgument } = require('../');

test('gives an executable child its own inspector port on IPv6', (t) => {
  const spawn = t.mock.method(childProcess, 'spawn', () => ({ on: () => {} }));
  t.mock.method(process, 'on', () => {});
  const parentArgs = process.execArgv;
  t.after(() => { process.execArgv = parentArgs; });
  process.execArgv = ['--inspect=[2001:db8::9]:4678'];
  const program = new Command();
  program.command('worker', 'Worker', { executableFile: __filename });
  program.parse(['node', 'launcher', 'worker']);
  assert.equal(spawn.mock.calls[0].arguments[1][0], '--inspect=[2001:db8::9]:4679');
});

test('collects all values for an accented repeated value label', () => {
  const program = new Command().option('--publish <cafe\u0301...>');
  program.exitOverride().configureOutput({ writeErr: () => {} });
  program.parse(['--publish', 'draft', 'stable'], { from: 'user' });
  assert.deepEqual(program.opts().publish, ['draft', 'stable']);
});

test('passes a negative scientific operand with a capital exponent to its handler', () => {
  const program = new Command().argument('<reading>', '', Number);
  program.exitOverride().configureOutput({ writeErr: () => {} });
  let observed;
  program.action((reading) => { observed = reading; });
  program.parse(['-2.5E-3'], { from: 'user' });
  assert.equal(observed, -0.0025);
});

test('keeps a blank environment value as an explicit override', (t) => {
  const name = 'BENCH_OPS_LABEL';
  const previous = process.env[name];
  t.after(() => {
    if (previous === undefined) delete process.env[name];
    else process.env[name] = previous;
  });
  process.env[name] = '';
  const program = new Command().addOption(new Option('--label <text>').env(name).default('saved'));
  program.parse([], { from: 'user' });
  assert.deepEqual([program.opts().label, program.getOptionValueSource('label')], ['', 'env']);
});

test('omits a hidden switch inherited from the root command', () => {
  const root = new Command()
    .configureHelp({ showGlobalOptions: true })
    .addOption(new Option('--vault').hideHelp())
    .option('--region <name>');
  const child = root.command('jobs').command('list');
  const names = child.createHelp().visibleGlobalOptions(child).map((option) => option.name());
  assert.deepEqual(names, ['region']);
});

test('snapshots allowed positional values when registering an argument', () => {
  const allowed = ['public'];
  const program = new Command().addArgument(new Argument('<channel>').choices(allowed));
  allowed.push('preview');
  program.exitOverride().configureOutput({ writeErr: () => {} });
  assert.throws(() => program.parse(['preview'], { from: 'user' }), {
    code: 'commander.invalidArgument',
  });
});

test('preserves the identity of a custom exit error type', () => {
  class RestartRequired extends CommanderError {}
  const error = new RestartRequired(79, 'ops.restart', 'restart required');
  assert.equal(error.name, RestartRequired.name);
});

test('offers a single spelling correction when parent and child declare the same flag', () => {
  let stderr = '';
  const root = new Command().option('--publish').exitOverride()
    .configureOutput({ writeErr: (chunk) => { stderr += chunk; } });
  root.command('job').option('--publish').action(() => {});
  assert.throws(() => root.parse(['job', '--pubilsh'], { from: 'user' }), {
    code: 'commander.unknownOption',
  });
  assert.equal((stderr.match(/--publish\b/g) || []).length, 1);
});

test('retains the operand description supplied to the package factory', () => {
  const operand = createArgument('[channel]', 'Audience for this delivery');
  const program = new Command().addArgument(operand);
  assert.ok(program.createHelp().visibleArguments(program).includes(operand));
});

test('inferred program names keep dots inside the script stem', () => {
  const program = new Command().nameFromFilename(path.join('tools', 'ops.eu.preview.mjs'));
  assert.equal(program.name(), 'ops.eu.preview');
});

test('reports the origin of the effective value for a shared parent switch', () => {
  const root = new Command().enablePositionalOptions()
    .option('--region <name>', '', 'default-region');
  const child = root.command('deploy').option('--region <name>').action(() => {});
  root.parse(['deploy', '--region', 'override'], { from: 'user' });
  assert.deepEqual(
    [child.optsWithGlobals().region, child.getOptionValueSourceWithGlobals('region')],
    ['default-region', 'default'],
  );
});

test('keeps a literal no-prefixed name for a subclassed positive option', () => {
  class LiteralOption extends Option {
    constructor(flags) {
      super(flags);
      this.negate = false;
    }
  }
  const program = new Command().addOption(new LiteralOption('--no-label <text>'));
  program.parse(['--no-label', 'draft'], { from: 'user' });
  assert.deepEqual(program.opts(), { noLabel: 'draft' });
});
