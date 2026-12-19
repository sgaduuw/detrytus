# Compiled code that survives a program start, shared between harts: design (#203)

Status: draft for the owner's approval, 2026-12-19. Written as design
only: no code, builds or timing runs went into it. PR 1 and PR 2 have
since been built; where PR 2's sections below say "as built", they
describe the code as PR 2 delivers it (its last code commit; the docs
commits after it change no code), and the departures from the design
as first written are under Decided. Labels: **MEASURED** (a figure from
a run, the issue's or CONTEXT.md's), **TRACED** (read in code or docs at
eff9cb1), **REASONED** (inference, to check before relying on it).

## Intent

Under `run --threads`, a guest store to any decoded word throws away
every hart's compiled code. Each hart's JIT then interprets, counts and
recompiles the same working set on its own. Every program start on a
real trylobite system can do this, so it is detrytus's to fix under the
"no self-inflicted slowdowns" rule, not the guest's. The fix should
leave compiled code alone unless its own code was written, and stop
each hart from paying again for code another hart has already made hot
and compiled.

## The mechanism, as the code has it

- **One count for the whole RAM.** `PackedRam::code_writes` is bumped
  by `hit_code` (rust/core/src/packed.rs:301) from six store paths: a
  tryte store, a block run, a word store, an AMO, an `sc` and a block
  read into a page (:312, :350, :463, :482, :523, :617) (TRACED).
  `TryteRam` does the same and also forgets every page's marks
  (`self.code.clear()`, rust/core/src/ram.rs:404, :576) (TRACED).
- **Every page's marks go stale at once.** A page's `code_at` is the
  global count when that page's marks were last cleared, and they are
  current while `code_at >= code_writes` (packed.rs:296). A code write on
  one page makes every page's marks stale until a hart marks a word on
  it again (`shared_mark_code`, :639) (TRACED). So `code_at` does not
  say which page was written. It cannot scope anything as it stands.
- **The JIT drops everything.** `Jit::run` compares `bus.code_writes()`
  with its own `writes` before each block. When they differ it calls
  `flush`: blocks, visit counts, and the Cranelift module, which is
  freed whole (rust/jit/src/lib.rs:1268, :659-667) (TRACED). A
  `fence.i` that dropped the hart's decoded code (`code_drops`) does
  the same (:1261) (TRACED).
- **The hart drops its decoded code too.** `Hart::fetch` checks the
  same count on every fetch and `fetch_miss` clears the whole decode
  cache when it moved (rust/core/src/hart.rs:781, :810-813) (TRACED).
- **One JIT per hart life.** `live` makes a `Jit<Port>` on each hart's
  thread (rust/parallel/src/lib.rs:475), so a hart stopped and started
  again also starts cold (TRACED).
- **What the issue measured** (MEASURED, `small`, 8 clients, 30 s
  warm-up, medians of 3, eff9cb1): 1 hart ~1,040 req/s and 6 harts ~793
  without an exec before the window (6/1 = 0.76); ~890 and ~540 with
  one (0.61). With no exec, 200 to 280 compiles land in the window at
  6 harts, against about 22 at 1 hart. The harness's 3 flushes a run
  match its 3 execs.

Four facts from the code shape the design:

1. **A block never leaves its page.** `gather` stops at the page's
   edge (lib.rs:685), and blocks are keyed by (virtual pc, physical
   address) (TRACED). A block's code is therefore a function of one
   physical page's words. Invalidating by physical page is exact for
   blocks, not an approximation.
2. **Compiled code reads no hart state.** `compile` embeds helper
   addresses, `Ctx` offsets and its own `tlut` tables; registers, page
   tables, the hart and the bus all come through `Ctx` (lib.rs:733 to
   :1070) (TRACED). The same compiled function can run on any hart's
   thread with that hart's `Ctx`. Sharing code is possible in principle.
3. **A Cranelift `JITModule` frees only as a whole** (`free_memory`,
   cranelift-jit 0.138 backend.rs:206) (TRACED). Dropping one page's
   blocks from a module leaves their machine code allocated until the
   module goes. Each block's `finalize_definitions` maps and protects
   memory of its own (`SystemMemoryProvider`, memory/system.rs:96-110)
   (TRACED).
4. **Cranelift publishes code for its own thread only on Apple arm64.**
   `finalize_definitions` clears the instruction cache for the new code
   and calls `pipeline_flush_mt`, which is `membarrier` on Linux arm64
   and a no-op everywhere else, macOS arm64 included
   (wasmtime-internal-jit-icache-coherence 51.0.0, src/libc.rs:4-15)
   (TRACED). Today each hart runs only code its own thread compiled,
   and a thread that moves between host cores gets a context switch,
   which synchronises the core's instruction stream (REASONED). A
   shared cache would run code one thread compiled on another thread's
   core, which arm64 requires an instruction synchronisation barrier
   for, on the core that runs it (REASONED, Arm ARM's rule for
   cross-modifying code).

## Goals

- A code write drops only the compiled code built from the page it hit.
  An exec into recycled frames no longer costs every hart a cold start.
- Harts stop rebuilding each other's hot code: compiled once, counted
  together.
- No configuration gets slower: rounds mode on both layouts, and
  `--threads` at 1 hart, with and without the JIT.
- #114's rules for code written at run time hold unchanged (below).

## Non-goals

