import 'package:flutter_test/flutter_test.dart';
import 'package:mobile/utils/formatters.dart';

void main() {
  test('completed modes name the transport, not the physical route', () {
    expect(formatTransferMode('Lan'), 'LAN (TCP)');
    expect(formatTransferMode('Direct'), 'WebRTC (direct)');
    expect(formatTransferMode('Relay'), 'WebRTC (relay)');
    expect(formatTransferMode(null), isNull);
    expect(formatTransferMode('Unknown'), isNull);
  });

  test('LAN selection and legacy LAN values are recognized', () {
    expect(
      formatSelectedPath({
        'Local': {'address': '192.168.1.7:1234'},
      }),
      'LAN (TCP)',
    );
    expect(formatSelectedPath('DirectLan'), 'LAN (TCP)');
  });

  test(
    'pre-connection WebRTC selection is provisional unless relay is known',
    () {
      expect(
        formatSelectedPath({
          'Internet': {'room_code': 'test', 'is_relayed': false},
        }),
        'WebRTC (connecting)',
      );
      expect(
        formatSelectedPath({
          'Internet': {'is_relayed': true},
        }),
        'WebRTC (relay)',
      );
      expect(
        formatSelectedPath({
          'Internet': {'connection_type': 'P2P'},
        }),
        'WebRTC (connecting)',
      );
      expect(formatSelectedPath(null), isNull);
      expect(formatSelectedPath({'Unexpected': {}}), isNull);
    },
  );
}
