import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'package:flutter/material.dart';
import 'package:file_picker/file_picker.dart';
import 'package:mobile/src/rust/api/plenum_api.dart';
import '../services/internet_settings.dart';
import '../theme.dart';
import 'package:provider/provider.dart';
import '../services/settings_service.dart';
import '../services/transfer_lock.dart';
import '../services/share_intent_handler.dart';

import '../utils/transfer_status.dart';
import '../utils/formatters.dart';
import '../utils/transfer_metrics.dart';
import '../widgets/success_check.dart';
import '../widgets/qr_scanner_sheet.dart';
import '../widgets/app_icons.dart';
import '../widgets/transfer_route_badge.dart';
import '../utils/qr_payload.dart';
import 'settings_screen.dart';

class SelectedTransferItem {
  final String path;
  final String name;
  final int size;
  final bool isDirectory;

  const SelectedTransferItem({
    required this.path,
    required this.name,
    required this.size,
    required this.isDirectory,
  });
}

class SendScreen extends StatefulWidget {
  const SendScreen({super.key});

  @override
  State<SendScreen> createState() => _SendScreenState();
}

class _SendScreenState extends State<SendScreen> {
  TransferUiPhase _phase = TransferUiPhase.idle;
  bool _terminalEventReceived = false;
  final List<SelectedTransferItem> _selectedItems = [];

  String? get _selectedFile {
    if (_selectedItems.isEmpty) return null;
    if (_selectedItems.length == 1) return _selectedItems.first.path;
    return jsonEncode(_selectedItems.map((e) => e.path).toList());
  }

  int? get _selectedFileSize {
    if (_selectedItems.isEmpty) return null;
    return _selectedItems.fold<int>(0, (sum, item) => sum + item.size);
  }

  String get _displayNameForSelectedItems {
    if (_selectedItems.isEmpty) return 'Unknown file';
    if (_selectedItems.length == 1) return _selectedItems.first.name;
    return '${_selectedItems.first.name} + ${_selectedItems.length - 1} more';
  }

  String _transferStatus = '';
  String? _currentTransferPeerName;
  double? _progress;

  int? _totalBytes;
  int? _transferredBytes;
  int? _resumeBaselineBytes;
  TransferMetricsState? _metrics;
  String? _speedText;
  String? _etaText;

  final TextEditingController _roomCodeController = TextEditingController();
  bool _isConnectingRemote = false;
  String? _sessionToken;

  /// Ownership token for the currently-held [TransferLock], if any.
  Object? _lockToken;
  StreamSubscription<String>? _transferSub;
  bool _transferActive = false;
  bool _showSuccess = false;
  Timer? _autoResetTimer;

  QrPayload? _lastConnectedPayload;
  String? _lastConnectedRoomCode;
  String? _lastPeerName;
  bool _showAllFiles = false;

  String? _completedFileName;
  String? _completedPeerName;
  String? _completedDuration;
  String? _completedMode;
  String? _activePathBadge;
  StreamSubscription<List<SharedFile>>? _shareIntentSub;

  @override
  void initState() {
    super.initState();
    _shareIntentSub = ShareIntentHandler.getSharingStream().listen(
      _handleIncomingSharedFiles,
    );
    ShareIntentHandler.getInitialSharing().then((files) {
      if (files.isNotEmpty && mounted) {
        _handleIncomingSharedFiles(files);
        ShareIntentHandler.consumeInitialSharing();
      }
    });
  }