- Making the best-effort invalidation exact under threads. `fence.i`
  stays the contract (isa.md 7.12); an exact count would need a full
  barrier on every plain store, which #114 rejected at 13 to 23 ns a
  store (CONTEXT.md, 2026-12-13, item 2) (MEASURED there).
- The rest of #328's 1.95x busy time with no flush: `wrs` spinning,
  atomics and system instructions never compiled, compiled code running
  slower, the devices mutex (the issue's split, MEASURED shares).
- Scoping the hart's decode cache (see Approaches, "The decode cache").
- The host's core mix.

## Constraints

- **#114's rules for stores to code under threads** (CONTEXT.md
  2026-12-13 item 4, 2026-12-14 "Parallel mode built" item 5,
  platform.md "Code written at run time"):
  - `fence.i` orders the hart's earlier memory operations before its
    later fetches; after it the hart sees code from any store that
    precedes them in global memory order. Today it drops the hart's
    decoded and compiled code whatever the count says (port.rs:279,
    lib.rs:1261) (TRACED).
  - The global invalidation is a best effort software must not rely
    on: a hart decoding a word as another stores over it, or seeing the
    count before the word, may run the old instruction until its
    `fence.i` "or until a later code write anywhere" (platform.md:584).
  - Marks are cleared and retagged under the RAM's `clearing` mutex;
    `code_at` is loaded Acquire before marking and stored Release; a
    mark tagged newer than the count read is current (`>=`), in the
    core and in compiled code (lower/packed.rs:406-418) (TRACED).
- Rust only; the core keeps no dependencies; Miri runs on the RAM and
  pointer models (CONTEXT.md 2026-12-14, PR E), so any new structure
  shared between threads gets a Rust model Miri can check.
- `opt_level` stays `none`: the packed lowering's plain accesses being
  single host accesses rests on it (lib.rs:418-425) (TRACED).
- Output is interface: a new `--stats` field changes goldens.

## Decided

What the issue settles, no more:

- The cause: one RAM-wide count of code writes, and every hart's JIT
  flushing everything when it moves (TRACED; 3 flushes for 3 execs,
  MEASURED).
- It is not a benchmark artifact and it is detrytus's to fix: every
  program start can throw away every hart's compiled code.
- A long-lived fix needs invalidation limited to what was written, and
  compiled code, or at least hotness, that harts do not each rebuild,
  under #114's rules for stores to code under threads.
- A cheaper compile path is probably needed too.

Eelco decided (2026-12-19):

- **Scope:** PR 1 and PR 2 are approved. PR 2 does not start until PR 1
  is merged and its numbers are in.
- **PR 3 (`fence.i` by revalidation) belongs to this issue,** not to
  trylobite#278.
- **Per-hart compile and drop counts go in `--stats`,** beside
  `compiled`. The golden files change with them.
- **Rounds mode gets scoped invalidation too:** one invalidation path,
  with the same steps and output and more compiled.
- **Acceptance:** the measurements and the test suite also run on
  coruscant (Linux), not only on this laptop with its mixed cores.

Eelco decided, for PR 2 (2026-12-19):

- **Reclamation by reference count, not epoch slots.** A block holds its
  module's owner; the module is freed by the last holder.
- **A `fence.i` that dropped the hart's decoded code retires the whole
  store**, every page's set, not only this hart's lookaside.
- **Rounds mode uses the same store and lookaside path**, with a store
  of its own: one invalidation path, not two.
- **#206 is fixed by this PR.** A hart's compiled code leaked when its
  thread ended (the module was never freed); now it is freed with its
  last holder.

Rulings made during the build, by the controller, for the owner to see
and overturn if wrong:

