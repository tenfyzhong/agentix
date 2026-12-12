# Application metrics

Agentix and Taskix expose opt-in OpenMetrics endpoints for an existing Grafana
Alloy installation to forward to Grafana Cloud Metrics. A local Prometheus server
is not needed in production. The applications never contact Grafana Cloud and do
not hold its credentials.

This integration exports application behavior and resources of the Agentix/Taskix
service process itself. It does not register host, other-process, child-agent,
runtime, exporter or collector metrics. The supplied Alloy
branch uses an exact metric-name allowlist **after scraping**, which also drops
Alloy-generated `up` and `scrape_*` samples. Keep the existing OTLP usage pipeline
unchanged. Other pre-existing Alloy pipelines are outside this branch's filter.

## Enable the endpoints

Add to the Agentix configuration (normally `~/.config/agentix/config.toml`):

```toml
[metrics]
enabled = true
listen = "127.0.0.1:9464"
```

Add to the Taskix configuration (normally `~/.config/taskix/config.toml`):

```toml
[metrics]
enabled = true
listen = "127.0.0.1:9465"
```

Metrics default to disabled. Only loopback IP addresses are accepted. Use the
existing native service restart procedure after changing these settings; reload
rejects metrics changes. `taskix serve` always serves task coordination. Metrics can be enabled
while Memory and Decisions are disabled. Ordinary Taskix CLI invocations do not open metrics ports. The background
Taskix service reads the shared persisted database to observe CLI and plugin work.
When using a non-default config, pass the same `--config` path to the service.

Check locally:

```sh
curl --fail http://127.0.0.1:9464/metrics
curl --fail http://127.0.0.1:9465/metrics
```

Process CPU time, RSS, virtual memory, start time and uptime are included. There
are no PID, hostname, file path, Project, session, task, message, model name,
prompt, response or error-text labels. Labels are finite enums, except the
application build version and the explicitly configured application instance
alias. Use one stable alias per installation, not a generated identifier.

## Connect the existing Alloy

Append [alloy-applications.alloy](../monitoring/alloy-applications.alloy) to the
existing Alloy configuration. It reuses `prometheus.remote_write.default`; change
that reference if your existing component has another name. Set `instance` from
`local` to the same stable deployment alias on both targets. Do not use a hostname
or add host exporters. Remove a target if that application is intentionally absent.

The default scrape interval is 60 seconds and timeout is five seconds. Validate
the **complete combined configuration**, then restart/reload Alloy through its
existing native service management. Do not replace the existing remote-write
credentials or OTLP receiver/exporter definitions.

```sh
alloy validate /opt/homebrew/etc/alloy/config.alloy
```

The allowlist is generated alongside the dashboards; adding a new metric requires
an explicit update. It is intentionally narrower than `agentix_.*|taskix_.*`.
Do not put self-monitoring into this application's remote-write branch.

## Import dashboards and alerts

Import the single [agentix-applications.json](../monitoring/dashboards/agentix-applications.json)
using Grafana's **Dashboards → New → Import** and select your Grafana Cloud Metrics
Prometheus data source. This dashboard has ten expandable rows, a shared data
source and application instance selector, one-minute refresh, units and metric
semantics. Missing data stays missing rather than being substituted with zero.
The previous seven JSON files are retired; existing imported dashboards are not
automatically deleted from Grafana Cloud.

| Row | Coverage |
| --- | --- |
| Application overview | Builds, throughput, errors, queues and workflow state |
| Process resources | Per-service CPU, RSS, virtual memory, start time and uptime |
| Messages | Inbound traffic, sends, updates, latency, retries and rejections |
| Agents and dispatch | Live connections, backend RPC, turns, first output, in-flight work, queue capacity/age and lost events |
| Workflow | Task/Job/Issue states, age, transitions, expired leases and projection backlog |
| Memory | API/retrieval/work/provider latency and outcomes, queues, retries, projection, embedding and lifecycle |
| Observed token usage | Codex, Pi, OMP, Claude and OpenCode input/output/cache-read usage by source, plus Memory usage |
| Decisions | Decisions, adoption, mean/P95/P99 latency, mean confidence, fallbacks and human-reviewed accuracy |
| Taskix client latency | Hook, MCP and skill-read P50/P95/P99, observation rate and cumulative duration by client |
| Agentix request latency | P50/P95/P99, mean, observation rate and cumulative duration by component and operation |

