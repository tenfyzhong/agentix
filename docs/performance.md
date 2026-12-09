# Runtime and native bridge performance

The bridge refactor includes reusable component benchmarks and behavioral regression tests. These numbers describe this local run, not a provider throughput limit or a guarantee of IM latency.

## Reproduce

From the repository root:

```sh
node plugins/agentix-bridge/benchmarks/runtime.mjs
cargo bench -p agentix-bridge --bench list_sessions
node plugins/agentix-bridge/benchmarks/claude-state.mjs
```

The Node benchmark accepts `BENCH_SAMPLES`, `BENCH_HISTORY_ITERATIONS`, and `BENCH_QUEUE_ITEMS`. Defaults are three samples, 200 history queries per sample, and 500 queue deliveries. The Rust benchmark runs five measured samples after one warmup and builds in release mode. Neither invokes a model or sends real IM messages. The Rust list path includes the local best-effort rmux/process inventory lookup.

## Recorded results

Measured on September 9, 2026, on macOS arm64 with Node 26.8.1; the Rust listing benchmark used the release profile. Before/after samples use matching fixture sizes and benchmark procedures. The listing samples record platform and profile, but not the compiler version. Raw samples and captured environment fields are in [benchmarks/](benchmarks/).

| Workload | Before, median | After, median | Change |
| --- | ---: | ---: | --- |
| Page of 20 turns from 40,000 native entries | 1.289 ms | 0.00569 ms | Reuse the stable branch index |
| Enqueue, claim and finish 500 deliveries | 354.43 ms | 7.42 ms | Append queue mutations instead of full receipt snapshots |
| Serialized queue records for those deliveries | 51,604,235 bytes | 182,170 bytes | About 99.65% fewer serialized bytes |
| Extension `stop` while a 100 ms model lookup is pending | 97.77 ms | 6.52 ms | Stop bypasses unrelated command serialization |
| List 32 native connections, each with a 10 ms response delay | 508.93 ms | 86.92 ms | Up to 16 concurrent metadata requests |

Sources: [runtime before](benchmarks/runtime-before.json), [runtime after](benchmarks/runtime-after.json), [list before](benchmarks/list-sessions-before.json), [list after](benchmarks/list-sessions-after.json).

History samples include the first index construction in the first sample, followed by repeated queries of an unchanged branch. Real activity invalidates the index and incurs reconstruction. Hosts without a stable leaf API still rebuild on reads. The result therefore describes repeated history browsing, not arbitrary writes or branch switches.

Queue timing includes cloning and JSON serialization through the benchmark persistence callback. The byte count covers queue records, not all native session entries, turn text, association metadata, filesystem writes, or `fsync`. Receipts still grow with the number of distinct requests so replay can retain deduplication; this change reduces repeated writes rather than imposing a receipt eviction policy.

Stop measurement uses a local socket fixture with a five-millisecond polling interval. It verifies the extension scheduling improvement; service handlers, IM APIs, host abort behavior, and providers can add latency. Other extension mutations remain serialized.

The Rust fixture returns the same small snapshot-shaped JSON payload in both runs. The new adapter reads its metadata subset. Consequently, this comparison primarily captures concurrency and includes inventory/process overhead, scheduler variation, and transport cost. Production extensions also avoid constructing or transferring history and queue data during registration/listing. A stalled host still consumes its RPC deadline; bounded concurrency prevents unbounded fanout but is not a promise that a large list always returns immediately.

## Correctness constraints

Optimization retains FIFO ownership, session isolation, stable turn association, and explicit recovery. Tests verify linear journal growth, legacy checkpoint replay, duplicate record replay, uncertain in-flight recovery, failed append atomicity, history index invalidation, stop/read progress during pending commands, concurrent list requests, and rejection of foreign metadata. The full workspace checks and optional real Pi/OMP loader tests passed after the changes; see [integration coverage](integration-coverage.md).

Further optimization should start with a representative workload and a failing behavioral regression test when semantics change. These measurements do not establish a global performance maximum. Native storage cost, large active turn persistence, inventory lookup, and upstream command serialization remain workload-dependent costs.


## Claude and shared transport review

The [Claude state benchmark](../plugins/agentix-bridge/benchmarks/claude-state.mjs) compares full-snapshot serialization with the incremental persistence callback using the same session operations. It defaults to 500 turns and three samples; `BENCH_CLAUDE_TURNS` and `BENCH_SAMPLES` override them. Each turn has a short prompt and a 1,020-character reply.

