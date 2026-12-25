# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_merman_cli_global_optspecs
    string join \n h/help V/version
end

function __fish_merman_cli_needs_command
    # Figure out if the current invocation already has a command.
    set -l cmd (commandline -opc)
    set -e cmd[1]
    argparse -s (__fish_merman_cli_global_optspecs) -- $cmd 2>/dev/null
    or return
    if set -q argv[1]
        # Also print the command, so this can be used to figure out what it is.
        echo $argv[1]
        return 1
    end
    return 0
end

function __fish_merman_cli_using_subcommand
    set -l cmd (__fish_merman_cli_needs_command)
    test -z "$cmd"
    and return 1
    contains -- $cmd[1] $argv
end

complete -c merman-cli -n "__fish_merman_cli_needs_command" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "lint-rules" -d 'List lint rule metadata'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "rustdoc" -d 'Build or check committed static Mermaid fragments for Rustdoc'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "theme" -d 'List, export, or check native theme documents'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "capabilities" -d 'Print the compiled capabilities from the canonical capability descriptor'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "detect" -d 'Detect the Mermaid diagram type'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "parse" -d 'Parse Mermaid source and print the semantic JSON model'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "render" -d 'Render one Mermaid diagram with Merman\'s native interface'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "batch" -d 'Render every Mermaid diagram in one Markdown document'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "lint" -d 'Analyze Mermaid source and print diagnostics JSON or text'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "fix" -d 'Apply non-conflicting diagnostics fixes to Mermaid or Markdown source'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "completion" -d 'Generate shell completion scripts'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "layout" -d 'Parse and layout Mermaid source, then print layout JSON'
complete -c merman-cli -n "__fish_merman_cli_needs_command" -f -a "mmdc" -d 'Render through the pinned mmdc-compatible interface'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint-rules" -l format -d 'Output format for rule metadata' -r -f -a "json\t''
text\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint-rules" -l pretty -d 'Pretty-print JSON output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint-rules" -l configurable -d 'Only list rules that public lint configuration can reference'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint-rules" -s h -l help -d 'Print help'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint-rules" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and not __fish_seen_subcommand_from build check" -s h -l help -d 'Print help'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and not __fish_seen_subcommand_from build check" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and not __fish_seen_subcommand_from build check" -f -a "build" -d 'Build the complete managed Rustdoc fragment bundle'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and not __fish_seen_subcommand_from build check" -f -a "check" -d 'Check the managed Rustdoc fragment bundle without writing'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from build" -s c -l config -d 'Rustdoc fragment configuration file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from build" -s j -l jobs -d 'Maximum number of Rustdoc diagram variants rendered concurrently' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from build" -l resource-profile -d 'Resource policy for input, semantic models, output, and CLI acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from build" -l resource-limit -d 'Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from build" -l operation-timeout-ms -d 'Cancel the complete command operation after this many milliseconds' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from build" -s q -l quiet -d 'Suppress non-error progress output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from build" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from build" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from check" -s c -l config -d 'Rustdoc fragment configuration file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from check" -s j -l jobs -d 'Maximum number of Rustdoc diagram variants rendered concurrently' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from check" -l resource-profile -d 'Resource policy for input, semantic models, output, and CLI acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from check" -l resource-limit -d 'Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from check" -l operation-timeout-ms -d 'Cancel the complete command operation after this many milliseconds' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from check" -s q -l quiet -d 'Suppress non-error progress output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from check" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand rustdoc; and __fish_seen_subcommand_from check" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and not __fish_seen_subcommand_from list export check" -s h -l help -d 'Print help'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and not __fish_seen_subcommand_from list export check" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and not __fish_seen_subcommand_from list export check" -f -a "list" -d 'List native presets and their default-appearance swatches'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and not __fish_seen_subcommand_from list export check" -f -a "export" -d 'Export an editable v2 document for a native preset'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and not __fish_seen_subcommand_from list export check" -f -a "check" -d 'Validate a v2 document and show its contrast results'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from list" -l json -d 'Print the shared theme catalog as JSON'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from list" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from export" -s o -l output -d 'Output file. Defaults to stdout' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from export" -l minimal -d 'Export a small template that extends the preset'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from export" -s h -l help -d 'Print help'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from export" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from check" -l appearance -d 'Check only this appearance. When omitted, check all available appearances, including those inherited via `extends`' -r -f -a "light\t''
dark\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from check" -l operation-timeout-ms -d 'Cancel the complete command operation after this many milliseconds' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from check" -l strict-contrast -d 'Exit with status 1 if any checked appearance misses a contrast target'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from check" -l json -d 'Print JSON with an aggregate `ok` and, when checking multiple appearances, per-appearance results in `appearances`'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from check" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand theme; and __fish_seen_subcommand_from check" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand capabilities" -l json -d 'Emit the machine-readable capability document'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand capabilities" -s h -l help -d 'Print help'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand capabilities" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand detect" -l resource-profile -d 'Resource policy used to bound source acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand detect" -l resource-limit -d 'Override source bytes as max_source_bytes=POSITIVE_U64' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand detect" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand detect" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -s t -l theme -d 'Mermaid theme override' -r -f -a "default\t''
base\t''
dark\t''
forest\t''
neutral\t''
neo\t''
neo-dark\t''
redux\t''
redux-dark\t''
redux-color\t''
redux-dark-color\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l compat -d 'Input compatibility policy (`mermaid-12` or `mermaid-13`)' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -s c -l config-file -d 'JSON Mermaid configuration file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l runtime -d 'Runtime source for clock, local timezone, and operation randomness' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l fixed-today -d 'Override the local "today" date for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l fixed-unix-millis -d 'Override the clock with exact Unix milliseconds within the JavaScript Date range.' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l fixed-local-offset-minutes -d 'Override the local timezone offset in minutes for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l resource-profile -d 'Resource policy for input, semantic models, output, and CLI acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l resource-limit -d 'Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l pretty -d 'Pretty-print JSON output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l meta -d 'Include parse metadata alongside the model'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l suppress-errors -d 'Emit an error diagram instead of failing on parse errors'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l system-clock -d 'Use the system clock while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l system-timezone -d 'Use the system local timezone while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l system-random -d 'Use system randomness while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -l system-timing -d 'Enable operation timing diagnostics through the compiled system timing adapter'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand parse" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s o -l output -d 'Output file. Use `-` for stdout' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l preview-frame-in -d 'Replay an optional Shoal preview layout frame from a JSON file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l preview-frame-out -d 'Write a captured Shoal preview layout frame to a new JSON file when available' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l input-kind -d 'Interpret the input as Mermaid source or an existing SVG document for PNG, JPEG, or PDF output' -r -f -a "mermaid\t''
svg\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s f -l format -d 'Output format. Defaults to the first compiled output format' -r -f -a "svg\t''
ascii\t''
unicode\t''
png\t''
jpg\t''
pdf\t''
draw-list-json\t'Export native drawing commands as JSON. Requires a Compact-compatible scene'
draw-list-bin\t'Export native drawing commands as DrawListBin v1 (MDLB) bytes. Requires a Compact-compatible scene'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l layout -d 'Set an explicit site layout for every diagram, including every chart in batch. Unsupported families fail under Mermaid 13. tidy-tree is Mindmap-only' -r -f -a "dagre\t''
elk\t''
shoal\t''
cose-bilkent\t''
tidy-tree\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l compat -d 'Input compatibility policy. Mermaid 12 selects Parity SVG and defaults to no Shoal preference' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l svg-pipeline -d 'Select SVG processing for the consumer. The parity pipeline (default) preserves browser markup. Use --svg-profile to choose the producer' -r -f -a "parity\t'Default for browsers and Webviews; preserves Mermaid HTML labels and styles'
static\t'Generates SVG for fixed markup, emitting only the container palette slots it uses'
readable\t'Advanced text fallback for consumers that ignore HTML labels; browsers may show duplicates'
resvg-safe\t'Converts HTML labels and cleans SVG for resvg/usvg consumers'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l svg-profile -d 'Choose the producer. Auto (default) tries Compact with compatible defaults, then Parity. Explicit Compact requires compatible input such as classic SVG labels' -r -f -a "parity\t''
compact\t''
auto\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l native-math-fallback -d 'Use strict (default) to reject unavailable math, source-text to show its source, or drop to omit it' -r -f -a "strict\t''
source-text\t''
drop\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s C -l css-file -d 'CSS file injected into SVG output before export' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s s -l scale -d 'Raster output scale factor. Defaults to 1' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l raster-fit-width -d 'Downscale to at most this CSS-pixel width before applying --scale' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l raster-fit-height -d 'Downscale to at most this CSS-pixel height before applying --scale' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l raster-max-width -d 'Maximum raster output width after scale and fit. Defaults to 4096' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l raster-max-height -d 'Maximum raster output height after scale and fit. Defaults to 4096' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l raster-max-pixels -d 'Maximum raster output pixels after scale and fit. Defaults to 4096*4096' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l jpeg-quality -d 'JPEG encoding quality (1-100). Defaults to 90' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l pdf-filter-scale -d 'Sampling scale for SVG filters that require localized PDF bitmaps. Defaults to 4' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l pdf-max-filter-image-pixels -l pdf-max-filter-pixels -d 'Maximum aggregate pixels retained as localized PDF filter images. Defaults to 33554432' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l embedded-image-max-bytes -d 'Maximum decoded data-URL bytes for one embedded image. Defaults to 16777216' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l embedded-image-max-total-bytes -d 'Maximum aggregate decoded data-URL bytes for embedded images. Defaults to 33554432' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l embedded-image-max-pixels -d 'Maximum intrinsic pixels for one embedded raster image. Defaults to 16777216' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l embedded-image-max-total-pixels -d 'Maximum aggregate intrinsic pixels for embedded raster images. Defaults to 33554432' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l icon-pack -d 'Iconify package name or local package path. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l icon-pack-source -d 'Iconify prefix and source as PREFIX#SOURCE. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s c -l config-file -d 'JSON Mermaid configuration file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l runtime -d 'Runtime source for clock, local timezone, and operation randomness' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l fixed-today -d 'Override the local "today" date for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l fixed-unix-millis -d 'Override the clock with exact Unix milliseconds within the JavaScript Date range.' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l fixed-local-offset-minutes -d 'Override the local timezone offset in minutes for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s t -l theme -d 'Merman preset ID, v2 JSON file (`-` for stdin), or Mermaid theme ID' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l appearance -d 'Appearance for a native preset or document. Defaults to the selected theme\'s default' -r -f -a "light\t''
dark\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l theme-precedence -d 'Decide whether the CLI selection or a source-authored Mermaid theme takes precedence' -r -f -a "host\t''
source\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s b -l background -d 'Paint the diagram canvas with a color or use `transparent`. Native SVG paints an opaque background as a rectangle behind the diagram' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l font-file -d 'Load a local font file and enable native Mermaid text measurement; repeatable, earlier sources take precedence' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l font-dir -d 'Load fonts from a bounded directory scan and enable native Mermaid text measurement; repeatable' -r -f -a "(__fish_complete_directories)"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l font-measurement -d 'SVG defaults to deterministic measurement. PNG/JPEG/PDF default to native measurement and fall back to deterministic measurement for unsupported CSS' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l font-system -d 'Control system font discovery. Native encoded output enables it by default. The values on, bounded, and platform enable system fallback for explicit fonts.' -r -f -a "off\t''
on\t'Enable the build\'s default system font provider'
bounded\t'Use Merman\'s bounded system font discovery'
platform\t'Query the platform\'s font catalog. Platform metadata access is outside Merman\'s scan limits'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l font-max-bytes -d 'Byte budget for the entire native font context, including explicit and selected system fonts (default 256 MiB, or 384 MiB on macOS with system fonts and a trusted input profile). Use bytes or a case-insensitive K/KB/KiB, M/MB/MiB, or G/GB/GiB suffix (powers of 1024), such as 256MiB' -r -f
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l font-max-measurements -d 'Maximum uncached native font shaping probes per diagram (default: 16384); independent of --resource-profile' -r -f
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l font-family -d 'Default Mermaid font family or CSS family list. Diagram configuration can override it' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l math-renderer -d 'Math renderer override. Unspecified uses the compiled default; `ratex` requires `math`' -r -f -a "none\t''
ratex\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s w -l width -d 'Available container width for size-sensitive layouts' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s H -l height -d 'Available container height for size-sensitive layouts' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s I -l svg-id -d 'Root SVG id and internal marker prefix' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l hand-drawn-seed -d 'Stabilize rough/hand-drawn rendering where supported' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-charset -d 'Override the text renderer character set' -r -f -a "ascii\t''
unicode\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-width-profile -d 'Display-width convention used for terminal text measurement' -r -f -a "unicode\t''
cjk\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-node-padding -d 'Padding inside Flowchart, Swimlane, and State node frames on both axes (zero is allowed)' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-node-padding-x -d 'Horizontal node padding in columns; overrides --ascii-node-padding for this axis' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-node-padding-y -d 'Vertical node padding in rows; overrides --ascii-node-padding for this axis' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-graph-padding-x -d 'Preferred graph column gap; required label, route, and group clearance can increase it' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-graph-padding-y -d 'Preferred graph row gap; required label, route, and group clearance can increase it' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-flowchart-node-label-wrap-width -d 'Flowchart node-label wrap width in terminal display cells' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-direction -d 'Override the default graph direction when Mermaid input omits one' -r -f -a "left-right\t''
top-down\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-color -d 'Color mode for terminal text output' -r -f -a "plain\t''
auto\t''
ansi16\t''
ansi256\t''
truecolor\t''
html\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l xychart-vertical-plot-height -d 'XYChart vertical plot height for text output' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l xychart-category-band-width -d 'XYChart category band width for text output' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l xychart-horizontal-plot-width -d 'XYChart horizontal plot width for text output' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-max-grid-cells -d 'Maximum graph grid cells for text route planning' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-max-width -d 'Maximum terminal display-cell width for ASCII/Unicode output' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-overflow -d 'Width overflow behavior for ASCII/Unicode output' -r -f -a "allow\t''
fallback\t''
error\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-layout-profile -d 'Select canonical, compact, or automatic ASCII layout (auto requires --ascii-max-width)' -r -f -a "canonical\t''
compact\t''
auto\t'Try Compact once if Canonical exceeds the explicit width; then apply --ascii-overflow'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-graph-presentation -d 'Permit a complete Plain graph document when bounded routing cannot draw the graph' -r -f -a "strict\t''
adaptive\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-graph-routing-space -d 'Use fixed node sizes and rank gaps for a flat Flowchart with strict presentation' -r -f -a "expand\t''
fixed\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l resource-profile -d 'Resource policy for input, semantic models, output, and CLI acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l resource-limit -d 'Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l operation-timeout-ms -d 'Cancel the complete command operation after this many milliseconds' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l fit-width -d 'Fit Shoal or Kanban placement toward --width in CSS pixels when supported (experimental)'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l draw-list-expand-markers -d 'Bake endpoint markers and edge overlays into DrawList paths'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l prefer-shoal -d 'Prefer Shoal where supported, including with --compat mermaid12. Explicit layouts win'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l no-prefer-shoal -d 'Use family defaults unless --layout or the diagram selects a layout'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l explain-layout -d 'Explain the layout backend, its source and SVG profile on stderr for each diagram'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l svg-outlines -d 'Convert SVG text to vector paths for font-independent display in <img>, Confluence, and wikis'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l fast -d 'Compatibility shorthand for the default Auto preference. Explicit --svg-profile takes precedence'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s q -l quiet -d 'Suppress non-error log output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l raster-unbounded -d 'Disable raster size limits. Use only for trusted oversized exports'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l pdf-filter-images-unbounded -l pdf-filter-unbounded -d 'Disable the retained PDF filter-image pixel budget for trusted inputs'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l embedded-images-unbounded -d 'Disable embedded raster image decode budgets for trusted inputs'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l allow-network -d 'Allow icon pack loading from public HTTP(S) destinations'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l allow-private-network -d 'Allow explicitly configured icon URLs to resolve to private or loopback addresses'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l suppress-errors -d 'Emit an error diagram instead of failing on parse errors'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l system-clock -d 'Use the system clock while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l system-timezone -d 'Use the system local timezone while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l system-random -d 'Use system randomness while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l system-timing -d 'Enable operation timing diagnostics through the compiled system timing adapter'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l sequence-mirror-actors -d 'Mirror sequence participants below lifelines for ASCII/Unicode output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-trim-trailing-spaces -d 'Remove renderer-owned trailing spaces from emitted text rows'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -l ascii-report -d 'Emit the canonical ASCII report JSON instead of text bytes'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand render" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l stdin-file-name -d 'Logical source file name for Markdown read from stdin' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s o -l output-dir -d 'Tool-owned directory for the rewritten document and generated artifacts' -r -f -a "(__fish_complete_directories)"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s j -l jobs -d 'Maximum number of Markdown charts rendered concurrently' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s f -l format -d 'Output format. Defaults to SVG' -r -f -a "svg\t''
png\t''
jpg\t''
pdf\t''
draw-list-json\t''
draw-list-bin\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l layout -d 'Set an explicit site layout for every diagram, including every chart in batch. Unsupported families fail under Mermaid 13. tidy-tree is Mindmap-only' -r -f -a "dagre\t''
elk\t''
shoal\t''
cose-bilkent\t''
tidy-tree\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l compat -d 'Input compatibility policy. Mermaid 12 selects Parity SVG and defaults to no Shoal preference' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l svg-pipeline -d 'Select SVG processing for the consumer. The parity pipeline (default) preserves browser markup. Use --svg-profile to choose the producer' -r -f -a "parity\t'Default for browsers and Webviews; preserves Mermaid HTML labels and styles'
static\t'Generates SVG for fixed markup, emitting only the container palette slots it uses'
readable\t'Advanced text fallback for consumers that ignore HTML labels; browsers may show duplicates'
resvg-safe\t'Converts HTML labels and cleans SVG for resvg/usvg consumers'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l svg-profile -d 'Choose the producer. Auto (default) tries Compact with compatible defaults, then Parity. Explicit Compact requires compatible input such as classic SVG labels' -r -f -a "parity\t''
compact\t''
auto\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l native-math-fallback -d 'Use strict (default) to reject unavailable math, source-text to show its source, or drop to omit it' -r -f -a "strict\t''
source-text\t''
drop\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s C -l css-file -d 'CSS file injected into SVG output before export' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s s -l scale -d 'Raster output scale factor. Defaults to 1' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l raster-fit-width -d 'Downscale to at most this CSS-pixel width before applying --scale' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l raster-fit-height -d 'Downscale to at most this CSS-pixel height before applying --scale' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l raster-max-width -d 'Maximum raster output width after scale and fit. Defaults to 4096' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l raster-max-height -d 'Maximum raster output height after scale and fit. Defaults to 4096' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l raster-max-pixels -d 'Maximum raster output pixels after scale and fit. Defaults to 4096*4096' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l jpeg-quality -d 'JPEG encoding quality (1-100). Defaults to 90' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l pdf-filter-scale -d 'Sampling scale for SVG filters that require localized PDF bitmaps. Defaults to 4' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l pdf-max-filter-image-pixels -l pdf-max-filter-pixels -d 'Maximum aggregate pixels retained as localized PDF filter images. Defaults to 33554432' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l embedded-image-max-bytes -d 'Maximum decoded data-URL bytes for one embedded image. Defaults to 16777216' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l embedded-image-max-total-bytes -d 'Maximum aggregate decoded data-URL bytes for embedded images. Defaults to 33554432' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l embedded-image-max-pixels -d 'Maximum intrinsic pixels for one embedded raster image. Defaults to 16777216' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l embedded-image-max-total-pixels -d 'Maximum aggregate intrinsic pixels for embedded raster images. Defaults to 33554432' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l icon-pack -d 'Iconify package name or local package path. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l icon-pack-source -d 'Iconify prefix and source as PREFIX#SOURCE. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s c -l config-file -d 'JSON Mermaid configuration file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l runtime -d 'Runtime source for clock, local timezone, and operation randomness' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l fixed-today -d 'Override the local "today" date for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l fixed-unix-millis -d 'Override the clock with exact Unix milliseconds within the JavaScript Date range.' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l fixed-local-offset-minutes -d 'Override the local timezone offset in minutes for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s t -l theme -d 'Merman preset ID, v2 JSON file (`-` for stdin), or Mermaid theme ID' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l appearance -d 'Appearance for a native preset or document. Defaults to the selected theme\'s default' -r -f -a "light\t''
dark\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l theme-precedence -d 'Decide whether the CLI selection or a source-authored Mermaid theme takes precedence' -r -f -a "host\t''
source\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s b -l background -d 'Paint the diagram canvas with a color or use `transparent`. Native SVG paints an opaque background as a rectangle behind the diagram' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l font-file -d 'Load a local font file and enable native Mermaid text measurement; repeatable, earlier sources take precedence' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l font-dir -d 'Load fonts from a bounded directory scan and enable native Mermaid text measurement; repeatable' -r -f -a "(__fish_complete_directories)"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l font-measurement -d 'SVG defaults to deterministic measurement. PNG/JPEG/PDF default to native measurement and fall back to deterministic measurement for unsupported CSS' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l font-system -d 'Control system font discovery. Native encoded output enables it by default. The values on, bounded, and platform enable system fallback for explicit fonts.' -r -f -a "off\t''
on\t'Enable the build\'s default system font provider'
bounded\t'Use Merman\'s bounded system font discovery'
platform\t'Query the platform\'s font catalog. Platform metadata access is outside Merman\'s scan limits'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l font-max-bytes -d 'Byte budget for the entire native font context, including explicit and selected system fonts (default 256 MiB, or 384 MiB on macOS with system fonts and a trusted input profile). Use bytes or a case-insensitive K/KB/KiB, M/MB/MiB, or G/GB/GiB suffix (powers of 1024), such as 256MiB' -r -f
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l font-max-measurements -d 'Maximum uncached native font shaping probes per diagram (default: 16384); independent of --resource-profile' -r -f
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l font-family -d 'Default Mermaid font family or CSS family list. Diagram configuration can override it' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l math-renderer -d 'Math renderer override. Unspecified uses the compiled default; `ratex` requires `math`' -r -f -a "none\t''
ratex\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s w -l width -d 'Available container width for size-sensitive layouts' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s H -l height -d 'Available container height for size-sensitive layouts' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s I -l svg-id -d 'Root SVG id and internal marker prefix' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l hand-drawn-seed -d 'Stabilize rough/hand-drawn rendering where supported' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l resource-profile -d 'Resource policy for input, semantic models, output, and CLI acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l resource-limit -d 'Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l operation-timeout-ms -d 'Cancel the complete command operation after this many milliseconds' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l draw-list-expand-markers -d 'Bake endpoint markers and edge overlays into DrawList paths'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l prefer-shoal -d 'Prefer Shoal where supported, including with --compat mermaid12. Explicit layouts win'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l no-prefer-shoal -d 'Use family defaults unless --layout or the diagram selects a layout'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l explain-layout -d 'Explain the layout backend, its source and SVG profile on stderr for each diagram'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l svg-outlines -d 'Convert SVG text to vector paths for font-independent display in <img>, Confluence, and wikis'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l fast -d 'Compatibility shorthand for the default Auto preference. Explicit --svg-profile takes precedence'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s q -l quiet -d 'Suppress non-error log output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l raster-unbounded -d 'Disable raster size limits. Use only for trusted oversized exports'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l pdf-filter-images-unbounded -l pdf-filter-unbounded -d 'Disable the retained PDF filter-image pixel budget for trusted inputs'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l embedded-images-unbounded -d 'Disable embedded raster image decode budgets for trusted inputs'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l allow-network -d 'Allow icon pack loading from public HTTP(S) destinations'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l allow-private-network -d 'Allow explicitly configured icon URLs to resolve to private or loopback addresses'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l suppress-errors -d 'Emit an error diagram instead of failing on parse errors'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l system-clock -d 'Use the system clock while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l system-timezone -d 'Use the system local timezone while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l system-random -d 'Use system randomness while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -l system-timing -d 'Enable operation timing diagnostics through the compiled system timing adapter'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand batch" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l stdin-file-name -d 'Optional file name to use when linting stdin' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l format -d 'Output format for diagnostics' -r -f -a "json\t''
text\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -s c -l config-file -d 'JSON Mermaid configuration file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l compat -d 'Input compatibility policy (`mermaid-12` or `mermaid-13`)' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l runtime -d 'Runtime source for clock, local timezone, and operation randomness' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l fixed-today -d 'Override the local "today" date for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l fixed-unix-millis -d 'Override the clock with exact Unix milliseconds within the JavaScript Date range.' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l fixed-local-offset-minutes -d 'Override the local timezone offset in minutes for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l lint-profile -d 'Built-in lint rule profile: core, recommended, or strict' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l enable-rule -d 'Enable a configurable lint rule by stable rule id. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l disable-rule -d 'Disable a configurable lint rule by stable rule id. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l rule-severity -d 'Override a configurable lint rule severity as RULE_ID=error|warning|info|hint. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l resource-profile -d 'Resource policy for input, semantic models, output, and CLI acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l resource-limit -d 'Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l pretty -d 'Pretty-print JSON output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l markdown -d 'Include Markdown fence diagnostics by scanning `.md`, `.markdown`, or `.mdx` input'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l system-clock -d 'Use the system clock while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l system-timezone -d 'Use the system local timezone while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l system-random -d 'Use system randomness while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -l system-timing -d 'Enable operation timing diagnostics through the compiled system timing adapter'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand lint" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l stdin-file-name -d 'Optional file name to use when fixing stdin' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -s o -l output -d 'Write the result to this file instead of stdout' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l rule -d 'Restrict fixes to this fixable lint rule id. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l fix -d 'Select an exact stable fix id. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -s c -l config-file -d 'JSON Mermaid configuration file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l compat -d 'Input compatibility policy (`mermaid-12` or `mermaid-13`)' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l runtime -d 'Runtime source for clock, local timezone, and operation randomness' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l fixed-today -d 'Override the local "today" date for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l fixed-unix-millis -d 'Override the clock with exact Unix milliseconds within the JavaScript Date range.' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l fixed-local-offset-minutes -d 'Override the local timezone offset in minutes for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l lint-profile -d 'Built-in lint rule profile: core, recommended, or strict' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l enable-rule -d 'Enable a configurable lint rule by stable rule id. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l disable-rule -d 'Disable a configurable lint rule by stable rule id. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l rule-severity -d 'Override a configurable lint rule severity as RULE_ID=error|warning|info|hint. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l resource-profile -d 'Resource policy for input, semantic models, output, and CLI acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l resource-limit -d 'Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l check -d 'Exit 1 when the selected fixes would change the source'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l diff -d 'Print a unified diff and exit 1 when the source would change'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l write -d 'Write the result back to the input file'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -s q -l quiet -d 'Suppress non-error fix selection diagnostics'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l markdown -d 'Include Markdown fence diagnostics by scanning `.md`, `.markdown`, or `.mdx` input'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l system-clock -d 'Use the system clock while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l system-timezone -d 'Use the system local timezone while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l system-random -d 'Use system randomness while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -l system-timing -d 'Enable operation timing diagnostics through the compiled system timing adapter'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand fix" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand completion" -s h -l help -d 'Print help'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand completion" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -s t -l theme -d 'Mermaid theme override' -r -f -a "default\t''
base\t''
dark\t''
forest\t''
neutral\t''
neo\t''
neo-dark\t''
redux\t''
redux-dark\t''
redux-color\t''
redux-dark-color\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l compat -d 'Input compatibility policy (`mermaid-12` or `mermaid-13`)' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -s c -l config-file -d 'JSON Mermaid configuration file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l runtime -d 'Runtime source for clock, local timezone, and operation randomness' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l fixed-today -d 'Override the local "today" date for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l fixed-unix-millis -d 'Override the clock with exact Unix milliseconds within the JavaScript Date range.' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l fixed-local-offset-minutes -d 'Override the local timezone offset in minutes for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l math-renderer -d 'Math renderer override. Unspecified uses the compiled default; `ratex` requires `math`' -r -f -a "none\t''
ratex\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -s w -l width -d 'Available container width for size-sensitive layouts' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -s H -l height -d 'Available container height for size-sensitive layouts' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l resource-profile -d 'Resource policy for input, semantic models, output, and CLI acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l resource-limit -d 'Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l operation-timeout-ms -d 'Cancel the complete command operation after this many milliseconds' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l pretty -d 'Pretty-print JSON output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l snapshot -d 'Include compatibility semantics, metadata, and the full effective configuration'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l explain-layout -d 'Explain the layout backend and its source on stderr'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l suppress-errors -d 'Emit an error diagram instead of failing on parse errors'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l system-clock -d 'Use the system clock while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l system-timezone -d 'Use the system local timezone while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l system-random -d 'Use system randomness while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -l system-timing -d 'Enable operation timing diagnostics through the compiled system timing adapter'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand layout" -s V -l version -d 'Print version'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s i -l input -d 'Input Mermaid file. Use `-` for stdin' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s o -l output -d 'Output file. Use `-` for stdout' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s a -l artefacts -d 'Output artefacts directory for Markdown input' -r -f -a "(__fish_complete_directories)"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s j -l jobs -d 'Parallel jobs for Markdown input. Defaults and maxima come from the resource profile' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s e -l outputFormat -l format -d 'Output format. Defaults to the output extension, then SVG' -r -f -a "svg\t''
png\t''
pdf\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l svg-pipeline -d 'SVG consumer: parity (default), static for fixed markup, or resvg-safe for resvg/usvg' -r -f -a "parity\t'Default for browsers and Webviews; preserves Mermaid HTML labels and styles'
static\t'Generates SVG for fixed markup, emitting only the container palette slots it uses'
readable\t'Advanced text fallback for consumers that ignore HTML labels; browsers may show duplicates'
resvg-safe\t'Converts HTML labels and cleans SVG for resvg/usvg consumers'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l layout -d 'Set an explicit site layout for every diagram, including every chart in batch. Unsupported families fail under Mermaid 13. tidy-tree is Mindmap-only' -r -f -a "dagre\t''
elk\t''
shoal\t''
cose-bilkent\t''
tidy-tree\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l compat -d 'Input compatibility policy. Mermaid 12 selects Parity SVG and defaults to no Shoal preference' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l svg-profile -d 'Choose the producer. Auto (default) tries Compact with compatible defaults, then Parity. Explicit Compact requires compatible input such as classic SVG labels' -r -f -a "parity\t''
compact\t''
auto\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l native-math-fallback -d 'Use strict (default) to reject unavailable math, source-text to show its source, or drop to omit it' -r -f -a "strict\t''
source-text\t''
drop\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s b -l backgroundColor -d 'Background color for the selected rendered output. `mmdc` defaults to white' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s C -l cssFile -d 'CSS file injected into SVG output before export' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s p -l puppeteerConfigFile -d 'JSON Puppeteer configuration file. Accepted for mmdc compatibility' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s s -l scale -d 'Raster output scale factor. Defaults to 1' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l raster-fit-width -d 'Downscale to at most this CSS-pixel width before applying --scale' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l raster-fit-height -d 'Downscale to at most this CSS-pixel height before applying --scale' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l raster-max-width -d 'Maximum raster output width after scale and fit. Defaults to 4096' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l raster-max-height -d 'Maximum raster output height after scale and fit. Defaults to 4096' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l raster-max-pixels -d 'Maximum raster output pixels after scale and fit. Defaults to 4096*4096' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l pdf-filter-scale -d 'Sampling scale for SVG filters that require localized PDF bitmaps. Defaults to 4' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l pdf-max-filter-image-pixels -l pdf-max-filter-pixels -d 'Maximum aggregate pixels retained as localized PDF filter images. Defaults to 33554432' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l embedded-image-max-bytes -d 'Maximum decoded data-URL bytes for one embedded image. Defaults to 16777216' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l embedded-image-max-total-bytes -d 'Maximum aggregate decoded data-URL bytes for embedded images. Defaults to 33554432' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l embedded-image-max-pixels -d 'Maximum intrinsic pixels for one embedded raster image. Defaults to 16777216' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l embedded-image-max-total-pixels -d 'Maximum aggregate intrinsic pixels for embedded raster images. Defaults to 33554432' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l iconPacks -d 'Iconify package names' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l iconPacksNamesAndUrls -d 'Iconify prefix#url definitions' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s c -l configFile -d 'JSON Mermaid configuration file' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s t -l theme -d 'Official Mermaid CLI theme selector' -r -f -a "default\t''
forest\t''
dark\t''
neutral\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l runtime -d 'Runtime source for clock, local timezone, and operation randomness' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l fixed-today -d 'Override the local "today" date for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l fixed-unix-millis -d 'Override the clock with exact Unix milliseconds within the JavaScript Date range.' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l fixed-local-offset-minutes -d 'Override the local timezone offset in minutes for time-dependent diagrams' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l font-file -d 'Load a local font file and enable native Mermaid text measurement; repeatable, earlier sources take precedence' -r -F
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l font-dir -d 'Load fonts from a bounded directory scan and enable native Mermaid text measurement; repeatable' -r -f -a "(__fish_complete_directories)"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l font-measurement -d 'SVG defaults to deterministic measurement. PNG/JPEG/PDF default to native measurement and fall back to deterministic measurement for unsupported CSS' -r -f -a "deterministic\t''
native\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l font-system -d 'Control system font discovery. Native encoded output enables it by default. The values on, bounded, and platform enable system fallback for explicit fonts.' -r -f -a "off\t''
on\t'Enable the build\'s default system font provider'
bounded\t'Use Merman\'s bounded system font discovery'
platform\t'Query the platform\'s font catalog. Platform metadata access is outside Merman\'s scan limits'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l font-max-bytes -d 'Byte budget for the entire native font context, including explicit and selected system fonts (default 256 MiB, or 384 MiB on macOS with system fonts and a trusted input profile). Use bytes or a case-insensitive K/KB/KiB, M/MB/MiB, or G/GB/GiB suffix (powers of 1024), such as 256MiB' -r -f
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l font-max-measurements -d 'Maximum uncached native font shaping probes per diagram (default: 16384); independent of --resource-profile' -r -f
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l math-renderer -d 'Math renderer override. Unspecified uses the compiled default' -r -f -a "none\t''
ratex\t''"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s w -l width -d 'Width of the page' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s H -l height -d 'Height of the page' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s I -l svgId -d 'Root SVG id and internal marker prefix' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l hand-drawn-seed -d 'Stabilize rough/hand-drawn rendering where supported' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l resource-profile -d 'Resource policy for input, semantic models, output, and CLI acquisition' -r -f -a "interactive\t'General interactive applications and public binding surfaces'
constrained\t'Constrained rendering for untrusted or publicly submitted documents'
trusted-native\t'Local CLI and controlled native batch rendering'
unbounded-for-trusted-input\t'Explicitly disable policy budgets while retaining hard backend capabilities'"
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l resource-limit -d 'Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l operation-timeout-ms -d 'Cancel the complete command operation after this many milliseconds' -r
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l svg-outlines -d 'Convert SVG text to vector paths for font-independent display in <img>, Confluence, and wikis'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l prefer-shoal -d 'Prefer Shoal where supported, including with --compat mermaid12. Explicit layouts win'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l no-prefer-shoal -d 'Use family defaults unless --layout or the diagram selects a layout'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l explain-layout -d 'Explain the layout backend, its source and SVG profile on stderr for each diagram'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l fast -d 'Compatibility shorthand for the default Auto preference. Explicit --svg-profile takes precedence'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s f -l pdfFit -d 'Scale PDF to fit chart. Accepted for mmdc compatibility'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s q -l quiet -d 'Suppress non-error log output'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l raster-unbounded -d 'Disable raster size limits. Use only for trusted oversized exports'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l pdf-filter-images-unbounded -l pdf-filter-unbounded -d 'Disable the retained PDF filter-image pixel budget for trusted inputs'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l embedded-images-unbounded -d 'Disable embedded raster image decode budgets for trusted inputs'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l allow-network -d 'Allow icon pack loading from HTTP(S) URLs'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l allow-private-network -d 'Allow explicitly configured icon URLs to resolve to private or loopback addresses'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l system-clock -d 'Use the system clock while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l system-timezone -d 'Use the system local timezone while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l system-random -d 'Use system randomness while keeping other runtime sources deterministic'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -l system-timing -d 'Enable operation timing diagnostics through the compiled system timing adapter'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s h -l help -d 'Print help (see more with \'--help\')'
complete -c merman-cli -n "__fish_merman_cli_using_subcommand mmdc" -s V -l version -d 'Print version'