[alerts.yaml](../monitoring/alerts.yaml) contains 14 Prometheus-compatible alerts.
Import these as data source-managed rules into Grafana Cloud Metrics using its
Ruler API or `mimirtool rules load`; they are not a Grafana-managed provisioning
file. Use your existing authorized Cloud access policy, namespace and notification
routing. Customize the two missing-data selectors to each expected `instance`
(and remove rules for applications you intentionally do not run).

Defaults: missing application build data for five minutes; operation error ratio
above 5% with at least 20 observations in ten minutes; queue occupancy above 80%;
pending work without progress; expired leases; failed Memory work; projection and
embedding backlogs. Interactive RPC/message p95 has a ten-second threshold;
Memory provider p95 has a separate two-minute threshold. Both latency alerts must
persist for ten minutes. Long Agent turns and human-waiting tasks have no generic
timeout alert. Tune defaults against actual traffic; a backlog alert means a
persistent backlog, not proof of a stalled writer. Missing application data does
not identify whether the application or its delivery path failed.

For an explanation of every chart, see the [complete dashboard panel guide](dashboard-panel-guide.md).

## Metric dictionary and semantics

`<service>` below is `agentix` or `taskix`. Families appear when their corresponding
operation/source has been observed. An empty successful database snapshot reports
zero for workflow states and durable Memory queues; an unavailable source is not
reported as zero.

| Family | Type / labels | Meaning |
| --- | --- | --- |
| `<service>_process_cpu_seconds_total` | counter | Cumulative process user/system CPU time; rate of 1 means one fully occupied core |
| `<service>_process_resident_memory_bytes` | gauge | Process resident memory (RSS) in bytes |
| `<service>_process_virtual_memory_bytes` | gauge | Process virtual address space in bytes, not physical RAM usage |
| `<service>_process_start_time_seconds` | gauge | Actual process start time as Unix seconds, not metrics enablement time |
| `<service>_process_uptime_seconds` | gauge | Elapsed process lifetime in seconds |
| `<service>_build_info` | info: `version` | Application build presence |
| `agentix_backend_connections` | gauge: `backend` | Live transport connections, including concurrent bridge peers |
| `<service>_operations_total` | counter: `component,operation,outcome` | Completed operations; success/error/cancelled/timeout categories |
| `<service>_operation_duration_seconds` | histogram: `component,operation,le` | Completed duration; boundaries .001,.005,.025,.1,.5,2,10,30,120,600,3600,+Inf seconds |
| `<service>_operations_in_flight` | gauge: `component,operation` | Currently observed operations |
| `<service>_events_total` | counter: `component,event` | Inbound messages, rate-limit retries, overload rejection, agent event loss, retrieval fallback/results |
| `agentix_queue_items` | gauge: `queue,state` | Engine/control pending and active work |
| `agentix_queue_capacity` | gauge: `queue` | Pending admission capacity |
| `agentix_queue_oldest_age_seconds` | gauge: `queue` | Oldest pending work |
| `<service>_tokens_total` | counter: `source,kind` | Real optional usage fields only; input/output/cached_input |
| `taskix_entities` | gauge: `kind,state` | Current Task/Job/Issue counts |
| `taskix_oldest_age_seconds` | gauge: `kind,state` | Oldest nonterminal time since entity update, not execution duration |
| `taskix_workflow_events_total` | counter: `event` | Persisted transitions observed after service startup baseline |
| `taskix_expired_leases` | gauge | Expired persisted execution leases |
| `taskix_pending_documents` | gauge | Pending workflow document projection |
| `taskix_memory_work_items` | gauge: `kind,state` | Durable extract/consolidate work state |
| `taskix_memory_oldest_pending_age_seconds` | gauge: `kind` | Oldest ready pending work, excluding future retry delays |
| `taskix_memory_retrying_items` | gauge | Pending work with previous attempts |
| `taskix_memory_failed_items` | gauge | Failed work |
| `taskix_memory_pending_projection` | gauge | Unpublished memory revisions |
| `taskix_memory_pending_embeddings` | gauge | Active, unexpired memories missing the configured embedding revision |
| `taskix_memory_embedding_failures` | gauge | Persisted embedding failure records |
| `taskix_memories` | gauge: `status` | Stored memory lifecycle state |
| `taskix_jev_decisions_total` | counter: `kind,outcome` | Persisted accepted/fallback decisions since baseline |
| `taskix_jev_duration_seconds` | histogram: `kind,le` | Persisted request durations observed after the baseline; sum/count retain the mean and buckets support P95/P99 |
| `taskix_jev_request_confidence_{sum,count}` | summary: `kind` | Available average answer confidence per request |
| `taskix_jev_fallbacks_total` | counter: `kind,reason` | Finite fallback reason categories; unknown values map to other |
| `taskix_jev_reviewed` | gauge: `kind,result` | Current reviewed records, including late reviews of historical requests |