On the same September 9 macOS arm64 / Node 26.8.1 environment, median processing time was 435.52 ms with snapshots and 3.45 ms with the journal callback. Serialized state fell from 475,248,986 to 1,366,617 bytes (about 99.71% less). [Raw samples](benchmarks/claude-state.json) include both paths. This measures session bookkeeping and JSON serialization, excluding filesystem writes, fsync, native transcript parsing, MCP model context, rmux, and IM latency. The store tests separately verify filesystem replay, legacy checkpoints, partial-tail repair, receipt deduplication, and linear serialized growth.

Claude now watches its mailbox rather than reading identity and scanning the directory ten times per idle second; a one-second fallback scan remains. Processing removes events only after success. Default rmux mode no longer advertises unused Channel tools/instructions. Shared Node framing assembles completed frames once, avoiding repeated prefix copies for fragmented frames. Rust registration writes reserve a single identity without holding the global connection map, so a blocked acknowledgement cannot stall unrelated registrations or listing.

These changes remove measured or directly demonstrated costs, not every possible bottleneck. Claude history and receipt indexes, and its journal replay at startup, still grow with the session lifetime; no receipt eviction is performed because it would weaken duplicate suppression. Pi/OMP turn checkpoints can still contain substantial active output. Listing still performs best-effort rmux/process discovery, host RPCs have finite deadlines, and rmux delivery deliberately retains process/UI checks and settling delays. Those checks protect delivery to the original terminal; removing them to lower latency would change correctness. No global performance optimum or end-to-end IM latency guarantee is claimed.


## Engine dispatch isolation and bounds

The production runtime has a fixed-load regression in `engine_runtime_fixed_load_preserves_isolation_and_admission_bounds`. Run it with:

```sh
cargo test -p agentix --bin agentix engine_runtime_ --all-features -- --nocapture
```

On September 9, 2026, with Rust 1.95.0 on macOS arm64, 64 independent conversations completed their replies in 15.66 ms while 31 host prompt acknowledgments remained withheld. That historical fixture then held all 32 workers: the runtime admitted 224 additional pending requests and the upstream test channel held eight, after which the producer remained blocked. The [recorded run](benchmarks/engine-dispatch.json) predates deferred prompt acknowledgments.

The current fixture gates session-list requests until explicitly released: 31 blocked lists leave room for 64 independent replies, then a 32nd blocked list fills worker capacity. After waiting beyond the 100 ms prompt feedback deadline, exactly 224 further operations fit in the runtime and eight in the upstream channel. Slow prompt acknowledgments now move to background tracking after that deadline, so they cannot reliably hold worker slots for this capacity test. The strict 232-envelope backpressure assertion remains unchanged.

This is one regression run with in-memory SQLite and local agent/channel fixtures. It proves that unrelated work can finish before a slow host is released and that admission remains bounded; it is not a provider throughput benchmark or an IM latency guarantee. Separate tests verify same-conversation order, independent working-card refresh, dynamic binding transfers, early replacement events, and shutdown fencing. Both mocked IM end-to-end suites now run the production scheduler, including their native bridge paths.

## Dispatch telemetry and overload handling

The `agentix::telemetry` tracing target emits structured Engine and control queue statistics every 30 seconds at INFO: pending and active counts, cumulative admitted/rejected/started/retired counts, total and maximum waiting and execution-slot times, and the oldest pending request's age. Slot time runs until worker retirement; DEBUG completion events include the handler's own duration and queue wait. Counter memory is constant. Queue counters reset on service restart. Queue rejection counts describe global-capacity refusals; per-conversation overload refusals appear in the persistent `rejected_inputs` count.

The source maintenance worker also reports `uncertain_inputs` and `rejected_inputs` from runtime SQLite, so those counts survive restart. Codex and Pi/OMP/Claude/OpenCode bridge timeouts emit WARN events with the backend and method; count these events by backend to identify transport timeouts. No prompt body or session history is added to telemetry. Enable detailed events with `[logging].level = "info,agentix::telemetry=debug"`.

Idle queues and queues with all workers occupied skip binding/action snapshot creation. When work can start, routes are resolved afresh, preserving attachment and replacement fences. This removes unnecessary cloning without retaining potentially stale snapshots; no unmeasured CPU speedup is claimed.

Each IM conversation can have 16 unfinished inbound operations, including its active operation. Excess requests are atomically marked rejected and represented by a coalesced, durable Session busy notice. They are not sent to the agent or replayed automatically. Resend rejected requests after the conversation queue clears. Duplicate pending event IDs use no extra quota; retirement releases quota. The global 256-operation / 32-worker bound and shared IM rate limits still apply. A workload occupying all workers can still backpressure new conversations.

