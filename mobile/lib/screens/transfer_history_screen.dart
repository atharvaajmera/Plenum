import 'dart:io';
import 'package:flutter/material.dart';
import 'package:provider/provider.dart';
import 'package:open_filex/open_filex.dart';
import '../theme.dart';
import '../services/settings_service.dart';

import '../utils/formatters.dart';

class TransferHistoryScreen extends StatelessWidget {
  const TransferHistoryScreen({super.key});

  @override
  Widget build(BuildContext context) {
    final settings = context.watch<SettingsService>();
    final history = settings.transferHistory;

    return Scaffold(
      appBar: AppBar(
        title: Text(
          'Transfer History',
          style: TextStyle(
            color: AppTheme.textPrimaryOf(context),
            fontSize: 18,
          ),
        ),
        actions: history.isNotEmpty
            ? [
                IconButton(
                  icon: const Icon(Icons.delete_outline),
                  tooltip: 'Clear History',
                  onPressed: () async {
                    final confirm = await showDialog<bool>(
                      context: context,
                      builder: (ctx) => AlertDialog(
                        backgroundColor: AppTheme.bgCardOf(context),
                        shape: RoundedRectangleBorder(
                          borderRadius: BorderRadius.circular(16),
                        ),
                        title: Text(
                          'Clear Transfer History',
                          style: TextStyle(
                            color: AppTheme.textPrimaryOf(context),
                            fontWeight: FontWeight.bold,
                          ),
                        ),
                        content: Text(
                          'Are you sure you want to clear all past transfer records?',
                          style: TextStyle(
                            color: AppTheme.textSecondaryOf(context),
                            fontSize: 13,
                          ),
                        ),
                        actions: [
                          TextButton(
                            onPressed: () => Navigator.pop(ctx, false),
                            child: Text(
                              'Cancel',
                              style: TextStyle(
                                color: AppTheme.textSecondaryOf(context),
                              ),
                            ),
                          ),
                          TextButton(
                            onPressed: () => Navigator.pop(ctx, true),
                            style: TextButton.styleFrom(
                              foregroundColor: AppTheme.accentDanger,
                            ),
                            child: const Text(
                              'Clear',
                              style: TextStyle(fontWeight: FontWeight.bold),
                            ),
                          ),
                        ],
                      ),
                    );
                    if (confirm == true) {
                      await settings.clearTransferHistory();
                    }
                  },
                ),
              ]
            : null,
      ),
      body: history.isEmpty
          ? Center(
              child: Text(
                'No past transfers',
                style: TextStyle(color: AppTheme.textSecondaryOf(context)),
              ),
            )
          : ListView.builder(
              itemCount: history.length,
              itemBuilder: (context, index) {
                final item = history[index];
                final isSend = item['direction'] == 'send';
                final fileName = item['fileName'] ?? 'Unknown file';
                final size = item['size'] ?? 0;
                final peer = item['peerName'] ?? 'Unknown device';
                final path = item['path'];
                final timestamp = item['timestamp'] != null
                    ? DateTime.parse(item['timestamp'])
                    : DateTime.now();
                final timeStr = timestamp.toString().substring(0, 16);
                final durationMs = item['durationMs'];
                final durationStr = durationMs is int
                    ? formatDuration(durationMs)
                    : '—';
                final modeLabel = formatTransferMode(item['mode']);
                final resumedBytes = item['resumedBytes'] is int
                    ? item['resumedBytes'] as int
                    : 0;
                final resumedStr = resumedBytes > 0
                    ? ' (Resumed from ${formatBytes(resumedBytes)})'
                    : '';

                return ListTile(
                  leading: CircleAvatar(
                    backgroundColor: AppTheme.bgCardHoverOf(context),
                    child: Icon(
                      isSend ? Icons.upload : Icons.download,
                      color: AppTheme.accentPrimary,
                      size: 18,
                    ),
                  ),
                  title: Text(
                    fileName,
                    style: TextStyle(color: AppTheme.textPrimaryOf(context)),
                  ),
                  subtitle: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        '${isSend ? 'To' : 'From'} $peer • ${formatBytes(size)} • $durationStr$resumedStr',
                        style: TextStyle(
                          color: AppTheme.textSecondaryOf(context),
                          fontSize: 12,
                        ),
                      ),
                      const SizedBox(height: 2),
                      Row(
                        children: [
                          _ModeChip(label: modeLabel ?? '—'),
                          const SizedBox(width: 6),
                          Text(
                            timeStr,
                            style: TextStyle(
                              color: AppTheme.textSecondaryOf(context),
                              fontSize: 11,
                            ),
                          ),
                        ],
                      ),
                    ],
                  ),
                  isThreeLine: true,
                  onTap: (!isSend && path != null)
                      ? () async {
                          if (!await File(path).exists()) {
                            if (context.mounted) {
                              ScaffoldMessenger.of(context).showSnackBar(
                                const SnackBar(
                                  content: Text(
                                    'This file was moved or deleted and can no longer be opened.',
                                  ),
                                ),
                              );
                            }
                            return;
                          }
                          final result = await OpenFilex.open(path);
                          if (result.type != ResultType.done &&
                              context.mounted) {
                            ScaffoldMessenger.of(context).showSnackBar(
                              SnackBar(
                                content: Text(
                                  result.type == ResultType.noAppToOpen
                                      ? 'No app is available to open this file type'
                                      : 'Could not open the file',
                                ),
                              ),
                            );
                          }
                        }
                      : null,
                );
              },
            ),
    );
  }
}

class _ModeChip extends StatelessWidget {
  final String label;

  const _ModeChip({required this.label});

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
      decoration: BoxDecoration(
        color: AppTheme.accentPrimary.withValues(alpha: 0.12),
        borderRadius: BorderRadius.circular(10),
        border: Border.all(
          color: AppTheme.accentPrimary.withValues(alpha: 0.35),
        ),
      ),
      child: Text(
        label,
        style: const TextStyle(
          color: AppTheme.accentPrimary,
          fontSize: 10,
          fontWeight: FontWeight.w600,
        ),
      ),
    );
  }
}
