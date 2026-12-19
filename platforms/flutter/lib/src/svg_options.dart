import 'dart:convert';

import 'generated/resource_options.dart' show mermanBindingOptionsSchemaVersion;

/// SVG producer selection for an Options JSON request.
enum MermanSvgProfile { parity, compact, auto }

/// Default layout backend for a request. Source configuration can override it.
enum MermanLayoutBackend {
  dagre('dagre'),
  elk('elk'),
  cytoscape('cose-bilkent'),
  shoal('shoal'),
  grid('grid'),
  layered('layered');

  const MermanLayoutBackend(this.id);

  final String id;
}

/// Request-local SVG and layout options for `renderSvg` and related methods.
class MermanSvgOptions {
  const MermanSvgOptions({this.profile, this.layoutBackend})
    : preferShoal = null,
      compatibility = null;

  const MermanSvgOptions.mixedFamily({this.preferShoal, this.compatibility})
    : profile = MermanSvgProfile.auto,
      layoutBackend = null;

  const MermanSvgOptions.configured({
    this.profile,
    this.layoutBackend,
    this.preferShoal,
    this.compatibility,
  });

  final bool? preferShoal;
  final String? compatibility;

  final MermanSvgProfile? profile;
  final MermanLayoutBackend? layoutBackend;

  /// Encodes Options JSON v4, omitting unset groups so engine defaults apply.
  String toOptionsJson() => jsonEncode({
    'version': mermanBindingOptionsSchemaVersion,
    if (profile case final profile?) 'svg': {'profile': profile.name},
    if (layoutBackend != null || preferShoal != null)
      'layout': {
        if (layoutBackend case final backend?) 'backend': backend.id,
        if (preferShoal != null) 'prefer_shoal': preferShoal,
      },
    if (compatibility != null) 'compatibility': compatibility,
  });
}