The production flood regression holds one prompt and submits 300 further inputs to that conversation. It verifies that an independent conversation completes, exactly 15 following requests remain accepted, rejected requests cannot replay, and another request succeeds after the quota drains. The production outbox regression holds one IM send while both an existing and a newly staged notification reach other conversations, then checks the held conversation's delivery order.

## Slack transport

See the [Slack architecture and performance review](slack-review.md) for bounded rendering measurements, retained payload limits, and channel/method pacing tests. The reusable benchmark is `cargo +1.95.0 bench -p agentix-slack --bench render`.

## Codex proxy transport and observation

The October 2026 [bounded streaming observer comparison](codex-streaming-observer.md) measures observer CPU/RSS and a registry-verified relay matrix against the previous implementation, including raw results and remaining observed regressions.

The local release benchmarks exercise the production proxy with reusable socket fixtures, without starting a model or touching the running shared app-server:

```sh
PROXY_BENCH_ROUNDS=3 cargo test --release -p agentix-codex --test proxy_performance -- --ignored --nocapture --test-threads=1
cargo test --release -p agentix-codex --test proxy_stdio_performance -- --ignored --nocapture --test-threads=1
cargo test --release -p agentix-codex --test proxy_registry benchmark_stream_notification_observation -- --ignored --nocapture
```

The transport matrix compares direct and proxied traffic across Unix→Unix, WS→Unix, WS→WS, and Unix→WS, using 300 small RPCs per client, 1/16 concurrent clients, and streams with 1 KiB, 16 KiB, and 1 MiB text fields. Every received payload is checked. For mixed transports, the direct baseline uses the upstream transport. Streaming samples send at least 8 MiB per client (32 MiB for 1 MiB messages). RPC p50/p99 measure round trips; stream p50/p99 measure receive interarrival, not end-to-end delivery latency. A separate paced test waits 10 ms between 100 RPCs and excludes that wait from timing.

Stdio compares direct JSONL over a local Unix socket pair with the production JSONL→Unix WebSocket adapter over the same frontend fixture. It does not measure terminal rendering or redirected disk I/O. Completion acknowledgments keep streaming fixtures alive until the receiver has consumed all data. Samples include framing, copying, observation, scheduling, and payload checks, but exclude model inference, IM delivery, remote network latency, and service startup. Matrix samples alternate direct/proxy order; stdio samples use direct then proxy. Benchmarks run sequentially to avoid competing benchmark loads; these are local measurements, not capacity guarantees.

The review removed an expired accept timer that added roughly 1 ms to each connection, added an early rejection path for method-first server notifications, grew full transfer buffers from 16 KiB to at most 128 KiB per direction, and avoided stdio output reserialization for already single-line JSON. Buffers grow only after a full read and do not wait to fill. Stdio still validates complete JSON and compacts multiline messages. Connection ownership changes still require complete validated responses; escaped method keys and reordered fields have regression coverage.

The opt-in timing regressions check average acceptance below 750 µs, median large WS transfer overhead below 2.5× direct, and notification observation below one third of full-value parsing. These thresholds reproduced the original costs on this machine, but can be noisy on other or heavily loaded hosts, so they are excluded from normal CI. Behavioral tests run normally.

Measured on September 11, 2026, macOS arm64 with Rust 1.95.0 in release mode. The following transport medians use three samples; acceptance aggregates the matching transport's sample averages. [Before raw samples](benchmarks/codex-proxy-before.json) and [after raw samples](benchmarks/codex-proxy-after.json) retain direct baselines, all loads, and repeated paced runs.

| Measurement | Proxy before | Proxy after |
| --- | ---: | ---: |
| Unix→Unix connection establishment | 1,235 µs | 73 µs |
| WS→WS connection establishment | 1,268 µs | 133 µs |
| WS→WS, 32 × 1 MiB text stream | 14.91 ms | 5.80 ms |
| Unix→WS, 32 × 1 MiB text stream | 26.25 ms | 20.53 ms |
| Stdio, 32 × 1 MiB text stream | 63.54 ms | 57.00 ms |
| Observe 20,000 × 16 KiB notifications (single release diagnostic) | 27.49 ms | 1.63 ms |

