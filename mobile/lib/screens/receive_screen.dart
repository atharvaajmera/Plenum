import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'package:open_filex/open_filex.dart';
import 'package:share_plus/share_plus.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:mobile/src/rust/api/plenum_api.dart';
import 'package:permission_handler/permission_handler.dart';
import '../services/receive_storage.dart';
import '../services/internet_settings.dart';
import '../services/transfer_lock.dart';
import '../theme.dart';
import '../widgets/animated_radar.dart';
import 'package:provider/provider.dart';
import '../services/settings_service.dart';

import '../utils/transfer_status.dart';
import '../utils/formatters.dart';
import '../utils/transfer_metrics.dart';
import '../widgets/success_check.dart';
import '../widgets/qr_card_frame.dart';
import '../widgets/app_icons.dart';
import '../widgets/transfer_route_badge.dart';
import 'package:qr_flutter/qr_flutter.dart';
import '../utils/qr_payload.dart';
import 'settings_screen.dart';

class ReceiveScreen extends StatefulWidget {
  const ReceiveScreen({super.key});

  @override
  State<ReceiveScreen> createState() => _ReceiveScreenState();
}

class _ReceiveScreenState extends State<ReceiveScreen> {
  TransferUiPhase _phase = TransferUiPhase.idle;
  bool _terminalEventReceived = false;

  bool _isListening = false;
  String _statusMessage = 'Tap radar to start receiving';
  String? _pin;
  double? _progress;

  String? _roomCode;
  bool _roomCodeCopied = false;
  String? _unifiedQrPayload;
  String? _selectedPathBadge;

  StreamSubscription<String>? _localSub;
  StreamSubscription<String>? _remoteSub;
  String? _sessionToken;
  Object? _lockToken;
  bool _requirePinActive = false;

  int? _totalBytes;
  int? _transferredBytes;
  int? _resumeBaselineBytes;
  TransferMetricsState? _metrics;
  String? _speedText;
  String? _etaText;
  String? _savedFilePath;
  String? _savedLocation;
  Timer? _reArmTimer;

  String? _currentFileName;
  String? _currentPeerName;

  // Summary fields kept for the success card after completion.
  String? _completedFileName;
  String? _completedPeerName;
  String? _completedDuration;
  String? _completedMode;

  void _handleLogEvent(dynamic log) {
    final level = log['level'] ?? 'Info';
    final message = log['message'] ?? '';
    debugPrint('[$level] $message');
  }

  @override
  void dispose() {
    final active = _isListening;
    final token = _sessionToken;
    if (token != null && !active) {
      try {
        cancelSession(sessionToken: token);
      } catch (_) {}
    }
    // Clean up app-dir copy if it was already exported to Downloads.
    _deleteAppDirCopyIfExported();
    if (!active) {
      TransferLock.release(_lockToken);
      _lockToken = null;
      _localSub?.cancel();
      _remoteSub?.cancel();
    }
    _reArmTimer?.cancel();
    super.dispose();
  }

  /// Deletes the app-dir copy of the received file if it was successfully
  /// exported to public Downloads. The app-dir copy is only needed for
  /// Open/Share; once the user moves on, reclaim the space.
  void _deleteAppDirCopyIfExported() {
    final path = _savedFilePath;
    if (path != null && _savedLocation != null) {
      try {
        final f = File(path);
        if (f.existsSync()) f.deleteSync();
      } catch (_) {}
    }
  }

  void _stopReceiving({
    Object? lockToken,
    bool resetPhase = true,
    bool keepRoomCode = false,
  }) {
    TransferLock.release(lockToken ?? _lockToken);
    _lockToken = null;
    final token = _sessionToken;
    if (token != null) {
      try {
        cancelSession(sessionToken: token);
      } catch (_) {}
    }
    _sessionToken = null;
    _localSub?.cancel();
    _remoteSub?.cancel();
    _reArmTimer?.cancel();
    setState(() {
      _isListening = false;
      if (resetPhase) {
        _phase = TransferUiPhase.idle;
        _terminalEventReceived = false;
      }
      _statusMessage = 'Tap radar to start receiving';
      _pin = null;
      _unifiedQrPayload = null;
      if (!keepRoomCode) {
        _roomCode = null;
      }
      _selectedPathBadge = null;
      _requirePinActive = false;
      _progress = null;
      _totalBytes = null;
      _transferredBytes = null;
      _resumeBaselineBytes = null;
      _metrics = null;
      _speedText = null;
      _etaText = null;
      _savedFilePath = null;
      _savedLocation = null;
    });
  }

