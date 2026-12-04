import 'package:flutter/material.dart';
import '../theme.dart';

class TransferRouteBadge extends StatelessWidget {
  final String route;
  final EdgeInsetsGeometry? margin;

  const TransferRouteBadge({super.key, required this.route, this.margin});

  @override
  Widget build(BuildContext context) {
    final lower = route.toLowerCase();
    final isLocal =
        lower.contains('local') ||
        lower.contains('wi-fi') ||
        lower.contains('lan');
    final isDirect = lower.contains('direct');
    final isRelay = lower.contains('relay');

    final IconData icon;
    final Color bg;
    final Color border;
    final Color text;

    if (isLocal) {
      icon = Icons.wifi_rounded;
      bg = AppTheme.accentPrimary.withValues(alpha: 0.12);
      border = AppTheme.accentPrimary.withValues(alpha: 0.28);
      text = AppTheme.accentPrimary;
    } else if (isDirect) {
      icon = Icons.sensors_rounded;
      bg = const Color(0xFF38BDF8).withValues(alpha: 0.12);
      border = const Color(0xFF38BDF8).withValues(alpha: 0.28);
      text = const Color(0xFF38BDF8);
    } else if (isRelay) {
      icon = Icons.dns_rounded;
      bg = const Color(0xFF818CF8).withValues(alpha: 0.12);
      border = const Color(0xFF818CF8).withValues(alpha: 0.28);
      text = const Color(0xFFA5B4FC);
    } else {
      icon = Icons.alt_route_rounded;
      bg = AppTheme.bgSidebarOf(context);
      border = AppTheme.borderColorOf(context);
      text = AppTheme.textPrimaryOf(context);
    }

    return Container(
      margin: margin,
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 3.5),
      decoration: BoxDecoration(
        color: bg,
        borderRadius: BorderRadius.circular(20),
        border: Border.all(color: border),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(icon, size: 12, color: text),
          const SizedBox(width: 5),
          Text(
            route,
            style: TextStyle(
              fontSize: 11.5,
              fontWeight: FontWeight.w600,
              color: text,
              letterSpacing: 0.2,
            ),
          ),
        ],
      ),
    );
  }
}