The same final run took 1.85 ms direct / 3.54 ms proxied for 300 small Unix RPCs, and 4.62 ms / 10.14 ms for WS RPCs: average added cost about 6 µs and 18 µs respectively. The mixed WS→Unix comparison added about 49 µs per RPC relative to Unix direct. These are warm, continuously active round trips. Paced runs showed median proxied round trips of 172–220 µs on Unix and 296–520 µs on WS; tails varied substantially (including a 14.9 ms direct-WS outlier and a 5.6 ms proxied-WS outlier). The benchmark does not attribute such outliers to a specific scheduler or networking cause and does not establish a hard latency bound.

Saturation overhead remains workload-dependent. For example, Unix→WS delivered the large stream in 20.53 ms versus 3.53 ms for WS direct, which also changes the frontend transport; stdio must still validate JSON and translate framing. These differences should not be described as zero overhead or identical throughput. The demonstrated accept timer, observation scan, small-copy and repeated serialization costs have been addressed. No remaining repeatable artificial delay was identified in these fixtures. This review does not measure production CPU/RSS, WAN loss, TLS, a live model's token rate, or arbitrarily many clients; those require separate representative measurements.

For small continuously active RPCs, the same final samples give the following per-request averages (median total time divided by 300):

| Mode | Direct | Proxy | Added time | Increase |
| --- | ---: | ---: | ---: | ---: |
| Unix→Unix | 6.2 µs | 11.8 µs | 5.6 µs | 91% |
| WS→WS | 15.4 µs | 33.8 µs | 18.4 µs | 119% |
| Stdio→Unix WS | 6.0 µs | 22.4 µs | 16.3 µs | 271% |

Percentages use a microsecond-scale local baseline and do not represent model response slowdown. Streaming throughput has different ratios; use the workload-specific raw samples rather than applying this RPC percentage to token generation.

### Medium and large message streams

These are single-client, continuous stream measurements from the same three release samples, not sequential request–response RPC timings. Each cell is the median total elapsed time for the entire stream. The size labels describe the text field; JSON framing adds bytes. Medium streams contain 509 WebSocket messages (16,461 bytes each) or 510 stdio messages (16,442 bytes each), totaling approximately 8 MiB. Large streams contain 32 messages totaling approximately 32 MiB.

| Text field / total stream | Mode | Direct | Proxy | Elapsed-time change |
| --- | --- | ---: | ---: | ---: |
| 16 KiB / ~8 MiB | Unix→Unix | 4.59 ms | 7.46 ms | +62.5% |
| 16 KiB / ~8 MiB | WS→WS | 2.43 ms | 1.86 ms | -23.6% |
| 16 KiB / ~8 MiB | Stdio→Unix WS | 8.40 ms | 12.70 ms | +51.2% |
| 1 MiB / ~32 MiB | Unix→Unix | 49.56 ms | 48.81 ms | -1.5% |
| 1 MiB / ~32 MiB | WS→WS | 5.92 ms | 5.80 ms | -2.1% |
| 1 MiB / ~32 MiB | Stdio→Unix WS | 30.14 ms | 57.00 ms | +89.1% |

Elapsed-time change is (proxy / direct − 1) × 100%; a positive value means slower transfer. For large stdio messages, the extra elapsed time is about 26.86 ms (+89.1%), corresponding to a throughput reduction of 47.1%, not 89.1%. That path includes full JSON validation and JSONL/WebSocket conversion.

Some WS samples finish faster through the proxy. Buffering, scheduling and run-to-run variation may contribute, but this benchmark does not establish their individual causes or a general proxy speedup. The approximately 1.5–2.1% differences in the large Unix and WS samples should be treated as roughly comparable results, not a guaranteed improvement. Medium/large RPC round-trip latency requires a separate request–response workload and cannot be inferred by dividing these stream totals by message count.

Source: [all final direct/proxy samples](benchmarks/codex-proxy-after.json); environment, reproduction commands and exclusions are documented above.

### Native Codex CLI against a mock app-server

The [native CLI benchmark](../crates/agentix-codex/tests/native_cli_performance.rs) runs the installed Codex TUI in a Python-standard-library PTY, comparing these local Unix paths:

- Codex CLI → mock app-server
- Codex CLI → production Agentix proxy → the same mock implementation

Run it explicitly; it requires Python 3 and an installed Codex CLI, but no model access:

```sh
PROXY_NATIVE_BENCH_ROUNDS=10 cargo test --release -p agentix-codex --test native_cli_performance -- --ignored --nocapture --test-threads=1
```

