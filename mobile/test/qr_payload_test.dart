import 'package:flutter_test/flutter_test.dart';
import 'package:mobile/utils/qr_payload.dart';

void main() {
  test('QR credential roundtrips independently of the visible PIN', () {
    final token = List.filled(32, 'ab').join();
    final key = List.filled(32, '12').join();
    final uri = const UnifiedSharePayload(roomCode: 'QRTEST001').toUri();
    expect(QrPayload.parse(uri)!.unifiedPayload!.qrSecret, isNull);
    final payload = UnifiedSharePayload(
      roomCode: 'QRTEST001',
      port: 12345,
      publicKey: key,
      qrSecret: token,
    );
    final parsed = QrPayload.parse(payload.toUri())!.unifiedPayload!;
    expect(parsed.qrSecret, token);
    expect(parsed.publicKey, key);
    expect(parsed.pin, isNull);
  });

  test('manual room codes do not invent QR authentication', () {
    expect(QrPayload.parse('QRTEST001')!.unifiedPayload!.qrSecret, isNull);
  });

  test('empty damaged token survives parsing for core rejection', () {
    final payload = QrPayload.parse(
      'plenum://v1/connect?r=QRTEST001&q=',
    )!.unifiedPayload!;
    expect(payload.qrSecret, '');
    expect(Uri.parse(payload.toUri()).queryParameters['q'], '');
  });
}
