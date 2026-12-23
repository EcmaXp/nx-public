import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const requiredExports = ['memory', 'nx_alloc', 'nx_free', 'nx_call'];
const exitRefused = 1;
const exitUsage = 2;
const exitNeedsNative = 70;
const nativeVariable = 'NX_WASM_NATIVE';
const largestNativeOutput = 256 * 1024 * 1024;
const opOfFixtureVerb = { replay: 'replay', 'dump-segments': 'segments' };
const fixtureDirectory = fileURLToPath(new URL('../tests/fixtures/', import.meta.url));
const fixtureEnvironment = { TMPDIR: '/tmp/claude', SCRATCHPAD: '/tmp/claude/scratchpad', HOME: '/nonexistent' };

const encoder = new TextEncoder();
const decoder = new TextDecoder();

const bash = (command, payload = {}, input = {}) =>
  JSON.stringify({
    hook_event_name: 'PreToolUse',
    permission_mode: 'default',
    tool_name: 'Bash',
    tool_input: { command, ...input },
    ...payload,
  });

const parityInputs = [
  ['an allowed read', bash('git status')],
  ['an allowed list of reads', bash('git status && rg -n foo src/')],
  ['a mutating command that stays silent', bash('git push origin main')],
  ['a PermissionRequest in plan mode', bash('git status', { hook_event_name: 'PermissionRequest', permission_mode: 'plan' })],
  ['a PermissionRequest outside plan mode', bash('git status', { hook_event_name: 'PermissionRequest' })],
  ['a reason that plan mode blocks', bash('git fetch origin', { permission_mode: 'plan' })],
  ['a sandbox-off call', bash('git status', {}, { dangerouslyDisableSandbox: true })],
  ['a redirect into $TMPDIR', bash('git status > $TMPDIR/status.txt')],
  ['a redirect into $SCRATCHPAD', bash('git status > $SCRATCHPAD/status.txt')],
  ['a redirect out of tmp', bash('git status > status.txt')],
  ['$HOME as an argument', bash('cat $HOME/notes.txt')],
  ['a heredoc that feeds a pipeline', bash("cat <<'PY' | uv run python -\nprint(1)\nPY")],
  ['a command that does not parse', bash('if then fi (')],
  ['a payload wrapped in whitespace', `\n  ${bash('git log --oneline -5')}\n`],
  ['a non-Bash tool', JSON.stringify({ tool_name: 'Read', tool_input: { file_path: '/etc/passwd' } })],
  ['malformed JSON', '{not json'],
  ['empty input', ''],
  ['input that is not UTF-8', Uint8Array.of(0x7b, 0xff, 0x7d)],
];

const requestsBeforeAnyLoad = [
  ['a hook before any load', `{"op":"hook"}\n${bash('git status')}`],
  ['a replay before any load', '{"op":"replay"}\n{"c":"git status"}'],
  ['segments before any load', '{"op":"segments"}\n{"c":"git status"}'],
];

const requestsNoCoreAnswers = [
  ['an unknown op', '{"op":"unknown"}\n{}'],
  ['a request without a newline', '{"op":"hook"}'],
  ['a header that is not an object', '["hook"]\n{}'],
  ['a header that is not JSON', 'hook\n{}'],
  ['a replay of a row that is not JSON', '{"op":"replay"}\nnot json'],
  ['segments of a row that is not JSON', '{"op":"segments"}\nnot json'],
];

const loadsThatAreRefused = [
  ['a load whose body is not JSON', 'not json'],
  ['a load of another snapshot version', '{"v":2,"source":"baseline","files":[],"problems":[],"facts":{"home":null,"tmp_ok":{}}}'],
  ['a load without facts', '{"v":1,"source":"baseline","files":[],"problems":[]}'],
];