Set `CODEX_BENCH_BINARY` to select a particular installed CLI binary. Each sample uses a temporary working directory and CODEX_HOME. One completed warmup turn prepares the session; the driver then pastes a fixed prompt, waits for input handling, and measures from writing Enter to receiving the first and final answer markers in PTY output. These are TUI-output observations, not display-pixel timestamps or per-frame proxy timestamps. A separate launch-to-ready value is retained. The mock supports the TUI bootstrap RPCs and valid thread IDs, emits item-start/delta/completion events, and never calls a model.

The immediate workload returns a short answer without intentional generation delay. The paced workload emits 32 newline-terminated 69-byte chunks with a 10 ms sleep before each chunk, between first and completion markers. Actual sleeps can exceed 10 ms. Both paths use identical fixture behavior, including a 1 ms polling interval for new turns. Every sample must observe the complete answer; a timeout fails the run. Direct/proxy order alternates by round.

Measured September 11, 2026, macOS arm64, Codex CLI 0.154.0, release proxy, ten samples per path/workload (40 samples total):

| Workload / observation | Direct median | Proxy median | Median difference |
| --- | ---: | ---: | ---: |
| Immediate / first output | 11.822 ms | 11.651 ms | −0.171 ms |
| Immediate / complete output | 12.106 ms | 12.037 ms | −0.069 ms |
| Paced / first output | 21.140 ms | 21.472 ms | +0.332 ms |
| Paced / complete output | 404.916 ms | 401.251 ms | −3.664 ms |

Immediate complete-output samples ranged from 10.781–24.386 ms direct and 10.321–14.400 ms proxied. Paced complete-output samples ranged from 387.508–425.030 ms direct and 394.197–419.565 ms proxied. The overlap and negative differences do not establish a proxy speedup or zero cost. This run found no consistent user-visible slowdown for these two local workloads; scheduling, mock timing, PTY handling and TUI rendering dominate the microsecond transport cost. Ten samples are insufficient for reliable p99 estimates or a sub-percent regression guarantee.

[Raw native CLI samples](benchmarks/codex-proxy-native-cli.json) preserve every measurement. Use the protocol benchmarks above to isolate transport costs and exercise WS/stdio, concurrency and larger payloads. This native CLI comparison covers Unix→Unix only; native `--remote` does not accept `stdio://`. It does not establish performance with a real model, tool execution, a remote network, terminal emulator painting, or another CLI version.

## Session notification routing follow-up

The lifecycle workload in `crates/agentix-codex/tests/lifecycle_performance.rs`
measures owned-session notifications and history RPC counts separately from raw
transport. Run timing cases serially to avoid competing microbenchmarks:

```sh
cargo test --release -p agentix-codex --test lifecycle_performance -- --include-ignored --nocapture --test-threads=1
```

In the September 15 follow-up on macOS arm64, 220 notifications over approximately
11.6 seconds caused 114 history requests with one attached session and 113 with
ten attached sessions when only one emitted content. Both idle 11-second windows
issued zero history requests. These counts verify targeted reads; they do not
measure IM delivery latency or imply request parity with a ten-second poller.

The initial release run exposed a routing scan regression when a 16KiB payload
preceded `threadId`: 10,000 observations took 8.99ms, versus 2.38ms with a 64-byte
payload. The scanner now uses the existing `memchr` dependency's vectorized byte
search in release builds. A serial follow-up measured 5.17ms and 2.91ms respectively
(about 0.52 microseconds per large notification versus 0.90 before). These are the
minimum of three local samples, not percentile latency estimates; the small-case
variation does not establish a general speedup for all notification sizes.

Debug builds retain the preoptimized standard-library character search, because
inlining the unoptimized byte scanner made the large case slower. The shared
escape handling and routing semantics are unchanged. Both build modes pass the
existing before/after-payload timing regressions without changing their thresholds.
Routing tests cover escaped Unicode payloads at 65 padding offsets and four ending
patterns, along with nested IDs, escaped keys, and malformed routing input.

The broader interaction review remains in progress. Pi/OMP component reruns gave
0.00573ms per stable history page, 8.37ms for 500 queue deliveries, and 5.94ms for
Stop during a pending 100ms command. Claude's journal callback processed 500 turns
in 6.51ms. These preserve the existing benchmark exclusions described above.
A new opt-in transcript benchmark measures a different cost:

```sh
AGENTIX_HISTORY_BENCH=1 node --test plugins/agentix-bridge/tests/claude-history.test.mjs
```

