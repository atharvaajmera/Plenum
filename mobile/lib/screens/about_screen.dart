import 'package:flutter/material.dart';
import 'package:package_info_plus/package_info_plus.dart';
import 'package:url_launcher/url_launcher.dart';
import '../theme.dart';
import '../widgets/app_icons.dart';

class AboutScreen extends StatefulWidget {
  const AboutScreen({super.key});

  @override
  State<AboutScreen> createState() => _AboutScreenState();
}

class _AboutScreenState extends State<AboutScreen> {
  String _appVersion = '0.3.0';

  @override
  void initState() {
    super.initState();
    _loadVersion();
  }

  Future<void> _loadVersion() async {
    try {
      final info = await PackageInfo.fromPlatform();
      if (mounted) {
        setState(() {
          _appVersion = info.version;
        });
      }
    } catch (_) {}
  }

  Future<void> _launchUrlSafe(String urlString) async {
    final uri = Uri.parse(urlString);
    try {
      final launched = await launchUrl(
        uri,
        mode: LaunchMode.externalApplication,
      );
      if (!launched && mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Could not open link: $urlString')),
        );
      }
    } catch (e) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Could not open link: $urlString')),
        );
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('About')),
      body: ListView(
        padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 16),
        children: [
          // App Summary & Version Card
          _buildCard([
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Plenum',
                    style: TextStyle(
                      color: AppTheme.textPrimaryOf(context),
                      fontWeight: FontWeight.w700,
                      fontSize: 18,
                    ),
                  ),
                  const SizedBox(height: 4),
                  Text(
                    'High-performance, private peer-to-peer file transfer. No accounts required.',
                    style: TextStyle(
                      fontSize: 13,
                      color: AppTheme.textSecondaryOf(context),
                      height: 1.35,
                    ),
                  ),
                ],
              ),
            ),
            _divider(),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
              child: Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: [
                  Text(
                    'Version',
                    style: TextStyle(
                      color: AppTheme.textPrimaryOf(context),
                      fontWeight: FontWeight.w600,
                      fontSize: 14,
                    ),
                  ),
                  Text(
                    'v$_appVersion',
                    style: TextStyle(
                      fontSize: 13,
                      color: AppTheme.textSecondaryOf(context),
                    ),
                  ),
                ],
              ),
            ),
          ]),

          const SizedBox(height: 24),

          // Support & Community Section
          _buildSectionHeader('Support & Community'),
          const SizedBox(height: 8),
          _buildCard([
            ListTile(
              leading: const Icon(
                Icons.email_outlined,
                color: AppTheme.accentPrimary,
                size: 22,
              ),
              title: Text(
                'Email Support',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'Reach out directly at support@plenumonline.me',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              trailing: Icon(
                Icons.open_in_new,
                size: 16,
                color: AppTheme.textSecondaryOf(context),
              ),
              onTap: () => _launchUrlSafe(
                'mailto:support@plenumonline.me?subject=Plenum%20Mobile%20Support',
              ),
            ),
            _divider(),
            ListTile(
              leading: const AppCodeIcon(
                size: 22,
                color: AppTheme.accentPrimary,
              ),
              title: Text(
                'Source Code',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'github.com/atharvaajmera/Plenum (MIT Licensed)',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              trailing: Icon(
                Icons.open_in_new,
                size: 16,
                color: AppTheme.textSecondaryOf(context),
              ),
              onTap: () =>
                  _launchUrlSafe('https://github.com/atharvaajmera/Plenum'),
            ),
            _divider(),
            ListTile(
              leading: const Icon(
                Icons.public,
                color: AppTheme.accentPrimary,
                size: 22,
              ),
              title: Text(
                'Official Website',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'plenumonline.me',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                ),
              ),
              trailing: Icon(
                Icons.open_in_new,
                size: 16,
                color: AppTheme.textSecondaryOf(context),
              ),
              onTap: () => _launchUrlSafe('https://plenumonline.me'),
            ),
          ]),

          const SizedBox(height: 24),

          // How it works Section
          _buildSectionHeader('How it works'),
          const SizedBox(height: 8),
          _buildCard([
            ListTile(
              leading: const Icon(
                Icons.wifi,
                color: AppTheme.accentPrimary,
                size: 22,
              ),
              title: Text(
                'Unified Smart Routing',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'Use a single room code or QR. Plenum automatically picks the fastest route: direct local Wi-Fi or secure internet P2P/relay.',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                  height: 1.3,
                ),
              ),
            ),
            _divider(),
            ListTile(
              leading: const Icon(
                Icons.public,
                color: AppTheme.accentPrimary,
                size: 22,
              ),
              title: Text(
                'Any Device, Any Network',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'Works across phones, tablets, and computers on the same network or across the globe without manual configuration.',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                  height: 1.3,
                ),
              ),
            ),
            _divider(),
            ListTile(
              leading: const Icon(
                Icons.lock_outline,
                color: AppTheme.accentPrimary,
                size: 22,
              ),
              title: Text(
                'End-to-End Encrypted',
                style: TextStyle(
                  color: AppTheme.textPrimaryOf(context),
                  fontWeight: FontWeight.w600,
                  fontSize: 14,
                ),
              ),
              subtitle: Text(
                'Transfers are authenticated and encrypted peer-to-peer. Neither relays nor third parties can read your files.',
                style: TextStyle(
                  color: AppTheme.textSecondaryOf(context),
                  fontSize: 12,
                  height: 1.3,
                ),
              ),
            ),
          ]),

          const SizedBox(height: 32),
        ],
      ),
    );
  }

  Widget _buildSectionHeader(String title) {
    return Text(
      title,
      style: TextStyle(
        fontWeight: FontWeight.w700,
        color: AppTheme.textPrimaryOf(context),
        fontSize: 13.5,
        letterSpacing: 0.2,
      ),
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
