import 'dart:ffi' as ffi;
import 'dart:io';

import 'package:merman/merman.dart';
import 'package:merman/src/merman_ffi.dart'
    show operationControlTimeoutMilliseconds;
import 'package:test/test.dart';

void main() {
  test('negative timeouts fail even below one millisecond', () {
    for (final micros in [-1, -999, -1000]) {
      expect(
        () =>
            operationControlTimeoutMilliseconds(Duration(microseconds: micros)),
        throwsArgumentError,
      );
    }
  });

  test(
    'positive sub-millisecond timeouts reach the native boundary as 1 ms',
    () {
      expect(operationControlTimeoutMilliseconds(null), 0);
      expect(operationControlTimeoutMilliseconds(Duration.zero), 0);
      for (var micros = 1; micros < 1000; micros++) {
        expect(
          operationControlTimeoutMilliseconds(Duration(microseconds: micros)),
          1,
        );
      }
      expect(
        operationControlTimeoutMilliseconds(const Duration(milliseconds: 2)),
        2,
      );
    },
  );

  test('theme response preserves contrast data and editable documents', () {
    final response =
        MermanThemeResolution.fromJson({
              'ok': true,
              'resolved': {'appearance': 'dark'},
              'notices': <Object?>[],
              'contrast_grade': 'AA',
              'contrast_rows': [
                {
                  'foreground': 'text.primary',
                  'background': 'canvas',
                  'ratio': 6.1,
                },
              ],
              'expanded_document': {'schema_version': 2, 'name': 'Expanded'},
              'fixed_document': {'schema_version': 2, 'name': 'Fixed'},
            })
            as MermanThemeResolutionSuccess;
    expect(response.contrastGrade, 'AA');
    expect(response.contrastRows!.single['ratio'], 6.1);
    expect(() => response.contrastRows!.clear(), throwsUnsupportedError);
    expect(response.expandedDocument!.jsonObject['name'], 'Expanded');
    final edited = response.fixedDocument!.jsonObject..['name'] = 'Edited';
    expect(edited['name'], 'Edited');
    expect(response.fixedDocument!.jsonObject['name'], 'Fixed');
  });

  test('theme response rejects malformed authoring fields', () {
    for (final invalid in [
      {'contrast_grade': false},
      {
        'contrast_rows': [0],
      },
      {'expanded_document': 'not an object'},
      {'fixed_document': []},
    ]) {
      expect(
        () => MermanThemeResolution.fromJson({
          'ok': true,
          'resolved': <String, Object?>{},
          'notices': <Object?>[],
          ...invalid,
        }),
        throwsA(isA<MermanException>()),
      );
    }
  });

  final library = Platform.environment['MERMAN_TEST_LIBRARY'];
  group(
    'native ABI v4',
    () {
      const source = 'flowchart LR\nA[Hello] --> B[World]';

      test('engine and control are finalizable and explicitly close once', () {
        final client = Merman.openPath(library!);
        final engine = MermanEngine.openPath(library);
        final control = client.createOperationControl(
          timeout: const Duration(microseconds: 999),
        );
        expect(engine, isA<ffi.Finalizable>());
        expect(control, isA<ffi.Finalizable>());
        expect(
          () => client.createOperationControl(
            timeout: const Duration(microseconds: -1),
          ),
          throwsArgumentError,
        );
        engine.close();
        engine.close();
        control.dispose();
        control.release();
        expect(engine.isClosed, isTrue);
        expect(control.isReleased, isTrue);
        expect(() => engine.renderSvg(source), throwsA(isA<MermanException>()));
        expect(control.cancel, throwsA(isA<MermanException>()));
      });

      test(
        'one-shot options preserve theme, runtime policy, and resource profile',
        () {
          final result = Merman.openPath(library!).execute(
            MermanOperation.svg,
            source,
            optionsJson:
                '{"runtime_policy":"deterministic","theme":"studio",'
                '"svg":{"diagram_id":"once"},'
                '"resources":{"profile":"interactive","limits":{"max_source_bytes":512}}}',
          );
          expect(result.utf8Text, contains('id="once"'));
          expect(result.metadata.runtimePolicy, 'deterministic');
          expect(result.metadata.themeOutcome?['mode'], 'merman_native');
        },
      );

      test('one-shot options still enforce operation-specific admission', () {
        final client = Merman.openPath(library!);
        expect(
          () => client.execute(
            MermanOperation.svg,
            source,
            optionsJson: '{"raster":{"scale":2}}',
          ),
          throwsA(
            isA<MermanException>().having(
              (error) => error.message,
              'message',
              contains('`raster` does not apply'),
            ),
          ),
        );
        expect(
          () => client.execute(
            MermanOperation.semanticJson,
            source,
            optionsJson:
                '{"analysis":{"resources":{"limits":{"max_svg_bytes":1024}}}}',
          ),
          throwsA(
            isA<MermanException>().having(
              (error) => error.message,
              'message',
              contains('`max_svg_bytes` is not available'),
            ),
          ),
        );
      });

      test(
        'native options validation retains duplicate keys and engine policy',
        () {
          final client = Merman.openPath(library!);
          expect(
            () => client.renderSvg(
              source,
              optionsJson:
                  '{"runtime_policy":"deterministic","theme":'
                  '{"schema_version":2,"extends":"studio","extends":"blueprint"}}',
            ),
            throwsA(
              isA<MermanException>().having(
                (error) => error.message,
                'message',
                contains('duplicate'),
              ),
            ),
          );
          final engine = MermanEngine.openPath(library);
          addTearDown(engine.close);
          expect(
            () => engine.renderSvg(
              source,
              optionsJson: '{"runtime_policy":"deterministic"}',
            ),
            throwsA(
              isA<MermanException>().having(
                (error) => error.message,
                'message',
                contains('cannot set runtime_policy'),
              ),
            ),
          );
        },
      );

      test(
        'both clients send typed appearance, expand, and auto-fix flags',
        () {
          final client = Merman.openPath(library!);
          final engine = MermanEngine.openPath(library);
          addTearDown(engine.close);
          final document = MermanThemeDocument.fromJson({
            'schema_version': 2,
            'extends': 'studio',
            'roles': {'text.primary': '#EEEEEE'},
          });
          for (final resolve in [client.resolveTheme, engine.resolveTheme]) {
            final expanded =
                resolve(
                      document,
                      appearance: MermanThemeAppearance.light,
                      expand: true,
                    )
                    as MermanThemeResolutionSuccess;
            expect(expanded.resolved['appearance'], 'light');
            expect(expanded.contrastGrade, 'warning');
            expect(expanded.contrastRows, hasLength(13));
            expect(
              expanded.expandedDocument!.jsonObject,
              isNot(contains('extends')),
            );
            expect(expanded.fixedDocument, isNull);

            final fixed =
                resolve(
                      document,
                      appearance: MermanThemeAppearance.light,
                      autoFixContrast: true,
                    )
                    as MermanThemeResolutionSuccess;
            expect(fixed.contrastGrade, isNot('warning'));
            expect(fixed.expandedDocument, isNull);
            expect(fixed.fixedDocument!.jsonObject['schema_version'], 2);
          }
        },
      );
    },
    skip: library == null
        ? 'set MERMAN_TEST_LIBRARY to a locally built merman-ffi library'
        : false,
  );
}