Reading the latest result by parsing the bounded transcript took a median 0.291ms
for 100 turns and 26.17ms for 10,000 turns (7.2MB), across seven reads per size.
This demonstrates history-dependent completion processing cost; it is a baseline
for further optimization. The completion-reader optimization below addresses repeat parsing.

### Optional input recovery and IM responsiveness

A controlled pending `read_turn_input` exposed another critical-path wait:
`render_turn` previously awaited the read before sending an already received
answer. The regression kept that read pending and observed that rendering still
had not returned after 100ms; the same scenario with existing input passed.

Input recovery now retains a pending read outside session dispatch. Up to eight
reads run concurrently; repeated renders reuse the same session/turn request.
Read completion wakes the runtime, which applies the result under its normal
conversation/session reservation. The input is merged into the original card,
including a completed card in cold storage. Newer native input takes precedence.
Exit cancels recovery and finalizes cards using known content only. Shutdown and
runtime cancellation also cancel owned readers, including when another caller
retains the Engine.

Validation uses deterministic local adapters rather than a live IM client:

- `cargo test -p agentix-core --all-features`: 288 tests passed, including input
  recovery, turn completion, session switching, exit, and existing rendering tests.
- `cargo test -p agentix --all-features --bin agentix engine_runtime`: nine tests
  passed, including output and Stop while input recovery remains blocked,
  subsequent input restoration, runtime cancellation, load isolation, reload,
  admission bounds, and shutdown.

The 100ms regression deadline detects a dependency on a blocked read. It is not
an end-to-end delivery latency measurement or a guarantee about channel APIs.


### Claude completion transcript cache

Claude completion hooks now use a session-owned latest-turn reader. It retains
one turn, UUID deduplication state, and a raw tail bounded at 16MiB. Each read
compares the old bytes before accepting an append, then parses only newly complete
JSONL records. This preserves in-place rewrite detection without trusting file
size or modification timestamps alone. A rewrite, truncation, identity change,
moving tail window, or projection failure invalidates the projection. Returned
snapshots cannot mutate the cache.

The reusable regression first observed 101 JSON parse attempts when rereading
100 unchanged records. It now observes zero; appending one record requires one
parse. Additional tests cover partial UTF-8, duplicate UUIDs, foreign/sidechain/meta
entries, file replacement and deletion, window movement, exception recovery, and
completion-hook reasoning and output. The Claude suite passed 69 tests with four
opt-in tests skipped; the enabled history benchmark passed all ten tests.

The September 15 macOS arm64 / Node 26.8.1 benchmark measures seven append/read
iterations on the same file for both readers:

| Initial history | Bytes | Full parse median | Cached append median |
| --- | ---: | ---: | ---: |
| 100 turns | 71,570 | 0.294ms | 0.055ms |
| 10,000 turns | 7,216,670 | 20.028ms | 2.046ms |

The large-history repeated read is approximately 9.8 times faster in this fixture.
The first cached read still builds the projection (21.831ms for 10,000 turns).
Reads still fetch and compare the bounded raw tail; this change reduces repeated
JSON parsing and projection, not bytes read. A window shift beyond 16MiB still
rebuilds the bounded projection. These are local transcript timings, excluding
model execution, hook scheduling and IM delivery.

### Codex observed snapshot comparison

Observed turns previously checked every current item with a linear search through
the old snapshot. Long turns therefore incurred quadratic comparison work even
when only the last output item changed. Snapshots with more than 16 old items now
use a borrowed hash index over every equality field. Smaller snapshots retain the
allocation-free scan. Output order and repeated new items are preserved; matching
by ID alone would incorrectly suppress changed content or duplicate-ID variants.

The September 15 macOS arm64 benchmark compares one changed item in snapshots of
128-byte output items. Each result is the median of three batches of ten calls to
`publish_turn_snapshot`, excluding history RPC and IM delivery:

| Items | Release before | Release after | Debug before | Debug after |
| --- | ---: | ---: | ---: | ---: |
| 128 | 58us | 41us | 155us | 270us |
| 4,096 | 28,022us | 797us | 67,808us | 7,485us |

The large Release fixture is approximately 35 times faster. The 32-fold item
increase no longer causes quadratic growth. Hashing has overhead, visible in the
smaller Debug fixture; its work also depends on total content bytes. The index
borrows content but allocates an entry per distinct old item. These measurements
do not establish end-to-end IM latency.

Reproduce the opt-in scaling check with:

```sh
cargo test -p agentix-codex --all-features --release --lib observed_snapshot_diff -- --include-ignored --nocapture
```

