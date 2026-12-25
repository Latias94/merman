/// Flutter and Dart FFI bindings for the `merman` headless Mermaid engine.
///
/// This public facade owns Dart-friendly lifecycle, error, resource, and text
/// measurement APIs. Its C declarations stay private and are generated from
/// the native ABI header by `ffigen`.
library;

export 'src/generated/resource_options.dart'
    show
        MermanResourceLimitId,
        MermanResourceOverrideId,
        MermanResourceOptions,
        MermanResourceOptionsBuilder,
        MermanResourceProfile;
export 'src/generated/package_version.dart' show mermanPackageVersion;
export 'src/generated/text_measurement_protocol.dart'
    show
        MermanTextDirection,
        MermanTextMeasurementOperation,
        MermanTextMeasurementPhase,
        MermanTextMeasurementResultKind,
        MermanTextWhiteSpace,
        MermanTextWrapMode;
export 'src/operation_metadata.dart'
    show
        MermanAsciiOutputPlan,
        MermanNativeMathFallbackObservation,
        MermanOperationMetadata,
        MermanOutputPlan,
        MermanPdfFilterImagesOutputPlan,
        MermanRasterOutputPlan,
        MermanUnknownOutputPlan;
export 'src/svg_options.dart'
    show
        MermanCompatibility,
        MermanLayoutBackend,
        MermanSvgOptions,
        MermanSvgProfile;
export 'src/merman_ffi.dart'
    show
        Merman,
        MermanAsciiCapability,
        MermanAsciiCapabilityEvidence,
        MermanBusyException,
        MermanCancellationErrorDetails,
        MermanCancelledException,
        MermanDiagnosticErrorDetails,
        MermanDiagnosticSpan,
        MermanDiagramFamilyCapability,
        MermanEngine,
        MermanEngineServices,
        MermanErrorKind,
        MermanException,
        MermanExactResourceErrorDetails,
        MermanIconPack,
        MermanIconPackSet,
        MermanIconRegistryErrorDetails,
        MermanLintRuleCatalogEntry,
        MermanMissingCapabilityException,
        MermanOperation,
        MermanOperationControl,
        MermanOperationResult,
        MermanThemeAppearance,
        MermanThemeCatalog,
        MermanThemeDocument,
        MermanThemeFamilyCapabilities,
        MermanThemePreset,
        MermanThemeResolution,
        MermanThemeResolutionDiagnostic,
        MermanThemeResolutionSuccess,
        MermanReentrantCallException,
        MermanResourceErrorDetails,
        MermanResourceLimitDescriptor,
        MermanResourceProfileDescriptor,
        MermanRuntimeEmbeddedImageContract,
        MermanRuntimeEmbeddedImageLimits,
        MermanRuntimeCatalog,
        MermanRuntimeConstructorResourceLimit,
        MermanRuntimeConstructorServiceContract,
        MermanRuntimeOutputContract,
        MermanRuntimePayloadSchema,
        MermanRuntimeSystemFontContract,
        MermanTextMeasureRequest,
        MermanTextMeasureResult,
        MermanTextMeasurer,
        MermanUnknownOperationException,
        MermanUnsupportedOperationException,
        MermanValidationResult,
        openMermanLibraryFromPath;