const wordCountsOnBothSidesOf32Bits = `version = 1

[[command]]
name = "widetool"
kind = "verbs"
verbs = ["get"]
min_words = 4294967296

[[command]]
name = "narrowtool"
kind = "verbs"
verbs = ["get"]
min_words = 1
`;

const rowsAsReplayReadsThem = {
  'cases.jsonl': (row) => ({ c: row.c, s: row.s ?? null, m: row.m ?? null }),
  'decide.jsonl': (row) => ({ c: row.input.command, s: row.input.dangerouslyDisableSandbox === true, m: row.m ?? null }),
  'grammar.jsonl': (row) => row,
};

const bytesOf = (input) => (typeof input === 'string' ? encoder.encode(input) : input);

function open(wasmPath) {
  const bytes = readFileSync(wasmPath);
  const module = new WebAssembly.Module(bytes);
  const imports = WebAssembly.Module.imports(module);
  if (imports.length > 0) {
    const listed = imports.map((entry) => `${entry.module}.${entry.name} (${entry.kind})`).join(', ');
    return { refusal: `${wasmPath} is refused: it imports ${listed}` };
  }
  const exported = WebAssembly.Module.exports(module).map((entry) => entry.name);
  const missing = requiredExports.filter((name) => !exported.includes(name));
  if (missing.length > 0) {
    return { refusal: `${wasmPath} is refused: it does not export ${missing.join(', ')}` };
  }
  return { instantiate: () => new WebAssembly.Instance(module, {}).exports, byteLength: bytes.length };
}

function exchange(core, request) {
  const ptr = core.nx_alloc(request.length) >>> 0;
  if (ptr === 0) {
    throw new Error(`nx_alloc(${request.length}) returned 0`);
  }
  new Uint8Array(core.memory.buffer, ptr, request.length).set(request);
  const packed = BigInt.asUintN(64, core.nx_call(ptr, request.length));
  core.nx_free(ptr, request.length);
  const outPtr = Number(packed >> 32n);
  const outLen = Number(packed & 0xffffffffn);
  const text = decoder.decode(new Uint8Array(core.memory.buffer, outPtr, outLen));
  core.nx_free(outPtr, outLen);
  return JSON.parse(text);
}

function requestFor(op, body) {
  const header = encoder.encode(`${JSON.stringify({ op })}\n`);
  const request = new Uint8Array(header.length + body.length);
  request.set(header);
  request.set(body, header.length);
  return request;
}

function printedBy(answer) {
  if (typeof answer.stdout !== 'string') {
    return null;
  }
  return answer.stdout === '' ? '' : `${answer.stdout}\n`;
}

function policyArguments(args) {
  const found = [];
  for (let index = 0; index < args.length; index += 1) {
    if (args[index] === '--policy' && index + 1 < args.length) {
      found.push('--policy', args[index + 1]);
      index += 1;
    }
  }
  return found;
}

function snapshotFrom(nativeBinary, policyArgs, env) {
  const taken = spawnSync(nativeBinary, ['snapshot', ...policyArgs], { env, maxBuffer: largestNativeOutput });
  if (taken.error || taken.status !== 0) {
    throw new Error(`${nativeBinary} snapshot failed (${taken.error?.message ?? `exit ${taken.status}`})`);
  }
  return taken.stdout;
}

function loadedRules(core, snapshot) {
  const expected = JSON.parse(decoder.decode(snapshot)).rules;
  const answer = exchange(core, requestFor('load', snapshot));
  if (!Number.isInteger(expected) || answer.rules !== expected) {
    throw new Error(`the module answered ${JSON.stringify(answer)} to a snapshot of ${expected} rules`);
  }
  return expected;
}

function delegated(nativeBinary, args) {
  const ran = spawnSync(nativeBinary, args, { stdio: 'inherit' });
  if (ran.error) {
    console.error(`wasm: ${nativeBinary} did not run (${ran.error.message})`);
    return exitNeedsNative;
  }
  return ran.status ?? exitRefused;
}