1. **The adopt check and the found check.** A hart new to a page
   checks the store's set against the page's count of code writes when
   it first takes it, and retires the set on a mismatch. Without it, a
   hart that never ran page P would take P's still-linked old set after
   a write and run old code (trylobite's exec onto another hart). It
   applies to sets another hart made. A hart that finds a block in a
   set (`Visit::Found`) checks the same count against the set's first,
   and on a mismatch drops the page's blocks, retires the set and
   interprets. It applies to blocks another hart compiled into any set,
   one this hart made included: a hart that made a set while a write it
   had seen counted was not yet settled on the page would otherwise
   take a block another hart, which had not seen the write, compiled
   from the old words (tests/port_like.rs,
   `a_jit_takes_no_block_older_than_a_write_it_has_seen_from_a_set_it_made`).
2. **The claim check.** The compiling hart reads the page's settled
   count itself before it gathers, and declines if it differs from the
   set's. Another hart read the set's count, with its own fence, which
   orders nothing for this hart's decoded code.
3. **Compiling happens outside the set's lock, under a per-key claim; a
   visit to the key being compiled waits for it** (publish, decline or
   retire), and visits to other keys never wait. This departs from the
   design's "the others interpret meanwhile" and from the plan's
   `try_lock` and `Busy` decline. As first built, a hart that found the
   set busy interpreted for the whole of the compile, and the release
   guest-litmus guard (at most one interpreted instruction per 100
   tries for each hart, `INTERPRETED_PER_100_TRIES` in
   rust/parallel/src/tests/litmus/guest.rs) failed: 40k to 155k
   interpreted instructions per hart per case, against 8 at base
   (MEASURED in review: release build of detrytus-parallel, the guest
   litmus test, 3 of 3 runs failing at the head under review). A waiter
   waits for the compile of its key, and that compile may itself queue
   on the page's module lock (`Code::module`, code.rs) behind compiles
   of other keys of the same page: the wait is one compile of the key
   plus any compiles of the same page ahead of it on that lock
   (REASONED; the Task 5 measurement will check it). At base a hart
   compiled the key itself, with no other hart's compile ahead of it.
4. **`writes`**, the JIT's last-seen count of the RAM's code writes, is
   set only in `refresh`, after its Acquire fence. The adopt check
   relies on it: every page count a hart reads in `miss` includes each
   write whose RAM count that hart has acted on.
5. **Visits to cold code are counted by each hart, and taken to the
   set in batches.** A miss once took every visit to the set: the set's
   `Arc`, its lock and three lookups in its maps, some hundred host
   instructions a visit where each JIT had counted its own in two
   lookups. Cold visits are a third of the lookaside's lookups in
   trylobite's benchmark (3.21M of 8.39M, MEASURED: counted in an
   instrumented build, rounds mode, packed), and rounds mode ran 1.0%
   more host instructions than base on both layouts. Now a key's first
   visit goes to the set, so a hart finds a block another hart compiled
   at once; while the key stays cold the hart counts its visits itself
   (`Jit::cold`), and takes them to the set every `VISIT_BATCH` (64)
   visits, or at once when they would make the key hot by the set's
   count as last answered. One hart alone makes a key hot on the same
   visit as before; the claim, its wait and compile-once are unchanged,
   as the set still decides. Under threads the set's count lags the
   harts' visits by up to 63 a hart, and a hart that found a key cold
   finds another hart's block for it at most 64 of its visits late
   (tests/shared.rs,
   `a_jit_that_found_a_key_cold_finds_its_block_within_a_batch`).
   Visits a hart holds go with its page's set (a retire, `forget`) and
   with the hart's life; at `BLOCKS_MAX` those taken just before the
   store empties count on the page's next set.

Eelco decided, for PR 3 (2026-12-19), approving this design:

- **A `fence.i` keeps the shared store.** It clears the hart's own
  lookaside, its pages' sets and its cold tallies, and retires nothing.
  This replaces PR 2's call 2 (a `fence.i` retires the whole store),
  which was right only while trylobite runs no `fence.i`.
- **Revalidation on the miss path, not the hit path.** A block found in
  the store is compared with what the hart now fetches before it is
  kept; the block-entry path gains nothing.
- **A mismatch retires the page's set; it counts no code write.** A
  counted write moves the RAM's count, and every hart drops its whole
  decode cache on that; retiring the set is enough for the contract,
  as the other harts have not fenced.
- **Measured against the worst case:** a scratch trylobite with
  trylobite#278's stopgap, a `fence.i` on every dispatch, on the #328
  harness, laptop and coruscant.

## Approaches

### Granularity of invalidation

- **Physical page (recommended).** Each page gets a count of the code
  writes that hit it, bumped with the global count. A block records its
  page's count when it is gathered, and is stale when the count moved.
  It is exact for blocks (fact 1). It matches the marks, which are a
  bitmap a page and are cleared a page at a time under the existing
  protocol, so each page's marks can be made current against that
  page's own count instead of the global one. Cost: one `AtomicU64` a
  page (packed) or a map entry (tryte), and one more RMW on a code
  write, which is rare (REASONED).
- **Word ranges, per block.** A block would be dropped only if the
  written word is one it was gathered from. More exact on a page with
  many blocks, but it needs each block's word set, a log of written
  words for every JIT to read, and marks that go stale a word at a time.
  The lazy clear under one mutex exists because clearing raced with
  marking (CONTEXT.md 2026-12-13, stage 3 PR 1, MEASURED 10 of 10 runs
  losing marks); word-at-a-time staleness reopens that. An exec rewrites
  whole frames anyway, so the gain is for self-modifying code, which
  trylobite does not do (REASONED). Rejected.
- **`code_at` as it is.** Rejected: it is the global count at the last
  clear, so it moves on every page at once (TRACED, above).

Why page marks must change with the JIT, not after it: if the JIT kept
page Q's blocks across a write to page P while Q's marks still went
stale globally, a later store over Q's compiled code would find no
current mark, count nothing, and Q's block would run stale code with no
code write to drop it (REASONED). Today that cannot happen only because
everything is dropped whenever anything is written.

### Where dropped code's memory goes

The JIT can drop a page's blocks from its maps, but Cranelift frees a
module only whole (fact 3).

- **A module a page (recommended).** Blocks gathered from one physical
  page are compiled into a module of their own, dropped with the page's
  blocks. Exact: no dead code accrues, and no later full flush pays it
  back. Cost: a `JITModule::new` and eight helper declarations the first
  time a page compiles a block after it was written; the target ISA is
  built once and cloned (it is an `Arc`), so the CPU is not probed per
  module (REASONED; measure in PR 1).
- **One module, dead code left in it.** Simplest: drop the keys, keep
  the memory, flush everything when dead blocks outnumber live ones.
  Rejected: it brings back a whole cold start every so many execs, the
  thing this issue removes.

### Sharing between harts

