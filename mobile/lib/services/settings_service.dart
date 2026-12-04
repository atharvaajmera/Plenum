import 'dart:convert';
import 'dart:io';
import 'package:flutter/material.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:device_info_plus/device_info_plus.dart';
import 'package:path_provider/path_provider.dart';

import '../config.dart';
import '../models/saved_device.dart';
import '../src/rust/api/plenum_api.dart';
export '../models/saved_device.dart';

class SettingsService extends ChangeNotifier {
  final SharedPreferences _prefs;
  List<String> _quarantinedFiles = [];

  SettingsService(this._prefs);

  static Future<SettingsService> init() async {
    final prefs = await SharedPreferences.getInstance();
    final service = SettingsService(prefs);
    await service._ensureDefaults();
    return service;
  }

  Future<void> _ensureDefaults() async {
    // Default Mode was removed; screens always open on Local. Drop the stale key.
    await _prefs.remove('defaultTransferMode');
    // Migrate away from the stale relay default an earlier build persisted;
    // clearing it lets the PlenumConfig-derived getter default take over.
    if (_prefs.getString('relayServerUrl') == 'wss://plenum-relay.fly.dev/ws') {
      await _prefs.remove('relayServerUrl');
    }
    if (_prefs.getString('iceServers') ==
        'stun:stun.l.google.com:19302\nstun:stun1.l.google.com:19302') {
      await _prefs.remove('iceServers');
    }
    if (_prefs.getString('deviceName') == null) {
      String name = 'Unknown Device';
      try {
        final deviceInfo = DeviceInfoPlugin();
        if (Platform.isAndroid) {
          final info = await deviceInfo.androidInfo;
          name = info.model;
        } else if (Platform.isIOS) {
          final info = await deviceInfo.iosInfo;
          name = info.utsname.machine;
        }
      } catch (_) {}
      await _prefs.setString('deviceName', name);
    }
    _syncFallbackIpsToRust();
    await checkQuarantineFiles();
  }

  List<String> get quarantinedFiles => List.unmodifiable(_quarantinedFiles);

  void dismissQuarantineAlert() {
    _quarantinedFiles = [];
    notifyListeners();
  }

  Future<void> checkQuarantineFiles() async {
    try {
      final list = <String>[];
      for (final getDir in [
        getApplicationSupportDirectory,
        getApplicationDocumentsDirectory,
      ]) {
        try {
          final dir = await getDir();
          if (await dir.exists()) {
            await for (final entity in dir.list()) {
              final segs = entity.uri.pathSegments
                  .where((s) => s.isNotEmpty)
                  .toList();
              if (segs.isNotEmpty) {
                final name = segs.last;
                if (name.contains('.corrupt.') && !list.contains(name)) {
                  list.add(name);
                }
              }
            }
          }
        } catch (_) {}
      }
      _quarantinedFiles = list;
      notifyListeners();
    } catch (_) {}
  }

  bool get requirePin => _prefs.getBool('requirePin') ?? false;
  Future<void> setRequirePin(bool value) async {
    await _prefs.setBool('requirePin', value);
    notifyListeners();
  }

  String get deviceName => _prefs.getString('deviceName') ?? 'Unknown Device';
  Future<void> setDeviceName(String value) async {
    await _prefs.setString('deviceName', value);
    notifyListeners();
  }

  bool get autoAccept => _prefs.getBool('autoAccept') ?? false;
  Future<void> setAutoAccept(bool value) async {
    await _prefs.setBool('autoAccept', value);
    notifyListeners();
  }

  List<SavedDevice> get savedDevices {
    final list = _prefs.getStringList('savedDevices') ?? [];
    return SavedDevice.decodeList(list);
  }

  Future<void> addSavedDevice(SavedDevice device) async {
    final current = savedDevices;
    current.removeWhere(
      (d) =>
          d.id == device.id ||
          d.name.toLowerCase() == device.name.toLowerCase(),
    );
    current.insert(0, device);
    await _prefs.setStringList('savedDevices', SavedDevice.encodeList(current));
    notifyListeners();
  }

  Future<void> removeSavedDevice(String id) async {
    final current = savedDevices;
    current.removeWhere((d) => d.id == id);
    await _prefs.setStringList('savedDevices', SavedDevice.encodeList(current));
    notifyListeners();
  }

  Future<void> updateDeviceAutoAccept(String id, bool autoAccept) async {
    final current = savedDevices;
    final index = current.indexWhere((d) => d.id == id);
    if (index != -1) {
      current[index] = current[index].copyWith(autoAccept: autoAccept);
      await _prefs.setStringList(
        'savedDevices',
        SavedDevice.encodeList(current),
      );
      notifyListeners();
    }
  }

  bool isSavedDevice(String? peerName) => isTrustedDevice(peerName);

  bool isTrustedDevice(String? peerName) {
    if (peerName == null || peerName.trim().isEmpty) return false;
    final trimmed = peerName.trim().toLowerCase();
    for (final d in savedDevices) {
      if (d.name.trim().toLowerCase() == trimmed && d.autoAccept) {
        return true;
      }
    }
    return false;
  }