The ordinary regression covers full-field equality, absent versus empty values,
duplicate IDs, repeated new items, filtering native input, and output order on both
the small-snapshot and indexed paths.

## Taskix local command latency

The resident service keeps storage open and reports committed results before
publishing generated notes. The reusable Node service test can compare a plugin
request, a CLI request to the same server, and an explicit direct CLI read:

```sh
cargo build -p taskix
AGENTIX_TEST_TASKIX="$PWD/target/debug/taskix" TASKIX_BENCH_IPC=1 \
    node --test plugins/taskix-manager/tests/service-client.test.mjs
```

One macOS arm64 debug run measured 100 warm `job show` calls per path, after five
warmups, using isolated SQLite and no optional providers.

| Path | p95 | p99 |
| --- | ---: | ---: |
| Plugin IPC | 1.58 ms | 4.48 ms |
| CLI IPC | 18.12 ms | 50.45 ms |
| CLI direct database | 14.58 ms | 92.68 ms |

CLI rows include process launch. These samples do not estimate provider or
contention latency. The service logs command, Decision credential lookup, and
document publication durations separately at debug level.

## OpenCode working set and Taskix overhead

The opt-in reusable measurement exercises the production OpenCode bridge state
and Taskix server adapter with deterministic SDK responses and isolated temporary
state. It records CPU/time, post-GC RSS, peak parent RSS, retained cache counts,
SDK calls, filesystem writes and Taskix subprocess counts. It makes no provider
requests or live IM calls. The idle-session workload counts evicted wrappers
through native session reloads and checks that memory submissions wait until
session shutdown. Reproduce the current limits with:

```sh
AGENTIX_OPENCODE_PERFORMANCE=1 node --test plugins/agentix-bridge/tests/opencode-performance.test.mjs
OPENCODE_PERF_TASKIX=/absolute/path/to/taskix OPENCODE_PERF_TASKIX_ONLY=1 AGENTIX_OPENCODE_PERFORMANCE=1 node --test plugins/agentix-bridge/tests/opencode-performance.test.mjs
```

`OPENCODE_PERF_ROOT` selects the comparison checkout's `plugins` directory.
The historical OpenCode 1.19.3 paired measurement below predates the 2.x migration.
It is not a before/after comparison for OpenCode 2.0.32.

The optional actual-CLI scenario starts a temporary Taskix service with a fresh
HOME, config, document vault and SQLite database, with Jev and memory disabled.
The recorded binary was a debug
`taskix 0.0.0-dev+3add9529a43c.dirty`; its 40 native tool callbacks run without
Jobs or owned leases. Three alternating before/after samples on macOS arm64 with
Node 26.9.0 give these medians. [Raw samples](benchmarks/opencode-audit.json)
record each run. The baseline is a frozen copy of the prior uncommitted OpenCode
implementation, not `main` (which had no OpenCode backend). That frozen checkout
is not a published commit; the raw samples preserve its measurements, while the
commands above run the corrected current 2.x fixture and do not reproduce that
unpublished 1.x baseline. These historical callbacks are host hook notifications,
not forty requested Taskix tool executions. The paired snapshot also predates the
prompt-byte/media-retention repair:

| Workload | Before | After | Scope |
| --- | ---: | ---: | --- |
| Historical hook phase elapsed time | 767.33 ms | 204.06 ms | 40 host hook callbacks plus initialization/bootstrap; not actual requested tool commands |
| Cumulative Taskix child elapsed time | 756.68 ms | 196.41 ms | Time awaiting actual CLI subprocesses |
| Actual Taskix CLI calls | 47 | 8 | Per-tool heartbeats: 40 to 0; context calls: 1 to 2 |
| Parent Node CPU | 66.51 ms | 22.40 ms | Excludes Taskix child CPU |
| Parent peak RSS | 53.25 MiB | 52.09 MiB | CLI-only scenario, separate from cache stress |
| Queue stress processing time | 874 ms | 1,876 ms | 5,000 receipts and 10,000 state updates |
| Queue stress CPU | 752 ms | 1,689 ms | Includes filesystem/checkpoint/archive maintenance |
| Queue stress filesystem writes | 6.77 MB | 18.66 MB | After path creates seven checkpoints |
| Synthetic sequence peak RSS | 153.14 MiB | 114.83 MiB | Cumulative process peak across stress phases |

The historical hook path reduces heartbeat subprocess overhead; its measurements
do not establish the cost of executing forty Taskix commands. Checkpointing and
hash-addressed receipt archives add write cost and
make the synthetic queue phase slower. These results do not establish an overall
zero-regression claim or predict provider/IM latency. Warm filesystem state,
process startup and workload shape affect the samples; parent CPU/RSS do not
include child-process resource use.