**C. Per-hart JITs, invalidation scoped.** Each hart keeps its own
`Jit<Port>`; only the drop changes. Costs: nothing shared is added, no
new unsafe, no new ordering beyond the count's (below). It should take
the with-exec ratio to the no-exec one, 0.61 toward 0.76 (REASONED: the
no-exec runs are this case without the flushes). It leaves duplicated
compiles (about twice rounds mode's compile time in all at 3 and 6
harts, MEASURED in CONTEXT.md 2026-12-16) and hotness diluted N ways, so
a newly started program's hot code is compiled once per hart it runs on
and reaches the threshold up to N times later (REASONED).

**B. Shared hotness, per-hart code.** Visits are counted once for all
harts; each hart still compiles its own copy. Costs: a shared map of
counters and a shared cache line per hot key during warm-up. It removes
the dilution but not the duplicated compile time, and it can make it
worse: a hart that visits globally hot code a few times compiles a block
it barely runs, at about 0.5 to 1 ms each (REASONED; per-block figures
MEASURED in CONTEXT.md and the issue). Rejected.

**A. A shared code cache.** One cache for the machine, owned by the
parallel machine's `Shared`, outliving hart threads. Compiled code and
visit counts are shared; each hart keeps a private lookaside from key to
block and its own page tables (`Views`), so the block-entry path reads
nothing new that other harts write (REASONED). Costs:

- the shared map, its lock taken on a lookaside miss, a visit to code
  not yet compiled, and a compile, never on a hit;
- one compiler per key (a claim, then publish); a visit to a key being
  compiled waits for it, and visits to other keys go on (Decided, 3);
- reclamation: a page's code may be retired while another hart is
  running it, so its module is freed only by its last holder, by
  reference count (Decided; below);
- an instruction synchronisation barrier on a hart's first use of a
  block another thread compiled (fact 4): `isb` on arm64; on x86-64 the
  cross-modifying-code protocol asks for a serialising instruction
  (REASONED, Intel SDM);
