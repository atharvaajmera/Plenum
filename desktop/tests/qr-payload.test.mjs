import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import ts from 'typescript';

const source = await readFile(new URL('../src/utils/qrPayload.ts', import.meta.url), 'utf8');
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022 },
});
const { encodeUnifiedQr, parseQrPayload } = await import(`data:text/javascript;base64,${Buffer.from(outputText).toString('base64')}`);

test('QR session credential roundtrips without requiring the visible PIN setting', () => {
  const payload = { version: 1, room_code: 'QRTEST001', lan_ips: ['192.168.1.7'], port: 12345,
    public_key: '12'.repeat(32), qr_secret: 'ab'.repeat(32) };
  const uri = encodeUnifiedQr(payload);
  assert.equal(new URL(uri).searchParams.has('pin'), false);
  assert.equal(parseQrPayload(uri).payload.qr_secret, payload.qr_secret);
  assert.equal(parseQrPayload(uri).payload.public_key, payload.public_key);
});

test('manual/legacy room codes do not invent a QR credential', () => {
  assert.equal(parseQrPayload('QRTEST001').payload.qr_secret, undefined);
  assert.equal(parseQrPayload('plenum://v1/connect?r=QRTEST001').payload.qr_secret, undefined);
});

test('damaged empty QR credential is retained for core validation, not silently stripped', () => {
  const parsed = parseQrPayload('plenum://v1/connect?r=QRTEST001&q=');
  assert.equal(parsed.payload.qr_secret, '');
  assert.equal(new URL(encodeUnifiedQr(parsed.payload)).searchParams.get('q'), '');
});
