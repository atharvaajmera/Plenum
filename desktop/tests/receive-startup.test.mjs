import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import ts from 'typescript';

// Execute the actual Receive effect's setup function with mocked Tauri I/O.
// A never-resolving optional TURN lookup must not prevent native local startup.
const source = await readFile(new URL('../src/pages/ReceivePage.tsx', import.meta.url), 'utf8');
const ast = ts.createSourceFile('ReceivePage.tsx', source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
let setup;
function visit(node) {
  if (ts.isVariableDeclaration(node) && node.name.getText(ast) === 'setupUnifiedReceiver') {
    setup = node.getText(ast);
  }
  ts.forEachChild(node, visit);
}
visit(ast);
assert.ok(setup, 'Receive setup exists');
const { outputText } = ts.transpileModule(`const ${setup};`, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022 },
});

test('fresh authenticated desktop QR does not depend on optional TURN lookup', async () => {
  const commands = [];
  const qr = { secret: 'old-session-token', key: 'old-session-key', port: 54321 };
  const pending = new Promise(() => {});
  let onEvent;
  let request;
  let started;
  const nativeStarted = new Promise(resolve => { started = resolve; });
  const noop = () => {};
  const refs = {
    settings: { receive: { requirePin: false, autoAccept: false }, relayServerUrl: 'wss://relay.test/ws' },
    activeSessionRef: { current: 0 }, sessionFloorRef: { current: 0 },
    peerIdRef: { current: null }, outputDirRef: { current: null },
    terminalEventRef: { current: false }, dismissSuccessRef: { current: null },
    handleTransferEventRef: { current: noop }, handleLogEventRef: { current: noop },
  };
  const env = {
    ...refs,
    settingsRef: { current: refs.settings },
    cancelled: false, prior: Promise.resolve(), unlisten: undefined,
    setQrSecret: value => { qr.secret = value; },
    setPublicKey: value => { qr.key = value; },
    setPort: value => { qr.port = value; },
    setRoomCode: value => { qr.room = value; },
    setLocalIps: value => { qr.ips = value; },
    setPin: value => { qr.pin = value; },
    setVerificationCode: noop, setPhase: noop, setStatus: noop,
    isStaleSession: () => false,
    getRelayServerUrl: url => url,
    DEFAULT_ICE_SERVERS: [{ urls: ['stun:stun.test:3478'] }],
    downloadDir: async () => 'C:/Downloads',
    listen: async (_name, callback) => { onEvent = callback; return noop; },
    invoke: async (command, args) => {
      commands.push(command);
      if (command === 'generate_room_code_command') return 'FRESHQR01';
      if (command === 'generate_peer_id_command') return 'fresh-peer';
      if (command === 'get_local_ips_command') return ['192.168.1.7'];
      if (command === 'fetch_turn_credentials_command') return pending;
      if (command === 'receive_file_unified_command') {
        assert.equal(qr.secret, null, 'old session token must be cleared before rearming');
        assert.equal(qr.key, null, 'old public key must be cleared before rearming');
        assert.equal(qr.port, null, 'old listener port must be cleared before rearming');
        request = args.request;
        onEvent({ payload: { session_id: 1, event: { Transfer: { Listening: {
          port: 12345, public_key: '12'.repeat(32), qr_secret: 'ab'.repeat(32), pin: '123456',
        } } } } });
        started();
        return pending;
      }
      throw new Error(`Unexpected command: ${command}`);
    },
  };
  const fn = new Function(...Object.keys(env), `${outputText}\nreturn setupUnifiedReceiver;`)(...Object.values(env));
  const task = fn();
  let timer;
  try {
    await Promise.race([
      nativeStarted,
      task.then(() => { throw new Error('Receive ended without starting'); }),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error('Local startup waited for optional TURN')), 500);
      }),
    ]);
  } finally { clearTimeout(timer); }
  assert.equal(commands.includes('fetch_turn_credentials_command'), false);
  assert.equal(qr.room, 'FRESHQR01');
  assert.equal(qr.port, 12345);
  assert.equal(qr.key, '12'.repeat(32));
  assert.equal(qr.secret, 'ab'.repeat(32));
  assert.equal(qr.pin, null, 'PIN preference must remain independent of QR authentication');
  assert.deepEqual(request.ice_servers, env.DEFAULT_ICE_SERVERS);
  assert.equal(request.auto_accept, false, 'normal consent must remain enabled');
});