- blocks and the store shared across threads, with a Miri model of the
  reclamation. As built this needs no `unsafe impl`: a block's code and
  tables are not written after it is published and its `tlut` tables are
  its own (#173), so `Send` and `Sync` hold by their fields, and a const
  assert in code.rs fails the build if a field stops them (TRACED);
- per-hart compiles fall to one a key; a restarted hart starts warm.

Its gain beyond C is at warm-up and program start, not in a long steady
state: with no exec, the 200 to 280 compiles in a 30 s window at 6 harts
are a fraction of a percent of six threads' time (REASONED from the
issue's MEASURED counts and the per-block cost). Measure it there.

**Recommendation: A, built on C.** C is a step every design needs
(sharing code that any write anywhere throws away gains little), and
it is the measured cause. A is the end state the issue asks for: it is
the only option that removes both the duplicated compiles and the
diluted hotness. Three pull requests:

1. **PR 1, scoped invalidation (C).** Both RAM layouts, so rounds mode
   gets it too: per-page code-write counts, marks current per page, the
   JIT dropping one page's blocks, visits and module at a time. The
   hart's decode cache, `fence.i` and `BLOCKS_MAX` keep their present
   full drops.
2. **PR 2, the shared code cache (A)**, parallel mode only. Rounds mode
   already has one JIT for every hart (`Machine::set_accelerator`,
   machine.rs:236) (TRACED). (As built, Eelco's call of 2026-12-19:
   rounds mode takes the same store and lookaside path, with a store of
   its own; see Decided.)
3. **PR 3, `fence.i` by revalidation**, before trylobite#278 lands.
   Before PR 3 a `fence.i` dropped all the hart's compiled code, and
   after PR 2's first cut retired the whole store. As built, a
   `fence.i` clears only the hart's own lookaside and keeps the store;
   a block a hart finds there is checked against the code it fetches
   now, kept if alike, and if not its page's set is retired with no
   code write counted. See "Eelco decided, for PR 3" and "### PR 3:
   `fence.i` by revalidation". trylobite runs no `fence.i` yet
   (trylobite#278 open, TRACED).

### The decode cache

The hart's decode cache keeps its global drop in this design. Scoping
it would change `fetch`'s inlined hit path, which #114 stage 5 PR 4
tuned at length (a 5% regression and its fix, MEASURED there); a decode
miss costs a decode, not a compile, so its share of an exec's cost
should be small (REASONED). If PR 1 leaves the with-exec ratio short of
the no-exec one, this is the first suspect.

## Design

### PR 1: scoped invalidation

- **The RAM.** Each page keeps `writes`, its count of code writes
  (packed: an `AtomicU64` in `Page`, beside `code_at`; tryte: a map by
  page). A code write bumps the page's count and then the global one,
  for every page it hit (a binary store can reach two). The global
  count stays: it is the one cheap load the fetch and block-entry paths
  make (TRACED: a `Relaxed` load in both), now meaning "some page was
  written".
- **Marks.** A page's marks are current while `code_at >= writes`, the
  page's own, in `is_code`, `shared_mark_code` and the packed
  lowering's `marked`, which then loads `writes` from the page instead
  of `Ctx::code_writes` (same number of loads, the same cache line as
  `code_at`). `TryteRam` forgets the hit page's marks, not every page's.
  The `clearing` protocol is unchanged; it is now taken for the written
  page only, not harts x pages per code write (REASONED).
- **The JIT.** Blocks are grouped by physical page: the page's count
  when the first of them was gathered, its module, its keys. On a
  changed global count the JIT walks its pages (tens of them, REASONED)
  and drops each whose count moved: keys, visits and module. A new
  method reads a page's count: on `Ram`, reached through `JitMemory`
  (the Port and `Bus` forward it; the test memories in port_like.rs and
  mapping.rs implement it too).
- **Unchanged:** `fence.i` and `code_drops`, `BLOCKS_MAX`, a new RAM id
  (full flushes); the hart's decode cache; the tryte lowering
  (`page_ptr` already sends stores on code pages to the core).

### PR 2: the shared code cache

As built (rust/jit/src/store.rs, code.rs, lib.rs; rust/parallel/src/lib.rs):

- **The store.** `CodeStore` holds one `PageSet` per physical page, in a
  map sharded 64 ways by page, each shard under a mutex. It lives in
  detrytus-jit, generic over the block and the per-set compile state so
  Miri can run it with stand-ins and no Cranelift. A set holds the
  page's settled count of code writes when it was made, its blocks and
  visit counts by key, the keys being compiled, and its module's owner
  (`Code`, shared with every block compiled in it). Lock order: a
  shard's lock, then a set's; a shard's is never taken while a set's is
  held, and no visit waits while it holds a shard's. A set's lock is
  held to look up, count, claim, publish and retire, and to take or put
  in the set's module, not to compile or to make the module: a set's
  first claim makes the module outside the lock and puts it in under
  it, and a claim on another key that put one in first wins (TRACED,
  lib.rs `miss`).
- **Parallel mode** makes one `CodeStore` in `Parallel::use_jit`, held
  by `Shared`, so it outlives each hart's thread and hart life: a hart
  stopped and started again, or plugged in later, starts with the code
  other harts compiled. Rounds mode has one JIT for every hart already,
  with a store of its own (`Jit::new`, `Jit::with_threshold`).
- **Each hart's JIT** keeps a lookaside from key to `Arc<Block>` and the
  set each page's keys came from. A hit reads only that map: no lock,
  no atomic read-modify-write, no `Arc` cloned, no visit counted. A miss
  (`Jit::miss`) takes the page's set from the store, and visits the key
  in it, taking the hart's visits since its last (Decided, 5): counted
  until hot; the visit that makes it hot claims it, gathers
  and compiles outside the set's lock, and publishes. The set's other
  keys are visited, found and claimed meanwhile. A visit to the key being
  compiled waits on the set's condition variable for the claim to end.
- **A claim ended unpublished**, by a decline, a panic mid-compile
  (`Claim::drop`) or the set's retirement, wakes its waiters, which find
  the key claimable again or the set retired.
- **Counts.** `compiles` counts blocks this JIT compiled; `drops` counts
  compiled blocks this JIT dropped from its lookaside, its own or those
  it found in the store, for any cause (stale page, `fence.i`, a new RAM,
  past `BLOCKS_MAX`).
- **`BLOCKS_MAX`** is checked against the store's count of compiled
  blocks in live sets when a hart misses, and against the lookaside's
  length before each block; either retires every set.
- **One RAM per store.** Every JIT on a store runs on one RAM, its
  machine's. A JIT given another RAM retires every set in its store,
  which is its own in rounds mode; the invariant is held by this doc,
  not by the types.

### Memory ordering: a hart running a block while another invalidates it

**PR 1 (per-hart JITs).** Hart A stores over code on page P; hart B is
inside a block compiled from P.

1. A's store lands; its mark check finds the word current and A
   increments P's `writes` (Relaxed), then the global count (Release).
2. B keeps running the old block until it returns: at most its budget
   of 4,096 steps (`RUN_STEPS`), less at a system instruction or a
   refusal. That is allowed: the global invalidation is a best effort,
   and B's guarantee is its own `fence.i` (isa.md 7.12). It is also what
   happens today, which checks only at block entry (TRACED).
3. At its next block entry B loads the global count (Relaxed, as now).
   If it moved, B issues an Acquire fence before reading page counts.
   If B's load read A's increment, or any later one (RMWs continue the
   release sequence), the fence synchronises with A's Release, so B
   sees P's new count and drops P's blocks. If it read an older value,
   B drops them at a later entry. Nothing holds that back, and nothing
   makes it prompt: the best effort as platform.md states it (REASONED).
4. Only B's own thread frees B's modules, between blocks (TRACED: a JIT
   is its thread's alone, lib.rs:474-475). No code is freed under a
   running block, and PR 1 needs no reclamation protocol.

A gathering hart reads the page's count before it fetches the block's
words, so a write racing the gather leaves the block recorded as older
than the page, and it is dropped at the next look (REASONED). The block-
entry path gains no load and no barrier: the Acquire fence runs only
when the count moved (REASONED; PR 1 measures it).

Self-modifying code within one hart is as today: a compiled store over a
current mark goes to the core, `helper_store` returns 2, the block ends,
and the loop sees the count move before the next block (lib.rs:532-547)
(TRACED).

**What changes for software, and in platform.md:** a hart that missed a
write (the best-effort window) now keeps the old code until its
`fence.i` or a later code write *to that page*, not "anywhere"
(platform.md:584). Software was never allowed to rely on either; the
"anywhere" happened only because everything was dropped (REASONED).

**PR 2 (shared cache), as built.** B's lookaside may point into P's
module when P's set is retired. Every hart's walk and block entry are
PR 1's above; what PR 2 adds is who frees what, and what a hart takes
from the store.

1. **Holding.** A running block holds code through its hart's lookaside:
   the lookaside's `Arc<Block>` holds the block's `Arc<Code>`, the owner
   of the module its function is in. A block is run only through the
   lookaside, so the lookaside's hold lasts for the call.
2. **Retiring.** The first hart to find P's set stale (its page count
   moved, or, from PR 3, a found block unlike the hart's code) retires
   it under the shard's lock: the set is unlinked from the store, marked
   retired under its own lock, and its blocks are released from the set.
   The page's next set starts empty. Waiters on the set wake and find it
   retired. As built in PR 2, a `fence.i` that dropped the hart's
   decoded code retired every set in the store the same way
   (`retire_all`) and cleared that hart's own lookaside. PR 3 changed it
   (Decided, for PR 3): a `fence.i` clears only that hart's own
   lookaside (`forget_all`), keeps the store, and checks each block the
   hart then finds against its code; `retire_all` is left to a new RAM
   and `BLOCKS_MAX`. Neither moves the RAM's count, so the other harts
   keep the blocks already in their lookasides. Another hart lets go of
   P's retired blocks only on a miss on P (`Visit::Retired`), on a code
   write to P, at its own `fence.i`, at a new RAM, or when its
   lookaside, or the store at its miss, reaches `BLOCKS_MAX` (TRACED,
   lib.rs `miss`, `refresh` and `run`).
3. **Freeing.** `Code`'s `Drop` runs `free_memory` on the module, and
   runs when the last `Arc<Code>` goes: the set (through its kit), the
   store's blocks, and every hart's lookaside entry that came from the
   module each hold one. So the last holder frees, whichever hart it is
   and whenever it drops the entry. B, inside P's block, holds it, so
   the module is not freed under B. B drops its entry by one of the
   ways in 2, and only then can the module go.
4. **A parked hart.** A hart in `wfi` keeps the lookaside it had, and
   so keeps retired code alive until it wakes and drops it by one of
   those ways. That is memory held, never a use after free (REASONED).
   A hart whose thread ends drops its lookaside with its JIT, and a
   module goes when its last holder does: #206, a hart's compiled code
   leaked when its thread ended, is fixed by this (tests/shared.rs
   `code_is_freed_when_its_last_holder_lets_go`).
5. **Publishing and instruction sync.** A published block becomes
   visible through its set's lock, after Cranelift's instruction cache
   clean on the compiling thread. A hart that takes a block from a set
   (a `Visit::Found` with code) runs `sync_instructions` before its first
   call of it: `isb` on aarch64, `__cpuid` on x86-64, a compiler fence
   elsewhere (fact 4; TRACED, code.rs).
6. **A set or a block from another hart.** A set's count of settled
   code writes was read by the hart that made it, with its own Acquire
   fence, which orders nothing for another hart's decoded code; a block
   was compiled from the decoded code of the hart that claimed it. Three
   checks follow, each reading the page's count after this hart's own
   fence (Decided, 1 and 2):
   - the adopt check, when a hart first takes a page's set that another
     hart made: `code_writes_on(page)` against the set's count; unlike,
     retire the set and interpret this time, with no retry (a write in
     flight would only repeat);
   - the claim check, before the compiling hart gathers: the page's
     settled count again, against the set's; unlike, decline the claim,
     retire the set and interpret. It covers what the adopt check
     skips, a set this hart made itself, and a write that lands after
     the adopt. Where the set is another hart's the adopt check catches
     a stale one first, so a scripted memory pins the claim check on its
     own (`tests/port_like.rs`,
     `a_claim_on_a_set_made_before_a_settled_write_declines`);
   - the found check, when a hart finds a block in a set: the page's
     count again, against the set's; unlike, drop the page's blocks,
     retire the set and interpret. It covers what the adopt check
     skips, a set this hart made itself, into which another hart that
     had not yet seen a write this hart has compiled the old words
     (`tests/port_like.rs`,
     `a_jit_takes_no_block_older_than_a_write_it_has_seen_from_a_set_it_made`).
7. **What the block-entry path costs.** Unchanged from PR 1: one Relaxed
   load of the RAM's count, one compare, and a lookaside lookup.

The Miri model (store.rs `retired_code_is_freed_after_the_last_holder`,
run by the `store::tests::` step of miri-fast.yml) uses stand-in blocks:
one thread holds a block and reads its payload while another retires
its set, and a drop count says the payload is freed once, when the
holder lets go, not at the retire. It was seen to fail when retire
freed early (MEASURED, in Task 1's sabotage run of the retire path:
`cargo miri test -p detrytus-jit --lib
store::tests::retired_code_is_freed_after_the_last_holder`, exit 1). Miri
reported a data race between the holder's read of the payload and the
free; it reported the use after free (a dangling box) only with its race
detector off (`-Zmiri-disable-data-race-detector`).

### PR 3: `fence.i` by revalidation

Parallel mode only: in rounds mode `fence.i` never moves `code_drops`
(`STALE_CODE` is false), so the JIT never sees one there (TRACED,
lib.rs `run`).

- **What a `fence.i` drops.** Where `run` finds the hart's
  `code_drops` moved, it calls `forget_all` in place of `retire_all`:
  the hart's lookaside, its `local` pages and its `cold` tallies go, and
  `dropped` counts the blocks, as now. The store is not touched, so
  every set and block stays for the other harts and for this one.
- **Every page is new to the hart.** With `local` empty, its next miss
  on a page takes the page's set by the adopt path (`!made`), with the
  adopt check as now. Nothing else marks a fence: what follows covers
  it.
- **Blocks keep where their words came from.** A block keeps the pcs
  of its instructions, beside `insns` (`gather` has them), so it can be
  checked: each instruction's `d.word` and `advance` against a fetch at
  its pc.
- **The revalidation.** On `Visit::Found(Some(block))`, after the
  found check and before `sync_instructions`, the hart fetches each of
  the block's pcs with `Hart::jit_fetch` and compares word and advance.
  - All alike: keep the block, as now.
  - A fetch that fails (`None`): leave the pc to the interpreter this
    time; keep the set, as the interpreter will raise what it raises.
  - A word or advance unlike: `forget` the page, retire its set, and
    leave the pc to the interpreter. The page's next set starts empty
    and compiles from the hart's current code.
- **Every found block is checked, not only after a fence.** Without
  fences a found block is taken once a key a hart a set's life, so the
  check costs a decode an instruction on the miss path (REASONED: about
  1,290 blocks at 6 harts in the #328 harness, each decoded once a
  hart). After each `fence.i`, though, every key the hart touches is
  found and checked again: with a fence on every dispatch the cost is
  per fence, a visit under the set's mutex, a `current` decode from an
  empty decode cache and a `sync_instructions`, a block (REASONED; the
  measurement decides whether it matters). The check also covers a block
  another hart compiled from code it had decoded before a write this
  hart has fetched past. A block this hart compiled itself is kept as
  compiled (`Visit::Claim`), not checked.
- **Why it is exact for the contract** (REASONED). After `fence.i` the
  hart's decode cache is empty; `jit_fetch` decodes from RAM, after the
  fence's Acquire, so it reads what a re-decode would. A block whose
  words all match is the code the hart would decode now. Its fetches
  mark the words as code. On a mismatch, words before the unlike one
  may be marked that the new code no longer reaches: at worst one
  extra counted write each, a cost, not a fault.

## Compile cost

The cheap levers are already pulled: `opt_level` `none`, the
single-pass register allocator, the verifier off (lib.rs:425-428)
(TRACED). The per-block cost is 0.53 ms in rounds mode (1,037 blocks in
554 ms) and 0.65 ms at 1 hart under threads (614 in about 397 ms)
(CONTEXT.md 2026-12-16, MEASURED); the issue's "roughly 1 ms" is in the
same range. Nothing cheap is left that this design can claim, so it is
a follow-up issue, with three leads:

- **Profile one compile:** IR building, register allocation, emission,
  and finalising, which maps and protects memory and cleans the
  instruction cache once per block (fact 3).
- **Overlapping regions:** each hot entry pc compiles everything it
  reaches in its page, up to 256 instructions (`REGION_MAX`), so blocks
  entered at different pcs of one loop or function compile the same
  instructions again (TRACED, `gather`). How much of the 1,100 blocks is
  overlap is not known.
- **Compiling off the hart's thread**, which PR 2's shared store makes
  natural: the guest keeps running interpreted while a compile thread
  works.

## Measurement

Matched release builds per detrytus version, each in its own worktree
and target directory, with a control copy of the base, interleaved,
medians (CONTEXT.md's practice). Timing waits until the CPU is free of
other benchmark work.

- **The target, PR 1:** #328's harness, `small`, 8 clients, 30 s
  warm-up, medians of 3, at 1 and 6 harts, with and without an exec
  before the window. Done when the with-exec 6/1 ratio is within noise
  of the no-exec one (0.76 at eff9cb1), and with-exec throughput at 1
  hart is within noise of no-exec (~1,040 against ~890). Counted with
  Sherlock's probe: no full flushes in the window, and compiles after
  the exec only for blocks on written pages.
- **The target, PR 2:** compiles in the no-exec window at 6 harts near
  1 hart's (about 22, against 200 to 280), and time from a program's
  start to steady throughput at 6 harts. 1 hart must not lose.
- **Where:** every target and the full test suite run on this laptop
  and on coruscant (Linux). The laptop's 2P+4E core mix skews 6-hart
  ratios, and coruscant checks them on a different host.
- **No slower:** trylobite's benchmark and boot, tryte and packed, JIT
  and `--no-jit`, and `--threads` at 1, 3 and 6 harts, instructions and
  cycles against the base and the control. Steps and output in rounds
  mode must be identical; only the count of compiled instructions may
  change.

## Tests

Each seen to fail for its reason before it is relied on.

- **Marks stay current per page** (core, both layouts): mark words on
  pages P and Q, write over P's, then store over Q's marked word: it
  must count a code write and bump Q's count only. Fails today: Q's
  marks went stale with P's write (TRACED). ram_layouts.rs's seeded
  comparison also compares every page's count.
- **Every path that counts** (packed.rs's existing test, extended): a
  tryte store, a word store, an AMO, an `sc`, a block run, a block read
  into a page, a received frame and a loader's poke each bump the hit
  page's count, and only its.
- **A write keeps other pages' blocks** (jit, rounds, both layouts):
  compile hot blocks on P and Q, rewrite P's code, run both: Q's block
  is not compiled again and P's runs the new code, compiled and
  interpreted agreeing (same.rs style). Needs a count of compiles the
  test can read. Fails today (full flush).
- **An exec on one hart does not discard unrelated blocks on others**
  (parallel tests/jit.rs): harts 1 and 2 run a compiled loop on page Q;
  hart 0 rewrites code on page P, which they decoded earlier and do not
  run; harts 1 and 2 compile nothing more and their compiled counts keep
  rising. Fails today. In PR 2, the same with Q compiled once for both.
- **Self-modifying code:**
  - same.rs `rewritten_code_runs_as_rewritten` and packed.rs
    `a_compiled_store_over_decoded_code_counts_a_code_write` pass
    unchanged;
  - a compiled loop that stores over a later instruction of its own
    page runs as the interpreter does;
  - a block on Q that jumps into P after P is rewritten runs P's new
    code, and Q's block is kept;
  - a frame rewritten with other code at the same addresses (same key)
    runs the new code;
  - threads: `fence_i_after_another_harts_code_write_runs_the_new_code`
    (tests/jit.rs) passes unchanged through all three PRs. So did
    port_like.rs `fence_i_drops_compiled_code_the_best_effort_missed`
    through PR 2; in PR 3 its run-count line changed (a mismatch
    retires the set and interprets that pc this time, where the empty
    store used to compile it at once, so the run after the `fence.i`
    is interpreted if the JIT leaves it), its guard, that the new code
    ran, did not, and it must still fail with the revalidation
    removed.
- **PR 2:** the Miri model of reclamation above; a threaded test where
  one hart rewrites a page again and again while others run its
  compiled loop, every hart's results checked
  (`a_page_rewritten_again_and_again_while_others_run_it`); harts
  running one loop compile it once (`harts_running_one_loop_compile_it_once`);
  a hart started after another ran the code compiles none of it
  (`a_hart_started_after_another_ran_its_code_compiles_none_of_it`);
  two JITs on one store compile a loop once, and a module is freed only
  after its last holder lets go (#206) (tests/shared.rs); a set made
  before a write is neither compiled into nor run from by a JIT new to
  its page (tests/shared.rs, tests/port_like.rs); the release
  guest-litmus guard, at most one interpreted instruction per 100 tries
  for each hart, which found the decline-on-busy design's cost
  (Decided, 3).
- **PR 3:**
  - a `fence.i` on one hart leaves the store: another JIT on the same
    store, and the fencing one, find its block with no new compile
    (port_like.rs `a_fence_i_keeps_the_store`);
  - port_like.rs `fence_i_drops_compiled_code_the_best_effort_missed`
    passes, and fails with the revalidation removed (the old block
    runs after the `fence.i`);
  - a block whose words changed with no counted write is not taken
    after a `fence.i`, its set is retired, and the next compile runs the
    new code (port_like.rs, scripted);
  - a block another hart compiled from old words, found by a hart that
    has fetched the new ones, is not taken (port_like.rs or shared.rs);
  - a block found in a set older than a write counted on its page is
    not taken though its words match the hart's, so the revalidation
    passes and only the page's count shows the write (port_like.rs
    `a_found_block_in_a_set_older_than_a_counted_write_is_not_taken_though_its_words_match`):
    it fails with PR 2's found check removed, which the named PR 2 test
    (`a_jit_takes_no_block_older_than_a_write_it_has_seen_from_a_set_it_made`)
    no longer does, the revalidation catching its case too;
  - threads: harts that each `fence.i` between runs of one loop compile
    it once (`harts_that_fence_between_runs_of_a_loop_compile_it_once`,
    tests/jit.rs), and
    `fence_i_after_another_harts_code_write_runs_the_new_code` passes.

## What changes elsewhere

- platform.md, "Code written at run time" and the JIT bullet under
  `run --threads` (a code cache of its own, today): done in PR 2.
- jit/src/lib.rs's crate doc ("all are dropped when a store hits
  decoded code").
- CONTEXT.md, an entry per PR; AGENTS.md's table if test files are
  added.
- tests/clif/packed.clif: the mark check's count load moves (PR 1).

## Risks

- **Marks that never go stale.** With per-page currency, a page that
  once held code keeps its marks until it is written over one. On
  `TryteRam` such a page keeps sending compiled stores to the core
  (`page_ptr`), where today the next code write anywhere set it free;
  the rounds benchmark would show it (REASONED).
- **Module count.** A module a code page; a page's module is made again
  each time the page is written and compiled. If module setup is not
  cheap, compile cost per exec rises (REASONED; PR 1 measures it).
- **PR 2's reclamation** is new shared structure. As built its one
  `unsafe` is `free_memory`, reached only by the last `Arc<Code>`'s drop,
  and the Miri model checks the free.
- **A hart waiting on a compile.** A visit to a key being compiled
  blocks the hart for that compile (about 0.5 to 1 ms each) and any
  compiles of the same page ahead of it on the module's lock, without
  looking at its interrupt lines or the halt (REASONED; at base the hart
  compiled the key itself, blocked the same way for one compile; the
  Task 5 measurement will check the queue).
- **Measurements on this host** follow how many threads are busy (the
  issue's 2P+4E finding); ratios between builds are fair, absolute
  6-hart figures are not portable.

## Left to the builder

- Names: the page count, the `Ram` and `JitMemory` method, the page
  code set.
- Whether `Ctx::code_writes` stays once the lowering stops reading it.
- Where PR 2's store lives (detrytus-parallel or detrytus-jit) and its
  map's shape. Built: detrytus-jit, sharded by page.
- Whether a page's visits are dropped with its blocks (recommended:
  yes, they counted code that is no longer there).
