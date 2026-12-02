# CLI Resource Policy

Merman CLI resolves one resource policy before it acquires input, opens a network
connection, creates an output directory, or starts rendering. The selected
profile covers the complete workflow:

- Mermaid source, semantic-model, layout, and SVG budgets come from the
  canonical `merman` resource contract.
- CLI-owned budgets cover Markdown documents, auxiliary files, icon packs,
  staged output, scheduler admission, concurrency, redirects, and timeouts.
- A named `--resource-limit ID=VALUE` override changes one budget. It does not
  disable the other budgets selected by the profile.

These values are operational policy, not Mermaid syntax, compatibility, or ABI
limits. They may change between releases when measured evidence supports the
change.

## Profiles

| Profile | Intended use |
| --- | --- |
| `constrained` | Untrusted submissions and tightly budgeted services |
| `interactive` | Editor previews and other latency-sensitive local work |
| `trusted-native` | Default CLI use on trusted local files and batch jobs |
| `unbounded-for-trusted-input` | Explicitly trusted exceptional workloads |

The unbounded profile removes caller-policy ceilings where the underlying
capability is actually unbounded. It does not remove integer overflow checks,
renderer-owned icon-registry ceilings, backend hard capabilities, job and
redirect guards, or finite network timeouts.

## CLI-Owned Defaults

Byte values use binary units. The job default also depends on available CPU
parallelism.

| Limit ID | Constrained | Interactive | Trusted native | Trusted unbounded |
| --- | ---: | ---: | ---: | ---: |
| `max_markdown_document_bytes` | 4 MiB | 8 MiB | 64 MiB | Unlimited |
| `max_config_bytes` | 256 KiB | 512 KiB | 4 MiB | Unlimited |
| `max_css_bytes` | 512 KiB | 1 MiB | 8 MiB | Unlimited |
| `max_puppeteer_config_bytes` | 256 KiB | 512 KiB | 2 MiB | Unlimited |
| `max_local_icon_body_bytes` | 8 MiB | 16 MiB | 16 MiB | 16 MiB hard capability |
| `max_remote_icon_body_bytes` | 8 MiB | 16 MiB | 16 MiB | 16 MiB hard capability |
| `max_aggregate_icon_bytes` | 16 MiB | 32 MiB | 32 MiB | 32 MiB hard capability |
| `max_icon_packs` | 8 | 16 | 16 | 16 hard capability |
| `max_markdown_charts` | 256 | 1,024 | 8,192 | Unlimited |
| `max_staged_bytes` | 512 MiB | 1 GiB | 8 GiB | Unlimited |
| `max_scheduling_weight_bytes` | 576 MiB | 1 GiB | 2 GiB | Unlimited |
| `max_jobs` | 2 | 4 | 32 | 64 hard guard |
| default jobs | 1 | `min(CPU, 2)` | `min(max(CPU / 2, 1), 8)` | `min(max(CPU / 2, 1), 32)` |
| `max_redirects` | 3 | 5 | 10 | 20 hard guard |
| `connect_timeout_seconds` | 5 | 5 | 10 | 30 hard guard |
| `per_hop_timeout_seconds` | 15 | 30 | 60 | 300 hard guard |
| `workflow_timeout_seconds` | 30 | 60 | 300 | 900 hard guard |

`max_scheduling_weight_bytes` is a conservative scheduler admission weight. It
is not measured RSS and does not promise an operating-system memory ceiling.
Deployments that need a hard memory boundary must also use process or container
isolation.

## Layout Work And Backend Scheduling

`trusted-native` allows 15,000,000 deterministic layout work units for offline files and
batch jobs. `rustdoc build` and `rustdoc check` default to the same profile and accept
`--resource-profile` and repeatable `--resource-limit` overrides. `interactive` allows 14,100,000
and `constrained`
remains at 125,000; the general library and Web defaults remain interactive. These counts do not denote
milliseconds, resident bytes, source lines, or a guaranteed number of nodes. The native calibration
uses both light and dark themes, including nested Class namespaces under the Mermaid 12 ELK default. The
[2026-10-01 native calibration receipt](../performance/native_layout_work_calibration_2026-10-01.md)
records the 12,759,734-unit corpus maximum, margin rule, exact rejection boundaries, and output
controls. The separate [interactive calibration receipt](../performance/interactive_layout_work_calibration_2026-10-01.md)
records the same corpus under the 14,100,000-unit general library/Web default. These source-checkout
defaults are newer than the published alpha.7 release.