  Future<void> _startUnifiedReceiver({String? existingRoomCode}) async {
    if (_isListening) return;

    final grantedStorage = await ReceiveStorage.ensurePermission();
    if (!grantedStorage) {
      if (mounted) {
        setState(() {
          _terminalEventReceived = true;
          _phase = TransferUiPhase.failed;
          _statusMessage = 'Storage permission needed to save files';
        });
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: const Text(
              'Storage permission is required to save files to Download',
            ),
            action: SnackBarAction(
              label: 'Settings',
              onPressed: () => openAppSettings(),
            ),
          ),
        );
      }
      return;
    }

    await Permission.nearbyWifiDevices.request();
    if (!mounted) return;

    final settings = context.read<SettingsService>();
    final outputDir = await ReceiveStorage.outputDir(
      customDir: settings.customReceiveFolder,
    );
    if (!mounted) return;
    final deviceName = settings.deviceName;
    final requirePin = settings.requirePin;
    final relayServerUrl = settings.relayServerUrl;

    final code = existingRoomCode ?? generateRoomCodeSync();
    final myPeerId = generatePeerIdSync();
    final localIps = getLocalIpsSync();

    final iceServers = settings.iceServers
        .split('\n')
        .map((e) => e.trim())
        .where((e) => e.isNotEmpty)
        .map((e) => IceServerSetting(urls: e))
        .toList();

    final iceServersJson = await InternetSettings.buildIceServersJsonWithTurn(
      relayServerUrl,
      myPeerId,
      iceServers,
    );

    if (!mounted) return;

    setState(() {
      _isListening = true;
      _phase = TransferUiPhase.listening;
      _terminalEventReceived = false;
      _requirePinActive = requirePin;
      _roomCode = code;
      _selectedPathBadge = null;
      _statusMessage = 'Ready to receive files (Wi-Fi & Internet active)';
      // Publish only the full, fresh session QR after Listening arrives.
      _unifiedQrPayload = null;
    });

    Object? lockToken;
    try {
      lockToken = await TransferLock.acquire();
      _lockToken = lockToken;
    } catch (error) {
      if (mounted) {
        _handleLogEvent({
          'level': 'Warn',
          'message': 'Transfer lock unavailable: $error',
        });
      }
    }

    final sessionToken = DateTime.now().millisecondsSinceEpoch.toString();
    _sessionToken = sessionToken;
    _localSub =
        startReceiveUnified(
          sessionToken: sessionToken,
          outputDir: outputDir,
          relayServerUrl: relayServerUrl,
          sessionId: code,
          myPeerId: myPeerId,
          iceServersJson: iceServersJson,
          connectTimeoutSecs: BigInt.from(600),
          port: 0,
          requirePin: requirePin,
          autoAccept: false,
          deviceName: deviceName,
        ).listen(
          (eventJson) {
            if (!mounted) return;
            final event = jsonDecode(eventJson);

            if (event['Log'] != null) {
              _handleLogEvent(event['Log']);
              return;
            }

            if (event['Transfer'] != null) {
              final trans = event['Transfer'];
              if (trans['Listening'] != null) {
                final listening = trans['Listening'];
                final token = listening['pin']?.toString();
                final port = listening['port'] as int?;
                final pubKey = listening['public_key']?.toString();
                final qrSecret = listening['qr_secret']?.toString();
                setState(() {
                  _pin = token;
                  _statusMessage = 'Ready to receive files';
                  _unifiedQrPayload = QrPayload.encodeUnified(
                    UnifiedSharePayload(
                      roomCode: code,
                      lanIps: localIps,
                      port: port ?? 0,
                      pin: requirePin ? token : null,
                      peerId: myPeerId,
                      deviceName: deviceName,
                      publicKey: pubKey,
                      qrSecret: qrSecret,
                    ),
                  );
                });
                return;
              }
              if (trans['PathSelected'] != null) {
                final path = trans['PathSelected']['path'];
                setState(() {
                  _selectedPathBadge = formatSelectedPath(path);
                });
              }
              _handleTransferEvent(trans, outputDir, lockToken);
            }
          },
          onDone: () {
            TransferLock.release(lockToken);
            _lockToken = null;
            if (mounted) {
              setState(() {
                _isListening = false;
                if (!_terminalEventReceived && !_phase.isTerminal) {
                  _phase = TransferUiPhase.idle;
                }
              });
            }
          },
          onError: (e) {
            TransferLock.release(lockToken);
            _lockToken = null;
            if (mounted) {
              if (_terminalEventReceived || _phase.isTerminal) return;
              setState(() {
                _terminalEventReceived = true;
                _phase = TransferUiPhase.failed;
                _statusMessage = friendlyError(e);
                _isListening = false;
              });
            }
          },
        );
  }

  void _handleTransferEvent(
    dynamic transEvent,
    String outputDir,
    Object? lockToken,
  ) {
    if (transEvent['StateChanged'] != null) {
      if (_terminalEventReceived) return;
      final state = transEvent['StateChanged']['state'];
      if (state != 'Closed') {
        setState(() {
          _statusMessage = friendlyState(state);
        });
      }
    } else if (transEvent['ConnectionEstablished'] != null) {
      if (_terminalEventReceived) return;
      final mode = transEvent['ConnectionEstablished']['mode'];
      setState(() {
        _selectedPathBadge = formatTransferMode(mode);
        _statusMessage = _selectedPathBadge == null
            ? 'Connected to device'
            : 'Connected via $_selectedPathBadge';
      });
    } else if (transEvent['IncomingRequest'] != null) {
      if (_terminalEventReceived) return;
      final req = transEvent['IncomingRequest'];
      final fileName = req['file_name'] ?? 'Unknown file';
      final totalBytes = req['total_bytes'] ?? 0;
      final senderName = req['sender_name'] as String?;
      final peer = req['peer'] as String?;
      final pubKey = req['public_key'] as String?;
      final settings = context.read<SettingsService>();
      final trust = settings.getTrustStatus(
        peerName: senderName ?? peer,
        publicKey: pubKey,
      );

      final masterAutoAccept = settings.autoAccept;
      final shouldAutoAccept =
          (masterAutoAccept || trust.autoAccept) && !trust.sameNameNewKey;

      if (shouldAutoAccept) {
        final token = _sessionToken;
        if (token != null) {
          try {
            respondToIncoming(sessionToken: token, accept: true);
          } catch (_) {}
        }
        setState(() {
          _phase = TransferUiPhase.connecting;
          _statusMessage =
              'Accepting $fileName (${formatBytes(totalBytes)}) from ${senderName ?? peer ?? "device"}...';
        });
      } else {
        setState(() {
          _phase = TransferUiPhase.awaitingApproval;
        });
        _showIncomingRequestDialog(
          fileName: fileName,
          totalBytes: totalBytes,
          peer: peer,
          senderName: senderName,
          trustState: trust.trustState,
          sameNameNewKey: trust.sameNameNewKey,
        );
      }
    } else if (transEvent['Cancelled'] != null) {
      TransferLock.release(lockToken);
      _lockToken = null;
      setState(() {
        _terminalEventReceived = true;
        _phase = TransferUiPhase.cancelled;
        _statusMessage = 'Sender cancelled the transfer';
        _progress = null;
        _speedText = null;
        _etaText = null;
      });
      _reArmTimer?.cancel();
    } else if (transEvent['Declined'] != null) {
      TransferLock.release(lockToken);
      _lockToken = null;
      final reason = transEvent['Declined']['reason'];
      setState(() {
        _terminalEventReceived = true;
        _phase = TransferUiPhase.failed;
        _statusMessage = reason == 'cancelled'
            ? 'Sender cancelled the transfer'
            : 'Transfer declined';
        _progress = null;
        _speedText = null;
        _etaText = null;
      });
      _reArmTimer?.cancel();
    } else if (transEvent['Started'] != null) {
      if (_terminalEventReceived) return;
      final started = transEvent['Started'];
      final total = started['total_bytes'] as int? ?? 0;
      final resumed = started['resumed_bytes'] as int? ?? 0;
      setState(() {
        _phase = TransferUiPhase.transferring;
        _statusMessage = resumed > 0
            ? 'Resuming ${started['file_name']} from ${formatBytes(resumed)}...'
            : 'Receiving ${started['file_name']}...';
        _resumeBaselineBytes = resumed;
        _transferredBytes = resumed;
        _totalBytes = total;
        _metrics = TransferMetricsState.start(
          totalBytes: total,
          resumedBytes: resumed,
        );
        _progress = total > 0 ? (resumed / total).clamp(0.0, 1.0) : 0.0;
        _speedText = null;
        _etaText = null;
      });
    } else if (transEvent['Failed'] != null) {
      setState(() {
        _terminalEventReceived = true;
        _phase = TransferUiPhase.failed;
        _statusMessage = friendlyError(transEvent['Failed']['message']);
        _progress = null;
        _speedText = null;
        _etaText = null;
        _metrics = null;
      });
    } else if (transEvent['Resumed'] != null) {
      if (_terminalEventReceived) return;
      setState(() {
        _phase = TransferUiPhase.transferring;
        final resumedBytes = transEvent['Resumed']['resumed_bytes'] ?? 0;
        final percent = _totalBytes != null && _totalBytes! > 0
            ? (resumedBytes / _totalBytes! * 100).toStringAsFixed(1)
            : '0';
        _statusMessage = 'Resuming from $percent%...';
      });
    } else if (transEvent['Progress'] != null) {
      if (_terminalEventReceived) return;
      final p = transEvent['Progress'];
      final currentTransferred = p['transferred_bytes'] as int? ?? 0;
      final total = p['total_bytes'] as int? ?? _totalBytes ?? 0;
      setState(() {
        _phase = TransferUiPhase.transferring;
        _transferredBytes = currentTransferred;
        _totalBytes = total;
        if (_metrics != null) {
          final update = _metrics!.update(currentTransferred);
          _progress = update.progressFraction;
          if (update.speedBps != null) {
            _speedText = '${formatBytes(update.speedBps!.round())}/s';
          }
          _etaText = update.etaSeconds != null && update.etaSeconds! > 0
              ? '${update.etaSeconds}s left'
              : '';
        } else if (_totalBytes != null && _totalBytes! > 0) {
          _progress = (currentTransferred / _totalBytes!).clamp(0.0, 1.0);
        }
      });
    } else if (transEvent['Completed'] != null) {
      _terminalEventReceived = true;
      TransferLock.release(lockToken);
      _lockToken = null;
      final summary = transEvent['Completed'];
      final fileName = summary['file_name'];
      final localPath = fileName != null ? '$outputDir/$fileName' : null;
      final peerName =
          summary['peer_name'] ?? summary['peer'] ?? 'Unknown sender';
      final elapsedMs = summary['elapsed_ms'];
      final mode = formatTransferMode(summary['mode']);
      _selectedPathBadge = mode;
      final resumedBytes =
          summary['resumed_bytes'] as int? ?? _resumeBaselineBytes ?? 0;
      final totalBytes = summary['total_bytes'] as int? ?? _totalBytes ?? 0;
      final sessionBytes = max(0, totalBytes - resumedBytes);
      final settings = context.read<SettingsService>();
      settings.addTransferHistory({
        'direction': 'receive',
        'fileName': fileName ?? 'Unknown file',
        'size': totalBytes,
        'resumedBytes': resumedBytes,
        'sessionBytes': sessionBytes,
        'peerName': peerName,
        'durationMs': elapsedMs,
        'mode': summary['mode'],
        'path': localPath,
        'timestamp': DateTime.now().toIso8601String(),
      });

      // Build a rich status message with summary details.
      String statusMsg = 'Transfer complete!';
      if (elapsedMs != null) {
        statusMsg = resumedBytes > 0
            ? 'Received from $peerName in ${formatDuration(elapsedMs)} (Resumed from ${formatBytes(resumedBytes)})'
            : 'Received from $peerName in ${formatDuration(elapsedMs)}';
      }

      setState(() {
        _phase = TransferUiPhase.succeeded;
        _statusMessage = statusMsg;
        _progress = 1.0;
        _savedFilePath = localPath;
        _savedLocation = null;
        _completedPeerName = peerName;
        _completedDuration = elapsedMs != null
            ? formatDuration(elapsedMs)
            : null;
        _completedMode = mode;
        _metrics = null;
      });

      if (localPath != null) {
        ReceiveStorage.exportToDownloads(localPath)
            .then((saved) {
              if (mounted && saved != null) {
                setState(() => _savedLocation = saved);
              }
            })
            .catchError((_) {});
      }
    }
  }

  void _reArmReceiving() {
    _reArmTimer?.cancel();
    // Delete the app-dir copy now that the user has had time to Open/Share.
    _deleteAppDirCopyIfExported();
    final currentCode = _roomCode;
    _stopReceiving(resetPhase: true, keepRoomCode: true);
    _startUnifiedReceiver(existingRoomCode: currentCode);
  }

  Future<void> _showIncomingRequestDialog({
    required String fileName,
    required int totalBytes,
    String? peer,
    String? senderName,
    String trustState = 'unverified',
    bool sameNameNewKey = false,
  }) async {
    final token = _sessionToken;
    if (token == null) return;
    setState(
      () => _statusMessage = 'Incoming file — waiting for your decision',
    );
    final accepted = await showDialog<bool>(
      context: context,
      barrierDismissible: false,
      builder: (context) => AlertDialog(
        title: Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            const Text('Incoming file'),
            if (trustState == 'trusted')
              Container(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                decoration: BoxDecoration(
                  color: AppTheme.accentPrimary.withValues(alpha: 0.12),
                  borderRadius: BorderRadius.circular(6),
                  border: Border.all(
                    color: AppTheme.accentPrimary.withValues(alpha: 0.3),
                  ),
                ),
                child: const Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Icon(
                      Icons.shield_outlined,
                      size: 12,
                      color: AppTheme.accentPrimary,
                    ),
                    SizedBox(width: 4),
                    Text(
                      'Saved Device',
                      style: TextStyle(
                        color: AppTheme.accentPrimary,
                        fontSize: 10.5,
                        fontWeight: FontWeight.w700,
                      ),
                    ),
                  ],
                ),
              ),
          ],
        ),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (sameNameNewKey)
              Container(
                margin: const EdgeInsets.only(bottom: 12),
                padding: const EdgeInsets.all(10),
                decoration: BoxDecoration(
                  color: AppTheme.accentDanger.withValues(alpha: 0.1),
                  borderRadius: BorderRadius.circular(8),
                  border: Border.all(
                    color: AppTheme.accentDanger.withValues(alpha: 0.35),
                  ),
                ),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    const Icon(
                      Icons.shield_outlined,
                      color: AppTheme.accentDanger,
                      size: 20,
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          const Text(
                            'Same Name, New Key Warning',
                            style: TextStyle(
                              color: AppTheme.accentDanger,
                              fontWeight: FontWeight.bold,
                              fontSize: 12,
                            ),
                          ),
                          const SizedBox(height: 2),
                          Text(
                            'A saved device is named "$senderName", but this connection uses a DIFFERENT cryptographic key. Possible spoofing or impersonation attempt.',
                            style: TextStyle(
                              color: AppTheme.textPrimaryOf(context),
                              fontSize: 11,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
            Text(fileName, style: const TextStyle(fontWeight: FontWeight.bold)),
            const SizedBox(height: 4),
            Text(
              formatBytes(totalBytes),
              style: TextStyle(color: AppTheme.textSecondaryOf(context)),
            ),
            if (senderName != null) ...[
              const SizedBox(height: 8),
              Text(
                'From: $senderName',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              if (peer != null) ...[
                const SizedBox(height: 2),
                Text(
                  peer,
                  style: TextStyle(
                    color: AppTheme.textSecondaryOf(context),
                    fontSize: 11,
                  ),
                ),
              ],
            ] else if (peer != null) ...[
              const SizedBox(height: 4),
              Text(
                'From: $peer',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
            ],
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Decline'),
          ),
          ElevatedButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Accept'),
          ),
        ],
      ),
    );
    if (!mounted) return;
    try {
      respondToIncoming(sessionToken: token, accept: accepted == true);
    } catch (_) {}
    setState(() {
      if (accepted != true) {
        _statusMessage = 'Transfer declined';
      }
    });
  }

  Future<void> _copyRoomCode() async {
    if (_roomCode == null) return;
    try {
      await Clipboard.setData(ClipboardData(text: _roomCode!));
      if (!mounted) return;
      setState(() => _roomCodeCopied = true);
      Future.delayed(const Duration(seconds: 2), () {
        if (mounted) setState(() => _roomCodeCopied = false);
      });
    } catch (_) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text('Could not copy — copy the code manually'),
          ),
        );
      }
    }
  }

  void _showFileMissingSnack() {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(
        content: Text(
          'This file was moved or deleted and can no longer be opened.',
        ),
      ),
    );
  }

  String _openResultMessage(ResultType type) {
    switch (type) {
      case ResultType.noAppToOpen:
        return 'No app is available to open this file type';
      case ResultType.permissionDenied:
        return 'Permission denied while opening the file';
      case ResultType.fileNotFound:
        return 'This file was moved or deleted';
      default:
        return 'Could not open the file';
    }
  }

  Future<void> _openSavedFile() async {
    final path = _savedFilePath;
    if (path == null) return;
    if (!await File(path).exists()) {
      _showFileMissingSnack();
      return;
    }
    final result = await OpenFilex.open(path);
    if (result.type != ResultType.done && mounted) {
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(SnackBar(content: Text(_openResultMessage(result.type))));
    }
  }

  Future<void> _shareSavedFile() async {
    final path = _savedFilePath;
    if (path == null) return;
    if (!await File(path).exists()) {
      _showFileMissingSnack();
      return;
    }
    try {
      // ignore: deprecated_member_use
      await Share.shareXFiles([XFile(path)]);
    } catch (_) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('Could not share the file')),
        );
      }
    }
  }

  Widget _buildUnifiedCard() {
    if (_roomCode == null) return const SizedBox.shrink();
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
      decoration: BoxDecoration(
        color: AppTheme.bgCardOf(context),
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: AppTheme.accentPrimary),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      'Room Code',
                      style: TextStyle(
                        fontSize: 12,
                        color: AppTheme.textSecondaryOf(context),
                      ),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                    ),
                    const SizedBox(height: 4),
                    FittedBox(
                      fit: BoxFit.scaleDown,
                      alignment: Alignment.centerLeft,
                      child: Text(
                        _roomCode!,
                        style: const TextStyle(
                          fontSize: 26,
                          fontWeight: FontWeight.bold,
                          letterSpacing: 3,
                          color: AppTheme.accentPrimary,
                        ),
                        maxLines: 1,
                      ),
                    ),
                    if (_requirePinActive && _pin != null) ...[
                      const SizedBox(height: 2),
                      Text(
                        'PIN: $_pin',
                        style: TextStyle(
                          fontSize: 12,
                          fontWeight: FontWeight.w600,
                          color: AppTheme.textSecondaryOf(context),
                        ),
                      ),
                    ],
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        GestureDetector(
                          onTap: _copyRoomCode,
                          child: Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 10,
                              vertical: 6,
                            ),
                            decoration: BoxDecoration(
                              color: AppTheme.bgSidebarOf(context),
                              borderRadius: BorderRadius.circular(8),
                            ),
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Icon(
                                  _roomCodeCopied ? Icons.check : Icons.copy,
                                  size: 16,
                                  color: _roomCodeCopied
                                      ? AppTheme.accentPrimary
                                      : AppTheme.textSecondaryOf(context),
                                ),
                                const SizedBox(width: 4),
                                Text(
                                  _roomCodeCopied ? 'Copied' : 'Copy',
                                  style: TextStyle(
                                    fontSize: 12,
                                    color: _roomCodeCopied
                                        ? AppTheme.accentPrimary
                                        : AppTheme.textSecondaryOf(context),
                                    fontWeight: FontWeight.w500,
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                        const SizedBox(width: 8),
                        GestureDetector(
                          // ignore: deprecated_member_use
                          onTap: () => Share.share(
                            'Use this code to send files on Plenum: $_roomCode',
                          ),
                          child: Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 10,
                              vertical: 6,
                            ),
                            decoration: BoxDecoration(
                              color: AppTheme.bgSidebarOf(context),
                              borderRadius: BorderRadius.circular(8),
                            ),
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Icon(
                                  Icons.share,
                                  size: 16,
                                  color: AppTheme.textSecondaryOf(context),
                                ),
                                const SizedBox(width: 4),
                                Text(
                                  'Share',
                                  style: TextStyle(
                                    fontSize: 12,
                                    color: AppTheme.textSecondaryOf(context),
                                    fontWeight: FontWeight.w500,
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                      ],
                    ),
                  ],
                ),
              ),
              if (_unifiedQrPayload != null) ...[
                const SizedBox(width: 14),
                GestureDetector(
                  onTap: () => _showEnlargedQrDialog(context),
                  child: QrCardFrame(
                    showCorners: false,
                    cardRadius: 14,
                    padding: const EdgeInsets.all(6),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        QrImageView(
                          data: _unifiedQrPayload!,
                          version: QrVersions.auto,
                          size: 84,
                          backgroundColor: Colors.white,
                          padding: const EdgeInsets.all(2),
                          eyeStyle: const QrEyeStyle(
                            eyeShape: QrEyeShape.square,
                            color: Colors.black,
                          ),
                          dataModuleStyle: const QrDataModuleStyle(
                            dataModuleShape: QrDataModuleShape.square,
                            color: Colors.black,
                          ),
                        ),
                        const SizedBox(height: 2),
                        const Text(
                          'Tap to enlarge',
                          style: TextStyle(
                            fontSize: 9,
                            fontWeight: FontWeight.w600,
                            color: Colors.black54,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ],
          ),
          const SizedBox(height: 8),
          Text(
            'Scan QR with sender, or enter room code above',
            style: TextStyle(
              fontSize: 11,
              color: AppTheme.textSecondaryOf(context),
            ),
            textAlign: TextAlign.center,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          ),
        ],
      ),
    );
  }

  void _showEnlargedQrDialog(BuildContext context) {
    if (_unifiedQrPayload == null) return;
    showDialog(
      context: context,
      builder: (ctx) => Dialog(
        backgroundColor: AppTheme.bgCardOf(context),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(20),
          side: BorderSide(color: AppTheme.borderColorOf(context)),
        ),
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  Text(
                    'Scan to Connect',
                    style: TextStyle(
                      fontSize: 16,
                      fontWeight: FontWeight.bold,
                      color: AppTheme.textPrimaryOf(context),
                    ),
                  ),
                  IconButton(
                    icon: Icon(
                      Icons.close,
                      size: 20,
                      color: AppTheme.textSecondaryOf(context),
                    ),
                    onPressed: () => Navigator.of(ctx).pop(),
                  ),
                ],
              ),
              const SizedBox(height: 20),
              QrCardFrame(
                cardRadius: 18,
                cornerLength: 28,
                borderWidth: 3.5,
                cornerOffset: 4,
                padding: const EdgeInsets.all(12),
                child: QrImageView(
                  data: _unifiedQrPayload!,
                  version: QrVersions.auto,
                  size: 220,
                  backgroundColor: Colors.white,
                  padding: const EdgeInsets.all(4),
                  eyeStyle: const QrEyeStyle(
                    eyeShape: QrEyeShape.square,
                    color: Colors.black,
                  ),
                  dataModuleStyle: const QrDataModuleStyle(
                    dataModuleShape: QrDataModuleShape.square,
                    color: Colors.black,
                  ),
                ),
              ),
              const SizedBox(height: 20),
              Text(
                'Room: $_roomCode${_pin != null ? ' • PIN: $_pin' : ''}',
                style: const TextStyle(
                  fontSize: 13,
                  fontWeight: FontWeight.w600,
                  color: AppTheme.accentPrimary,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildSuccessCard() {
    return Container(
      margin: const EdgeInsets.only(top: 12),
      padding: const EdgeInsets.all(20),
      decoration: BoxDecoration(
        color: AppTheme.bgCardOf(context),
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: AppTheme.borderColorOf(context)),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          const Center(child: SuccessCheck()),
          const SizedBox(height: 14),
          Text(
            _completedFileName ?? 'File received successfully',
            style: TextStyle(
              fontSize: 17,
              fontWeight: FontWeight.bold,
              color: AppTheme.textPrimaryOf(context),
            ),
            textAlign: TextAlign.center,
            maxLines: 2,
            overflow: TextOverflow.ellipsis,
          ),
          const SizedBox(height: 14),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
            decoration: BoxDecoration(
              color: AppTheme.bgSidebarOf(context),
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: AppTheme.borderColorOf(context)),
            ),
            child: Column(
              children: [
                if (_completedPeerName != null) ...[
                  Row(
                    children: [
                      Icon(
                        Icons.monitor,
                        size: 16,
                        color: AppTheme.textSecondaryOf(context),
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Text(
                          _completedPeerName!,
                          style: TextStyle(
                            color: AppTheme.textSecondaryOf(context),
                            fontSize: 13,
                          ),
                        ),
                      ),
                      if (!context.watch<SettingsService>().isSavedDevice(
                        _completedPeerName,
                      ))
                        GestureDetector(
                          onTap: () {
                            context.read<SettingsService>().addSavedDevice(
                              SavedDevice(
                                id: DateTime.now().millisecondsSinceEpoch
                                    .toString(),
                                name: _completedPeerName!,
                                addedAt: DateTime.now(),
                                autoAccept: true,
                              ),
                            );
                            ScaffoldMessenger.of(context).showSnackBar(
                              SnackBar(
                                content: Text(
                                  'Saved "$_completedPeerName" to saved devices',
                                ),
                                behavior: SnackBarBehavior.floating,
                                shape: RoundedRectangleBorder(
                                  borderRadius: BorderRadius.circular(8),
                                ),
                              ),
                            );
                          },
                          child: Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 8,
                              vertical: 3,
                            ),
                            decoration: BoxDecoration(
                              color: AppTheme.accentPrimary.withValues(
                                alpha: 0.15,
                              ),
                              borderRadius: BorderRadius.circular(6),
                            ),
                            child: const Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Icon(
                                  Icons.shield_outlined,
                                  size: 13,
                                  color: AppTheme.accentPrimary,
                                ),
                                SizedBox(width: 4),
                                Text(
                                  'Save Device',
                                  style: TextStyle(
                                    fontSize: 11,
                                    fontWeight: FontWeight.bold,
                                    color: AppTheme.accentPrimary,
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                    ],
                  ),
                  const SizedBox(height: 8),
                ],
                Row(
                  children: [
                    Icon(
                      Icons.timer_outlined,
                      size: 16,
                      color: AppTheme.textSecondaryOf(context),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        '${_completedDuration ?? "-"} • ${_completedMode ?? "Unknown"}',
                        style: TextStyle(
                          color: AppTheme.textSecondaryOf(context),
                          fontSize: 13,
                        ),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
          const SizedBox(height: 10),
          Container(
            width: double.infinity,
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
            decoration: BoxDecoration(
              color: AppTheme.accentPrimary.withValues(alpha: 0.1),
              borderRadius: BorderRadius.circular(8),
              border: Border.all(
                color: AppTheme.accentPrimary.withValues(alpha: 0.4),
              ),
            ),
            child: Text(
              _savedLocation != null
                  ? 'Saved to $_savedLocation'
                  : 'Saved to Downloads',
              style: TextStyle(
                color: AppTheme.textPrimaryOf(context),
                fontSize: 12,
                fontWeight: FontWeight.w600,
              ),
              textAlign: TextAlign.center,
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
            ),
          ),
          const SizedBox(height: 16),
          Row(
            children: [
              Expanded(
                child: ElevatedButton(
                  onPressed: _openSavedFile,
                  style: ElevatedButton.styleFrom(
                    backgroundColor: AppTheme.accentPrimary,
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  child: const Text(
                    'Open',
                    style: TextStyle(
                      fontWeight: FontWeight.w600,
                      color: Colors.white,
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: OutlinedButton(
                  onPressed: _shareSavedFile,
                  style: OutlinedButton.styleFrom(
                    side: const BorderSide(color: AppTheme.accentPrimary),
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  child: const Text(
                    'Share',
                    style: TextStyle(
                      fontWeight: FontWeight.w600,
                      color: AppTheme.accentPrimary,
                    ),
                  ),
                ),
              ),
            ],
          ),
          const SizedBox(height: 10),
          Row(
            children: [
              Expanded(
                child: ElevatedButton(
                  onPressed: _reArmReceiving,
                  style: ElevatedButton.styleFrom(
                    backgroundColor: AppTheme.accentPrimary,
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  child: const Text(
                    'Receive More',
                    style: TextStyle(
                      fontWeight: FontWeight.w600,
                      color: Colors.white,
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: OutlinedButton(
                  onPressed: _reArmReceiving,
                  style: OutlinedButton.styleFrom(
                    side: BorderSide(color: AppTheme.borderColorOf(context)),
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  child: Text(
                    'Done',
                    style: TextStyle(
                      fontWeight: FontWeight.w600,
                      color: AppTheme.textPrimaryOf(context),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _buildInterruptedCard() {
    final isCancelled = _phase == TransferUiPhase.cancelled;
    return Container(
      margin: const EdgeInsets.only(top: 12),
      padding: const EdgeInsets.all(24),
      decoration: BoxDecoration(
        color: AppTheme.bgCardOf(context),
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: AppTheme.borderColorOf(context)),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Container(
            width: 56,
            height: 56,
            decoration: BoxDecoration(
              color: isCancelled
                  ? AppTheme.textSecondaryOf(context).withValues(alpha: 0.12)
                  : AppTheme.accentDanger.withValues(alpha: 0.12),
              borderRadius: BorderRadius.circular(16),
              border: Border.all(
                color: isCancelled
                    ? AppTheme.textSecondaryOf(context).withValues(alpha: 0.25)
                    : AppTheme.accentDanger.withValues(alpha: 0.25),
              ),
            ),
            child: Center(
              child: Icon(
                isCancelled ? Icons.close_rounded : Icons.error_outline_rounded,
                size: 26,
                color: isCancelled
                    ? AppTheme.textSecondaryOf(context)
                    : AppTheme.accentDanger,
              ),
            ),
          ),
          const SizedBox(height: 14),
          Text(
            isCancelled ? 'Transfer Cancelled' : 'Transfer Interrupted',
            style: TextStyle(
              fontSize: 17,
              fontWeight: FontWeight.bold,
              color: AppTheme.textPrimaryOf(context),
            ),
            textAlign: TextAlign.center,
          ),
          const SizedBox(height: 6),
          Text(
            _statusMessage.isNotEmpty
                ? _statusMessage
                : (isCancelled
                      ? 'Transfer was cancelled.'
                      : 'Could not receive file.'),
            style: TextStyle(
              fontSize: 13,
              color: AppTheme.textSecondaryOf(context),
            ),
            textAlign: TextAlign.center,
          ),
          const SizedBox(height: 20),
          ElevatedButton.icon(
            onPressed: () {
              _stopReceiving(resetPhase: true);
              _startUnifiedReceiver();
            },
            icon: const Icon(
              Icons.refresh_rounded,
              size: 16,
              color: Colors.white,
            ),
            label: const Text(
              'Start Over',
              style: TextStyle(
                fontWeight: FontWeight.bold,
                color: Colors.white,
              ),
            ),
            style: ElevatedButton.styleFrom(
              backgroundColor: AppTheme.accentPrimary,
              padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 12),
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(8),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildActiveReceivingCard() {
    final fileName = _currentFileName ?? 'Incoming file';
    final fileSize = _totalBytes ?? 0;

    return Container(
      margin: const EdgeInsets.only(top: 12),
      padding: const EdgeInsets.all(24),
      decoration: BoxDecoration(
        color: AppTheme.bgCardOf(context),
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: AppTheme.borderColorOf(context)),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Container(
            width: 56,
            height: 56,
            decoration: BoxDecoration(
              color: AppTheme.accentPrimary.withValues(alpha: 0.12),
              borderRadius: BorderRadius.circular(16),
            ),
            child: const Center(child: AppFileIcon(size: 28)),
          ),
          const SizedBox(height: 14),
          Text(
            'Receiving $fileName...',
            style: TextStyle(
              fontSize: 17,
              fontWeight: FontWeight.bold,
              color: AppTheme.textPrimaryOf(context),
            ),
            textAlign: TextAlign.center,
            maxLines: 2,
            overflow: TextOverflow.ellipsis,
          ),
          const SizedBox(height: 4),
          Text(
            _currentPeerName != null
                ? 'From $_currentPeerName'
                : (fileSize > 0
                      ? 'Receiving (${formatBytes(fileSize)})...'
                      : 'Receiving file...'),
            style: TextStyle(
              fontSize: 13,
              color: AppTheme.textSecondaryOf(context),
            ),
            textAlign: TextAlign.center,
          ),
          if (_selectedPathBadge != null) ...[
            TransferRouteBadge(
              route: _selectedPathBadge!,
              margin: const EdgeInsets.only(top: 12),
            ),
          ],
          const SizedBox(height: 20),
          if (_progress != null) ...[
            ClipRRect(
              borderRadius: BorderRadius.circular(4),
              child: LinearProgressIndicator(
                value: _progress,
                minHeight: 8,
                backgroundColor: AppTheme.bgSidebarOf(context),
                valueColor: const AlwaysStoppedAnimation<Color>(
                  AppTheme.accentPrimary,
                ),
              ),
            ),
            const SizedBox(height: 8),
            Row(
              children: [
                Text(
                  '${(_progress! * 100).toStringAsFixed(1)}% • ${formatBytes(_transferredBytes ?? 0)} / ${formatBytes(_totalBytes ?? 0)}',
                  style: TextStyle(
                    color: AppTheme.textSecondaryOf(context),
                    fontSize: 12,
                  ),
                ),
                if (_speedText != null) ...[
                  const Spacer(),
                  Flexible(
                    child: Text(
                      '$_speedText${_etaText != null && _etaText!.isNotEmpty ? " • $_etaText" : ""}',
                      style: TextStyle(
                        color: AppTheme.textSecondaryOf(context),
                        fontSize: 12,
                      ),
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.end,
                    ),
                  ),
                ],
              ],
            ),
          ] else ...[
            Row(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                const SizedBox(
                  width: 16,
                  height: 16,
                  child: CircularProgressIndicator(
                    strokeWidth: 2,
                    color: AppTheme.accentPrimary,
                  ),
                ),
                const SizedBox(width: 10),
                Text(
                  _statusMessage.isNotEmpty
                      ? _statusMessage
                      : 'Connecting to sender...',
                  style: TextStyle(
                    color: AppTheme.textSecondaryOf(context),
                    fontSize: 13,
                  ),
                ),
              ],
            ),
          ],
          const SizedBox(height: 24),
          OutlinedButton(
            onPressed: () async {
              if (_sessionToken != null) {
                try {
                  cancelSession(sessionToken: _sessionToken!);
                } catch (_) {}
              }
              setState(() {
                _phase = TransferUiPhase.cancelled;
                _statusMessage = 'Transfer cancelled';
              });
            },
            style: OutlinedButton.styleFrom(
              side: BorderSide(color: AppTheme.borderColorOf(context)),
              padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 10),
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(8),
              ),
            ),
            child: Text(
              'Cancel Transfer',
              style: TextStyle(
                color: AppTheme.textPrimaryOf(context),
                fontWeight: FontWeight.w600,
                fontSize: 13,
              ),
            ),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final isSuccess = _phase == TransferUiPhase.succeeded;
    final isInterrupted =
        _phase == TransferUiPhase.failed || _phase == TransferUiPhase.cancelled;
    final isTransferring =
        _phase == TransferUiPhase.transferring ||
        (_phase == TransferUiPhase.connecting && _currentFileName != null) ||
        (_progress != null && !isSuccess);

    return Scaffold(
      resizeToAvoidBottomInset: false,
      appBar: AppBar(
        title: const Text(
          'Plenum',
          style: TextStyle(
            fontWeight: FontWeight.w900,
            color: AppTheme.accentPrimary,
            letterSpacing: -0.5,
          ),
        ),
        actions: [
          IconButton(
            icon: const Icon(Icons.settings),
            onPressed: () {
              Navigator.push(
                context,
                MaterialPageRoute(builder: (context) => const SettingsScreen()),
              );
            },
          ),
        ],
      ),
      body: SafeArea(
        child: CustomScrollView(
          physics: const AlwaysScrollableScrollPhysics(),
          slivers: [
            SliverPadding(
              padding: const EdgeInsets.fromLTRB(16, 10, 16, 20),
              sliver: SliverFillRemaining(
                hasScrollBody: false,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    if (isSuccess) ...[
                      _buildSuccessCard(),
                    ] else if (isInterrupted) ...[
                      _buildInterruptedCard(),
                    ] else if (isTransferring) ...[
                      _buildActiveReceivingCard(),
                    ] else ...[
                      const Spacer(),
                      Center(
                        child: GestureDetector(
                          onTap: _isListening ? null : _startUnifiedReceiver,
                          child: AnimatedRadar(isListening: _isListening),
                        ),
                      ),
                      const SizedBox(height: 16),
                      Text(
                        _statusMessage,
                        style: TextStyle(
                          fontSize: 15,
                          color: AppTheme.textSecondaryOf(context),
                        ),
                        textAlign: TextAlign.center,
                        maxLines: 2,
                        overflow: TextOverflow.ellipsis,
                      ),
                      if (_isListening) ...[
                        const SizedBox(height: 6),
                        Center(
                          child: TextButton.icon(
                            onPressed: () => _stopReceiving(resetPhase: true),
                            style: TextButton.styleFrom(
                              visualDensity: VisualDensity.compact,
                              tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                            ),
                            icon: const Icon(
                              Icons.stop_circle,
                              color: AppTheme.accentPrimary,
                              size: 18,
                            ),
                            label: const Text(
                              'Stop Receiving',
                              style: TextStyle(color: AppTheme.accentPrimary),
                            ),
                          ),
                        ),
                      ],
                      const Spacer(),
                      if (_isListening && _roomCode != null) ...[
                        _buildUnifiedCard(),
                      ],
                    ],
                  ],
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
