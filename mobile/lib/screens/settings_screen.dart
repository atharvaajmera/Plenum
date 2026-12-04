import 'dart:io';
import 'package:flutter/material.dart';
import 'package:file_picker/file_picker.dart';
import 'package:provider/provider.dart';
import '../config.dart';
import '../services/settings_service.dart';
import '../theme.dart';
import '../widgets/app_icons.dart';
import 'about_screen.dart';
import 'transfer_history_screen.dart';
import '../utils/qr_payload.dart';
import '../widgets/qr_scanner_sheet.dart';

class SettingsScreen extends StatefulWidget {
  const SettingsScreen({super.key});

  @override
  State<SettingsScreen> createState() => _SettingsScreenState();
}

class _SettingsScreenState extends State<SettingsScreen> {
  void _editDeviceName(SettingsService settings) {
    final controller = TextEditingController(text: settings.deviceName);
    showDialog(
      context: context,
      builder: (context) => AlertDialog(
        backgroundColor: AppTheme.bgCardOf(context),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(16)),
        title: Text(
          'Device Name',
          style: TextStyle(
            color: AppTheme.textPrimaryOf(context),
            fontWeight: FontWeight.bold,
          ),
        ),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              'This name is visible to nearby devices and connection rooms during transfer.',
              style: TextStyle(
                color: AppTheme.textSecondaryOf(context),
                fontSize: 13,
              ),
            ),
            const SizedBox(height: 12),
            TextField(
              controller: controller,
              autofocus: true,
              style: TextStyle(color: AppTheme.textPrimaryOf(context)),
              decoration: InputDecoration(
                filled: true,
                fillColor: AppTheme.bgSidebarOf(context),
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
                  borderSide: const BorderSide(color: AppTheme.accentPrimary),
                ),
                contentPadding: const EdgeInsets.symmetric(
                  horizontal: 14,
                  vertical: 12,
                ),
              ),
            ),
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(
              'Cancel',
              style: TextStyle(color: AppTheme.textSecondaryOf(context)),
            ),
          ),
          ElevatedButton(
            style: ElevatedButton.styleFrom(
              backgroundColor: AppTheme.accentPrimary,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(8),
              ),
            ),
            onPressed: () {
              final newName = controller.text.trim();
              if (newName.isNotEmpty) {
                settings.setDeviceName(newName);
              }
              Navigator.pop(context);
            },
            child: const Text(
              'Save',
              style: TextStyle(
                color: Colors.white,
                fontWeight: FontWeight.bold,
              ),
            ),
          ),
        ],
      ),
    );
  }

  void _showThemeBottomSheet(SettingsService settings) {
    showModalBottomSheet(
      context: context,
      backgroundColor: AppTheme.bgCardOf(context),
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(20)),
      ),
      builder: (ctx) {
        return SafeArea(
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 16),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 20,
                    vertical: 8,
                  ),
                  child: Row(
                    children: [
                      Text(
                        'Choose Theme',
                        style: TextStyle(
                          fontSize: 16,
                          fontWeight: FontWeight.bold,
                          color: AppTheme.textPrimaryOf(context),
                        ),
                      ),
                    ],
                  ),
                ),
                const Divider(),
                ListTile(
                  leading: const Icon(
                    Icons.brightness_auto_outlined,
                    color: AppTheme.accentPrimary,
                  ),
                  title: Text(
                    'System',
                    style: TextStyle(
                      color: AppTheme.textPrimaryOf(context),
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  trailing: settings.themeMode == ThemeMode.system
                      ? const Icon(Icons.check, color: AppTheme.accentPrimary)
                      : null,
                  onTap: () {
                    settings.setThemeMode(ThemeMode.system);
                    Navigator.pop(ctx);
                  },
                ),
                ListTile(
                  leading: const Icon(
                    Icons.light_mode_outlined,
                    color: AppTheme.accentPrimary,
                  ),
                  title: Text(
                    'Light',
                    style: TextStyle(
                      color: AppTheme.textPrimaryOf(context),
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  trailing: settings.themeMode == ThemeMode.light
                      ? const Icon(Icons.check, color: AppTheme.accentPrimary)
                      : null,
                  onTap: () {
                    settings.setThemeMode(ThemeMode.light);
                    Navigator.pop(ctx);
                  },
                ),
                ListTile(
                  leading: const Icon(
                    Icons.dark_mode_outlined,
                    color: AppTheme.accentPrimary,
                  ),
                  title: Text(
                    'Dark',
                    style: TextStyle(
                      color: AppTheme.textPrimaryOf(context),
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  trailing: settings.themeMode == ThemeMode.dark
                      ? const Icon(Icons.check, color: AppTheme.accentPrimary)
                      : null,
                  onTap: () {
                    settings.setThemeMode(ThemeMode.dark);
                    Navigator.pop(ctx);
                  },
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  void _editRelayServerUrl(SettingsService settings) {
    final controller = TextEditingController(
      text: settings.customRelayServerUrl ?? '',
    );
    showDialog(
      context: context,
      builder: (context) => AlertDialog(
        backgroundColor: AppTheme.bgCardOf(context),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(16)),
        title: Text(
          'Relay Server URL',
          style: TextStyle(
            color: AppTheme.textPrimaryOf(context),
            fontWeight: FontWeight.bold,
          ),
        ),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              'Server used to connect devices over the internet. Leave empty to use official relay (${PlenumConfig.relayServerUrl}).',
              style: TextStyle(
                color: AppTheme.textSecondaryOf(context),
                fontSize: 13,
              ),
            ),
            const SizedBox(height: 12),
            TextField(
              controller: controller,
              autofocus: true,
              style: TextStyle(color: AppTheme.textPrimaryOf(context)),
              decoration: InputDecoration(
                hintText: PlenumConfig.relayServerUrl,
                hintStyle: TextStyle(
                  color: AppTheme.textSecondaryOf(
                    context,
                  ).withValues(alpha: 0.5),
                ),
                filled: true,
                fillColor: AppTheme.bgSidebarOf(context),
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
                  borderSide: const BorderSide(color: AppTheme.accentPrimary),
                ),
                contentPadding: const EdgeInsets.symmetric(
                  horizontal: 14,
                  vertical: 12,
                ),
              ),
            ),
          ],
        ),
        actions: [
          if (settings.customRelayServerUrl != null)
            TextButton(
              onPressed: () {
                settings.setRelayServerUrl(null);
                Navigator.pop(context);
              },
              child: const Text(
                'Reset Default',
                style: TextStyle(color: AppTheme.accentPrimary),
              ),
            ),
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(
              'Cancel',
              style: TextStyle(color: AppTheme.textSecondaryOf(context)),
            ),
          ),
          ElevatedButton(
            style: ElevatedButton.styleFrom(
              backgroundColor: AppTheme.accentPrimary,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(8),
              ),
            ),
            onPressed: () {
              settings.setRelayServerUrl(
                controller.text.trim().isEmpty ? null : controller.text.trim(),
              );
              Navigator.pop(context);
            },
            child: const Text(
              'Save',
              style: TextStyle(
                color: Colors.white,
                fontWeight: FontWeight.bold,
              ),
            ),
          ),
        ],
      ),
    );
  }

  void _editRelayFallbackIps(SettingsService settings) {
    final controller = TextEditingController(
      text: settings.customRelayFallbackIps ?? '',
    );
    String? validationError;

    String? validateIps(String text) {
      if (text.trim().isEmpty) return null;
      final parts = text
          .split(RegExp(r'[,;\s]+'))
          .map((s) => s.trim())
          .where((s) => s.isNotEmpty);
      final invalid = <String>[];
      for (final p in parts) {
        if (InternetAddress.tryParse(p) == null) {
          invalid.add(p);
        }
      }
      if (invalid.isNotEmpty) {
        return 'Invalid IP: ${invalid.join(', ')}';
      }
      return null;
    }

    validationError = validateIps(controller.text);

    showDialog(
      context: context,
      builder: (context) => StatefulBuilder(
        builder: (context, setDialogState) => AlertDialog(
          backgroundColor: AppTheme.bgCardOf(context),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(16),
          ),
          title: Text(
            'Relay Fallback IPs',
            style: TextStyle(
              color: AppTheme.textPrimaryOf(context),
              fontWeight: FontWeight.bold,
            ),
          ),
          content: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                'Comma-separated fallback IPs used when the normal relay address cannot be reached (default: ${PlenumConfig.defaultRelayFallbackIps.join(", ")}).',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 13,
                ),
              ),
              const SizedBox(height: 12),
              TextField(
                controller: controller,
                autofocus: true,
                style: TextStyle(color: AppTheme.textPrimaryOf(context)),
                onChanged: (val) {
                  setDialogState(() {
                    validationError = validateIps(val);
                  });
                },
                decoration: InputDecoration(
                  hintText: PlenumConfig.defaultRelayFallbackIps.join(', '),
                  hintStyle: TextStyle(
                    color: AppTheme.textSecondaryOf(
                      context,
                    ).withValues(alpha: 0.5),
                  ),
                  errorText: validationError,
                  errorStyle: const TextStyle(
                    color: AppTheme.accentDanger,
                    fontSize: 11,
                  ),
                  filled: true,
                  fillColor: AppTheme.bgSidebarOf(context),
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
                    borderSide: const BorderSide(color: AppTheme.accentPrimary),
                  ),
                  contentPadding: const EdgeInsets.symmetric(
                    horizontal: 14,
                    vertical: 12,
                  ),
                ),
              ),
            ],
          ),
          actions: [
            if (settings.customRelayFallbackIps != null)
              TextButton(
                onPressed: () {
                  settings.setRelayFallbackIps(null);
                  Navigator.pop(context);
                },
                child: const Text(
                  'Reset Default',
                  style: TextStyle(color: AppTheme.accentPrimary),
                ),
              ),
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: Text(
                'Cancel',
                style: TextStyle(color: AppTheme.textSecondaryOf(context)),
              ),
            ),
            ElevatedButton(
              style: ElevatedButton.styleFrom(
                backgroundColor: AppTheme.accentPrimary,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(8),
                ),
              ),
              onPressed: () {
                settings.setRelayFallbackIps(
                  controller.text.trim().isEmpty
                      ? null
                      : controller.text.trim(),
                );
                Navigator.pop(context);
              },
              child: const Text(
                'Save',
                style: TextStyle(
                  color: Colors.white,
                  fontWeight: FontWeight.bold,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  String _inferPlatform(String? deviceName) {
    if (deviceName == null) return 'desktop';
    final lower = deviceName.toLowerCase();
    if (lower.contains('phone') ||
        lower.contains('pixel') ||
        lower.contains('galaxy') ||
        lower.contains('iphone') ||
        lower.contains('android')) {
      return 'mobile';
    }
    if (lower.contains('ipad') ||
        lower.contains('tablet') ||
        lower.contains('tab')) {
      return 'tablet';
    }
    return 'desktop';
  }

  Future<void> _scanAndAddDevice(SettingsService settings) async {
    final payload = await QrScannerSheet.show(context, title: 'Scan Device QR');
    if (payload == null || !mounted) return;

    String deviceName = '';
    String? publicKey;

    if (payload.type == QrPayloadType.unified &&
        payload.unifiedPayload != null) {
      final u = payload.unifiedPayload!;
      deviceName = u.deviceName ?? '';
      publicKey = u.publicKey;
    } else {
      deviceName = payload.code;
    }

    if (deviceName.isEmpty) {
      deviceName = 'Plenum Device';
    }

    final platform = _inferPlatform(deviceName);

    if (publicKey != null && publicKey.isNotEmpty) {
      final alreadySaved = settings.savedDevices.any(
        (d) =>
            (d.publicKey != null && d.publicKey == publicKey) ||
            d.name.toLowerCase() == deviceName.toLowerCase(),
      );
      if (alreadySaved) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text('"$deviceName" is already a saved device'),
            behavior: SnackBarBehavior.floating,
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(8),
            ),
          ),
        );
        return;
      }
    }

    _showAddDeviceDialog(
      settings,
      prefillName: deviceName,
      prefillKey: publicKey,
      prefillPlatform: platform,
    );
  }

  void _showAddDeviceDialog(
    SettingsService settings, {
    String? prefillName,
    String? prefillKey,
    String? prefillPlatform,
  }) {
    final nameController = TextEditingController(text: prefillName ?? '');
    final keyController = TextEditingController(text: prefillKey ?? '');
    String selectedPlatform = prefillPlatform ?? _inferPlatform(prefillName);
    bool autoAccept = settings.autoAccept;

    showDialog(
      context: context,
      builder: (ctx) => StatefulBuilder(
        builder: (context, setDialogState) => AlertDialog(
          backgroundColor: AppTheme.bgCardOf(context),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(16),
          ),
          title: Row(
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            children: [
              Text(
                prefillKey != null && prefillKey.isNotEmpty
                    ? 'Save Scanned Device'
                    : 'Pair Device Manually',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.bold,
                ),
              ),
              IconButton(
                icon: const Icon(
                  Icons.qr_code_scanner,
                  color: AppTheme.accentPrimary,
                ),
                tooltip: 'Scan QR code',
                onPressed: () async {
                  final payload = await QrScannerSheet.show(
                    context,
                    title: 'Scan Device QR',
                  );
                  if (payload != null && ctx.mounted) {
                    String name = '';
                    String? key;
                    if (payload.type == QrPayloadType.unified &&
                        payload.unifiedPayload != null) {
                      name = payload.unifiedPayload!.deviceName ?? '';
                      key = payload.unifiedPayload!.publicKey;
                    } else {
                      name = payload.code;
                    }
                    setDialogState(() {
                      if (name.isNotEmpty) nameController.text = name;
                      if (key != null && key.isNotEmpty) {
                        keyController.text = key;
                      }
                      selectedPlatform = _inferPlatform(name);
                    });
                  }
                },
              ),
            ],
          ),
          content: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  'Add a device by name and public key for 1-tap transfers and pinned cryptographic identity.',
                  style: TextStyle(
                    color: AppTheme.textSecondaryOf(context),
                    fontSize: 13,
                  ),
                ),
                const SizedBox(height: 14),
                TextField(
                  controller: nameController,
                  style: TextStyle(color: AppTheme.textPrimaryOf(context)),
                  decoration: InputDecoration(
                    labelText: 'Device Name *',
                    labelStyle: TextStyle(
                      color: AppTheme.textSecondaryOf(context),
                    ),
                    hintText: 'e.g. My Laptop',
                    filled: true,
                    fillColor: AppTheme.bgSidebarOf(context),
                    border: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                ),
                const SizedBox(height: 10),
                TextField(
                  controller: keyController,
                  style: TextStyle(
                    color: AppTheme.textPrimaryOf(context),
                    fontSize: 12,
                  ),
                  decoration: InputDecoration(
                    labelText: 'Public Key (Base58 / Hex, optional)',
                    labelStyle: TextStyle(
                      color: AppTheme.textSecondaryOf(context),
                    ),
                    hintText: 'Paste remote peer identity key',
                    filled: true,
                    fillColor: AppTheme.bgSidebarOf(context),
                    border: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                ),
                const SizedBox(height: 14),
                Row(
                  children: [
                    Text(
                      'Device Type: ',
                      style: TextStyle(
                        color: AppTheme.textSecondaryOf(context),
                        fontSize: 13,
                      ),
                    ),
                    const SizedBox(width: 8),
                    DropdownButton<String>(
                      value: selectedPlatform,
                      dropdownColor: AppTheme.bgCardOf(context),
                      style: TextStyle(
                        color: AppTheme.textPrimaryOf(context),
                        fontWeight: FontWeight.w600,
                      ),
                      underline: const SizedBox(),
                      items: const [
                        DropdownMenuItem(
                          value: 'desktop',
                          child: Text('Desktop / Laptop'),
                        ),
                        DropdownMenuItem(value: 'mobile', child: Text('Phone')),
                        DropdownMenuItem(
                          value: 'tablet',
                          child: Text('Tablet'),
                        ),
                      ],
                      onChanged: (val) {
                        if (val != null) {
                          setDialogState(() => selectedPlatform = val);
                        }
                      },
                    ),
                  ],
                ),
                const SizedBox(height: 14),
                SwitchListTile(
                  contentPadding: EdgeInsets.zero,
                  title: Text(
                    'Auto-accept transfers',
                    style: TextStyle(
                      color: AppTheme.textPrimaryOf(context),
                      fontSize: 13,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  subtitle: Text(
                    settings.autoAccept
                        ? 'Receive files from this device automatically'
                        : 'Disabled because master auto-accept is off',
                    style: TextStyle(
                      color: AppTheme.textSecondaryOf(context),
                      fontSize: 11,
                    ),
                  ),
                  value: settings.autoAccept ? autoAccept : false,
                  activeThumbColor: AppTheme.accentPrimary,
                  onChanged: settings.autoAccept
                      ? (val) => setDialogState(() => autoAccept = val)
                      : null,
                ),
              ],
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(ctx),
              child: Text(
                'Cancel',
                style: TextStyle(color: AppTheme.textSecondaryOf(context)),
              ),
            ),
            ElevatedButton(
              style: ElevatedButton.styleFrom(
                backgroundColor: AppTheme.accentPrimary,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(8),
                ),
              ),
              onPressed: () {
                final name = nameController.text.trim();
                final key = keyController.text.trim();
                if (name.isNotEmpty) {
                  final newDevice = SavedDevice(
                    id: DateTime.now().millisecondsSinceEpoch.toString(),
                    name: name,
                    platform: selectedPlatform,
                    addedAt: DateTime.now(),
                    autoAccept: settings.autoAccept && autoAccept,
                    publicKey: key.isNotEmpty ? key : null,
                    trustState: 'trusted',
                  );
                  settings.addSavedDevice(newDevice);
                  Navigator.pop(ctx);
                  ScaffoldMessenger.of(context).showSnackBar(
                    SnackBar(
                      content: Text('Added "$name" to saved devices'),
                      behavior: SnackBarBehavior.floating,
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(8),
                      ),
                    ),
                  );
                }
              },
              child: const Text(
                'Save Device',
                style: TextStyle(
                  color: Colors.white,
                  fontWeight: FontWeight.bold,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  void _confirmForgetDevice(SettingsService settings, SavedDevice device) {
    showDialog(
      context: context,
      builder: (context) => AlertDialog(
        backgroundColor: AppTheme.bgCardOf(context),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(16)),
        title: Text(
          'Forget Device?',
          style: TextStyle(
            color: AppTheme.textPrimaryOf(context),
            fontWeight: FontWeight.bold,
          ),
        ),
        content: Text(
          'Are you sure you want to forget "${device.name}"? You will be prompted to approve incoming transfers from it in the future.',
          style: TextStyle(
            color: AppTheme.textSecondaryOf(context),
            fontSize: 13,
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(
              'Cancel',
              style: TextStyle(color: AppTheme.textSecondaryOf(context)),
            ),
          ),
          ElevatedButton(
            style: ElevatedButton.styleFrom(
              backgroundColor: AppTheme.accentDanger,
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(8),
              ),
            ),
            onPressed: () {
              settings.removeSavedDevice(device.id);
              Navigator.pop(context);
              ScaffoldMessenger.of(context).showSnackBar(
                SnackBar(
                  content: Text('Forgot "${device.name}"'),
                  behavior: SnackBarBehavior.floating,
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(8),
                  ),
                ),
              );
            },
            child: const Text(
              'Forget',
              style: TextStyle(
                color: Colors.white,
                fontWeight: FontWeight.bold,
              ),
            ),
          ),
        ],
      ),
    );
  }

  IconData _deviceIconForPlatform(String? platform) {
    switch (platform) {
      case 'mobile':
        return Icons.phone_android;
      case 'tablet':
        return Icons.tablet;
      case 'desktop':
        return Icons.laptop_mac;
      default:
        return Icons.devices_outlined;
    }
  }

  @override
  Widget build(BuildContext context) {
    final settings = context.watch<SettingsService>();
    final savedDevices = settings.savedDevices;

    return Scaffold(
      appBar: AppBar(
        title: const Text(
          'Settings',
          style: TextStyle(
            fontWeight: FontWeight.w900,
            color: AppTheme.accentPrimary,
            letterSpacing: -0.5,
          ),
        ),
      ),
      body: ListView(
        padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 16),
        children: [
          // Quarantine Alert Banner if any
          if (settings.quarantinedFiles.isNotEmpty) ...[
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
              decoration: BoxDecoration(
                color: AppTheme.accentDanger.withValues(alpha: 0.12),
                borderRadius: BorderRadius.circular(12),
                border: Border.all(
                  color: AppTheme.accentDanger.withValues(alpha: 0.35),
                ),
              ),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.center,
                children: [
                  const Icon(
                    Icons.shield_outlined,
                    color: AppTheme.accentDanger,
                    size: 22,
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        const Text(
                          'Security Alert',
                          style: TextStyle(
                            fontWeight: FontWeight.bold,
                            fontSize: 13,
                            color: AppTheme.accentDanger,
                          ),
                        ),
                        const SizedBox(height: 2),
                        Text(
                          'A corrupted or rolled-back saved devices store file was detected and quarantined (${settings.quarantinedFiles.join(", ")}). Saved device settings have been initialized safely.',
                          style: TextStyle(
                            fontSize: 12,
                            color: AppTheme.textPrimaryOf(context),
                            height: 1.3,
                          ),
                        ),
                      ],
                    ),
                  ),
                  IconButton(
                    icon: Icon(
                      Icons.close,
                      size: 18,
                      color: AppTheme.textSecondaryOf(context),
                    ),
                    tooltip: 'Dismiss',
                    onPressed: settings.dismissQuarantineAlert,
                  ),
                ],
              ),
            ),
            const SizedBox(height: 16),
          ],

          // 1. General Section
          _buildSectionHeader('General'),
          const SizedBox(height: 8),
          _buildCard([
            ListTile(
              leading: const Icon(
                Icons.badge_outlined,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Device Name',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                settings.deviceName,
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              trailing: Icon(
                Icons.edit,
                color: AppTheme.textSecondaryOf(context),
                size: 18,
              ),
              onTap: () => _editDeviceName(settings),
            ),
            _divider(),
            ListTile(
              leading: const Icon(
                Icons.palette_outlined,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Theme',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                settings.themeMode == ThemeMode.system
                    ? 'System'
                    : settings.themeMode == ThemeMode.light
                    ? 'Light'
                    : 'Dark',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              trailing: Icon(
                Icons.chevron_right,
                color: AppTheme.textSecondaryOf(context),
              ),
              onTap: () => _showThemeBottomSheet(settings),
            ),
            _divider(),
            ListTile(
              leading: const AppFolderIcon(size: 22),
              title: Text(
                'Receive folder',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                settings.customReceiveFolder != null
                    ? settings.customReceiveFolder!
                    : 'Downloads/Plenum (default)',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
              trailing: settings.customReceiveFolder != null
                  ? IconButton(
                      icon: const Icon(Icons.clear, size: 18),
                      tooltip: 'Reset to default folder',
                      onPressed: () => settings.setCustomReceiveFolder(null),
                    )
                  : Icon(
                      Icons.chevron_right,
                      color: AppTheme.textSecondaryOf(context),
                    ),
              onTap: () async {
                try {
                  final String? selectedDirectory =
                      await FilePicker.getDirectoryPath();
                  if (selectedDirectory != null &&
                      selectedDirectory.isNotEmpty) {
                    await settings.setCustomReceiveFolder(selectedDirectory);
                  }
                } catch (e) {
                  if (context.mounted) {
                    ScaffoldMessenger.of(context).showSnackBar(
                      SnackBar(content: Text('Could not select folder: $e')),
                    );
                  }
                }
              },
            ),
          ]),

          const SizedBox(height: 24),

          // 2. Transfers Section
          _buildSectionHeader('Transfers'),
          const SizedBox(height: 8),
          _buildCard([
            SwitchListTile(
              secondary: const Icon(
                Icons.verified_user_outlined,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Auto-accept files',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'Automatically receive incoming files from all devices',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              value: settings.autoAccept,
              activeThumbColor: AppTheme.accentPrimary,
              onChanged: settings.setAutoAccept,
            ),
            _divider(),
            SwitchListTile(
              secondary: const Icon(
                Icons.pin_outlined,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Require PIN for incoming',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'Senders must enter a one-time code to connect',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              value: settings.requirePin,
              activeThumbColor: AppTheme.accentPrimary,
              onChanged: settings.setRequirePin,
            ),
            _divider(),
            ListTile(
              leading: const Icon(
                Icons.history_outlined,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Transfer history',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'View past sent and received files',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              trailing: Icon(
                Icons.chevron_right,
                color: AppTheme.textSecondaryOf(context),
              ),
              onTap: () {
                Navigator.push(
                  context,
                  MaterialPageRoute(
                    builder: (context) => const TransferHistoryScreen(),
                  ),
                );
              },
            ),
          ]),

          const SizedBox(height: 24),

          // 3. Saved Devices Section
          _buildSectionHeader(
            'Saved Devices',
            action: TextButton.icon(
              onPressed: () => _scanAndAddDevice(settings),
              icon: const Icon(
                Icons.qr_code_scanner,
                size: 18,
                color: AppTheme.accentPrimary,
              ),
              label: const Text(
                'Scan QR',
                style: TextStyle(
                  color: AppTheme.accentPrimary,
                  fontWeight: FontWeight.bold,
                  fontSize: 13,
                ),
              ),
              style: TextButton.styleFrom(
                padding: const EdgeInsets.symmetric(
                  horizontal: 10,
                  vertical: 4,
                ),
                minimumSize: Size.zero,
                tapTargetSize: MaterialTapTargetSize.shrinkWrap,
              ),
            ),
          ),
          const SizedBox(height: 8),

          if (savedDevices.isEmpty)
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 22),
              decoration: BoxDecoration(
                color: AppTheme.bgCardOf(context),
                borderRadius: BorderRadius.circular(14),
                border: Border.all(color: AppTheme.borderColorOf(context)),
              ),
              child: Center(
                child: Column(
                  children: [
                    Icon(
                      Icons.devices_outlined,
                      size: 38,
                      color: AppTheme.textSecondaryOf(
                        context,
                      ).withValues(alpha: 0.5),
                    ),
                    const SizedBox(height: 10),
                    Text(
                      'No saved devices yet',
                      style: TextStyle(
                        fontWeight: FontWeight.w700,
                        color: AppTheme.textPrimaryOf(context),
                        fontSize: 14,
                      ),
                    ),
                    const SizedBox(height: 4),
                    Text(
                      "Scan a device's QR code or tap Save Device after a transfer.",
                      textAlign: TextAlign.center,
                      style: TextStyle(
                        color: AppTheme.textSecondaryOf(context),
                        fontSize: 12,
                      ),
                    ),
                    const SizedBox(height: 14),
                    ElevatedButton.icon(
                      onPressed: () => _scanAndAddDevice(settings),
                      icon: const Icon(
                        Icons.qr_code_scanner,
                        size: 18,
                        color: Colors.white,
                      ),
                      label: const Text(
                        'Scan Device QR',
                        style: TextStyle(
                          color: Colors.white,
                          fontWeight: FontWeight.bold,
                        ),
                      ),
                      style: ElevatedButton.styleFrom(
                        backgroundColor: AppTheme.accentPrimary,
                        shape: RoundedRectangleBorder(
                          borderRadius: BorderRadius.circular(10),
                        ),
                        padding: const EdgeInsets.symmetric(
                          horizontal: 18,
                          vertical: 10,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            )
          else
            _buildCard(
              savedDevices.asMap().entries.map((entry) {
                final index = entry.key;
                final device = entry.value;
                return Column(
                  children: [
                    if (index > 0) _divider(),
                    ListTile(
                      leading: CircleAvatar(
                        backgroundColor: AppTheme.accentPrimary.withValues(
                          alpha: 0.15,
                        ),
                        child: Icon(
                          _deviceIconForPlatform(device.platform),
                          color: AppTheme.accentPrimary,
                          size: 20,
                        ),
                      ),
                      title: Text(
                        device.name,
                        style: TextStyle(
                          fontWeight: FontWeight.w600,
                          color: AppTheme.textPrimaryOf(context),
                          fontSize: 14,
                        ),
                        overflow: TextOverflow.ellipsis,
                      ),
                      subtitle: Text(
                        'Saved Device',
                        style: TextStyle(
                          color: AppTheme.textSecondaryOf(context),
                          fontSize: 12,
                        ),
                      ),
                      trailing: PopupMenuButton<String>(
                        icon: Icon(
                          Icons.more_vert,
                          size: 20,
                          color: AppTheme.textSecondaryOf(context),
                        ),
                        shape: RoundedRectangleBorder(
                          borderRadius: BorderRadius.circular(10),
                        ),
                        color: AppTheme.bgCardOf(context),
                        tooltip: 'Forget device',
                        onSelected: (val) {
                          if (val == 'forget') {
                            _confirmForgetDevice(settings, device);
                          }
                        },
                        itemBuilder: (context) => [
                          PopupMenuItem(
                            value: 'forget',
                            child: Row(
                              children: [
                                const Icon(
                                  Icons.delete_outline,
                                  size: 18,
                                  color: AppTheme.accentDanger,
                                ),
                                const SizedBox(width: 8),
                                const Text(
                                  'Forget device',
                                  style: TextStyle(
                                    color: AppTheme.accentDanger,
                                    fontSize: 13,
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ],
                      ),
                    ),
                  ],
                );
              }).toList(),
            ),

          const SizedBox(height: 24),

          // 4. Advanced Section
          _buildSectionHeader(
            'Advanced',
            subtitle: 'For self-hosted relays and manual pairing.',
          ),
          const SizedBox(height: 8),
          _buildCard([
            ListTile(
              leading: const Icon(
                Icons.qr_code_scanner,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Pair a device via QR',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'Scan remote device QR code to pair',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              trailing: Icon(
                Icons.chevron_right,
                color: AppTheme.textSecondaryOf(context),
              ),
              onTap: () => _scanAndAddDevice(settings),
            ),
            _divider(),
            ListTile(
              leading: const Icon(
                Icons.add_link_outlined,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Pair a device manually',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'Enter public key and details directly',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              trailing: Icon(
                Icons.chevron_right,
                color: AppTheme.textSecondaryOf(context),
              ),
              onTap: () => _showAddDeviceDialog(settings),
            ),
            _divider(),
            ListTile(
              leading: const Icon(
                Icons.dns_outlined,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Relay Server URL',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                settings.customRelayServerUrl ??
                    'Default (${PlenumConfig.relayServerUrl})',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
              trailing: settings.customRelayServerUrl != null
                  ? IconButton(
                      icon: const Icon(Icons.clear, size: 18),
                      tooltip: 'Reset to default relay',
                      onPressed: () => settings.setRelayServerUrl(null),
                    )
                  : Icon(
                      Icons.edit,
                      color: AppTheme.textSecondaryOf(context),
                      size: 18,
                    ),
              onTap: () => _editRelayServerUrl(settings),
            ),
            _divider(),
            ListTile(
              leading: const Icon(
                Icons.alt_route_outlined,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Relay Fallback IPs',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                settings.customRelayFallbackIps ??
                    'Default (${PlenumConfig.defaultRelayFallbackIps.join(", ")})',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
              trailing: settings.customRelayFallbackIps != null
                  ? IconButton(
                      icon: const Icon(Icons.clear, size: 18),
                      tooltip: 'Reset to default fallback IPs',
                      onPressed: () => settings.setRelayFallbackIps(null),
                    )
                  : Icon(
                      Icons.edit,
                      color: AppTheme.textSecondaryOf(context),
                      size: 18,
                    ),
              onTap: () => _editRelayFallbackIps(settings),
            ),
          ]),

          const SizedBox(height: 24),

          // 5. About Section
          _buildSectionHeader('About'),
          const SizedBox(height: 8),
          _buildCard([
            ListTile(
              leading: const Icon(
                Icons.info_outline,
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'About Plenum',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'Version, privacy, and support',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              trailing: Icon(
                Icons.chevron_right,
                color: AppTheme.textSecondaryOf(context),
              ),
              onTap: () {
                Navigator.push(
                  context,
                  MaterialPageRoute(builder: (context) => const AboutScreen()),
                );
              },
            ),
          ]),

          const SizedBox(height: 32),
        ],
      ),
    );
  }

  Widget _buildSectionHeader(String title, {String? subtitle, Widget? action}) {
    return Row(
      mainAxisAlignment: MainAxisAlignment.spaceBetween,
      crossAxisAlignment: CrossAxisAlignment.center,
      children: [
        Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              title,
              style: TextStyle(
                fontWeight: FontWeight.w700,
                color: AppTheme.textPrimaryOf(context),
                fontSize: 13.5,
                letterSpacing: 0.2,
              ),
            ),
            if (subtitle != null) ...[
              const SizedBox(height: 2),
              Text(
                subtitle,
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
            ],
          ],
        ),
        ?action,
      ],
    );
  }

  Widget _buildCard(List<Widget> children) {
    return Container(
      decoration: BoxDecoration(
        color: AppTheme.bgCardOf(context),
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: AppTheme.borderColorOf(context)),
      ),
      child: Column(children: children),
    );
  }

  Widget _divider() {
    return Divider(
      height: 1,
      thickness: 1,
      color: AppTheme.borderColorOf(context),
    );
  }
}