For PNG/JPEG/PDF, the scheduler reserves a shared semantic/SVG prefix plus the larger of the
layout and encoding phase weights. Layout artifacts are consumed before encoding starts, so their
transient weights are not added together. The encoding phase's actual-weight check still includes
the shared prefix. Raw-SVG imports use the same encoding and output accounting without a
Mermaid layout phase.

The layout coefficient remains 64 scheduling bytes per allowed work unit in the admission
envelope. The scheduler starts with a smaller source-sized parse reservation. It then adjusts
the reservation using parsed model complexity and, for encoded output, the prepared encoding
plan. Other workers can run concurrently in the space left after guaranteeing one worker its
full phase envelope. A worker waiting to grow keeps its existing charge. The worker with
guaranteed headroom can finish without waiting for another worker's phase to advance. Completed
artifacts may still occupy some capacity during writes, but those writes do not need to acquire
another permit.

For PNG, JPEG, and PDF, the CLI also uses `max_scheduling_weight_bytes` as a ceiling on the
length of a single encoded artifact, including standalone exports. The codecs check the length
after encoding into a `Vec<u8>`. The scheduler then charges the actual buffer capacity against
the shared pool until the bytes are written. If that capacity cannot fit alongside other live
work, the export fails without waiting or publishing the oversized buffer. Neither check caps
transient allocations inside a codec.

When `parallel-markdown` is enabled, `--jobs` caps the worker count for `batch` and both Rustdoc
commands. Chart tasks run on dedicated threads, so backend work stealing cannot start another
chart on a thread that already holds a permit. The shared admission budget can still reduce
effective concurrency. Neither the scheduling weights nor the deterministic layout work units
are measurements of resident memory.

`max_staged_bytes` is separate. It caps the total new bytes staged for a Markdown or Rustdoc
transaction, including the generated artifacts and its publication metadata. The same ceiling
independently caps the total prior bytes retained for rollback, including files removed as stale.
Merman checks those lengths before staging and checks for cancellation between backup chunks.
Rustdoc also applies that ceiling independently to the combined lengths of cached light and dark
SVGs before fragment assembly. Workers charge each SVG before retaining it in the cache and
stop taking new work after a cache-limit error. Already running renders may finish.

Once publishing starts, commit and recovery run to completion without cooperative cancellation.
New targets are installed without replacing a file that appeared concurrently. A conflict leaves
that file untouched and retains transaction evidence for recovery.

## ASCII Planning Work And Operation Deadlines

ASCII uses the separate `max_ascii_layout_work_units` budget. It counts deterministic units of
text traversal, geometry preparation, and route/label search, including charged bounds for batch
operations. One unit is not a CPU instruction, millisecond, terminal cell, token, or node. Long
conditions, reciprocal edges, and containers can require many attempts even in a small diagram.
The counter is an implementation policy and may change when an algorithm changes.

| Profile | ASCII work ceiling |
| --- | ---: |
| `constrained` | 1,000,000 |
| `interactive` | 2,000,000 |
| `trusted-native` (CLI default) | 8,000,000 |
| `unbounded-for-trusted-input` | No policy ceiling |

A work ceiling provides a deterministic stop for counted computation. A deadline instead limits
elapsed time at cooperative checkpoints, including the rest of the command operation. They are
independent controls; neither number measures the other. No operation deadline is set by default.
Private finite search allowances, overflow checks, and other hard guards still apply with an
unbounded profile. A work-limit error does not prove that an input has no valid terminal layout.

Increase only the ASCII work budget while keeping the profile's other ceilings:

```console
merman-cli render diagram.mmd --format unicode --resource-limit max_ascii_layout_work_units=64000000 --operation-timeout-ms 30000
```

For explicitly trusted local input, remove all policy budgets and set a separate deadline:

```console
merman-cli render diagram.mmd --format unicode --resource-profile unbounded-for-trusted-input --operation-timeout-ms 30000
```

