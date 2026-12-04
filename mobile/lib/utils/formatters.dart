String formatBytes(int bytes) {
  if (bytes < 1024) return '$bytes B';
  if (bytes < 1024 * 1024) return '${(bytes / 1024).toStringAsFixed(1)} KB';
  if (bytes < 1024 * 1024 * 1024) {
    return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MB';
  }
  return '${(bytes / (1024 * 1024 * 1024)).toStringAsFixed(2)} GB';
}

String formatDuration(int ms) {
  final totalSeconds = ms / 1000;
  if (totalSeconds < 60) return '${totalSeconds.toStringAsFixed(1)} s';
  final minutes = totalSeconds ~/ 60;
  final seconds = (totalSeconds % 60).round();
  return '$minutes m ${seconds.toString().padLeft(2, '0')} s';
}

String? formatTransferMode(dynamic mode) {
  switch (mode) {
    case 'Lan':
      return 'LAN (TCP)';
    case 'Direct':
      return 'WebRTC (direct)';
    case 'Relay':
      return 'WebRTC (relay)';
    default:
      return null;
  }
}

/// Selection can precede ICE nomination. A false flag is not yet proof of a
/// direct route; connected/completed modes replace this provisional badge.
String? formatSelectedPath(dynamic path) {
  if (path == 'DirectLan' ||
      (path is Map &&
          (path.containsKey('Local') || path.containsKey('DirectLan')))) {
    return formatTransferMode('Lan');
  }
  if (path is Map && path['Internet'] is Map) {
    return path['Internet']['is_relayed'] == true
        ? formatTransferMode('Relay')
        : 'WebRTC (connecting)';
  }
  return null;
}