Backend dimensions are codex/pi/omp/claude/opencode/antigravity. Channels are
telegram/feishu/slack. Internal operations use engine/control/memory/model/
embedding/provider. Unknown stored status/kind/reason values aggregate into
`other`; free-form strings never become dimensions. RPC outcomes cover the whole
logical request; retries are not separate successful requests. Dropping an
unfinished operation records cancellation. Errors currently include adapter and
provider timeouts; a separate timeout outcome is available to explicit callers.
Turns are deduplicated in bounded runtime-owned maps (256 active/completed keys),
and first output is observed once. Activity beyond the tracking bound is omitted,
not allowed to grow memory without a limit. Disconnect/reload can end incomplete
observations; these are not precise end-to-end user-response accounting.

Codex usage uses cumulative notification deltas, with a fresh baseline on the
first observation/reconnect/reset. Consequently it may undercount the initial
turn. Pi/OMP observe assistant `message_end` usage (`input`, `output`,
`cacheRead`); Claude observes matching-turn transcript response usage
(`input_tokens`, `output_tokens`, `cache_read_input_tokens`), deduplicated by
response ID across content blocks. OpenCode 2.0.32 observes
`session.step.ended`/`session.step.failed` tokens (`input`, `output`, `cache.read`).
Optional bridge-v2 `token_usage` fields carry cumulative live observations; each
connection's registration snapshot establishes its baseline. Old plugins remain
compatible but contribute no usage. Upgrade the bridge plugins and Agentix together.
Disconnect-period usage and prior history are excluded on reconnect. Deduplication
retains the latest 4,096 message identities per bridge incarnation; replay beyond
that window is outside the live-event coverage contract.

The three Agent input/output/cached tokens-per-second panels group all five hosts
by `source` and `instance`; sources are `codex_app_server`, `pi_bridge`,
`omp_bridge`, `claude_bridge`, `opencode_bridge`, and `antigravity_bridge`. Memory remains separate.
Only fields present in native usage are recorded; missing values are not zero.
Input/output preserve each host's native semantics. Codex cached input is a subset
of its input; other hosts may report cache reads separately from uncached input.
Cache writes and separately reported reasoning are not added to these counters.
These are **partial observed usage**, not costs or billing, and must never be
added to existing OTLP usage for the same requests.