  void _handleIncomingSharedFiles(List<SharedFile> files) {
    if (!mounted || files.isEmpty) return;
    if (_transferActive) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Cannot add files while a transfer is in progress'),
        ),
      );
      return;
    }
    if (_phase.isTerminal || _showSuccess) {
      _resetTransferUi();
    }
    setState(() {
      for (final f in files) {
        if (!_selectedItems.any((item) => item.path == f.path)) {
          _selectedItems.add(
            SelectedTransferItem(
              path: f.path,
              name: f.name,
              size: f.size,
              isDirectory: false,
            ),
          );
        }
      }
    });
  }

  @override
  void dispose() {
    _shareIntentSub?.cancel();
    final token = _sessionToken;
    if (token != null && !_transferActive) {
      try {
        cancelSession(sessionToken: token);
      } catch (_) {}
    }
    if (!_transferActive) _transferSub?.cancel();
    _autoResetTimer?.cancel();
    _roomCodeController.dispose();
    if (!_transferActive) {
      TransferLock.release(_lockToken);
      _lockToken = null;
      unawaited(FilePicker.clearTemporaryFiles());
      unawaited(ShareIntentHandler.clearSharedCache());
    }
    super.dispose();
  }

  /// Cancels an in-flight transfer: flips the Rust-side flag; the engine
  /// sends `Close` to the peer, emits `Cancelled`, and returns.
  void _cancelTransfer() {
    if (_phase == TransferUiPhase.cancelling || _phase.isTerminal) return;
    final token = _sessionToken;
    if (token != null) {
      setState(() {
        _phase = TransferUiPhase.cancelling;
        _transferStatus = 'Cancelling transfer...';
      });
      try {
        cancelSession(sessionToken: token);
      } catch (_) {}
    }
  }

  void _resetForSendMore() {
    _autoResetTimer?.cancel();
    setState(() {
      _phase = TransferUiPhase.idle;
      _terminalEventReceived = false;
      _transferStatus = '';
      _progress = null;
      _totalBytes = null;
      _transferredBytes = null;
      _resumeBaselineBytes = null;
      _metrics = null;
      _speedText = null;
      _etaText = null;
      _showSuccess = false;
      _completedFileName = null;
      _completedPeerName = null;
      _completedDuration = null;
      _completedMode = null;
      _activePathBadge = null;
      _isConnectingRemote = false;
      _transferActive = false;
      _currentTransferPeerName = null;
      _sessionToken = null;
      _selectedItems.clear();
      _showAllFiles = false;
      if (_lastConnectedRoomCode != null) {
        _roomCodeController.text = _lastConnectedRoomCode!;
      }
    });
  }

  void _resetTransferUi() {
    _autoResetTimer?.cancel();
    _roomCodeController.clear();
    setState(() {
      _phase = TransferUiPhase.idle;
      _terminalEventReceived = false;
      _transferStatus = '';
      _progress = null;
      _totalBytes = null;
      _transferredBytes = null;
      _resumeBaselineBytes = null;
      _metrics = null;
      _speedText = null;
      _etaText = null;
      _showSuccess = false;
      _completedFileName = null;
      _completedPeerName = null;
      _completedDuration = null;
      _completedMode = null;
      _activePathBadge = null;
      _sessionToken = null;
      _isConnectingRemote = false;
      _transferActive = false;
      _currentTransferPeerName = null;
      _lastConnectedPayload = null;
      _lastConnectedRoomCode = null;
      _lastPeerName = null;
      _showAllFiles = false;
    });
    _clearSelectedTemporaryFile();
  }

  Future<void> _clearSelectedTemporaryFile() async {
    try {
      final cleared = await FilePicker.clearTemporaryFiles();
      if (cleared != true) {
        debugPrint('File picker temporary files were not cleared');
      }
    } catch (error) {
      debugPrint('Failed to clear file picker cache: $error');
    }
    unawaited(ShareIntentHandler.clearSharedCache());

    if (!mounted) return;

    setState(() {
      _selectedItems.clear();
      _showAllFiles = false;
    });
  }

  Future<void> _pickFiles() async {
    try {
      if (!_transferActive && _selectedItems.isEmpty) {
        await FilePicker.clearTemporaryFiles();
      }
      final result = await FilePicker.pickFiles(allowMultiple: true);
      if (result != null && result.files.isNotEmpty) {
        setState(() {
          for (final f in result.files) {
            if (f.path != null &&
                !_selectedItems.any((item) => item.path == f.path)) {
              _selectedItems.add(
                SelectedTransferItem(
                  path: f.path!,
                  name: f.name,
                  size: f.size,
                  isDirectory: false,
                ),
              );
            }
          }
        });
      }
    } catch (e) {
      debugPrint('Failed to pick files: $e');
    }
  }

  Future<void> _pickFolder() async {
    try {
      final folderPath = await FilePicker.getDirectoryPath();
      if (folderPath != null && folderPath.isNotEmpty) {
        if (!_selectedItems.any((item) => item.path == folderPath)) {
          final dirName =
              folderPath
                  .split(RegExp(r'[\\/]'))
                  .where((s) => s.isNotEmpty)
                  .lastOrNull ??
              folderPath;
          final size = _computeDirectorySize(folderPath);
          setState(() {
            _selectedItems.add(
              SelectedTransferItem(
                path: folderPath,
                name: dirName,
                size: size,
                isDirectory: true,
              ),
            );
          });
        }
      }
    } catch (e) {
      debugPrint('Failed to pick folder: $e');
    }
  }

  int _computeDirectorySize(String dirPath) {
    try {
      final dir = Directory(dirPath);
      int total = 0;
      for (final entity in dir.listSync(recursive: true, followLinks: false)) {
        if (entity is File) {
          total += entity.lengthSync();
        }
      }
      return total;
    } catch (_) {
      return 0;
    }
  }

  void _removeItem(int index) {
    setState(() {
      _selectedItems.removeAt(index);
      if (_selectedItems.length <= 3) {
        _showAllFiles = false;
      }
    });
    if (_selectedItems.isEmpty) {
      unawaited(FilePicker.clearTemporaryFiles());
    }
  }

  void _clearAllItems() {
    setState(() {
      _selectedItems.clear();
      _showAllFiles = false;
    });
    unawaited(FilePicker.clearTemporaryFiles());
    unawaited(ShareIntentHandler.clearSharedCache());
  }

  void _handleTransferEvent(String eventJson) {
    if (!mounted) return;
    final event = jsonDecode(eventJson);
    if (event['Log'] != null) {
      final log = event['Log'];
      final level = log['level'] ?? 'Info';
      final message = log['message'] ?? '';
      debugPrint('[$level] $message');
      return;
    }
    if (event['Transfer'] != null) {
      final trans = event['Transfer'];
      if (trans['Packaging'] != null) {
        if (_terminalEventReceived) return;
        final pkg = trans['Packaging'];
        final current = pkg['current_item'] ?? 0;
        final total = pkg['total_items'] ?? 0;
        final name = pkg['current_name'] ?? '';
        setState(() {
          _phase = TransferUiPhase.connecting;
          _transferStatus = total > 0
              ? 'Archiving items ($current/$total): $name'
              : 'Preparing archive...';
        });
        return;
      }
      if (trans['PathSelected'] != null) {
        final path = trans['PathSelected']['path'];
        setState(() {
          _activePathBadge = formatSelectedPath(path);
        });
      }
      if (trans['ConnectionEstablished'] != null) {
        setState(() {
          _activePathBadge = formatTransferMode(
            trans['ConnectionEstablished']['mode'],
          );
        });
      }
      if (trans['StateChanged'] != null) {
        if (_terminalEventReceived) return;
        final state = trans['StateChanged']['state'];
        if (state == 'Closed') {
          if (!_showSuccess && !_phase.isTerminal) {
            setState(() {
              _phase = TransferUiPhase.idle;
              _transferStatus = '';
              _progress = null;
              _totalBytes = null;
              _transferredBytes = null;
              _speedText = null;
              _etaText = null;
              _isConnectingRemote = false;
              _transferActive = false;
            });
          }
        } else {
          setState(() {
            _phase = TransferUiPhase.connecting;
            _transferStatus = friendlyState(state);
          });
        }
      } else if (trans['AwaitingApproval'] != null) {
        if (_terminalEventReceived) return;
        setState(() {
          _phase = TransferUiPhase.awaitingApproval;
          _transferStatus = 'Waiting for the receiver to accept...';
          _transferActive = true;
        });
      } else if (trans['Cancelled'] != null) {
        setState(() {
          _terminalEventReceived = true;
          _phase = TransferUiPhase.cancelled;
          _transferStatus =
              'Transfer cancelled\nThe partial file can be resumed later.';
          _isConnectingRemote = false;
          _transferActive = false;
        });
        _autoResetTimer?.cancel();
      } else if (trans['Declined'] != null) {
        final reason = trans['Declined']['reason'];
        setState(() {
          _terminalEventReceived = true;
          _phase = TransferUiPhase.failed;
          _transferStatus = switch (reason) {
            'pin_rejected' =>
              'Wrong pairing code — check the code on the receiver\'s screen',
            'cancelled' => 'The receiver cancelled the transfer',
            _ => 'The receiver declined the transfer',
          };
          _progress = null;
          _isConnectingRemote = false;
          _transferActive = false;
        });
        _autoResetTimer?.cancel();
      } else if (trans['Failed'] != null) {
        setState(() {
          _terminalEventReceived = true;
          _phase = TransferUiPhase.failed;
          _transferStatus = friendlyError(trans['Failed']['message']);
          _progress = null;
          _isConnectingRemote = false;
          _transferActive = false;
        });
      } else if (trans['Started'] != null) {
        if (_terminalEventReceived) return;
        final started = trans['Started'];
        final total = started['total_bytes'] as int? ?? 0;
        final resumed = started['resumed_bytes'] as int? ?? 0;
        setState(() {
          _phase = TransferUiPhase.transferring;
          _transferStatus = resumed > 0
              ? 'Resuming ${started['file_name']} from ${formatBytes(resumed)}...'
              : 'Sending ${started['file_name']}...';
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
          _transferActive = true;
        });
      } else if (trans['Resumed'] != null) {
        if (_terminalEventReceived) return;
        setState(() {
          _phase = TransferUiPhase.transferring;
          final resumedBytes = trans['Resumed']['resumed_bytes'] ?? 0;
          final percent = _totalBytes != null && _totalBytes! > 0
              ? (resumedBytes / _totalBytes! * 100).toStringAsFixed(1)
              : '0';
          _transferStatus = 'Resuming from $percent%...';
        });
      } else if (trans['Progress'] != null) {
        if (_terminalEventReceived) return;
        final currentTransferred =
            trans['Progress']['transferred_bytes'] as int? ?? 0;
        final total =
            trans['Progress']['total_bytes'] as int? ?? _totalBytes ?? 0;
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
      } else if (trans['Completed'] != null) {
        _terminalEventReceived = true;
        final summary = trans['Completed'];
        final settings = context.read<SettingsService>();
        final peerName =
            summary['peer_name'] ??
            summary['peer'] ??
            _currentTransferPeerName ??
            'Unknown device';
        final elapsedMs = summary['elapsed_ms'];
        final mode = formatTransferMode(summary['mode']);
        _activePathBadge = mode;
        final resumedBytes =
            summary['resumed_bytes'] as int? ?? _resumeBaselineBytes ?? 0;
        final totalBytes =
            summary['total_bytes'] as int? ?? _selectedFileSize ?? 0;
        final sessionBytes = max(0, totalBytes - resumedBytes);
        settings.addTransferHistory({
          'direction': 'send',
          'fileName': summary['file_name'] ?? _displayNameForSelectedItems,
          'size': totalBytes,
          'resumedBytes': resumedBytes,
          'sessionBytes': sessionBytes,
          'peerName': peerName,
          'durationMs': elapsedMs,
          'mode': summary['mode'],
          'timestamp': DateTime.now().toIso8601String(),
        });
        _lastPeerName = peerName;
        setState(() {
          _phase = TransferUiPhase.succeeded;
          _transferStatus = elapsedMs != null
              ? (resumedBytes > 0
                    ? 'Sent to $peerName in ${formatDuration(elapsedMs)} (Resumed from ${formatBytes(resumedBytes)})'
                    : 'Sent to $peerName in ${formatDuration(elapsedMs)}')
              : 'Sent to $peerName';
          _progress = 1.0;
          _showSuccess = true;
          _isConnectingRemote = false;
          _transferActive = false;
          _completedFileName =
              summary['file_name'] ?? _displayNameForSelectedItems;
          _completedPeerName = peerName;
          _completedDuration = elapsedMs != null
              ? formatDuration(elapsedMs)
              : null;
          _completedMode = mode;
          _metrics = null;
        });
        _autoResetTimer?.cancel();
      }
    }
  }

  Future<void> _handleUnifiedConnect(QrPayload payload) async {
    if (_selectedFile == null) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Please select a file first')),
      );
      return;
    }
    if (_isConnectingRemote ||
        _phase == TransferUiPhase.connecting ||
        _phase == TransferUiPhase.transferring) {
      return;
    }

    final unified = payload.unifiedPayload;
    if (unified == null) return;

    final settings = context.read<SettingsService>();
    final relayServerUrl = settings.relayServerUrl;
    final iceServers = settings.iceServers
        .split('\n')
        .map((e) => e.trim())
        .where((e) => e.isNotEmpty)
        .map((e) => IceServerSetting(urls: e))
        .toList();
    final myPeerId = generatePeerIdSync();
    final iceServersJson = await InternetSettings.buildIceServersJsonWithTurn(
      relayServerUrl,
      myPeerId,
      iceServers,
    );

    _currentTransferPeerName =
        unified.deviceName ?? 'Receiver (${unified.roomCode})';
    _lastConnectedPayload = payload;
    _lastConnectedRoomCode = unified.roomCode;
    if (_roomCodeController.text.trim().isEmpty) {
      _roomCodeController.text = unified.roomCode;
    }
    final sessionToken = DateTime.now().millisecondsSinceEpoch.toString();
    _sessionToken = sessionToken;
    _autoResetTimer?.cancel();

    setState(() {
      _phase = TransferUiPhase.connecting;
      _terminalEventReceived = false;
      _transferActive = true;
      _showSuccess = false;
      _activePathBadge = null;
      _transferStatus = 'Connecting to ${unified.roomCode}...';
      _isConnectingRemote = true;
    });

    Object? lockToken;
    try {
      lockToken = await TransferLock.acquire();
      _lockToken = lockToken;

      final payloadStr = payload.rawUri ?? payload.unifiedPayload!.toUri();

      _transferSub =
          startSendUnified(
            sessionToken: sessionToken,
            filePath: _selectedFile!,
            payloadUriOrJson: payloadStr,
            relayServerUrl: relayServerUrl,
            myPeerId: myPeerId,
            iceServersJson: iceServersJson,
            connectTimeoutSecs: BigInt.from(30),
            deviceName: settings.deviceName,
          ).listen(
            _handleTransferEvent,
            onDone: () {
              TransferLock.release(lockToken);
              _lockToken = null;
              if (mounted) {
                setState(() {
                  _isConnectingRemote = false;
                  _transferActive = false;
                  if (!_terminalEventReceived && !_phase.isTerminal) {
                    _phase = TransferUiPhase.idle;
                  }
                });
              }
              unawaited(_clearSelectedTemporaryFile());
            },
            onError: (e) {
              TransferLock.release(lockToken);
              _lockToken = null;
              if (mounted) {
                if (_terminalEventReceived || _phase.isTerminal) return;
                setState(() {
                  _isConnectingRemote = false;
                  _transferActive = false;
                  _terminalEventReceived = true;
                  _phase = TransferUiPhase.failed;
                  _transferStatus = friendlyError(e);
                  _progress = null;
                });
              }
              unawaited(_clearSelectedTemporaryFile());
            },
          );
    } catch (e) {
      TransferLock.release(lockToken);
      if (identical(_lockToken, lockToken)) _lockToken = null;
      setState(() {
        _terminalEventReceived = true;
        _phase = TransferUiPhase.failed;
        _transferStatus = friendlyError(e);
        _isConnectingRemote = false;
        _transferActive = false;
      });
    }
  }

  Future<void> _handleRoomCodeConnect() async {
    if (_selectedFile == null) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Please select a file first')),
      );
      return;
    }
    final rawText = _roomCodeController.text.trim();
    if (rawText.isEmpty) {
      ScaffoldMessenger.of(
        context,
      ).showSnackBar(const SnackBar(content: Text('Please enter a room code')));
      return;
    }
    final parsed = QrPayload.parse(rawText);
    if (parsed != null && parsed.unifiedPayload != null) {
      return _handleUnifiedConnect(parsed);
    }
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(content: Text('Room codes are 9 letters or numbers')),
    );
  }

  Widget _buildFileItemRow(SelectedTransferItem item, int index) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 2),
      child: Row(
        children: [
          item.isDirectory
              ? const AppFolderIcon(size: 20)
              : const AppFileIcon(size: 20),
          const SizedBox(width: 8),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  item.name,
                  style: TextStyle(
                    fontWeight: FontWeight.w600,
                    color: AppTheme.textPrimaryOf(context),
                    fontSize: 13,
                  ),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
                Text(
                  item.isDirectory
                      ? 'Folder • ${formatBytes(item.size)}'
                      : formatBytes(item.size),
                  style: TextStyle(
                    color: AppTheme.textSecondaryOf(context),
                    fontSize: 11,
                  ),
                ),
              ],
            ),
          ),
          IconButton(
            visualDensity: VisualDensity.compact,
            padding: EdgeInsets.zero,
            constraints: const BoxConstraints(minWidth: 24, minHeight: 24),
            icon: Icon(
              Icons.close,
              size: 16,
              color: AppTheme.textSecondaryOf(context),
            ),
            onPressed: () => _removeItem(index),
          ),
        ],
      ),
    );
  }

  Widget _buildFilePicker() {
    if (_selectedItems.isNotEmpty) {
      final hasMore = _selectedItems.length > 3;
      final displayCount = (_showAllFiles || !hasMore)
          ? _selectedItems.length
          : 3;

      return Container(
        width: double.infinity,
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(
          color: AppTheme.bgCardOf(context),
          borderRadius: BorderRadius.circular(16),
          border: Border.all(
            color: AppTheme.accentPrimary.withValues(alpha: 0.5),
          ),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (_showAllFiles && hasMore)
              ConstrainedBox(
                constraints: const BoxConstraints(maxHeight: 220),
                child: Scrollbar(
                  thumbVisibility: true,
                  child: ListView.separated(
                    shrinkWrap: true,
                    padding: EdgeInsets.zero,
                    itemCount: displayCount,
                    separatorBuilder: (context, index) => Divider(
                      color: AppTheme.borderColorOf(
                        context,
                      ).withValues(alpha: 0.5),
                      height: 6,
                    ),
                    itemBuilder: (context, index) =>
                        _buildFileItemRow(_selectedItems[index], index),
                  ),
                ),
              )
            else
              ListView.separated(
                shrinkWrap: true,
                physics: const NeverScrollableScrollPhysics(),
                padding: EdgeInsets.zero,
                itemCount: displayCount,
                separatorBuilder: (context, index) => Divider(
                  color: AppTheme.borderColorOf(context).withValues(alpha: 0.5),
                  height: 6,
                ),
                itemBuilder: (context, index) =>
                    _buildFileItemRow(_selectedItems[index], index),
              ),
            const SizedBox(height: 8),
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [
                if (hasMore)
                  InkWell(
                    borderRadius: BorderRadius.circular(6),
                    onTap: () => setState(() => _showAllFiles = !_showAllFiles),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 4,
                        vertical: 4,
                      ),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text(
                            _showAllFiles
                                ? 'Show less'
                                : 'See all (${_selectedItems.length})',
                            style: const TextStyle(
                              fontSize: 12.5,
                              fontWeight: FontWeight.w600,
                              color: AppTheme.accentPrimary,
                            ),
                          ),
                          const SizedBox(width: 2),
                          Icon(
                            _showAllFiles
                                ? Icons.keyboard_arrow_up
                                : Icons.keyboard_arrow_down,
                            size: 18,
                            color: AppTheme.accentPrimary,
                          ),
                        ],
                      ),
                    ),
                  )
                else
                  const SizedBox.shrink(),
                InkWell(
                  borderRadius: BorderRadius.circular(6),
                  onTap: _clearAllItems,
                  child: Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 4,
                      vertical: 4,
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Icon(
                          Icons.delete_outline,
                          size: 16,
                          color: AppTheme.textSecondaryOf(context),
                        ),
                        const SizedBox(width: 4),
                        Text(
                          'Clear all',
                          style: TextStyle(
                            fontSize: 12,
                            fontWeight: FontWeight.w500,
                            color: AppTheme.textSecondaryOf(context),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 8),
            Row(
              children: [
                Expanded(
                  child: OutlinedButton.icon(
                    onPressed: _pickFiles,
                    style: OutlinedButton.styleFrom(
                      side: BorderSide(color: AppTheme.borderColorOf(context)),
                      padding: const EdgeInsets.symmetric(vertical: 8),
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(8),
                      ),
                    ),
                    icon: const AppFileIcon(size: 16),
                    label: Text(
                      'Add Files',
                      style: TextStyle(
                        fontSize: 12,
                        fontWeight: FontWeight.w600,
                        color: AppTheme.textPrimaryOf(context),
                      ),
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: OutlinedButton.icon(
                    onPressed: _pickFolder,
                    style: OutlinedButton.styleFrom(
                      side: BorderSide(color: AppTheme.borderColorOf(context)),
                      padding: const EdgeInsets.symmetric(vertical: 8),
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(8),
                      ),
                    ),
                    icon: const AppFolderIcon(size: 16),
                    label: Text(
                      'Add Folder',
                      style: TextStyle(
                        fontSize: 12,
                        fontWeight: FontWeight.w600,
                        color: AppTheme.textPrimaryOf(context),
                      ),
                    ),
                  ),
                ),
              ],
            ),
            if (_lastConnectedPayload != null) ...[
              const SizedBox(height: 10),
              SizedBox(
                width: double.infinity,
                child: ElevatedButton.icon(
                  onPressed: () =>
                      _handleUnifiedConnect(_lastConnectedPayload!),
                  style: ElevatedButton.styleFrom(
                    backgroundColor: AppTheme.accentPrimary,
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  icon: const Icon(Icons.send, size: 18, color: Colors.white),
                  label: Text(
                    'Send to ${_lastPeerName ?? _lastConnectedRoomCode ?? "receiver"}',
                    style: const TextStyle(
                      fontWeight: FontWeight.w600,
                      color: Colors.white,
                    ),
                  ),
                ),
              ),
            ],
          ],
        ),
      );
    }

    return Container(
      width: double.infinity,
      padding: const EdgeInsets.symmetric(vertical: 16, horizontal: 14),
      decoration: BoxDecoration(
        gradient: LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: [
            AppTheme.bgCardOf(context),
            AppTheme.isDark(context)
                ? const Color(0xFF1E2835)
                : const Color(0xFFEFF3F6),
          ],
        ),
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: AppTheme.borderColorOf(context)),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(
            Icons.drive_folder_upload_outlined,
            size: 36,
            color: AppTheme.accentPrimary.withValues(alpha: 0.8),
          ),
          const SizedBox(height: 8),
          Text(
            'Select Items to Send',
            style: TextStyle(
              fontWeight: FontWeight.w700,
              fontSize: 15,
              color: AppTheme.textPrimaryOf(context),
            ),
          ),
          const SizedBox(height: 4),
          Text(
            'Choose individual files or entire folders to transfer',
            style: TextStyle(
              fontSize: 12,
              color: AppTheme.textSecondaryOf(context),
            ),
          ),
          const SizedBox(height: 14),
          Row(
            children: [
              Expanded(
                child: OutlinedButton.icon(
                  onPressed: _pickFiles,
                  style: OutlinedButton.styleFrom(
                    foregroundColor: AppTheme.textPrimaryOf(context),
                    side: BorderSide(color: AppTheme.borderColorOf(context)),
                    padding: const EdgeInsets.symmetric(vertical: 11),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  icon: const AppFileIcon(size: 18),
                  label: const Text(
                    'Add Files',
                    style: TextStyle(fontWeight: FontWeight.w600, fontSize: 13),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: OutlinedButton.icon(
                  onPressed: _pickFolder,
                  style: OutlinedButton.styleFrom(
                    foregroundColor: AppTheme.textPrimaryOf(context),
                    side: BorderSide(color: AppTheme.borderColorOf(context)),
                    padding: const EdgeInsets.symmetric(vertical: 11),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  icon: const AppFolderIcon(size: 18),
                  label: const Text(
                    'Add Folder',
                    style: TextStyle(fontWeight: FontWeight.w600, fontSize: 13),
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _buildSuccessCard() {
    return Container(
      margin: const EdgeInsets.only(top: 8),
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
            'Sent ${_completedFileName ?? "file"}',
            style: TextStyle(
              color: AppTheme.textPrimaryOf(context),
              fontSize: 17,
              fontWeight: FontWeight.bold,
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
          const SizedBox(height: 20),
          Row(
            children: [
              Expanded(
                child: ElevatedButton(
                  onPressed: _resetForSendMore,
                  style: ElevatedButton.styleFrom(
                    backgroundColor: AppTheme.accentPrimary,
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  child: const Text(
                    'Send More',
                    style: TextStyle(
                      fontWeight: FontWeight.w600,
                      color: Colors.white,
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: OutlinedButton(
                  onPressed: _resetTransferUi,
                  style: OutlinedButton.styleFrom(
                    side: const BorderSide(color: AppTheme.accentPrimary),
                    padding: const EdgeInsets.symmetric(vertical: 12),
                    shape: RoundedRectangleBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  child: const Text(
                    'Done',
                    style: TextStyle(
                      fontWeight: FontWeight.w600,
                      color: AppTheme.accentPrimary,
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
      margin: const EdgeInsets.only(top: 8),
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
            _transferStatus.isNotEmpty
                ? _transferStatus
                : (isCancelled
                      ? 'Transfer was cancelled.'
                      : 'Could not complete transfer.'),
            style: TextStyle(
              fontSize: 13,
              color: AppTheme.textSecondaryOf(context),
            ),
            textAlign: TextAlign.center,
          ),
          const SizedBox(height: 20),
          ElevatedButton.icon(
            onPressed: _resetTransferUi,
            icon: const Icon(
              Icons.refresh_rounded,
              size: 16,
              color: Colors.white,
            ),
            label: const Text(
              'Try Again',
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

  Widget _buildActiveTransferCard() {
    final fileName = _selectedItems.isNotEmpty
        ? _selectedItems.first.name
        : (_selectedFile != null
              ? File(_selectedFile!).uri.pathSegments.lastWhere(
                  (s) => s.isNotEmpty,
                  orElse: () => 'File',
                )
              : 'File');
    final fileSize =
        _totalBytes ??
        (_selectedItems.isNotEmpty ? _selectedItems.first.size : 0);

    return Container(
      margin: const EdgeInsets.only(top: 8),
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
            'Sending $fileName...',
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
            _currentTransferPeerName != null
                ? 'Sending to $_currentTransferPeerName'
                : 'Sending file (${formatBytes(fileSize)})...',
            style: TextStyle(
              fontSize: 13,
              color: AppTheme.textSecondaryOf(context),
            ),
            textAlign: TextAlign.center,
          ),
          if (_activePathBadge != null) ...[
            TransferRouteBadge(
              route: _activePathBadge!,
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
                  _transferStatus.isNotEmpty
                      ? _transferStatus
                      : 'Connecting to receiver...',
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
            onPressed: _phase == TransferUiPhase.cancelling
                ? null
                : _cancelTransfer,
            style: OutlinedButton.styleFrom(
              side: BorderSide(color: AppTheme.borderColorOf(context)),
              padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 10),
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(8),
              ),
            ),
            child: Text(
              _phase == TransferUiPhase.cancelling
                  ? 'Cancelling...'
                  : 'Cancel Transfer',
              style: TextStyle(
                color: _phase == TransferUiPhase.cancelling
                    ? AppTheme.textSecondaryOf(context)
                    : AppTheme.textPrimaryOf(context),
                fontWeight: FontWeight.w600,
                fontSize: 13,
              ),
            ),
          ),
        ],
      ),
    );
  }

  Future<void> _scanRoomCode() async {
    if (_selectedFile == null) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Please select a file first')),
      );
      return;
    }
    final payload = await QrScannerSheet.show(
      context,
      title: 'Scan Receiver QR',
    );
    if (payload != null && mounted) {
      _roomCodeController.text = payload.code;
      if (payload.type == QrPayloadType.unified) {
        _handleUnifiedConnect(payload);
      } else if (payload.type == QrPayloadType.room ||
          payload.type == QrPayloadType.raw) {
        _handleRoomCodeConnect();
      }
    }
  }

  Widget _buildUnifiedConnectCard() {
    final isBusy = _isConnectingRemote || _transferActive;
    return Container(
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: AppTheme.bgCardOf(context),
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: AppTheme.borderColorOf(context)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // 1. Hero QR Scanner Button
          Container(
            decoration: BoxDecoration(
              gradient: LinearGradient(
                colors: [
                  AppTheme.accentPrimary,
                  AppTheme.accentPrimary.withValues(alpha: 0.85),
                ],
                begin: Alignment.topLeft,
                end: Alignment.bottomRight,
              ),
              borderRadius: BorderRadius.circular(12),
              boxShadow: [
                BoxShadow(
                  color: AppTheme.accentPrimary.withValues(alpha: 0.25),
                  blurRadius: 8,
                  offset: const Offset(0, 3),
                ),
              ],
            ),
            child: Material(
              color: Colors.transparent,
              child: InkWell(
                borderRadius: BorderRadius.circular(12),
                onTap: isBusy ? null : _scanRoomCode,
                child: const Padding(
                  padding: EdgeInsets.symmetric(vertical: 14, horizontal: 16),
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.center,
                    children: [
                      Icon(
                        Icons.qr_code_scanner,
                        color: Colors.white,
                        size: 22,
                      ),
                      SizedBox(width: 10),
                      Text(
                        'Scan Receiver QR Code',
                        style: TextStyle(
                          color: Colors.white,
                          fontWeight: FontWeight.bold,
                          fontSize: 15,
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),

          const SizedBox(height: 14),

          // 2. OR divider
          Row(
            children: [
              Expanded(
                child: Divider(
                  color: AppTheme.borderColorOf(context),
                  height: 1,
                ),
              ),
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 10),
                child: Text(
                  'OR',
                  style: TextStyle(
                    color: AppTheme.textSecondaryOf(
                      context,
                    ).withValues(alpha: 0.8),
                    fontSize: 11,
                    fontWeight: FontWeight.w600,
                    letterSpacing: 1,
                  ),
                ),
              ),
              Expanded(
                child: Divider(
                  color: AppTheme.borderColorOf(context),
                  height: 1,
                ),
              ),
            ],
          ),

          const SizedBox(height: 14),

          // 3. Room Code Input Row
          Row(
            children: [
              Expanded(
                child: TextField(
                  controller: _roomCodeController,
                  textCapitalization: TextCapitalization.characters,
                  decoration: InputDecoration(
                    isDense: true,
                    hintText: 'Enter 9-character room code',
                    hintStyle: TextStyle(
                      color: AppTheme.textSecondaryOf(context),
                      fontSize: 13,
                      letterSpacing: 0,
                    ),
                    border: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(10),
                      borderSide: BorderSide(
                        color: AppTheme.borderColorOf(context),
                      ),
                    ),
                    enabledBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(10),
                      borderSide: BorderSide(
                        color: AppTheme.borderColorOf(context),
                      ),
                    ),
                    focusedBorder: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(10),
                      borderSide: const BorderSide(
                        color: AppTheme.accentPrimary,
                      ),
                    ),
                    contentPadding: const EdgeInsets.symmetric(
                      horizontal: 12,
                      vertical: 12,
                    ),
                    prefixIcon: Icon(
                      Icons.tag,
                      size: 18,
                      color: AppTheme.textSecondaryOf(context),
                    ),
                  ),
                  style: TextStyle(
                    color: AppTheme.textPrimaryOf(context),
                    fontSize: 14,
                    letterSpacing: 1.5,
                    fontWeight: FontWeight.w600,
                  ),
                  onSubmitted: (_) => _handleRoomCodeConnect(),
                ),
              ),
              const SizedBox(width: 8),
              ElevatedButton(
                onPressed: isBusy ? null : _handleRoomCodeConnect,
                style: ElevatedButton.styleFrom(
                  backgroundColor: AppTheme.accentPrimary,
                  padding: const EdgeInsets.symmetric(
                    horizontal: 16,
                    vertical: 13,
                  ),
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(10),
                  ),
                ),
                child: const Text(
                  'Connect',
                  style: TextStyle(fontWeight: FontWeight.w600),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final isSuccess = _phase == TransferUiPhase.succeeded || _showSuccess;
    final isInterrupted =
        _phase == TransferUiPhase.failed || _phase == TransferUiPhase.cancelled;
    final isInFlight =
        _phase == TransferUiPhase.connecting ||
        _phase == TransferUiPhase.awaitingApproval ||
        _phase == TransferUiPhase.transferring ||
        _phase == TransferUiPhase.cancelling ||
        _isConnectingRemote ||
        _transferActive;

    return Scaffold(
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
        child: SingleChildScrollView(
          padding: const EdgeInsets.fromLTRB(16, 10, 16, 20),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (isSuccess) ...[
                _buildSuccessCard(),
              ] else if (isInterrupted) ...[
                _buildInterruptedCard(),
              ] else if (isInFlight) ...[
                _buildActiveTransferCard(),
              ] else ...[
                _buildFilePicker(),
                const SizedBox(height: 14),
                _buildUnifiedConnectCard(),
              ],
            ],
          ),
        ),
      ),
    );
  }
}
