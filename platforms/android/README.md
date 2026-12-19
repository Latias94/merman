# Merman For Android

[![GitHub Release](https://img.shields.io/github/v/release/Latias94/merman.svg)](https://github.com/Latias94/merman/releases) [![Android API 23+](https://img.shields.io/badge/Android-API%2023%2B-59636e.svg)](https://developer.android.com/) [![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-59636e.svg)](https://github.com/Latias94/merman/blob/main/LICENSE-MIT)

Parse, analyze, lay out, and render Mermaid diagrams in Android apps without a WebView or a JavaScript runtime. The Kotlin API uses a direct JNI transport over Merman's shared binding engine.

The installation examples use `0.12.5` ([Mermaid `12.4.1` baseline](../../docs/release/PACKAGE_SURFACES.md#release-versions)),
which uses Android JNI transport API `2` (independent of the C ABI), Theme v2, and Options JSON
schema `4`. Published `0.11.0` AARs also use JNI API `2` with Options JSON schema `3`.
See the [0.11.0 to 0.12.0 upgrade guide](../../docs/release/V0110_TO_V0120_UPGRADE_GUIDE.md) for migration details.

> Use Kotlin classes and `libmerman_android_jni.so` from the same AAR. The download below provides
> `io.merman:merman-android:0.12.5` through an extracted local Maven repository.

## Requirements

- Android API 23 or newer
- Java 17 toolchain
- `arm64-v8a` or `x86_64`

At load time, the wrapper validates the runtime catalog schema, transport API, native package metadata, Options JSON schema, both binding payload schemas, capability implications, callable operation/output/metadata relations, output policies, resource profiles, and the text-measurement protocol rather than relying on C ABI symbols or per-method JNI name lookup. The default Android AAR carries SVG with math, Cytoscape and ELK layout, ASCII, analysis, validation, and document analysis. Every known ID in that generated artifact contract must be present in stable sorted order. Unknown future IDs and fields remain additive and are preserved. The optional option-group and constructor-service sections may be omitted only for legacy schema-1 producers; when present, their known IDs and contracts must match the generated Android contract. Exact package-version equality is not checked, so always ship the Kotlin classes and native library from the same AAR.

## Resolve The Local Maven Package

<a id="resolve-a-candidate-maven-publication"></a>

Download [the Maven repository ZIP](https://github.com/Latias94/merman/releases/download/v0.12.5/merman-android-0.12.5-maven.zip)
and [its SHA-256 sidecar](https://github.com/Latias94/merman/releases/download/v0.12.5/merman-android-0.12.5-maven.zip.sha256),
verify the checksum and extract the ZIP into a local directory.
The ZIP is a complete Maven repository for exactly this version:
AAR, POM, Gradle module metadata, sources,
API documentation, available detached signatures, and checksum sidecars. Other staged versions
are excluded, and repository metadata lists only the selected version. The POM and Gradle
metadata retain transitive dependencies, so a Maven dependency also resolves the Kotlin runtime.

Add the extracted repository in the application's `settings.gradle.kts`:

```kotlin
dependencyResolutionManagement {
    repositories {
        google()
        mavenCentral()
        exclusiveContent {
            forRepository {
                maven { url = uri(providers.gradleProperty("mermanRepository").get()) }
            }
            filter {
                includeModule(providers.gradleProperty("mermanGroup").get(), "merman-android")
            }
        }
    }
}
```

Declare the exact selected version in `app/build.gradle.kts`:

```kotlin
dependencies {
    val group = providers.gradleProperty("mermanGroup").get()
    val version = providers.gradleProperty("mermanVersion").get()
    implementation("$group:merman-android:$version")
}
```

Pass `-PmermanRepository=/absolute/path/to/extracted/repository`,
`-PmermanGroup=io.merman` and `-PmermanVersion=0.12.5` to Gradle. The repository path is
the extraction root containing `io/merman/merman-android/`.

ASCII schema `4` reports nullable `primaryOverflowed` and required `emittedOverflowed` in `MermanAsciiOutputPlan`. [ASCII report migration](../../docs/migrations/render-reuse-host-integration.md#ascii-output-schema-3-to-4)

## Render A Diagram

```kotlin
import io.merman.Merman

val source = "flowchart TD\nA[Hello] --> B[World]"
val svg = Merman.renderSvg(source)
check(svg.startsWith("<svg"))
```

Use the generic API when the host chooses an available operation dynamically:

```kotlin
val result = Merman.execute("ascii", source)
check(result.operationId == "ascii")
check(result.mediaType == "text/plain; charset=utf-8")
val text = result.data.toString(Charsets.UTF_8)
```

Use `MermanOperationControl` when a host must cancel stale work or apply a relative deadline:

```kotlin
MermanOperationControl(timeoutMs = 250).use { control ->
    val result = Merman.execute(
        operationId = "svg",
        source = source,
        control = control,
    )
}
```

The timeout installs a monotonic deadline relative to control construction. Retain the same
control on another thread and call `cancel()` while `execute` is running; cancellation is
cooperative, so an opaque callback may finish before the next native checkpoint. `isCancelled()`
reports an explicit cancellation request, while deadline expiry is reported by execution.
`close()` and `release()` are equivalent and idempotent. Releasing the Kotlin token does not stop
an operation that already cloned the control, but using the released object for a new operation is
a typed invalid-argument failure.

`Merman` is the discovery and one-shot facade. Convenience methods cover SVG, DrawList JSON (`drawListJson`), ASCII, PNG, JPEG, PDF, semantic JSON, layout JSON, analysis facts, SVG planning, validation, and document analysis. The default AAR supports SVG with math, DrawList v1 JSON (`draw-list`), ASCII, semantic/layout operations, analysis, validation, and document analysis. PNG, JPEG and PDF remain source-build opt-ins; the default AAR reports `MISSING_CAPABILITY` with the exact codec capability ID. The `constrained` resource profile continues to reject the native math backend even when the artifact includes math; use the default or `interactive` profile for formulas. `metadataJson(id)` is the generic metadata path for every ID advertised by `runtimeCatalogJson()`. Calls are blocking; invoke substantial work from a background dispatcher. Native failures throw `MermanException` with a structured Merman error payload. Use `kind` to distinguish `UNKNOWN_OPERATION`, `MISSING_CAPABILITY`, `BUSY`, and `REENTRANT_CALL`; `capabilityId` is non-null only for `MISSING_CAPABILITY` and is the stable descriptor ID.

Resource failures always expose lossless `exactResourceDetails`; its `actual` and `max` fields are
canonical unsigned decimal strings covering the complete native `u64` range. The existing
`resourceDetails` API remains a signed-`Long` compatibility projection and is `null` when either
count exceeds `Long.MAX_VALUE`. Existing consumers can keep using `resourceDetails`; consumers that
inspect arithmetic-overflow counts should migrate to `exactResourceDetails`.

Cooperative cancellation and deadline failures expose `cancellationDetails` with the stable
`reason` (`requested` or `deadline_exceeded`) and observed checkpoint `phase`. They publish no
partial `MermanOperationResult` and remain separate from `resourceDetails`.

Resource failures also expose the stable `cause` discriminator (`ceiling` or `arithmetic_overflow`).

When a custom artifact enables binary exports, `renderPng`, `renderJpeg`, and `renderPdf` return bytes while their corresponding `*Result` methods retain the complete envelope and typed effective output plan. Unknown future output-plan kinds are preserved as `MermanUnknownOutputPlan` together with their raw JSON.

## Options And Capabilities

`optionsJson` follows [Options JSON schema `4`](https://github.com/Latias94/merman/blob/main/docs/bindings/OPTIONS_JSON.md):

```kotlin
val svg = Merman.renderSvg(
    source,
    optionsJson = """{"svg":{"pipeline":"readable"}}""",
)
```

`MermanResourceOptionsBuilder` emits Options JSON schema `4`. Its profile is unset by default so reusable request overlays inherit their constructor ceiling; limits accept only `MermanResourceOverrideId`, while `MermanResourceLimitId` describes the full runtime catalog.

`MermanSvgOptions` puts the SVG producer and default layout into the same `optionsJson` argument.

```kotlin
import io.merman.Merman
import io.merman.MermanSvgOptions

val options = MermanSvgOptions.mixedFamily()
val svg = Merman.renderSvg("flowchart LR\nA --> B", optionsJson = options.toOptionsJson())
```

Use `mixedFamily()` for varied diagrams. It selects automatic SVG production and leaves
layout selection to each family. Both `mixedFamily` and `configured` accept `preferShoal`
and `compatibility` (for example, `"mermaid-12"`). Use `configured` with an explicit
`layoutBackend` only when the diagram family supports it.

The profile choices are `PARITY`, `COMPACT`, and `AUTO`. Omitting `svg.profile` keeps Mermaid
12.4.1 Parity on the standard AAR. `AUTO` selects Compact for plain diagrams and falls back to
Parity for explicit HTML labels, Sankey gradients, hand-drawn looks, or `"compatibility":"mermaid-12"`.
Pass `PARITY` explicitly when you need fixed Mermaid 12.4.1 markup across every diagram.

The default AAR is deterministic and does not bundle native clock, time-zone, or random adapters. A source build may enable the atomic `native-runtime` feature and then select `"runtime_policy":"native"`; requesting native policy from the default AAR fails with a typed unsupported-operation error. Runtime discovery reports concrete adapter IDs only when the loaded artifact contains them.

The `android-native` recipe includes Shoal, Dagre, ELK, and Cytoscape. Shoal is preferred for
supported diagram families; pass `layout.prefer_shoal: false` to opt out of this default.

Use `Merman.runtimeCatalogJson()` to inspect the loaded artifact's options and payload schemas, operations, capabilities, constructor services, and resource limits. Use `Merman.themeCatalogJson()` to discover native presets, their appearances, classic Mermaid theme IDs, and native capabilities by family. A custom Android build that changes the selected SKU must regenerate and package its matching Kotlin artifact contract with the native library.

`analyzeJson` and `analyzeDocumentJson` return diagnostics schema `1`. Document facts use schema `3` and contain generic parser/editor facts plus required per-diagram `appearance` evidence tagged `known` or `unknown`. Known declarations carry source provenance and byte spans, independently of render metadata. These payload schemas are independent of the Android transport version. Pass full Markdown/MDX-like content plus a URI to document analysis:

````kotlin
val factsJson = Merman.analyzeDocumentFactsJson(
    "```mermaid\n$source\n```",
    uri = "file:///workspace/README.md",
)
````

## Diagram Themes

Read the schema-2 catalog to populate a theme picker. Each preset entry has an `id`,
`category`, `appearances`, `default_appearance`, and six `swatches` from the default appearance.

```kotlin
import org.json.JSONObject

val catalog = JSONObject(Merman.themeCatalogJson())
println(catalog.getJSONArray("presets"))
val source = "flowchart LR\nA[Review] --> B[Publish]"
val themedSvg = Merman.renderSvg(
    source,
    optionsJson = """{"version":4,"theme":{"preset":"studio","appearance":"dark"}}""",
)
```

Pass `"theme":"studio"` to use the default appearance. A reusable engine inherits its theme when
the request omits `theme`. Pass `"theme":"none"` or `"theme":null` to clear it for one request.
To follow the app's appearance, choose a supported `light` or `dark` value in Kotlin.

Export a preset with `exportThemePreset(id)` and validate or expand documents with `resolveTheme(document, ...)`. Both `Merman` and `MermanEngine` expose typed helpers returning `MermanThemeDocument` and `MermanThemeResolution` (`Success` or `Diagnostic`). `MermanThemeDocument.fromJsonText(...)` retains the exact source text so document diagnostics preserve `line`, `column`, and `path` even for malformed JSON or duplicate keys.

```kotlin
val document = Merman.exportThemePreset("studio")
val validation = Merman.resolveTheme(document, appearance = MermanThemeAppearance.DARK)
if (validation is MermanThemeResolution.Diagnostic) {
    error(validation.message)
}
val selection = JSONObject().put("document", document.jsonObject).put("appearance", "dark")
val options = JSONObject().put("version", 4).put("theme", selection)
val result = Merman.execute("svg", source, options.toString())
println(result.metadata.jsonObject.getJSONObject("theme_outcome"))
```

Save the exported document to edit settings such as `appearances.dark.seed.accent`. You can also
start with a smaller document that extends a preset. The SVG viewer needs the named fonts.
See the [Theme v2 guide](../../docs/rendering/custom-diagram-themes.md) for customization and
the [family coverage guide](../../docs/rendering/diagram-theme-coverage.md) for native settings.

## Reusable Engines And Constructor Services

Use `MermanEngine` when calls share options. The engine is constructor-configured and explicitly
closeable; no reusable-engine compatibility class is packaged.

```kotlin
import io.merman.MermanEngine

MermanEngine(optionsJson = """{"svg":{"pipeline":"readable"}}""").use { engine ->
    val svg = engine.renderSvg(source)
}
```

`MermanEngine.execute` accepts the same controlled overload as the one-shot facade. The native
transport clones the control before engine admission and never holds the operation-control registry
lock while parsing, analyzing, laying out, rendering, or invoking a host callback.

Merman owns a deterministic, font-agnostic text measurer by default. Keep it for background jobs, tests, and content generation. Supply a `MermanEngineServices` value when Android layout must match the final `TextPaint`/`StaticLayout` font stack:

```kotlin
val services = MermanEngineServices(
    textMeasurer = MermanTextMeasurer { request ->
        // Return null when this host cannot answer the request faithfully.
        null
    },
)

MermanEngine(services = services).use { engine ->
    engine.renderSvg(source)
}
```

A callback-free engine permits concurrent calls. An engine with a callback rejects a competing call immediately with `BUSY`, and calls or close attempts from its measurement callback return `REENTRANT_CALL`. Construction never invokes the callback. `close()` is idempotent, including concurrent callers. A `BUSY` or `REENTRANT_CALL` close preserves the complete engine for retry after the active call returns.

## Immutable Iconify Pack Inputs

Snapshot IconifyJSON once, then reuse that immutable input across engine constructors:

```kotlin
val iconPackSet = MermanIconPackSet.fromPacks(
    listOf(
        MermanIconPack(
            json = iconifyJson,
            registrationName = "product",
        ),
    ),
)

val services = MermanEngineServices(iconPackSet = iconPackSet)
MermanEngine(services = services).use { first ->
    MermanEngine(services = services).use { second ->
        first.renderSvg("flowchart TD\nA@{ icon: \"product:rocket\" }")
        second.renderSvg("flowchart TD\nB@{ icon: \"product:rocket\" }")
    }
}
```

`MermanIconPackSet.fromPacks` snapshots complete Iconify collections or host-curated subsets and exposes no mutation or lifecycle API. Each `MermanEngine` constructor borrows fresh string arrays, validates and parses them transactionally within the fixed native constructor limits, and returns only after that engine owns the parsed registry. The same Kotlin snapshot can therefore construct multiple independent engines; no native registry handle is shared between them. Merman performs no filesystem, package, or network acquisition—the host must load and, when necessary, pre-trim packs.

Icon bodies are treated as untrusted input and are bounded, XML-validated, deterministically ID-scoped, and sanitized under the effective Mermaid configuration before embedding. This does not make parity/readable SVG safe for direct browser DOM insertion. Use `SafeInlineSvg`, an appropriate CSP, or a sandbox at that boundary, and remember that policy-allowed external references may still cause downstream loaders to perform I/O.

## Add The Repository Module

Building the current repository module requires Python 3, the Rust toolchain selected in `rust-toolchain.toml`, JDK 27, Android SDK 35, and the NDK revision pinned in `gradle/libs.versions.toml`. The output retains Java 17 bytecode compatibility. To reproduce a published AAR, use its matching source revision and that revision's build requirements. Build both native slices:

```sh
python3 platforms/android/build-android.py --targets aarch64-linux-android x86_64-linux-android
```

The default `android-native` recipe builds the internal `merman-android-jni` crate. It is reserved for this Kotlin AAR; Flutter Android packages build `merman-ffi` from a separate C ABI recipe.

Include the module from the host project's `settings.gradle.kts`:

```kotlin
include(":merman-android")
project(":merman-android").projectDir = file("path/to/merman/platforms/android")
```

Then add `implementation(project(":merman-android"))`.

## Verify Locally

```sh
python3 platforms/android/build-android.py --install-missing-ndk --assemble-aar
```

The helper uses the checked-in Gradle Wrapper, pinned JDK 27/NDK toolchain, and exact default native artifact profile. Before packaging, NDK `llvm-nm` verifies that the JNI library exports `JNI_OnLoad` and does not export `merman_get_native_api`. A connected-device JNI smoke is available through `--only-android-instrumentation-smoke`.

<a id="add-a-release-aar"></a>

## Legacy: Add A Release AAR

The stable `0.9.3` channel uses `merman-android-v0.9.3.aar` from the matching
[GitHub Release](https://github.com/Latias94/merman/releases/tag/v0.9.3). Place it in the
application's `app/libs/` directory and add it as a local dependency:

```kotlin
dependencies {
    implementation(files("libs/merman-android-v0.9.3.aar"))
}
```

The AAR contains the Kotlin API and `libmerman_android_jni.so` for both supported Android ABIs.
Do not package a second native library beside it. This legacy release uses Options JSON
schema `2` and omits math and binary codecs. Follow its
[tagged guide](https://github.com/Latias94/merman/blob/v0.9.3/platforms/android/README.md) for API
examples. The Theme v2 examples in this README require an AAR from the current source.

## Documentation And Releases

- [Android JNI transport guide](https://github.com/Latias94/merman/blob/main/docs/bindings/ANDROID_JNI.md)
- [Package changelog](CHANGELOG.md)
- [Diagram coverage](https://github.com/Latias94/merman/blob/main/docs/alignment/STATUS.md)
- [GitHub Releases](https://github.com/Latias94/merman/releases)

The Android release owner and qualification commands are documented in
[`RELEASING.md`](RELEASING.md). They prepare local and CI candidates without publishing by
default. Central upload remains a separate, authorized operator action.

## License And Notices

This package is available under MIT or Apache-2.0. See [`LICENSE`](LICENSE), [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md), and [`THIRD_PARTY_LICENSES/`](THIRD_PARTY_LICENSES/). The AAR also carries these files under `META-INF/`.