Jev adoption is not accuracy. Confidence is not a calibrated success probability.
Human-reviewed accuracy describes only reviewed requests. Jev schema v1 and v2 are
supported. Startup, detected source replacement and retention gaps establish a
new baseline rather than replaying historical traffic. Incremental reads process
at most 1,000 new records per cycle; bursts can lag beyond one cycle.

### Agentix request latency

The Agentix service records `agentix_operation_duration_seconds` in seconds.
The existing Alloy allowlist forwards its buckets, sum and count. The service
also exports outcomes and active work through the existing operation families.
Each label pair belongs to one service. No request method supplied by a caller
becomes a label.

| Component | Operation | Timing boundary |
| --- | --- | --- |
| `control` | `reload`, `claim`, `sessions`, `call`, `session_send`, `session_stop`, `session_history`, `session_command` | Decoded local request through response write, including admission and queue wait |
| `control` | `invalid` | Error response for an invalid or oversized request |
| `bridge` | `register`, `inspect` | Native registration or inspection, excluding subsequent connection lifetime |
| `engine`, `control` | `dispatch` | Worker execution after queue admission |
| `telegram`, `feishu`, `slack` | `inbound` | Engine admission through completion or overload rejection, including queue wait. Concurrent duplicates are skipped |
| Same channels | `api` | Logical API calls including internal retries, credential checks, menus and card operations. Long-lived listeners and polling idle time are excluded |
| Same channels | `send`, `update` | Logical message delivery, which may involve several API calls |
| `slack` | `connect` | WebSocket upgrade |
| `tmux`, `rmux`, `rex` | `inventory`, `control` | Driver inventory and process discovery, workspace mutations, native input and terminal interactions |
| All six agent backends | `rpc`, `turn`, `first_output` | Agentix RPC to the host, observed turn and time to first output |
| `codex` | `proxy_rpc` | Client request frame to matching server response on one observed proxy connection |
| `claude`, `antigravity` | `hook`, `mcp` | Agentix Bridge mailbox hooks and MCP tools/list or tools/call handlers where supported |

Proxy observation retains at most 256 pending IDs per connection. Numeric and
short string IDs (up to 256 bytes) are matched separately. Unmatched replies
and notifications produce no duration. Disconnect cancels outstanding samples.

Install the updated Agentix Bridge with the service for hook and MCP timing.
The plugin reports elapsed time and success over a separate local control
connection with a 25 ms deadline. Reporting is best effort and excluded from
the measured interval. These completed samples have no live in-flight count.
No bridge tools are added. All measurements start with new traffic. Nested
calls and concurrent work overlap, so their sum cannot measure user wait time.

### Taskix client latency

These observations use the existing Taskix operation metric families with
`component` set to `codex_cli`, `codex_app` or `antigravity_app`. Codex
uses the native session originator. Antigravity uses the App hook envelope;
unidentified clients are omitted. Install the matching Taskix service and host
plugins. The current Alloy metric-name allowlist already passes these families.

| Operation | Timing boundary |
| --- | --- |
| `hook_prompt` | Taskix prompt or pre-invocation hook handler |
| `hook_tool` | Taskix pre- or post-tool hook handler |
| `hook_session` | Other Taskix native hooks, including session and invocation lifecycle |
| `mcp` | Taskix MCP handler from request entry through result preparation |
| `skill_read` | Time between matching host pre/post tool hooks for a dedicated read of the Taskix skill or workflow documents |

Hook and MCP samples include their own Taskix work and exclude the reporting
request. Skill reads include tool scheduling and host work between the hooks.
Automatic skill injection, model reasoning, and tool reads without matching
events have no skill duration. The durations can overlap and cumulative
duration is not a share of user-turn wall time. Collection is live only.
Observations are sent best effort over the private Taskix IPC connection with
a short timeout. Pairing is bounded and reset on service restart. Session IDs,
tool IDs, file paths, parameters and errors are not metric labels.

## Performance and failure isolation

