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

/// Input semantic compatibility policy for an Options JSON request.
enum MermanCompatibility {
  mermaid12('mermaid-12'),
  mermaid13('mermaid-13');

  const MermanCompatibility(this.id);

  final String id;
}

/// Request-local SVG, DrawList, theme, and layout options for `renderSvg` and related methods.
class MermanSvgOptions {
  const MermanSvgOptions({this.profile, this.layoutBackend})
    : preferShoal = null,
      compatibility = null,
      compatibilityPolicy = null,
      drawListExpandMarkers = null,
      theme = null,
      background = null,
      fitWidth = null,
      baseOptionsJson = null;

  const MermanSvgOptions.mixedFamily({
    this.preferShoal,
    this.compatibility,
    this.compatibilityPolicy,
    this.drawListExpandMarkers,
    this.theme,
    this.background,
    this.fitWidth,
    this.baseOptionsJson,
  }) : profile = MermanSvgProfile.auto,
       layoutBackend = null;

  const MermanSvgOptions.configured({
    this.profile,
    this.layoutBackend,
    this.preferShoal,
    this.compatibility,
    this.compatibilityPolicy,
    this.drawListExpandMarkers,
    this.theme,
    this.background,
    this.fitWidth,
    this.baseOptionsJson,
  });

  final bool? preferShoal;
  final String? compatibility;
  final MermanCompatibility? compatibilityPolicy;
  final bool? drawListExpandMarkers;
  final String? theme;
  final String? background;
  final bool? fitWidth;
  final String? baseOptionsJson;

  final MermanSvgProfile? profile;
  final MermanLayoutBackend? layoutBackend;

  /// Encodes Options JSON v4, omitting unset groups so engine defaults apply.
  ///
  /// Supplying `baseOptionsJson` (either here or on the constructor) merges
  /// configured fields onto that JSON object while retaining sibling keys.
  String toOptionsJson({String? baseOptionsJson}) {
    if (compatibility != null && compatibilityPolicy != null) {
      throw ArgumentError(
        'Specify either compatibility or compatibilityPolicy, not both.',
      );
    }
    final effectiveBase = baseOptionsJson ?? this.baseOptionsJson;
    final options = _parseBaseOptions(effectiveBase);
    if (profile case final profile?) {
      final svg = _mutableObjectGroup(options, 'svg');
      svg['profile'] = profile.name;
    }
    if (layoutBackend != null || preferShoal != null || fitWidth != null) {
      final layout = _mutableObjectGroup(options, 'layout');
      if (layoutBackend case final backend?) layout['backend'] = backend.id;
      if (preferShoal != null) layout['prefer_shoal'] = preferShoal;
      if (fitWidth case final fit?) {
        layout['adaptation'] = fit ? 'fit-width' : 'none';
      }
    }
    if (drawListExpandMarkers != null) {
      final drawList = _mutableObjectGroup(options, 'draw_list');
      drawList['expand_markers'] = drawListExpandMarkers;
    }
    final resolvedCompatibility = compatibilityPolicy?.id ?? compatibility;
    if (resolvedCompatibility != null) {
      options['compatibility'] = resolvedCompatibility;
    }
    if (theme != null) options['theme'] = theme;
    if (background != null) options['background'] = background;
    return jsonEncode(options);
  }

  static Map<String, Object?> _parseBaseOptions(String? baseOptionsJson) {
    if (baseOptionsJson == null) {
      return <String, Object?>{'version': mermanBindingOptionsSchemaVersion};
    }
    final decoded = jsonDecode(baseOptionsJson);
    if (decoded is! Map<String, dynamic>) {
      throw ArgumentError.value(
        baseOptionsJson,
        'baseOptionsJson',
        'must be a JSON object',
      );
    }
    final options = Map<String, Object?>.of(decoded);
    if (options.containsKey('version')) {
      final version = options['version'];
      if (version is! int || version != mermanBindingOptionsSchemaVersion) {
        throw ArgumentError.value(
          version,
          'baseOptionsJson.version',
          'must use Options JSON v$mermanBindingOptionsSchemaVersion',
        );
      }
    } else {
      options['version'] = mermanBindingOptionsSchemaVersion;
    }
    return options;
  }

  static Map<String, Object?> _mutableObjectGroup(
    Map<String, Object?> options,
    String key,
  ) {
    final existing = options[key];
    if (existing == null) {
      final created = <String, Object?>{};
      options[key] = created;
      return created;
    }
    if (existing is! Map<String, dynamic>) {
      throw ArgumentError.value(
        existing,
        'baseOptionsJson.$key',
        'must be a JSON object',
      );
    }
    final copy = Map<String, Object?>.of(existing);
    options[key] = copy;
    return copy;
  }
}
