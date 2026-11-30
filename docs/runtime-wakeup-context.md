# Event-driven waits and registered Run execution context

Baseline: `2e0fbb86d596c205e1dc06e24ea486ac3d2eb437` (the measured runtime baseline).
The indexed implementation from `refactor/runtime-wakeup-context` is now on `mvp-v1`.
The [indexed Windows results](performance/runtime-indexed-scalability.md)
include the repeated pooled matrix, inline control and paced SQLite release.

This stage implements local publication notifications, low-frequency recovery
checks, and an in-process RunContextRegistry. It retains one executor per Run;
shared cross-Run workers, durable Run Parking, remote transport and Sandbox
reattachment remain subsequent stages.

Outbox transitions and authorization notify the matching Run only after a
successful journal commit. Executor publication notifies Coordinator for every
completed result, without waiting for all Effects in a batch. Streams are
non-authoritative and do not require an Inbox read per delta. A shared Engine
clock wakes registered readers once per second to check Journal after a lost
notification, external publication or expired claim. These are per-Run checks
on a shared low-frequency tick, not a new global queue or distributed service.

RunExecutionContext holds owned executor dependencies, Run identity, cancellation,
a shared BudgetHandle, timeout, per-batch concurrency, child execution context
and Run-specific event routing. Registration is resolved by RunId; live duplicate
registrations are rejected, while a detached generation can drain committed
work without removing a replacement generation. Environment requirements remain
on EffectRecord and authorization remains in Coordinator.

Cancellation uses standard-library futures and wakers in Core, with parent-to-
child propagation and dropped-waiter cleanup. Core gains no Tokio or I/O dependency.
Journal claims, lease expiry, fencing, atomic result publication/consumption and
OutcomeUnknown semantics are retained.

The wakeup branch regression suite covered notification loss, publication
races, partial-batch result delivery, cancellation propagation/cleanup,
context generation replacement, shared budget reservations and recovery
clock restart across Tokio runtimes.

The active Run's drive scope owns its ContextRegistration. The per-Run
worker holds only a shared execution-context handle. A worker exit leaves
the registration resolvable while the Run owns it. If the Coordinator
detaches, an in-flight worker can still publish committed work and keep
budget reservations available to a replacement. The registry recovery tick
prunes expired weak entries. Cross-process workers still require trusted profile restoration, atomic durable budget
reservation and per-Run admission; a global Outbox batch must not reuse one
Run's DispatchOptions for other Runs.

## Indexed Outbox lookup and generation handover

The wakeup-only trial is retained in
`docs/performance/2026-11-26-wakeup.jsonl`. It reduced idle Journal traffic, but
showed a dense-work throughput regression and five failed stress cases. It is
an intermediate measurement, not the final implementation's performance claim.

Run-scoped Memory Outbox reads now use a secondary Run index, maintained with
Outbox publication/retirement under the same lock. SQLite uses a Run lookup
index and separate scoped/global queries. Existing schema-v3 databases acquire
the additive index on open; the data format and lease protocol are unchanged.
Tests verify index ordering, claim/release/retirement/reauthorization and SQLite
query-plan index selection after reopening a database without that index.

Within one Registry, a detached generation and its replacement share the same
budget handle, including prior reservations. A replacement cannot change
budget limits. Independent Registries/Engines/processes do not gain a shared
durable budget reservation protocol from this change.

The repeated matrix completed on Windows after retrying three disk-full
attempts. All 10,000-Run pooled SQLite repeats completed. One 5,000-Run mixed
repeat reported a SQLite lock error.

## Local Run admission

`AgentBuilder::run_admission_limit` (or `LocalEngine::with_run_admission_limit`)
optionally bounds the number of active Run-driving futures for one engine and
its clones. The default remains unlimited; zero rejects all Runs. New Runs,
resumes and child Runs using that engine share the limit. On saturation they
return `RunError::Overloaded` immediately, before acquiring a Run lease or
creating state. This avoids a parent waiting indefinitely for a child permit;
applications should size capacity for their child fan-out and retry or reject
work when overloaded. Background recovery counts overloaded resumes as skipped
and can retry them on a later scan.

A permit is released when the driving future completes, fails, or is dropped.
Detached Effect executors can outlive that future, so this is Run admission,
not a limit on all in-flight Effects. The limit is local to an engine and does
not provide a cross-process or cross-Agent quota. Configure the limit before
cloning the engine or starting Runs. Durable parking and a shared worker pool
remain future work.