function readable(path) {
  try {
    return readFileSync(path);
  } catch {
    return null;
  }
}

function runVerb(core, verb, args) {
  const nativeBinary = process.env[nativeVariable];
  if (!nativeBinary) {
    console.error(`wasm: ${nativeVariable} must name the native nx-bash-safe binary`);
    return exitUsage;
  }
  const isHook = verb === 'hook';
  const op = isHook ? 'hook' : opOfFixtureVerb[verb];
  const body = isHook ? readFileSync(0) : op === undefined || args.length === 0 ? null : readable(args[0]);
  if (body === null) {
    return delegated(nativeBinary, verb === undefined ? [] : [verb, ...args]);
  }
  let printed;
  try {
    loadedRules(core, snapshotFrom(nativeBinary, policyArguments(args), process.env));
    const answer = exchange(core, requestFor(op, body));
    printed = printedBy(answer);
    if (printed === null) {
      console.error(`wasm ${verb}: the module answered ${JSON.stringify(answer)}, so this call needs the native binary`);
      return exitNeedsNative;
    }
  } catch (error) {
    console.error(`wasm ${verb}: ${error.message}, so this call needs the native binary`);
    return exitNeedsNative;
  }
  process.stdout.write(printed);
  return 0;
}

function sameOutput(name, native, nativeBinary, answerOfModule) {
  if (native.error || native.status !== 0) {
    console.error(`DIFF ${name}: ${nativeBinary} failed (${native.error?.message ?? `exit ${native.status}`})`);
    return false;
  }
  let printed;
  try {
    printed = printedBy(answerOfModule());
  } catch (error) {
    console.error(`DIFF ${name}: the module trapped (${error.message})`);
    return false;
  }
  const same = printed !== null && Buffer.compare(Buffer.from(printed), native.stdout) === 0;
  if (!same) {
    const shown = (text) => (text.length > 2000 ? `${text.slice(0, 2000)}... (${text.length} characters)` : text);
    console.error(`DIFF ${name}\n  wasm:   ${shown(JSON.stringify(printed))}\n  native: ${shown(JSON.stringify(native.stdout.toString()))}`);
  }
  return same;
}

function hookParity(core, nativeBinary) {
  let same = 0;
  let allowed = 0;
  for (const [name, input] of parityInputs) {
    const body = bytesOf(input);
    const native = spawnSync(nativeBinary, ['hook'], { input: body });
    if (sameOutput(name, native, nativeBinary, () => exchange(core, requestFor('hook', body)))) {
      same += 1;
      allowed += native.stdout.length > 0 ? 1 : 0;
    }
  }
  return { same, allowed };
}

function fixtureParity(core, nativeBinary, scratch) {
  const env = { ...process.env, ...fixtureEnvironment };
  const comparisons = [];
  const compare = (name, path, body, policyArgs, verbs) => {
    for (const verb of verbs) {
      const native = spawnSync(nativeBinary, [verb, path, ...policyArgs], { env, maxBuffer: largestNativeOutput });
      const answerOfModule = () => exchange(core, requestFor(opOfFixtureVerb[verb], body));
      comparisons.push(sameOutput(`${verb} ${name}`, native, nativeBinary, answerOfModule));
    }
  };

  loadedRules(core, snapshotFrom(nativeBinary, [], env));
  for (const [name, shape] of Object.entries(rowsAsReplayReadsThem)) {
    const rows = readFileSync(join(fixtureDirectory, name), 'utf8').split('\n').filter((line) => line.trim() !== '');
    const body = encoder.encode(rows.map((line) => `${JSON.stringify(shape(JSON.parse(line)))}\n`).join(''));
    const path = join(scratch, name);
    writeFileSync(path, body);
    compare(name, path, body, [], Object.keys(opOfFixtureVerb));
  }

  const policy = join(scratch, 'width.toml');
  writeFileSync(policy, wordCountsOnBothSidesOf32Bits);
  const policyArgs = ['--policy', policy];
  loadedRules(core, snapshotFrom(nativeBinary, policyArgs, env));
  const body = encoder.encode('{"c":"widetool get"}\n{"c":"narrowtool get"}\n');
  const path = join(scratch, 'width.jsonl');
  writeFileSync(path, body);
  compare('a word count past 32 bits', path, body, policyArgs, ['replay']);

  return { same: comparisons.filter(Boolean).length, compared: comparisons.length };
}

