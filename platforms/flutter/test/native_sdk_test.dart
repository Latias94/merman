import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:io';

import 'package:merman/merman.dart';
import 'package:merman/src/generated/binding_contract.dart' as binding;
import 'package:merman/src/generated/native_abi.dart' as native;
import 'package:merman/src/merman_ffi.dart'
    show
        oneShotOptionsJsonForTesting,
        operationControlTimeoutMilliseconds,
        validateTextMeasurementLineCountForTesting;
import 'package:test/test.dart';

void main() {
  test('DrawList projects ABI operation codes 20 and 21', () {
    expect(MermanOperation.fromNativeCode(20), MermanOperation.drawListJson);
    expect(
      MermanOperation.fromOperationId('draw-list-json'),
      MermanOperation.drawListJson,
    );
    expect(MermanOperation.fromNativeCode(21), MermanOperation.drawListBin);
    expect(
      MermanOperation.fromOperationId('draw-list-bin'),
      MermanOperation.drawListBin,
    );
  });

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

  test(
    'one-shot options split keeps duplicate and nested runtime_policy intact',
    () {
      final catalog = _testRuntimeCatalog();

      const deterministic =
          '{"runtime_policy":"deterministic","theme":"studio"}';
      final deterministicSplit = oneShotOptionsJsonForTesting(
        deterministic,
        catalog,
      );
      expect(deterministicSplit.engine, '{"runtime_policy":"deterministic"}');
      expect(deterministicSplit.request?.trimRight(), '{"theme":"studio"}');
      expect(
        utf8.encode(deterministicSplit.request!).length,
        utf8.encode(deterministic).length,
      );

      const nativePolicy = '{"runtime_policy":"native"}';
      final nativeSplit = oneShotOptionsJsonForTesting(nativePolicy, catalog);
      expect(nativeSplit.engine, '{"runtime_policy":"native"}');
      expect(nativeSplit.request?.trimRight(), '{}');
      expect(
        utf8.encode(nativeSplit.request!).length,
        utf8.encode(nativePolicy).length,
      );

      for (final raw in const [
        '{"runtime_policy":"deterministic","runtime_policy":"native"}',
        '{"merman":{"runtime_policy":"native"}}',
        '{"analysis":{"runtime_policy":"bogus"}}',
        '{"runtime_policy":"deterministic","analysis":{"runtime_policy":"native"}}',
      ]) {
        final split = oneShotOptionsJsonForTesting(raw, catalog);
        expect(split.engine, isNull, reason: raw);
        expect(split.request, raw, reason: raw);
      }
    },
  );

  test(
    'icon registry staging resource limits populate exactResourceDetails',
    () {
      expect(
        () => MermanIconPackSet.fromPacks([
          MermanIconPack(
            json: '{"prefix":"test","icons":{}}',
            registrationName: 'a' * 65,
          ),
        ]),
        throwsA(
          isA<MermanException>()
              .having(
                (error) => error.code,
                'code',
                native.MERMAN_NATIVE_STATUS_RESOURCE_LIMIT_EXCEEDED,
              )
              .having(
                (error) => error.resourceDetails?.limitId.id,
                'resourceDetails.limitId',
                'max_icon_registry_prefix_bytes',
              )
              .having(
                (error) => error.exactResourceDetails?.cause,
                'exactResourceDetails.cause',
                'ceiling',
              )
              .having(
                (error) => error.exactResourceDetails?.limitId.id,
                'exactResourceDetails.limitId',
                'max_icon_registry_prefix_bytes',
              )
              .having(
                (error) => error.exactResourceDetails?.actual,
                'exactResourceDetails.actual',
                '65',
              )
              .having(
                (error) => error.exactResourceDetails?.max,
                'exactResourceDetails.max',
                '64',
              )
              .having(
                (error) => error.exactResourceDetails?.profile,
                'exactResourceDetails.profile',
                'constructor-fixed',
              ),
        ),
      );
    },
  );

  test('text measurement lineCount rejects 32-bit size_t overflow', () {
    expect(
      () => validateTextMeasurementLineCountForTesting(0xffffffff, 4),
      returnsNormally,
    );
    expect(
      () => validateTextMeasurementLineCountForTesting(0x100000000, 4),
      throwsRangeError,
    );
    expect(
      () => validateTextMeasurementLineCountForTesting(0x100000000, 8),
      returnsNormally,
    );
    expect(
      () => validateTextMeasurementLineCountForTesting(0x7fffffffffffffff, 8),
      returnsNormally,
    );
    expect(
      () => MermanTextMeasureResult.metrics(width: 1, height: 1, lineCount: 0),
      throwsRangeError,
    );
    expect(
      () => MermanTextMeasureResult.wrappedWithRawWidth(
        width: 1,
        height: 1,
        lineCount: 0,
      ),
      throwsRangeError,
    );
  });

  final library = Platform.environment['MERMAN_TEST_LIBRARY'];
  group(
    'native ABI v4',
    () {
      const source = 'flowchart LR\nA[Hello] --> B[World]';

      test('both clients render DrawList JSON and expand markers', () {
        final client = Merman.openPath(library!);
        final engine = MermanEngine.openPath(library);
        addTearDown(engine.close);
        const drawListSource = '''---
config:
  layout: dagre
  look: classic
  htmlLabels: false
  flowchart:
    htmlLabels: false
    curve: linear
---
flowchart LR
Alpha --> Beta''';
        const markerOptions = '{"draw_list":{"expand_markers":true}}';
        final drawList =
            jsonDecode(client.drawListJson(drawListSource))
                as Map<String, Object?>;
        expect(drawList['schemaVersion'], 1);
        expect(drawList['markers'], isNotEmpty);
        final expanded = client.drawListJson(
          drawListSource,
          optionsJson: markerOptions,
        );
        expect(
          engine.drawListJson(drawListSource, optionsJson: markerOptions),
          expanded,
        );
        expect(
          (jsonDecode(expanded) as Map<String, Object?>)['markers'],
          isEmpty,
        );
        final binResult = client.drawListBinaryResult(
          drawListSource,
          optionsJson: markerOptions,
        );
        expect(binResult.operation, MermanOperation.drawListBin);
        expect(
          binResult.mediaType,
          native.MERMAN_NATIVE_OPERATION_MEDIA_TYPE_DRAW_LIST_BIN,
        );
        expect(utf8.decode(binResult.bytes.sublist(0, 4)), 'MDLB');
        expect(
          engine.drawListBinary(drawListSource, optionsJson: markerOptions),
          binResult.bytes,
        );
      });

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
          expect(
            () => client.renderSvg(
              source,
              optionsJson:
                  '{"runtime_policy":"deterministic","runtime_policy":"native"}',
            ),
            throwsA(
              isA<MermanException>().having(
                (error) => error.code,
                'code',
                native.MERMAN_NATIVE_STATUS_OPTIONS_JSON_ERROR,
              ),
            ),
          );
          for (final nested in const [
            '{"merman":{"runtime_policy":"native"}}',
            '{"analysis":{"runtime_policy":"bogus"}}',
          ]) {
            expect(
              () => client.renderSvg(source, optionsJson: nested),
              throwsA(
                isA<MermanException>().having(
                  (error) => error.code,
                  'code',
                  native.MERMAN_NATIVE_STATUS_OPTIONS_JSON_ERROR,
                ),
              ),
            );
          }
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

MermanRuntimeCatalog _testRuntimeCatalog() {
  const capabilityIds = <String>['svg'];
  const outputIds = <String>['svg'];
  const operationIds = <String>['semantic-json', 'svg'];
  final optionGroupIds =
      binding.mermanBindingOptionGroupSpecs.values
          .where(
            (spec) =>
                spec.alwaysAvailable ||
                spec.requiresSvgPipeline ||
                spec.anyCapabilityIds.any(capabilityIds.contains),
          )
          .map((spec) => spec.id)
          .toList()
        ..sort();
  final transport = binding.mermanBindingTransportExposureSpecs['native-c']!;
  final serviceSpecs =
      binding.mermanBindingConstructorServiceSpecs.values
          .where(
            (spec) =>
                transport.constructorServiceCandidateIds.contains(spec.id) &&
                spec.id != 'native-font-context',
          )
          .toList()
        ..sort((left, right) => left.id.compareTo(right.id));
  final providers = <String>{
    binding.mermanDeterministicTextMeasurementProviderId,
    for (final spec in serviceSpecs) ...spec.providedTextMeasurementProviderIds,
  }.toList()..sort();
  final metadataIds =
      binding.mermanBindingMetadataSpecs.values
          .where(
            (spec) =>
                spec.requiredCapabilityId == null ||
                capabilityIds.contains(spec.requiredCapabilityId),
          )
          .map((spec) => spec.id)
          .toList()
        ..sort();
  return MermanRuntimeCatalog.fromJson({
    'schema_version': 1,
    'transport_api_version': native.MERMAN_NATIVE_ABI_VERSION,
    'package_version': 'test',
    'options_schema_versions': const [
      binding.mermanBindingOptionsContractSchemaVersion,
    ],
    'payload_schemas': const [
      {'id': 'binding-result', 'version': 1},
      {'id': 'operation-metadata', 'version': 1},
    ],
    'metadata_ids': metadataIds,
    'capabilities': {
      'capability_ids': capabilityIds,
      'output_ids': outputIds,
      'operation_ids': operationIds,
      'system_adapter_ids': const <String>[],
      'text_measurement': {'protocol_version': 1, 'provider_ids': providers},
    },
    'option_group_ids': optionGroupIds,
    'constructor_service_ids': serviceSpecs.map((spec) => spec.id).toList(),
    'constructor_service_contracts': <Object?>[
      for (final spec in serviceSpecs)
        <String, Object?>{
          'id': spec.id,
          'provided_text_measurement_provider_ids':
              spec.providedTextMeasurementProviderIds.toList()..sort(),
          'resource_limits': <Object?>[
            for (final limit in spec.resourceLimits)
              <String, Object?>{
                'id': limit.id,
                'phase': limit.phase,
                'unit': limit.unit,
                'description': limit.description,
                'value': limit.value,
              },
          ],
        },
    ],
    'output_contracts': const <Object?>[
      {
        'id': 'svg',
        'media_type': 'image/svg+xml',
        'system_fonts': null,
        'embedded_images': null,
      },
    ],
    'registry': {'diagram_family_count': 35},
    'resources': <String, Object?>{
      'general_binding_default_profile': MermanResourceProfile.interactive.id,
      'cli_default_profile': MermanResourceProfile.trustedNative.id,
      'limits': <Object?>[
        for (final limit in MermanResourceLimitId.knownValues)
          <String, Object?>{
            'id': limit.id,
            'phase': limit.phase,
            'description': 'Test descriptor for ${limit.id}',
            'overridable': limit.overridable,
            'hard_cap': !limit.overridable!,
            'minimum_value': limit.minimumValue,
            'operation_ids': operationIds,
          },
      ],
      'profiles': <Object?>[
        for (final profile in MermanResourceProfile.values)
          <String, Object?>{
            'id': profile.id,
            'purpose': 'Test purpose for ${profile.id}',
            'trust_assumption': 'Test trust assumption for ${profile.id}',
            'recommended_binding_default':
                profile == MermanResourceProfile.interactive,
            'limits': <String, Object?>{
              for (final limit in MermanResourceLimitId.knownValues)
                limit.id:
                    profile == MermanResourceProfile.unboundedForTrustedInput &&
                        limit.overridable!
                    ? null
                    : 4096,
            },
          },
      ],
    },
  });
}
