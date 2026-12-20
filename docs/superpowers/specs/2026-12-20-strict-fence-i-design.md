# Strict `fence.i`: code is seen only after the hart fences

Date: 2026-12-20. For sgaduuw/trylobite#278. Status: proposed.

## Intent

trylobite#278 adds the `fence.i` its kernel owes the ISA. Before a hart
runs text written since it last ran that slot, it must fence (isa.md 5.5,
7.12). Today nothing can show the fence is missing. In rounds mode every
hart sees every code write at once, and in parallel mode the best-effort
invalidation nearly always hides the gap. trylobite needs a test that
fails without the fence and passes with it, every run.

The fix is an opt-in run option. Under it, a hart keeps the instructions
it has decoded until its own `fence.i`, as a real non-coherent
instruction cache would. That gives a deterministic test in rounds mode.

## Goals

- **`run --strict-fence-i`.** A hart drops its decoded code only when it
  runs `fence.i`, or when its decode cache reaches its cap (an
  eviction, which the ISA allows). A code write by another hart, by the
  hart itself, or by a device no longer clears it.
  - A word the hart decoded keeps its old instruction until then.
  - A word it never decoded is read from RAM, so it is new.
  - The decode cache is keyed by physical address, so staleness
    survives remapping, new ASIDs and `fence.vm`, as a physically
    indexed cache's would.
- **Rounds mode stays deterministic.** The rule depends only on the
  hart's own `fence.i` history and the cap.
- **trylobite#278 lands with a test that needs no particular hart.** At
  1 hart: A runs from a page and exits, the kernel copies B into that
  page, and the same hart dispatches B. Without the fence, B runs A's
  old code.

## Non-goals and anti-goals

- **Not the default.** Default runs keep instant invalidation, and
  their speed (detrytus limitless).
- **No JIT under strict.** Rounds mode has one JIT for every hart, and
  its lookaside is not per hart. Under strict, a hart could run another
  hart's version of a page: stale code after a fence, or new code
  before one, which would let trylobite's test pass without the fix.
  Making the JIT per hart (one `Jit::sharing` per hart over one store,
  as parallel mode does) is deferred until a strict run needs the speed.
- **No `--threads` support yet.** It would fall out cheaply, but the
  host schedule decides when the case happens, so it gives no
  deterministic test.
- **Anti-goal:** any cost on the default path beyond noise. The only
  change there is one flag test on the cold fetch path, taken when the
  code-write count has moved.

## Approaches considered

- **(chosen) Strict refuses the JIT.** The rule lives in the
  interpreter's cold fetch path only, and the JIT is untouched. It is
  small and obviously right, and complete for what it is for: a
  correctness test.
- **One JIT per hart under strict.** Strict runs keep full speed. But
  the rounds path would have to run the JIT's stale-code look
  (`STALE_CODE`), which it skips today, and that cost would need
  measuring with matched builds. Deferred.
- **Forget the lookaside whenever the running hart changes.** This is
  less code than one JIT per hart, but costs a re-find and check of
  every block on each switch, and adds a rule of its own. Not chosen.

Eelco chose the first (2026-12-20).

## Design

**Core (`rust/core`).**
- `Bus` gets a `strict_fence_i: bool` field, beside `latency`, which
  `main.rs` already sets on the bus. It defaults to false.
- `Memory::fence_i` on `Bus` returns that field, true under strict.
  `Hart`'s `FenceI` arm then clears the decoded code and counts a drop,
  as on a `Port`.
- `Hart::fetch_miss`, the branch taken when the count has moved
  (`hart.rs:811-820`): under strict, take the new count and the Acquire
  fence, but do not clear. A new `Memory` method gives the flag, read
  only on this cold path. Its default is false, so `Port` and test
  memories are unchanged.
- The cap clear stays as it is: an eviction the ISA allows.
- Own stores, other harts' stores, and DMA (`dma_in`, `dma_page_in`)
  all count a code write as today. Strict changes only who drops on a
  count, not the counting.

**CLI (`rust/cli`).**
- `run --strict-fence-i` is a plain flag. There is nothing else to
  choose, so no valued form.
- It is refused, with a one-line reason as `threads_refusals` gives:
  - with the JIT on: "pass --no-jit with --strict-fence-i: the JIT's
    lookaside is shared by all harts";
  - with `--threads`.
- It is set on the machine's bus as `latency` is (`main.rs:522`).
  `debug` does not take it (the builder may add it if `restart` makes
  that free).

**Docs.**
- platform.md Options: a paragraph modelled on `--device-latency`.
- The mode table row "Code another hart wrote": a note for strict.
- "Code written at run time": one paragraph.
- isa.md 7.12's last sentence: name the option as the way to see the
  contract enforced.
- A CONTEXT.md entry, and AGENTS.md if its tables list run options.

**Tests (detrytus).**
- Core unit tests, on both RAM layouts. Under strict:
  - a hart keeps a word it decoded across another hart's store, its own
    store, and a DMA page-in, until its `fence.i`;
  - after the fence, it reads the new word;
  - a word it never decoded reads new at once.

  Without strict, today's behaviour is pinned unchanged. Each test must
  be watched failing first.
- CLI: the two refusals (golden transcripts or the `main.rs` tests), and
  a multi-hart rounds run under strict that the same program gives
  differently without the fence.
- Conformance: a `strict_fence_i` case key (README key table) and a case
  where a store over run code is seen only after `fence.i`, if the
  harness takes the key cheaply. Otherwise the core tests carry it.

**Measured before merge.** trylobite's `make benchmark` in rounds mode,
with matched builds: identical steps, and host instructions within noise
(`/usr/bin/time -l`).

## trylobite#278 (after this lands, then a pin bump)

- **`kernel/trap.s` `resume`:** a `fence.i` inside the existing epoch
  branch, beside `fence.vm zero, t2`. It reuses the slot epoch, which
  `mm::claim` bumps before spawn, `spawnw`, `spawnas` and `loadw` copy
  any text. The child becomes runnable (`ready`) only after the last of
  it. These are the only paths that write executable text: there is no
  exec in place, no loader, no JIT and no signal trampoline (TRACED).
  - A new thread claims a slot of its own, so each hart's first run of
    it costs one extra fence.
  - The kernel lock orders the writing hart's stores before the running
    hart's `fence.i`.
- **Test, `tests/test_spawn.py`,** beside the slot-reuse `fence.vm` test.
  - It runs under `--strict-fence-i --no-jit`, which needs the harness
    to pass extra detrytus options.
  - A runs from user page P and exits, and B is spawned until it lands
    on P. As `test_a_recycled_page_table_starts_empty` does, it asserts
    the precondition that B's `PCB_USERPG` is A's. The free list is LIFO
    and A's image pages are freed first, so the program sizes must make
    P come back to B's text.
  - B prints its own line, A's code a different one.
  - Without the fence it fails at 1 hart. The autouse fixture also runs
    it at 3 harts, where it must pass.
- **Docs:** `docs/kernel.md` (dispatch), `trap.s`'s comment on `resume`,
  and CONTEXT.md.
- **`make benchmark` in rounds mode:** within noise.
- **Afterwards:** detrytus platform.md:613-615 says trylobite does not
  fence yet. A one-line detrytus doc fix once #278 merges.

## Left to the builder

- The `Memory` method's name, and whether the flag reaches `fetch_miss`
  through it or through `Hart` state set at start. The method is
  preferred: hot-plug and starts would otherwise each have to set it.
- Whether the conformance key is cheap enough to add.
- The exact wording of the refusal messages.