function answers(core, name, request, expected) {
  let answer;
  try {
    answer = exchange(core, bytesOf(request));
  } catch (error) {
    console.error(`PROTOCOL ${name}: the module trapped (${error.message})`);
    return false;
  }
  if (!expected(answer)) {
    console.error(`PROTOCOL ${name}: got ${JSON.stringify(answer)}`);
    return false;
  }
  return true;
}

function protocol(core, snapshot) {
  const needsNative = (answer) => answer.native === true;
  const rules = JSON.parse(decoder.decode(snapshot)).rules;
  const load = (body) => requestFor('load', bytesOf(body));
  const hook = requestFor('hook', bytesOf(bash('git status')));
  const steps = [
    ...requestsBeforeAnyLoad.map(([name, request]) => [name, request, needsNative]),
    ['a load of a snapshot', load(snapshot), (answer) => answer.rules === rules],
    ['a hook after a load', hook, (answer) => typeof answer.stdout === 'string' && answer.stdout !== ''],
    ...requestsNoCoreAnswers.map(([name, request]) => [name, request, needsNative]),
    ...loadsThatAreRefused.flatMap(([name, body]) => [
      ['a load of a snapshot again', load(snapshot), (answer) => answer.rules === rules],
      [name, load(body), needsNative],
      [`a hook after ${name}`, hook, needsNative],
    ]),
  ];
  const passed = steps.filter(([name, request, expected]) => answers(core, name, request, expected)).length;
  return { passed, sent: steps.length };
}

function check(instantiate, byteLength, nativeBinary) {
  const scratch = mkdtempSync(join(tmpdir(), 'nx-bash-safe-check-'));
  try {
    const core = instantiate();
    const snapshot = snapshotFrom(nativeBinary, [], process.env);
    const rules = loadedRules(core, snapshot);
    const hooks = hookParity(core, nativeBinary);
    const fixtures = fixtureParity(core, nativeBinary, scratch);
    const { passed, sent } = protocol(instantiate(), snapshot);
    console.log(
      `wasm check: rules: ${rules}, hooks: ${hooks.same}/${parityInputs.length} same (${hooks.allowed} allowed), fixtures: ${fixtures.same}/${fixtures.compared} same, protocol: ${passed}/${sent}, imports: 0, bytes: ${byteLength}`,
    );
    const everyCheckPassed =
      rules > 0 &&
      hooks.same === parityInputs.length &&
      hooks.allowed > 0 &&
      fixtures.same === fixtures.compared &&
      passed === sent;
    return everyCheckPassed ? 0 : exitRefused;
  } catch (error) {
    console.error(`wasm check: ${error.message}`);
    return exitRefused;
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

function main([wasmPath, verb, ...rest]) {
  const isCheck = verb === 'check';
  const isMalformedCheck = isCheck && rest.length !== 1;
  if (wasmPath === undefined || isMalformedCheck) {
    console.error('usage: node run.mjs <file.wasm> <verb> [args...]\n       node run.mjs <file.wasm> check <native-binary>');
    return exitUsage;
  }
  const { instantiate, byteLength, refusal } = open(wasmPath);
  if (refusal) {
    console.error(refusal);
    return exitRefused;
  }
  return isCheck ? check(instantiate, byteLength, rest[0]) : runVerb(instantiate(), verb, rest);
}

process.exitCode = main(process.argv.slice(2));