  ({String trustState, bool sameNameNewKey, bool autoAccept}) getTrustStatus({
    String? peerName,
    String? publicKey,
  }) {
    if (peerName == null && publicKey == null) {
      return (
        trustState: 'unverified',
        sameNameNewKey: false,
        autoAccept: false,
      );
    }

    final trimmedName = peerName?.trim().toLowerCase();

    // 1. Check if public key matches a pinned saved device
    if (publicKey != null && publicKey.isNotEmpty) {
      for (final d in savedDevices) {
        if (d.publicKey != null &&
            d.publicKey!.toLowerCase() == publicKey.toLowerCase()) {
          return (
            trustState: d.trustState,
            sameNameNewKey: false,
            autoAccept: d.autoAccept,
          );
        }
      }
    }

    // 2. Check for "Same Name, New Key" spoofing attempt
    if (trimmedName != null && trimmedName.isNotEmpty) {
      for (final d in savedDevices) {
        if (d.name.trim().toLowerCase() == trimmedName) {
          final isDifferentKey =
              publicKey != null &&
              d.publicKey != null &&
              publicKey.toLowerCase() != d.publicKey!.toLowerCase();
          return (
            trustState: 'unverified',
            sameNameNewKey: isDifferentKey || publicKey == null,
            autoAccept: false,
          );
        }
      }
    }

    return (
      trustState: 'unverified',
      sameNameNewKey: false,
      autoAccept: autoAccept,
    );
  }

  ThemeMode get themeMode {
    final val = _prefs.getInt('themeMode') ?? 0;
    if (val == 1) return ThemeMode.light;
    if (val == 2) return ThemeMode.dark;
    return ThemeMode.system;
  }

  Future<void> setThemeMode(ThemeMode mode) async {
    int val = 0;
    if (mode == ThemeMode.light) val = 1;
    if (mode == ThemeMode.dark) val = 2;
    await _prefs.setInt('themeMode', val);
    notifyListeners();
  }

  String? get customRelayServerUrl => _prefs.getString('relayServerUrl');
  String get relayServerUrl =>
      _prefs.getString('relayServerUrl') ?? PlenumConfig.relayServerUrl;
  Future<void> setRelayServerUrl(String? value) async {
    if (value == null || value.trim().isEmpty) {
      await _prefs.remove('relayServerUrl');
    } else {
      await _prefs.setString('relayServerUrl', value.trim());
    }
    notifyListeners();
  }

  String? get customRelayFallbackIps => _prefs.getString('relayFallbackIps');
  String get relayFallbackIps =>
      _prefs.getString('relayFallbackIps') ??
      PlenumConfig.defaultRelayFallbackIps.join(', ');
  Future<void> setRelayFallbackIps(String? value) async {
    if (value == null || value.trim().isEmpty) {
      await _prefs.remove('relayFallbackIps');
    } else {
      await _prefs.setString('relayFallbackIps', value.trim());
    }
    _syncFallbackIpsToRust();
    notifyListeners();
  }

  void _syncFallbackIpsToRust() {
    try {
      final custom = _prefs.getString('relayFallbackIps');
      final ips = (custom != null && custom.trim().isNotEmpty)
          ? custom
                .split(RegExp(r'[,;\s]+'))
                .map((s) => s.trim())
                .where((s) => s.isNotEmpty)
                .toList()
          : <String>[];
      setRelayFallbackIpsSync(fallbackIps: ips);
    } catch (_) {}
  }

  String get iceServers =>
      _prefs.getString('iceServers') ??
      PlenumConfig.defaultIceServers().map((s) => s.urls).join('\n');
  Future<void> setIceServers(String value) async {
    await _prefs.setString('iceServers', value);
    notifyListeners();
  }

  String? get customReceiveFolder => _prefs.getString('customReceiveFolder');
  Future<void> setCustomReceiveFolder(String? value) async {
    if (value == null || value.trim().isEmpty) {
      await _prefs.remove('customReceiveFolder');
    } else {
      await _prefs.setString('customReceiveFolder', value.trim());
    }
    notifyListeners();
  }

  List<Map<String, dynamic>> get transferHistory {
    final list = _prefs.getStringList('transferHistory') ?? [];
    final result = <Map<String, dynamic>>[];
    for (final s in list) {
      try {
        final decoded = jsonDecode(s);
        if (decoded is Map<String, dynamic>) result.add(decoded);
      } catch (_) {}
    }
    return result;
  }

  Future<void> addTransferHistory(Map<String, dynamic> entry) async {
    final list = _prefs.getStringList('transferHistory') ?? [];
    list.insert(0, jsonEncode(entry));
    if (list.length > 100) list.removeLast();
    await _prefs.setStringList('transferHistory', list);
    notifyListeners();
  }

  Future<void> clearTransferHistory() async {
    await _prefs.remove('transferHistory');
    notifyListeners();
  }
}