Bridge metadata/alias caches target 4,096 entries with active identity pinning.
The part-text cache retains at most 8,192 entries / 8 MiB and evicts old entries
without active-text pinning. History reads have a twenty-page / 200-message page bound and a five-second total deadline.
Queue admission is 128 prompts / 8 MiB, with 256 KiB per prompt. Checkpoints
trigger after 4,096 delta records or 1 MiB of deltas, independently of checkpoint
size. Hot receipts retain 2,048 entries / 1 MiB except active pinned work; older
receipts remain in lazy hash-addressed disk archives to preserve exact retry
deduplication. Archive disk use still grows with distinct deliveries; there is
no receipt-eviction policy or lifetime session quota.

The Taskix stress fixture opens 100 native sessions and 2,000 tool callbacks.
Inactive wrappers are LRU-limited to 64 and retain no heartbeat timer. A separate
owned-lease fixture verifies 20 renewal ticks survive idle events and session
churn, retaining one renewal timer. Active owned work is not evicted merely to
meet the idle limit. These bounds constrain idle overhead, while the number and
size of simultaneously active sessions remain workload-dependent.

OpenCode 2.x uses bounded ID-only turn associations rather than the historical
prompt-fingerprint and user-part caches. Native plugin storage retains minimal
active Taskix context/ownership for compacted-history recovery.

### OpenCode 2.0.32 corrected current measurements

[Three corrected full and actual-CLI samples](benchmarks/opencode-2.0.32-review.json)
use Node 26.9.0 on macOS ARM64 with source hashes unchanged across all six runs.
The recorded fixture invoked the registered native Taskix tool forty times with
`args: ["context"]` and verified forty requested CLI calls. The current fixture sends one JSON-RPC request per native context call and reports its timing separately from setup and lifecycle CLI calls. The historical samples used isolated
Taskix state, with Jev and memory disabled. There is no paired 2.x baseline.

The [earlier 2.x dataset](benchmarks/opencode-2.0.32.json) is retained as historical
audit evidence: its forty old-hook callbacks were no-ops after the API migration.
Its eight CLI calls measured setup/lifecycle only. The former 169.93 ms figure
therefore does not measure forty actual tool executions and must not be compared
to the corrected tool phase as a performance regression or improvement.

| Workload | Median | Scope |
| --- | ---: | --- |
| 12,000 step/text events | 46.30 ms | Deterministic native event fixtures |
| 2,400-tool history | 5.58 ms | 13 SDK fixture reads |
| 5,000 receipts / 10,000 updates | 1,782.86 ms | Seven checkpoints |
| Queue logical filesystem writes | 18,656,608 bytes | Filesystem API bytes, not physical disk I/O |
| Queue restore | 46.63 ms | Archived oldest-delivery deduplication verified |
| Full synthetic workload peak RSS | 130.67 MiB | Parent Node process |
| Forty actual Taskix context tools | 1,297.24 ms | 88 CLI calls; zero per-tool heartbeats |
| Cumulative actual CLI elapsed time | 1,287.67 ms | Time awaiting child processes |
| CLI-only parent CPU / peak RSS | 68.16 ms / 55.02 MiB | Separate Node process |

The 88 CLI calls comprise two setup, six lifecycle, forty ownership-context
checks and forty explicitly requested context commands. This preserves current
ownership and requested behavior; it does not claim eight calls for forty actual
tools. The 2,000-tool synthetic session fixture invokes the registered tool and
verifies 4,000 mock tool-runner calls plus 200 lifecycle contexts (100.46 ms).
Its deterministic acknowledgment path uses one concurrent event job; separate
regressions exercise the production sixteen-global/four-per-session event pool.

The stress fixture retains no idle heartbeat timers, while a separate owned-lease
fixture renews twenty times with one timer. Active leases/work pin wrappers
against inactive-session LRU eviction. Bridge selected-session event count is
still uncapped during bounded SDK waits; unused tool payloads are excluded, but
cache limits do not establish a total memory ceiling. Receipt archives have no
lifetime disk quota and grow with distinct deliveries.

These samples measure the plugin Node parent and actual Taskix CLI elapsed time.
Node CPU/RSS excludes Taskix children. They do not profile native OpenCode TUI,
provider resources or external IM latency, and establish no zero-regression or
complete memory-bound claim.
