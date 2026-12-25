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

  test('typed compatibility, drawList, theme, background, fitWidth and baseOptionsJson merge cleanly', () {
    const base =
        '{"svg":{"diagram_id":"preview"},"layout":{"container_width":640},"site_config":{"theme":"neutral"}}';
    const configured = MermanSvgOptions.configured(
      profile: MermanSvgProfile.compact,
      layoutBackend: MermanLayoutBackend.shoal,
      preferShoal: true,
      compatibilityPolicy: MermanCompatibility.mermaid12,
      drawListExpandMarkers: true,
      theme: 'studio',
      background: 'transparent',
      fitWidth: true,
      baseOptionsJson: base,
    );
    expect(jsonDecode(configured.toOptionsJson()), {
      'version': 4,
      'compatibility': 'mermaid-12',
      'theme': 'studio',
      'background': 'transparent',
      'svg': {'diagram_id': 'preview', 'profile': 'compact'},
      'layout': {
        'container_width': 640,
        'backend': 'shoal',
        'prefer_shoal': true,
        'adaptation': 'fit-width',
      },
      'draw_list': {'expand_markers': true},
      'site_config': {'theme': 'neutral'},
    });

    const mixed = MermanSvgOptions.mixedFamily(
      preferShoal: false,
      compatibilityPolicy: MermanCompatibility.mermaid13,
      fitWidth: false,
    );
    expect(jsonDecode(mixed.toOptionsJson()), {
      'version': 4,
      'compatibility': 'mermaid-13',
      'svg': {'profile': 'auto'},
      'layout': {'prefer_shoal': false, 'adaptation': 'none'},
    });
    expect(
      jsonDecode(
        const MermanSvgOptions(profile: MermanSvgProfile.auto)
            .toOptionsJson(baseOptionsJson: base),
      ),
      {
        'version': 4,
        'svg': {'diagram_id': 'preview', 'profile': 'auto'},
        'layout': {'container_width': 640},
        'site_config': {'theme': 'neutral'},
      },
    );

    expect(
      () => const MermanSvgOptions.mixedFamily(
        compatibility: 'mermaid-12',
        compatibilityPolicy: MermanCompatibility.mermaid12,
      ).toOptionsJson(),
      throwsArgumentError,
    );
    for (final invalid in ['[]', '{"version":3}', '{"version":4.0}', '{"svg":[]}', '{"draw_list":1}']) {
      expect(
        () => MermanSvgOptions.configured(
          profile: MermanSvgProfile.auto,
          drawListExpandMarkers: true,
          baseOptionsJson: invalid,
        ).toOptionsJson(),
        throwsArgumentError,
      );
    }
    expect(
      () => const MermanSvgOptions.configured(baseOptionsJson: '{').toOptionsJson(),
      throwsFormatException,
    );
  });
}
