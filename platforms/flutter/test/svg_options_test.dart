import 'dart:convert';

import 'package:merman/merman.dart';
import 'package:test/test.dart';

void main() {
  test('mixed family requests keep the layout optional', () {
    expect(jsonDecode(const MermanSvgOptions.mixedFamily().toOptionsJson()), {
      'version': 4,
      'svg': {'profile': 'auto'},
    });
    const legacy = MermanSvgOptions.mixedFamily(
      preferShoal: false,
      compatibility: 'mermaid-12',
    );
    expect(jsonDecode(legacy.toOptionsJson()), {
      'version': 4,
      'svg': {'profile': 'auto'},
      'layout': {'prefer_shoal': false},
      'compatibility': 'mermaid-12',
    });
    const request = MermanSvgOptions.configured(
      layoutBackend: MermanLayoutBackend.dagre,
      preferShoal: true,
    );
    expect(jsonDecode(request.toOptionsJson())['layout'], {
      'backend': 'dagre',
      'prefer_shoal': true,
    });
  });

  test('SVG options emit only the supplied v4 groups', () {
    expect(jsonDecode(const MermanSvgOptions().toOptionsJson()), {
      'version': 4,
    });
    for (final (profile, id) in [
      (MermanSvgProfile.parity, 'parity'),
      (MermanSvgProfile.compact, 'compact'),
      (MermanSvgProfile.auto, 'auto'),
    ]) {
      final json = MermanSvgOptions(profile: profile).toOptionsJson();
      expect(jsonDecode(json), {
        'version': 4,
        'svg': {'profile': id},
      });
    }
  });

  test('SVG options encode the layout backend IDs independently', () {
    for (final (backend, id) in [
      (MermanLayoutBackend.dagre, 'dagre'),
      (MermanLayoutBackend.elk, 'elk'),
      (MermanLayoutBackend.cytoscape, 'cose-bilkent'),
      (MermanLayoutBackend.shoal, 'shoal'),
      (MermanLayoutBackend.grid, 'grid'),
      (MermanLayoutBackend.layered, 'layered'),
    ]) {
      final json = MermanSvgOptions(layoutBackend: backend).toOptionsJson();
      expect(jsonDecode(json), {
        'version': 4,
        'layout': {'backend': id},
      });
    }
    final options = const MermanSvgOptions(
      profile: MermanSvgProfile.auto,
      layoutBackend: MermanLayoutBackend.shoal,
    );
    expect(jsonDecode(options.toOptionsJson()), {
      'version': 4,
      'svg': {'profile': 'auto'},
      'layout': {'backend': 'shoal'},
    });
  });
}
