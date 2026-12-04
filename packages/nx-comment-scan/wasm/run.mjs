import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';

const requiredExports = ['memory', 'nx_alloc', 'nx_free', 'nx_call'];
const exitRefused = 1;
const exitUsage = 2;
const exitNeedsNative = 70;

const encoder = new TextEncoder();
const decoder = new TextDecoder();

const edit = (file_path, old_string, new_string) =>
  JSON.stringify({
    hook_event_name: 'PostToolUse',
    tool_name: 'Edit',
    tool_input: { file_path, old_string, new_string },
    tool_response: { filePath: file_path },
  });

const parityInputs = [
  ['an Edit that adds a comment', edit('/w/x.py', 'a = 1\n', 'a = 1\n# explain b\nb = 2\n')],
  [
    'a Write',
    JSON.stringify({
      hook_event_name: 'PostToolUse',
      tool_name: 'Write',
      tool_input: { file_path: '/w/y.ts', content: '// header\nconst a = 1\n// second\nexport default a\n' },
      tool_response: { type: 'create' },
    }),
  ],
  [
    'a Bash heredoc that writes comments',
    JSON.stringify({
      hook_event_name: 'PostToolUse',
      tool_name: 'Bash',
      tool_input: { command: "cat > /tmp/x.py <<'PY'\n# one\nimport os\n# two\nprint(os.getcwd())\nPY\npython3 /tmp/x.py" },
      tool_response: { stdout: '' },
    }),
  ],
  ['an Edit that adds no comment', edit('/w/x.rs', 'let a = 1;', 'let a = 1;\nlet b = 2;')],
  ['malformed JSON', 'not json'],
  ['empty input', ''],
  ['input that is not UTF-8', Uint8Array.of(0x7b, 0xff, 0x7d)],
];

const protocolRequests = [
  ['an unknown op', '{"op":"unknown"}\n{}'],
  ['a request without a newline', '{"op":"hook"}'],
  ['a header that is not an object', '["hook"]\n{}'],
  ['a header that is not JSON', 'hook\n{}'],
];

const bytesOf = (input) => (typeof input === 'string' ? encoder.encode(input) : input);

function load(wasmPath) {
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
  return { core: new WebAssembly.Instance(module, {}).exports, byteLength: bytes.length };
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

function hookRequest(body) {
  const header = encoder.encode('{"op":"hook"}\n');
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

function runHook(core) {
  let printed;
  try {
    const answer = exchange(core, hookRequest(readFileSync(0)));
    printed = printedBy(answer);
    if (printed === null) {
      console.error(`wasm hook: the module answered ${JSON.stringify(answer)}, so this call needs the native binary`);
      return exitNeedsNative;
    }
  } catch (error) {
    console.error(`wasm hook: the module trapped (${error.message}), so this call needs the native binary`);
    return exitNeedsNative;
  }
  process.stdout.write(printed);
  return 0;
}

function sameAsNative(core, nativeBinary, name, input) {
  const body = bytesOf(input);
  const native = spawnSync(nativeBinary, [], { input: body });
  if (native.error || native.status !== 0) {
    console.error(`DIFF ${name}: ${nativeBinary} failed (${native.error?.message ?? `exit ${native.status}`})`);
    return false;
  }
  let printed;
  try {
    printed = printedBy(exchange(core, hookRequest(body)));
  } catch (error) {
    console.error(`DIFF ${name}: the module trapped (${error.message})`);
    return false;
  }
  const expected = native.stdout.toString('latin1');
  const actual = printed === null ? null : Buffer.from(printed).toString('latin1');
  if (actual !== expected) {
    console.error(`DIFF ${name}\n  wasm:   ${JSON.stringify(printed)}\n  native: ${JSON.stringify(native.stdout.toString())}`);
    return false;
  }
  return true;
}

function answersNative(core, name, request) {
  let answer;
  try {
    answer = exchange(core, encoder.encode(request));
  } catch (error) {
    console.error(`PROTOCOL ${name}: the module trapped (${error.message})`);
    return false;
  }
  if (answer.native !== true) {
    console.error(`PROTOCOL ${name}: expected {"native":true}, got ${JSON.stringify(answer)}`);
    return false;
  }
  return true;
}

function check(core, byteLength, nativeBinary) {
  const same = parityInputs.filter(([name, input]) => sameAsNative(core, nativeBinary, name, input)).length;
  const sent = protocolRequests.filter(([name, request]) => answersNative(core, name, request)).length;
  console.log(
    `wasm check: ${same}/${parityInputs.length} same, protocol: ${sent}/${protocolRequests.length}, imports: 0, bytes: ${byteLength}`,
  );
  const everyCheckPassed = same === parityInputs.length && sent === protocolRequests.length;
  return everyCheckPassed ? 0 : exitRefused;
}

function main([wasmPath, verb, nativeBinary, ...rest]) {
  const isHook = wasmPath !== undefined && verb === undefined;
  const isCheck = verb === 'check' && nativeBinary !== undefined && rest.length === 0;
  if (!isHook && !isCheck) {
    console.error('usage: node run.mjs <file.wasm> [check <native-binary>]');
    return exitUsage;
  }
  const { core, byteLength, refusal } = load(wasmPath);
  if (refusal) {
    console.error(refusal);
    return exitRefused;
  }
  return isCheck ? check(core, byteLength, nativeBinary) : runHook(core);
}

process.exitCode = main(process.argv.slice(2));
