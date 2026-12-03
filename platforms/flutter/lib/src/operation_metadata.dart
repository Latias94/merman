import 'dart:convert';

/// Typed schema-1 metadata returned with every native operation result.
///
/// [rawJson] preserves the complete metadata document so callers can inspect
/// additive fields introduced by a newer compatible native producer.
final class MermanOperationMetadata {
  const MermanOperationMetadata({
    required this.version,
    required this.operationId,
    required this.mediaType,
    required this.runtimePolicy,
    required this.byteLength,
    required this.outputPlan,
    required this.rawJson,
  });

  final int version;
  final String operationId;
  final String mediaType;
  final String runtimePolicy;
  final int byteLength;
  final MermanOutputPlan? outputPlan;
  final String rawJson;

  /// Returns the immutable v2 theme outcome when the operation reports one.
  Map<String, Object?>? get themeOutcome {
    final outcome = jsonObject['theme_outcome'];
    if (outcome == null) return null;
    if (outcome is! Map<String, Object?>) {
      throw const FormatException(
        'operation metadata theme_outcome must be an object',
      );
    }
    return outcome;
  }

  /// Returns the number of math occurrences substituted or dropped.
  MermanNativeMathFallbackObservation? get nativeMathFallback {
    final fallback = jsonObject['native_math_fallback'];
    if (fallback == null) return null;
    if (fallback is Map<String, Object?>) {
      final policy = fallback['policy'];
      final count = fallback['fallback_count'];
      if (policy is String &&
          (policy == 'source-text' || policy == 'drop') &&
          count is int &&
          count > 0) {
        return MermanNativeMathFallbackObservation(
          policy: policy,
          fallbackCount: count,
        );
      }
    }
    throw const FormatException('invalid native_math_fallback metadata');
  }

  /// Decodes the preserved document, including fields unknown to this SDK.
  Map<String, Object?> get jsonObject {
    final value = jsonDecode(rawJson);
    if (value is! Map<Object?, Object?>) {
      throw const FormatException('operation metadata must be a JSON object');
    }
    return _immutableJsonObject(value, 'operation metadata');
  }
}

/// Native export's substitution or removal of unavailable math.
final class MermanNativeMathFallbackObservation {
  const MermanNativeMathFallbackObservation({
    required this.policy,
    required this.fallbackCount,
  });

  final String policy;
  final int fallbackCount;
}

/// Open output-plan vocabulary carried by operation metadata.
abstract base class MermanOutputPlan {
  const MermanOutputPlan._();

  String get kind;
}

/// Schema-4 terminal projection and viewport outcome for the ASCII operation.
final class MermanAsciiOutputPlan extends MermanOutputPlan {
  const MermanAsciiOutputPlan({
    required this.schemaVersion,
    required this.family,
    required this.projection,
    required this.encoding,
    required this.primaryWidth,
    required this.primaryHeight,
    required this.emittedWidth,
    required this.emittedHeight,
    required this.widthProfile,
    required this.layoutProfile,
    required this.requestedLayoutProfile,
    required this.requestedGraphPresentation,
    required this.compactAttempted,
    required this.requestedMaxWidth,
    required this.primaryOverflowed,
    required this.emittedOverflowed,
    required this.outcome,
    required this.fallbackCapability,
    required this.fallbackAttempted,
    required this.fallbackReason,
    required this.trimmed,
    required this.lossiness,
  }) : super._();

  @override
  String get kind => 'ascii';

  final int schemaVersion;
  final String family;
  final String projection;
  final String encoding;
  final int? primaryWidth;
  final int? primaryHeight;
  final int emittedWidth;
  final int emittedHeight;
  final String widthProfile;
  final String? layoutProfile;
  final String requestedLayoutProfile;
  final String requestedGraphPresentation;
  final bool compactAttempted;
  final int? requestedMaxWidth;
  final bool? primaryOverflowed;
  final bool emittedOverflowed;
  final String outcome;
  final String fallbackCapability;
  final bool fallbackAttempted;
  final String? fallbackReason;
  final bool trimmed;
  final String lossiness;
}

/// Effective raster dimensions after resource-limit planning.
final class MermanRasterOutputPlan extends MermanOutputPlan {
  const MermanRasterOutputPlan({
    required this.requestedWidthPx,
    required this.requestedHeightPx,
    required this.widthPx,
    required this.heightPx,
    required this.requestedScale,
    required this.effectiveScale,
    required this.limited,
  }) : super._();

  @override
  String get kind => 'raster';

  final double requestedWidthPx;
  final double requestedHeightPx;
  final int widthPx;
  final int heightPx;
  final double requestedScale;
  final double effectiveScale;
  final bool limited;
}

/// Effective rasterization budget for SVG filter groups embedded in a PDF.
final class MermanPdfFilterImagesOutputPlan extends MermanOutputPlan {
  const MermanPdfFilterImagesOutputPlan({
    required this.filteredGroups,
    required this.requestedScale,
    required this.effectiveScale,
    required this.requestedImagePixels,
    required this.effectiveImagePixels,
    required this.limited,
  }) : super._();

  @override
  String get kind => 'pdf-filter-images';

  final int filteredGroups;
  final double requestedScale;
  final double effectiveScale;
  final int requestedImagePixels;
  final int effectiveImagePixels;
  final bool limited;
}

/// A future output plan not understood by this SDK version.
///
/// [rawJson] preserves the complete plan object instead of discarding fields
/// or rejecting an additive plan kind.
final class MermanUnknownOutputPlan extends MermanOutputPlan {
  const MermanUnknownOutputPlan({required this.kind, required this.rawJson})
    : super._();

  @override
  final String kind;
  final String rawJson;

  Map<String, Object?> get jsonObject {
    final value = jsonDecode(rawJson);
    if (value is! Map<Object?, Object?>) {
      throw const FormatException('unknown output plan must be a JSON object');
    }
    return _immutableJsonObject(value, 'unknown output plan');
  }
}

Map<String, Object?> _immutableJsonObject(
  Map<Object?, Object?> value,
  String label,
) {
  final result = <String, Object?>{};
  for (final entry in value.entries) {
    final key = entry.key;
    if (key is! String) {
      throw FormatException('$label contains a non-string key');
    }
    result[key] = _immutableJsonValue(entry.value, '$label.$key');
  }
  return Map.unmodifiable(result);
}

Object? _immutableJsonValue(Object? value, String label) {
  if (value == null || value is String || value is num || value is bool) {
    return value;
  }
  if (value is List<Object?>) {
    return List<Object?>.unmodifiable(
      value.indexed.map(
        (entry) => _immutableJsonValue(entry.$2, '$label[${entry.$1}]'),
      ),
    );
  }
  if (value is Map<Object?, Object?>) {
    return _immutableJsonObject(value, label);
  }
  throw FormatException('$label is not a JSON value');
}
