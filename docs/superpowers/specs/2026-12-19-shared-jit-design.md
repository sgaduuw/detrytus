# Compiled code that survives a program start, shared between harts: design (#203)

Status: draft for the owner's approval, 2026-12-19. Design only: no code,
builds or timing runs went into it. Labels: **MEASURED** (a figure from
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
- one compiler per key (a claim, then publish); the others interpret
  meanwhile;
- reclamation: a page's code may be retired while another hart is
  running it, so its module is freed only once every hart has passed a
  point where it holds no pointer into it (below);
- an instruction synchronisation barrier on a hart's first use of a
  block another thread compiled (fact 4): `isb` on arm64; on x86-64 the
  cross-modifying-code protocol asks for a serialising instruction
  (REASONED, Intel SDM);
- `unsafe impl Send` and `Sync` for blocks, whose `tlut` tables are
  `NonNull` (#173), with a Miri model of the reclamation;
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
   machine.rs:236) (TRACED).
3. **PR 3, `fence.i` by revalidation**, before trylobite#278 lands.
   Today `fence.i` drops all the hart's compiled code (and with A it
   would make that hart ignore the shared cache). Each block keeps the
   words it was gathered from; after a `fence.i` the hart compares a
   block's words with RAM on its first use of it, keeps it if they
   match, and if not, counts a code write on that page, so every hart
   drops it. That is exact for the contract: after the fence's Acquire,
   those loads see what a re-decode would (REASONED). trylobite runs no
   `fence.i` yet (trylobite#278 open, TRACED), so nothing pays for the
   full drop today.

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

- A machine-wide store of page code sets (physical page, its count,
  module, blocks with their visit counters) under a lock, in
  detrytus-parallel or the JIT crate behind a type the Port names.
- Each hart: a lookaside from key to block, with the page count it was
  checked at; misses go to the store. A visit to code not yet compiled
  adds to the key's shared counter; the hart whose visit makes it hot
  claims the key and compiles it into its page's module, holding that
  page's lock, then publishes it.
- Each hart thread has a slot, its own cache line, saying which count
  it has synchronised its lookaside to, or that it is parked.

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

**PR 2 (shared cache).** B's lookaside may point into P's module when
P's code set is retired. The argument:

1. P's set is retired by the first hart to find it stale, under the
   store's lock: unlinked, then the retire epoch is incremented (AcqRel)
   to E, and the set is freed once every slot reads at least E or
   parked (Acquire loads). The retiring hart read P's new count before
   its increment.
2. A hart publishes its slot (Release) only at a block-entry sync,
   after dropping stale lookaside entries, with the retire epoch it
   loaded (Acquire) before checking them. If that load read E or later,
   the retiring hart's read of P's new count happens before this hart's
   reads, so by read-read coherence it sees the new count and drops P's
   entries (REASONED).
3. B is inside P's block, so B has not synchronised since entering it;
   its slot is below E and P's module is not freed. B finishes the
   block, syncs, drops P, publishes; then the module can go.
4. A parked hart is marked so with a Release store before it parks, and
   resynchronises before its first block after waking, so a parked
   hart does not hold frees back and a waking one does not use a freed
   block.
5. A published block becomes visible through the store's lock (or a
   Release store and an Acquire load), after Cranelift's instruction
   cache clean on the compiling thread; the using hart then runs the
   architecture's instruction synchronisation once before its first
   call of that block (fact 4).

This is the part to model before building: a Rust model of the store,
slots and retire epoch, with stand-in blocks, under Miri, where a free
too early is a use after free Miri reports, and checked to fail with
step 2's Acquire or step 3's slot check removed.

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
    (tests/jit.rs) and port_like.rs
    `fence_i_drops_compiled_code_the_best_effort_missed` pass unchanged
    through all three PRs; in PR 3 the second must still fail with the
    revalidation removed.
- **PR 2:** the Miri model of reclamation above; a threaded test where
  one hart rewrites a page again and again while others run its
  compiled loop, every hart's results checked; a hart restarted by
  hot-plug runs compiled code without compiling.

## What changes elsewhere

- platform.md, "Code written at run time" and the JIT bullet under
  `run --threads` (a code cache of its own, today).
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
- **PR 2's reclamation** is new shared, unsafe structure; the Miri model
  comes first.
- **Measurements on this host** follow how many threads are busy (the
  issue's 2P+4E finding); ratios between builds are fair, absolute
  6-hart figures are not portable.

## Left to the builder

- Names: the page count, the `Ram` and `JitMemory` method, the page
  code set.
- Whether `Ctx::code_writes` stays once the lowering stops reading it.
- Where PR 2's store lives (detrytus-parallel or detrytus-jit) and its
  map's shape.
- Whether a page's visits are dropped with its blocks (recommended:
  yes, they counted code that is no longer there).