Disabled recording avoids metric allocation and clock reads. Enabled recording
uses cached fixed-label counters/histograms and RAII gauges. Streaming fragments
do not update dispatch duration histograms. No raw samples or unbounded label maps
are retained. HTTP serving reads in-memory metrics only, with four connections,
five-second deadlines and bounded request buffers. The endpoint has no database
or network-provider calls.

Process resources are sampled every 15 seconds and limited to the current
process. On macOS, direct process-info and CPU-clock calls avoid PID enumeration;
other platforms use a current-PID filter with per-thread refresh disabled. Native
reads run on a blocking worker, not in request handlers; scraping reads the cached
snapshot. Dropping the exporter stops the sampler. Disabled metrics creates no process sampler or native
resource reads. CPU panels use cumulative CPU time rates; 100% means one core,
and multithreaded usage can exceed 100%. Agent child processes are excluded.
Process sampling failures omit data rather than synthesizing zero; cached samples
expire after two minutes. The dashboard shows process start time as a timestamp
and uptime as elapsed seconds.

One Taskix background worker reads the three databases sequentially every 60
seconds, using read-only connections and consistent read transactions. It never
creates missing databases or migrates schemas. Each source has a 25 ms busy wait,
a 500 ms SQLite progress deadline and a one-second outer timeout. Heavy snapshots
may therefore be omitted rather than completing an expensive scan. Last good
snapshots expire after two minutes. Snapshot errors stay in local logs; no
collector health/error metrics are uploaded. Reads still consume some database
I/O and CPU; the mechanism does not promise zero overhead.

The finite full operation space plus snapshot/queue/event/token allowance stays
under 2,400 application series per installation with six agent backends and
three Taskix clients. The finite-operation test reserves 450 series for
snapshots, queues, events and tokens. Build changes create historical
version series; multiple installations multiply the budget. Existing OTLP series
are separate from this budget.

Reproducible checks and measurements are in
[monitoring/README.md](../monitoring/README.md). Target overhead is at most 3%
throughput loss and 5% p95 increase on representative workloads. Report measured
results and scope; local fixtures do not establish live provider, IM or Cloud
performance. Whole-host resource measurements, if taken for an offline benchmark, are
never exported by these endpoints.

## Rollout and rollback

First enable one application endpoint and validate its local output, then append
and validate the Alloy branch, import dashboards/rules, and verify actual Cloud
series and notification routing. Keep the instance alias consistent with alerts.
This repository's isolated tests do not perform that live Cloud acceptance or
restart existing user services. To roll back, disable metrics and restart each
application, remove the added Alloy scrape/relabel components, and remove or pause
the corresponding Cloud rules. Keep existing OTLP configuration intact.

References: [Alloy scrape](https://grafana.com/docs/alloy/latest/reference/components/prometheus/prometheus.scrape/),
[Cloud rule import](https://grafana.com/docs/grafana-cloud/observe-and-act/monitor-infrastructure/kubernetes-monitoring/configuration/config-other-methods/helm-operator-migration/import_rules/).


### Tail latency panels

Every P95 panel has a matching P99 panel, including message operations, agent
operations, first output, Memory operations, and Jev decisions. The dashboard has
89 charts in ten rows. Agent usage panels distinguish all supported backends by source.

Jev duration buckets are 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10,
20, 30, 60, 120, 300, 600, 1800, 3600, and +Inf seconds. The collector folds
durations from its existing incremental query into fixed in-memory counters.
There are no additional database queries or schema changes. Invalid negative or
non-finite durations are excluded. Restart and database replacement rebaseline
without replaying old requests.

Deploy the updated Taskix binary and Alloy allowlist before using Jev quantiles,
then import the updated dashboard JSON. The existing duration sum/count series
remain available; their exposition family now has histogram type. New buckets
start with the new collector baseline, not historical data. Tail quantiles are
bucket-based estimates, become unstable with sparse traffic, and cannot resolve
values above the highest finite boundary. Read them alongside decision volume.