The latter also removes policy ceilings for input size, grid/document size, output bytes, and
other resources; it is broader than disabling just the work counter. Numeric overrides accept
positive values; a zero override does not mean unlimited. A higher budget or longer deadline
does not guarantee successful routing.

## Evidence And Margins

The initial policy was reviewed on 2026-07-27 against the checked-in corpus:

| Workload | Recorded high-water mark | Smallest relevant ceiling | Margin |
| --- | ---: | ---: | ---: |
| Mermaid fixture source | 9,970 bytes | 1 MiB constrained source | 105x |
| Upstream SVG fixture | 370,289 bytes | 12 MiB constrained SVG | 34x |
| Repository Markdown document | 552,874 bytes | 4 MiB constrained Markdown | 7.5x |
| Mermaid fences in one checked-in Markdown document | 4 | 256 constrained charts | 64x |

The measurements are reproducible with:

```text
rg --files fixtures -g '*.mmd' -g '*.mermaid' -g '*.txt' -g '*.md' -g '*.html'
rg --files fixtures -g '*.svg'
rg --files -g '*.md'
```

For each set, measure file bytes and select the maximum without splitting paths
on whitespace. Fence counts must use the CLI's Markdown scanner rather than a
regular-expression approximation.

Icon acquisition is intentionally no looser than the renderer constructor it
feeds. A CLI profile or `--resource-limit` override may tighten local, remote,
aggregate, or pack-count admission, but it cannot request a value above the
renderer-owned 16 MiB per-pack, 32 MiB aggregate, and 16-pack capabilities.
After acquisition, the same bytes still pass the renderer's JSON, identifier,
geometry, alias, XML, retained-memory, and build-work ceilings. The CLI never
substitutes its acquisition ledger for renderer admission.

The icon ceilings were calibrated on 2026-08-04 against four complete Iconify
collections totaling 23,705,343 encoded bytes and 44,210 resolved entries, a
256-icon-per-pack curated subset, and synthetic exact-ceiling body/alias,
entry/edge, and XML rewrite fixtures. The complete corpus high-water marks were
8,396,150 bytes for one pack and 23,705,343 bytes aggregate, leaving about 2.0x
and 1.42x encoded-byte headroom respectively. Exact and plus-one tests remain
authoritative for admission behavior; the calibration receipt records latency,
allocation, retained memory, render amplification, toolchain, host, and input
hash provenance. See
[`ICON_REGISTRY_CALIBRATION_2026-08-04.md`](../performance/ICON_REGISTRY_CALIBRATION_2026-08-04.md).

The CSS, Puppeteer compatibility, staged-output, and scheduling ceilings remain
initial engineering ceilings. The repository does not yet contain a
representative production corpus for those workload classes, so they must not
be presented as statistically calibrated limits. A future reduction requires a
checked-in measurement receipt, a representative near-high-water test, and an
explicit review of the remaining margin.

## Network Boundary

Network icon acquisition remains disabled unless explicitly authorized.
Public authorization is separate from private-network authorization. Every URL
and redirect hop must:

1. reject credentials and non-HTTP(S) schemes;
2. resolve and classify every returned address;
3. reject the entire hop when any address is outside the authorized classes;
4. pin the approved addresses while preserving the original host for HTTP and
   TLS verification;
5. enforce connect, per-hop, workflow, body-size, and redirect limits; and
6. omit credentials, paths, queries, and fragments from diagnostics.

The production DNS implementation must have a real cancellable deadline. A
post-return elapsed-time check around a blocking system resolver is not a
timeout and is not sufficient for the constrained profiles.

## Changing A Limit

A policy change is complete only when it includes:

1. the workload and threat model affected by the change;
2. a reproducible high-water measurement and its provenance;
3. the selected margin and why it is appropriate;
4. exact-limit and limit-plus-one tests;
5. profile monotonicity and hard-guard tests; and
6. dependency-closure and artifact-size evidence when the implementation adds
   a runtime, resolver, codec, or other non-trivial dependency.
## Cancellation is separate from resource policy

The CLI's resource profile bounds deterministic work and output. A caller-owned operation control
may additionally cancel a request or provide a monotonic deadline; those outcomes are surfaced as
structured cancellation rather than being rewritten as a resource failure. Synchronous rendering
is cooperative, so a hard timeout for an opaque encoder requires worker/process isolation.
