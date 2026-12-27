# Emulator platform

What the emulator puts around the CPU. The ISA leaves these choices to
the platform (`isa.md` 8.5 and 12.3).

## Memory map

| Physical page | Contents |
|---------------|----------|
| 0 | boot page: the program is loaded here and runs from address 0, or, with a disk and no program, the boot ROM (Booting from a disk, below); read and execute only |
| 1 .. 59049 | RAM (`--ram-pages` changes the count, up to 193,710,244; the RAM size register reads it) |
| -1 | console |
| -2 | power control |
| -3 | hart controller: one slot per hart (Harts, below) |
| -4 | hart controller: this hart's slot, group send, events |
| -5 .. -12 | reserved for more harts |
| -13 | interrupt controller (Device interrupts, below) |
| -14 | block device (The block device, below) |
| -15 | binary floating point coprocessor (below) |
| -16 | network device (The network device, below) |

A page is 19,683 trytes centred on a multiple of 19,683, so page `p`
spans `p·19683 − 9841` .. `p·19683 + 9841`.

RAM can be any number of pages from 1 to 193,710,244, (3¹⁸ − 1) / 2:
every positive page number, up to the top of the address space. The
emulator allocates a page's host memory the first time something writes
to it, so a large machine costs only what its programs use, and
`detrytus run` and `detrytus debug` give a machine 59,049 pages (3¹⁰,
about 1.16 billion trytes) unless `--ram-pages` says otherwise. Software
learns the size from the RAM size register rather than being built for
one machine. The loader may place data in
RAM pages too; only the program writes are checked.

## Devices

| Address | Register | Behaviour |
|---------|----------|-----------|
| −19683 | console out | writing a Unicode code point prints it |
| −19680 | console in | reading returns the next input code point, or a negative state when there is none (Console input states, below; test the sign: a code point is never negative) |
| −19677 | console rows | read-only: the rows of the terminal the console is shown on, or 0 if not known (The console's size, below) |
| −19674 | console columns | read-only: its columns, or 0 if not known |
| −39366 | power off | writing any value stops the machine; the value becomes the exit code |
| −39363 | RAM size | read-only: how many RAM pages the machine has (pages 1 to N are RAM); writes are ignored |
| −39360 | clock | read-only: the real-time clock, whole seconds since 1970-01-01 00:00:00 UTC; reading it latches clock micros (The real-time clock, below) |
| −39357 | clock micros | read-only: the microseconds, 0 to 999,999, past the second this hart's last read of clock gave |
| −39354 | monotonic | read-only: the monotonic clock, whole seconds since the machine started; reading it latches monotonic nanos (The monotonic clock, below) |
| −39351 | monotonic nanos | read-only: the nanoseconds, 0 to 999,999,999, past the second this hart's last read of monotonic gave |

Console input is the text `--input FILE` names, queued before the
first step, plus whatever the debugger's `input` command adds, or, with
a live console (`run` at a terminal, or `--live`), what is typed, as it
is typed. Once it is used up, reads say whether more may come (Console
input states, below). With `--input` a run's input is fixed in advance,
so runs stay deterministic and nothing waits for a person to type.

### The console's size

The console has a size, as a virtual console does: two read-only
registers say how many rows and columns of characters the terminal
showing it has, so a program can lay out a screen to fit. Both read 0
when the size is not known, and software then picks its own (24 by 80
is the usual guess). `run --console-size ROWSxCOLUMNS` sets them; a
live console on a terminal without that flag follows the terminal,
asking `stty size` at the start and every half second, so a window
made larger or smaller shows within a second. Nothing interrupts on a
change: a program reads the registers when it draws. Without a
terminal and without the flag (`--input`, a pipe, the debugger) they
read 0, so runs stay deterministic.

## Time

This section is rounds mode, the default. Parallel mode (`--threads`)
counts microseconds of host time instead (Rounds and parallel mode,
below).

`time` advances by one per step, so runs are deterministic. `wfi` skips
`time` forward to the earliest enabled timer compare, since a lone hart
has nothing else to wait for.

The clock is a 54-trit count that software reads as two words (`time`
and `timeh`, `isa.md` 8.2), and a timer compare is two words too. The
machine holds it in an `i64` that stops at 3^39 - 1 ticks (`TIME_END` is
3^39, about 4.05 x 10^18), every advance saturating there, a guest
skipping to a compare just below it included: at the million ticks a second of a live console's idle
time that is about 128,000 years, at one tick per step and a hundred
million steps a second about 1,300 years. A compare value or `wrs`
deadline at or beyond it is never reached, and the idle skip leaves it
out. Before 0.13 the clock was compared as it grew, against compare
values limited to one word, so a timer stayed pending for good once
`time` passed +H27 (3,812,798,742,493 ticks, about 44 days of idle
time at that rate).

With several harts, each step is a round: `time` advances by one, then
every running hart takes one step, in hart-number order, so every hart
reads the same clock and runs stay deterministic. A hart started during
a round first runs in the next one. `--max-steps` and `--stats` count
rounds. With one hart this is the same machine as before.

A block operation (isa.md 7.14) takes a pending, enabled interrupt
within one page, 19,683 trytes, of progress: that is the bound 7.14
leaves to the platform.

`wfi` waits: the hart sits rounds out until an interrupt is pending and
enabled in its `ie` (in either bank, whatever the rings and `IE` bits).
`wrs` waits the same way, and also ends once the hart's reservation is
gone (a store by another hart or a device) or `time` reaches its
deadline; with no reservation it does not wait at all. When every
running hart is waiting, time skips forward to the earliest moment one
could wake: an enabled timer compare, a `wrs` deadline or a scheduled
hot-plug change. If nothing could ever wake them, they all return from
`wfi` at once, which the ISA allows.

With a live console (`run` at a terminal, or `--live`) that skip takes
real time. The clock stays where it is while `run` waits for a key, a
frame the network link announces, or the moment the harts wait for,
whichever comes first; then it moves on by the real time that passed, a
microsecond a tick, but never past that moment, so a timer waited for
is never early by more than a tick for each wake (the round that found every
hart waiting counts one, as every round does). A program that sleeps a million ticks then sleeps about a
second, as a person watching expects, rather than not at all. Only what
the program asked to wait for (a timer compare, a `wrs` deadline, a
hot-plug change) and what the outside world brings (a frame, a key)
take real time. The machine's own work does not: a skip to a block
command or a send finishing goes by at once, and so does whatever falls
due on the way while one is in flight (the link's looks, a timer
compare, a `wrs` deadline, a hot-plug change), as the device would be
done by then on a real machine running flat out; that clock runs ahead
of real time, as it does while a hart runs. A link that announces its
frames (`--net user` and `udp:` on a unix host) is looked at in the
round after it does, so an idle machine with nothing else to wait for
sleeps until a frame or a key comes, and wakes for a frame as soon as
the host wakes `run`. `--net loop` announces too, but its frames come
only as a send finishes, when it is looked at; empty, it can bring
nothing, so an idle machine with it stalls as with no link (below). A link that does not announce
(where its thread cannot start) is waited for until its next look, as
below. With nothing to wait for and no such link, `run` waits up to
20 ms for a key and every waiting hart returns from `wfi`, as above.
Running, the clock still moves one tick per step, however fast that is;
a run with `--input` skips at once, as before, and stays deterministic.

## The real-time clock

`time` counts steps, which says nothing about the time of day. The
real-time clock does: two read-only registers in the power page give
Unix time, seconds since 1970-01-01 00:00:00 UTC, and the microseconds
past that second. There are no time zones and no leap seconds in it, as
in Unix time; turning seconds into a date is software's job.

- **Reading.** Load clock, then clock micros. Reading clock latches the
  microseconds of the same moment for the hart that read it, so the
  pair is consistent however a second turns over between the loads, and
  harts reading at once do not disturb each other's latch. Clock micros
  before a hart's first read of clock is 0. The seconds are rounded
  down, so the microseconds are never negative, before 1970 too.
- **Where the time comes from.** By default the host's clock, read at
  each access. `run --clock SECONDS` (and `debug --clock SECONDS`)
  instead starts the clock SECONDS after the epoch at tick 0 and moves
  it a microsecond a tick, the rate a live console waits over idle time at,
  so a run that reads it is still the same every time.
- **Writes are ignored.** Setting the time of day is the operating
  system's business: it keeps its own offset from the clock.

`examples/clock.s` reads and prints it.

## The entropy source

The `entropy` CSR (isa.md 8.2, ring 0, read-only) gives a fresh random
word at each read.

- **Where the words come from.** By default the host's own random
  source, `/dev/urandom`: each word is 27 random trits, every one of
  the 3^27 values as likely as any other, so an operating system can
  make keys from it (trylobite's ssh does).
- **`run --seed N`** reads a seeded stream instead, the same every run
  for the same N: Mersenne Twister, 48 bits a read wrapped to a word,
  as the Python core read it. It is for repeating a run, and is no use
  for keys, since a few of its values give the rest away. Each hart
  has its own stream, seeded from N. `debug` always reads the stream
  seeded with 1.

`examples/entropy.s` reads and prints three words.

## The monotonic clock

The real-time clock follows the host's, which a person or NTP can set
back or forward, and an operating system adds its own offset to it. To
measure how long something took, software needs a clock that only moves
forward at a steady rate: the monotonic clock, two read-only registers
after the real-time clock's, whole seconds since the machine started
and the nanoseconds past that second.

- **Reading.** As with the real-time clock: load monotonic, then
  monotonic nanos. Reading monotonic latches the nanoseconds of the
  same moment for the hart that read it; monotonic nanos before a
  hart's first read of monotonic is 0.
- **Where the time comes from.** By default the host's monotonic clock
  (Rust's `Instant`), from when the machine was made, so setting the
  host's time of day does not move it. With `--clock SECONDS` it is
  `time` instead, a microsecond (1,000 nanoseconds) a tick, so runs
  stay deterministic.
- **Writes are ignored.**

Unlike `time`, which counts steps and runs as fast as the emulator
does, the monotonic clock is real time.

## Harts

isa.md 5.6 describes harts; this is the reference platform's side.

The platform allows up to 729 harts, numbered −364..+364, one 27-tryte
slot each in page −3. `run --harts N` (default 1) makes N harts present
at reset, numbered outward from 0: 0, −1, +1, −2, +2, and so on, so 3
harts are a triad, 9 the middle nine, 27 the middle 27. Pages −5..−12
are reserved so a later platform can grow past 729.

`examples/harts.s` starts the two other harts of a triad and greets them
by message.

### Per-hart slots (page −3)

Hart `h`'s slot is centred on `S = −59049 + 27·h`. Every register is one
word, centred on the address given.

| Address | Register | Access | Behaviour |
|---------|----------|--------|-----------|
| S−12 | STATE | ro | −1 absent, 0 stopped, +1 running |
| S−9 | START_PC | rw | where the hart starts |
| S−6 | START_ARG | rw | put in `a0` when it starts |
| S−3 | CONTROL | wo | +1 starts a stopped hart; −1 stops the hart writing it (own slot only) |
| S | SEND | wo | queues the word, which must be 0 or more, in hart `h`'s mailbox |
| S+3 | RECEIVE | ro | own slot only: takes the oldest message, or reads `MAILBOX_EMPTY` (−1) if there is none |
| S+6 | COUNT | ro | messages waiting, 0..9 |
| S+9, S+12 | — | — | reserved, read 0 |

- **Starting.** Writing +1 to CONTROL of a stopped hart starts it in the
  reset state of isa.md 5.4: ring +1, `pc` = START_PC, `a0` = START_ARG,
  other registers 0, CSRs at reset values, an empty TLB and mailbox, no
  reservation. Writing +1 to a running or absent hart does nothing.
- **Stopping.** A hart writing −1 to its own CONTROL stops at once; its
  registers, TLB, reservation and messages are discarded. Writing −1 to
  another hart's CONTROL does nothing: removal is cooperative.
- **Mailbox.** Nine words deep. A SEND is accepted only if hart `h` is
  running, its mailbox has room and the word is 0 or more; otherwise it
  is rejected and the word is dropped. Messages are never negative, so
  RECEIVE's negative `MAILBOX_EMPTY` cannot be mistaken for one: a
  receiver tests the sign (`bltz`), never the number. The result of the hart's last send, to any slot or
  group, is in LAST (below), so a sender checks it when delivery
  matters; a send never fails silently.
- **Doorbell.** Hart `h`'s software interrupt (cause −3, `ip` trit 3)
  is pending while COUNT > 0, ORed with the bit software can set
  itself. Reading RECEIVE until it is empty clears it. It appears in
  ring +1's `ip`, or ring 0's when `ideleg` trit 3 is `+`.
- **Own slot only.** RECEIVE and CONTROL −1 act only from the hart that
  owns the slot; from another hart a read of RECEIVE gives
  `MAILBOX_EMPTY` and takes nothing.
- **Ordering.** The slots are MMIO: a sender fills any shared buffer,
  then `fence w, o`, then SEND; a receiver reads RECEIVE, then
  `fence i, r`, then reads the buffer.

### This hart, group send, events (page −4)

Page −4 is centred on `C = −78732`. Its middle 27 trytes, `C−12 .. C+12`,
are a window onto the slot of whichever hart accesses them, so code can
reach its own mailbox without computing its address from `hartid`.

| Address | Register | Access | Behaviour |
|---------|----------|--------|-----------|
| C−12 .. C+12 | own slot | as above | the accessing hart's slot in page −3 |
| C+27 | TARGET | rw, per hart | a hart number naming a subtree |
| C+30 | SPAN | rw, per hart | `k`, 0..6 (a write outside is clamped): the subtree is every hart whose number agrees with TARGET except in its lowest `k` trits |
| C+33 | GSEND | wo | sends the word, 0 or more, to every running hart in the subtree except the sender; a negative word reaches none and is a refusal |
| C+36 | LAST | ro, per hart | the last send's result: +1 accepted by all, −1 refused by at least one, 0 none yet |
| C−27 | HARTS | ro | slots on this platform: 729 |
| C−30 | EVENT_HART | rw | the hart that receives hot-plug events; 0 at reset |
| C−33 | EVENT | ro | takes the oldest hot-plug event: `kind + 3·h`, 0 if none |

- **Groups.** With SPAN `k`, TARGET `t` names the `3ᵏ` slots whose
  numbers agree with `t` above trit `k`: SPAN 0 is hart `t` alone, SPAN 1
  its triad, SPAN 2 its nine, SPAN 6 every hart. A group send skips
  absent and stopped harts without counting them as refusals; a full
  mailbox among the running ones is a refusal, and that hart gets
  nothing while the others still receive the word.
- **Hot-plug events.** Kind +1: hart `h` has been added and is stopped,
  ready to start. Kind −1: removal of hart `h` is requested; the kernel
  moves its work away and the hart stops itself, and the platform
  removes it as it stops. A hart already stopped when removal is asked
  for goes at once (the event still says so). Hart 0 cannot be removed.
  A hart added again while its removal still waits for it to stop is
  kept: it stops as asked, stays present (STATE 0), and its kind +1
  event comes then, so the kernel starts it as any added hart. A second
  removal before it stops withdraws that, and it goes.
  The external interrupt (cause −2) of hart EVENT_HART is pending while
  events are queued, in ring +1's `ip` or ring 0's as `ideleg` trit 2
  says.
- **Scheduling hot-plug.** `run --plug TIME:HART` adds a hart and
  `--unplug TIME:HART` asks for one to go, when `time` reaches TIME, so
  runs stay deterministic. Each may be given more than once.

## Rounds and parallel mode

`run` steps the harts in rounds (Time, above) on one host thread. Rounds
are the default and stay deterministic: a run with `--input`, `--clock`
and `--seed` and no outside link repeats exactly, which the golden
transcripts, the debugger and `--max-steps` depend on. They also use
one host core however many harts there are, so more harts only split
it.

**Parallel mode**, `run --threads` (#114), runs each running hart on a
host thread of its own. It is opt-in, and needs neither `--live` nor a
terminal: `--input` works as in rounds mode (Options, below). #114
first said "live only"; that was dropped (CONTEXT.md, #114 stage 3),
since the clock is the host's either way. This section is its
contract: what a guest may rely on in either mode, and what rounds mode
gives beyond the ISA that parallel mode does not. Code written to
isa.md runs in both, except the epoch case under Reservations, where
parallel mode keeps isa.md 5.5's atomicity axiom and 7.9's `wrs` rule
in practice, not provably. Code that leans on one of rounds mode's
extras may fail in parallel mode, rarely and not reproducibly, so the
parts below say what to rely on instead.

| | Rounds mode (default) | Parallel mode (`--threads`) |
|---|---|---|
| Memory order | sequentially consistent | isa.md 5.5's model only |
| `fence`, `aq`, `rl` | nothing to order | host barriers |
| `sc` after the hart's own store to the reserved word | can succeed | may fail |
| `sc` after its address moved to another physical word | stores to the new word | fails |
| Code another hart wrote | seen at once (under `--strict-fence-i`, a word a hart decoded is seen only after its `fence.i`) | seen after `fence.i`; sooner only as a best effort |
| A page-table entry another hart made valid (isa.md 9.7) | seen by the next walk | seen once the host's memory shows the store: each walk reads each entry afresh, an acquire load of the word |
| `time` | the round count | microseconds of the host's monotonic clock |
| Block and network commands | finish after their stated rounds (by default; `--device-latency`, Options) | finish after parallel mode's own figures, in microseconds of host time (by default; Time and devices) |
| `wfi`, `wrs` | sit rounds out; time skips when every hart waits | the host thread sleeps until woken |
| The same run every time | yes | no |
| `--max-steps`, `--trace`, `--mix`, `--profile` | yes | refused |
| `--stats` | a count of rounds and the exit status | wall time, the exit status, and each hart number's `instret`, how much of it ran compiled, and its JIT's blocks compiled and dropped |
| The JIT | on unless `--no-jit` | on unless `--no-jit`, a lookaside on each hart's thread over one store of compiled code |
| `debug`, the WebAssembly module | always | not available |

### Atomicity

Both modes keep isa.md 5.5's single-copy atomicity:

- **A word access is atomic.** Every word access is aligned, since a
  misaligned one traps (isa.md 5.2), which is what lets parallel mode
  keep each word in one host atomic.
- **A tryte access is atomic**, also while other harts store to the
  other trytes of its word: a tryte store never loses a neighbour's.
  `detrytus ll`'s lock-free Relaxed load depends on this (docs/rust.md,
  Atomics).
- **AMOs are atomic**, against each other and against plain stores.
- **Binary loads and stores (isa.md 7.8) and block operations (7.14)
  are atomic per tryte only.** Another hart may see some trytes of a
  `bst` or a `tmove` written and not others, and a word `wsum` reads may
  mix old and new trytes. Data shared across harts this way needs a lock
  or a flag with the ordering 5.5 asks for.

In rounds mode no other hart runs during a hart's step, so a binary
store may look atomic as a whole. That is not promised.

### Fences

In parallel mode `fence pred, succ` and the `aq` and `rl` trits order
accesses as isa.md 5.5 says, on host memory: a `fence` is a host
barrier, the weakest that orders its sets. An `lr` is a full host
barrier, then a sequentially consistent host load of the word, or a
compare-and-swap when the word has no epoch yet; the barrier is there
because the load alone would let the hart's earlier stores pass it,
against rule 4 for an `lr` with `rl` (CONTEXT.md, #114 stage 3). An
`sc` and the AMOs are sequentially consistent host read-modify-writes,
which on x86-64 and on arm64 with LSE (ARMv8.1 and later, every Apple
silicon Mac) also keep the hart's earlier stores before them and its
later loads after them: the hardware promises that, not Rust's memory
model. Each of the three thus orders at least as much as any `aq` or
`rl` asks, whether or not it carries one. On older arm64 an AMO or `sc`
is a load-acquire, store-release exclusive pair, and a later plain load
may take its value before the pair's store is seen, so the `aq` of an
AMO or `sc` is not kept there. Parallel mode does not target arm64
without LSE for now. Compiled code on packed RAM runs a `fence` in
place, through the same call the interpreter makes: the host barrier
above in parallel mode, nothing in rounds mode. On tryte RAM a
compiled block ends before a `fence` and the interpreter runs it.
That rounds mode orders nothing for a `fence` is right only because it
is sequentially consistent, so there is no reordering to prevent. Code that works in rounds mode with a fence
missing can fail in parallel mode.

Beyond the AMOs and `sc`, some of what a `fence` orders in parallel
mode is the hardware's too. A `fence` that needs no full barrier is a
Release or an Acquire host fence, and Rust's memory model, which the
emulator is written to, does not make those enough for every shape
isa.md 5.5 forbids. x86-64 and arm64 keep all of these, and they are
the hosts parallel mode targets:

- **IRIW**, two harts that each read two words written by two others,
  with `fence r, r` between their loads, rests on the host being
  multi-copy atomic: a store one other core sees, every core sees.
- **2+2W** with `fence w, w` on both harts, **S** and **R** with
  `fence w, w` on the writing side, and **LB** with `fence r, w`, rest
  on a Release host fence keeping the hart's earlier accesses before
  its later stores for every core: arm64's is `dmb ish`, and x86-64's
  TSO keeps every order but a store's before a later load. Rust's
  model orders them only for a hart that reads one of those stores and
  then acquires.
- **Dependencies** (isa.md 5.5 rule 7), address, data and control: Rust
  has no consume ordering, so they hold because the host keeps the
  order of a load and the accesses whose address, value or branch the
  interpreter derives from it.

Making the fence shapes Rust's own would take a full host barrier for
every `fence`, an `mfence` on x86-64 for each. Making the dependencies
Rust's own would take no fence but an Acquire load for every guest
load, since any of them may feed an address, a value or a branch. The
cheaper host ordering is kept (CONTEXT.md, #114 stage 4). Miri checks
code against Rust's model, so it can judge only the shapes that model
forbids too, and parallel mode's litmus tests
(rust/parallel/src/tests/litmus.rs) skip the rest under it: those
above, and an AMO keeping the hart's store before its later load.

The same litmus table also runs as guest programs, each hart's shape
compiled (litmus/guest.rs), so the accesses that race are compiled
code's loads, stores and fences, as a program makes them under
`--threads`. Interpreted, a guest shows no reordering on the hosts
measured: the interpreter's work between two accesses hides it. Each
case also checks that its harts ran next to nothing interpreted: at most
one instruction per 100 tries, where a shape not compiled would cost
several a try. `fence.i` and a page walk have no guest form, so the
`fence.i` case and the two page walk cases run at the Port only
(CONTEXT.md, #114 stage 5, PR 5).

Device accesses are over-ordered in parallel mode. Every access to a
device takes one lock, the device reads a command's RAM under it, and
a completion's data reaches RAM under it before the access that sees
the completion. So a driver that leaves out `fence w, o` before a
command or `fence i, r` after a completion works in parallel mode as
in rounds mode, though isa.md 5.5 does not promise it: a missing
driver fence cannot be found by running under `--threads` (trylobite
#279). For the same reason the litmus tests have no device shapes.

### Reservations

In parallel mode an `sc` is one host compare-and-swap of the word
together with a reservation stamp its `lr` set, and every store to the
word clears the stamp as part of the same host access. So a store to the
reserved word between `lr` and `sc` by any hart or device, the reserving
hart's own store included, makes the `sc` fail, as isa.md 7.9 allows,
and a plain store pays nothing extra for it. Rounds mode keeps a
reservation across the hart's own stores, which do not break it there,
except on `--ram packed` (Options, below); code must not depend on that.

`lr`, `sc` and the AMOs (`cas` included) work on RAM only (isa.md 7.9): on the boot page
or a device page they raise an access fault in both modes, before the
device sees anything. A device page has no epoch lane, and a device
changes its registers without any store to compare against. An `sc` is
also one compare-and-swap of the word its `lr` reserved, so in parallel
mode it fails when it reaches another physical word (a page table
change moved the address in between); rounds mode stores to the new
word, which isa.md 7.9 allows, except on `--ram packed`, where it fails
as parallel mode's does. An `sc` that fails never faults, in
either mode (isa.md 7.9): parallel mode meets it as rounds mode does,
by comparing the `sc`'s virtual address with its `lr`'s, then checking
the epoch at the physical word the `lr` recorded, both before it
translates the `sc`'s address. The epoch check works because an `lr`
reserves only RAM.

The layout (`PackedRam`) keeps each word in one 64-bit host word:
three 15-bit tryte lanes and a 19-bit epoch, 0 for none. These bits are
the host's, not the machine's: a tryte is still 9 trits, and no epoch is
visible to a program. Hart h's n-th fresh epoch is `1 + (h + 364) +
729 n`, n counted modulo 719. The count goes on across the hart's stops
and starts, and across an unplug and a replug of its number, so no two
harts make the same epoch and a hart's own come round only after 719
of its `lr`s, however often it is restarted.
An `lr` of a word that already carries an epoch takes that one rather
than putting a fresh one in: two harts reserving one word share it, and
the first `sc` defeats the other (CONTEXT.md, #114). An `sc` could
then succeed in error, after another hart's or a device's store, only
if within one `lr`/`sc` window the hart that put the epoch in made 719
fresh ones, the same epoch came back on that word, and the word again
held the trytes `lr` read. At a high rate of `lr`s the space wraps
within milliseconds, and nothing bounds how long a hart stays between
its `lr` and its `sc` (a long run of instructions between them, or its
host thread descheduled), so what keeps this rare is that the epoch and
the value must recur together: closed in practice, not provably. It is
harmless wherever a value compare-and-swap would be correct (locks,
counters, flags) and matters only to `lr`/`sc` algorithms that are
ABA-sensitive; the one `lr`/`sc` user known today, trylobite's kernel
lock, is not. The same case can let a `wrs` on the word sleep through
the store (Waiting, below). Rounds mode on the default layout has no
such case; on `--ram packed` it has, as rarely.

### Time and devices

In parallel mode one tick of `time` is one microsecond of the host's
monotonic clock, shared by every hart: a read of `time` reads that
clock afresh, against one starting point taken when the run begins, so
reads on different harts keep the order of real time, and `time` reads
the same on every hart as isa.md 5.6 asks. That rests on the host's
monotonic clock (Rust's `Instant`) being one clock across its cores,
which detrytus assumes and does not check. That is the rate a live console
already waits over idle time at and `--clock` moves the real-time clock at,
so code that reads ticks as microseconds (trylobite's 10,000-tick
scheduling slice is meant as 10 ms) is right in a parallel run, and in
a live rounds run only over idle time, since pacing applies only to
idle skips. Rounds mode keeps `time` as the round count, which
keeps its runs deterministic. Timer compares, `wrs` deadlines and
`--plug` and `--unplug` times are ticks in both modes, so microseconds
in parallel mode.

Between reads of `time`, a hart's thread reads the clock every 256
steps, some microseconds interpreted, so a timer interrupt is taken up
to 256 steps late, and later still if the host deschedules the thread.
On an arm64 Mac a 2,000 microsecond timer on a spinning hart was taken
late by a median of 3 microseconds, 17 at the 99th percentile and 22 at
most, over 300 runs with the host busy (MEASURED, CONTEXT.md #114).
With the JIT a hart's thread runs compiled code in runs of at most
4,096 instructions, fewer where a timer compare is due sooner, and
counts them toward the 256: a run ends at its cap, and the thread then
looks at the clock, its interrupt lines and the halt. A timer on a
spinning compiled hart was taken late by a median of 0 to 1
microseconds, 5 to 6 at the 99th percentile and 16 at most, against 2,
5 and 39 interpreted on the same host; a doorbell rung at a spinning
hart, a median of 0 either way, up to 60 microseconds compiled and 35
interpreted, both from the host's scheduling (MEASURED, CONTEXT.md
#114 stage 5).
A block operation (isa.md 7.14) still takes a pending, enabled
interrupt within one page of progress, the bound rounds mode keeps: a
step that leaves one unfinished retires nothing, and the thread reads
the clock again after such a step, before the next.

In parallel mode a block command or a network send also takes a
device latency, measured in the host's time: it finishes no sooner
than that latency after it is given, or when the host's work is done
if that is later. The figures are parallel mode's own, those of fast
hardware of today (CONTEXT.md, #192 PR 4), in whole microseconds. A
hart that polls STATUS sees a command finish at its figure; a hart
asleep in `wfi` is woken after the host's wake-up lateness besides
(Waiting, below), which can be longer than the figure, so for it the
figure is a floor:

- **A block command** takes 20 + 10·COUNT microseconds: 30 for one
  block, 100 for eight. That is an NVMe-class drive at queue depth 1.
- **A send** takes 5 microseconds to set up, then its octets on a
  gigabit link, 125 a microsecond, counting the 24 octets a frame costs
  on the wire besides TX_LEN (preamble and start delimiter 8, frame
  check sequence 4, interframe gap 12), rounded up:
  5 + ⌈(TX_LEN + 24) / 125⌉ microseconds. The smallest frame (14
  octets) takes 6, a full Ethernet frame (1,514) 18, and the largest
  (19,683) 163.

The link is looked at for arriving frames as each send finishes, so
a frame the link hands straight back
(loopback's, or a reply it made as it took the frame) is there at
once; and besides that when the link announces that frames wait. On a
unix host every link `run` attaches announces: `--net user` and `udp:`
each have a thread that waits on the host's sockets and tells the
device thread as a frame comes (#192). A link that does not announce
(on another host, or if its thread cannot be started) is looked at
every 1,000 microseconds. For a hart that polls, a one-block read
then costs about 700 to 850 steps at the 24 to 28 steps a microsecond
of an interpreted hart (24 measured for a load and store loop; 28 from
256 steps in about 9 microseconds), the order of the 1,100 rounds that
rounds mode charges; a compiled hart runs more steps in the same time.
A hart asleep in `wfi` is woken after the host's wake-up lateness
(Waiting), so the figure is a floor there. A kernel has
a real wait to fill in either mode, unless the run asks for
`--device-latency none` (Options, below), which makes a command or a
send take 1 microsecond.

### Code written at run time

isa.md 7.12: `fence.i` orders every earlier memory operation of its
hart before its later fetches, so the hart then sees code written by
any store, by any hart or device, that precedes one of those
operations in global memory order, or a later store to the same
trytes. That is the contract in both modes.

`run --strict-fence-i` makes rounds mode keep to the contract, so a
kernel's missing `fence.i` shows as the same stale word every run
(Options, below).

detrytus also notes every word a hart has decoded, and a store over one
makes every hart drop its decoded code before its next fetch, and the
compiled code of the page the store hit; code compiled from other pages
is kept. The machine has one store of compiled code, by physical page
(rounds mode's one JIT has a store of its own), and under threads each
hart a lookaside onto it: code one hart compiled the others run, a
page's compiled code is dropped for all of them, and its memory is
freed once the last hart running it lets go. In rounds mode every hart
therefore sees new code at once by default, `fence.i` or not. Parallel
mode keeps that invalidation as a best effort only. The store counts a
code write, and another hart drops its decoded code at the first fetch
that sees the new count, and its compiled code from the page before the
first block it runs after, which is as soon as the count reaches its
core: no barrier makes that prompt, but nothing holds it back either.
Code a hart compiles from its decoded code while the count is on its way is
dropped with it, and a hart that sees the new count reads the code
after it, so it decodes the stored word. A hart that was decoding the
word as the store landed may decode the old instruction; it runs it,
compiled or not, until it runs `fence.i`, or until a later code write
to the same page: a hart that missed a write is no better off for the
shared store. A hart that has seen a write, though, is not taken back
past it: it takes no compiled code from the store older than the page's
count of code writes as it reads it, neither a set another hart made,
when it first takes the page's set, nor a block another hart compiled
into any set, its own included, when it finds one. A `fence.i` that
drops the hart's decoded code, whatever the count said, clears that
hart's own lookaside and keeps the store: the other harts have not
fenced, and a block they run is as good for them as before. Every
block any hart finds in the store, after a fence or not, is checked
against the code that hart fetches now, at each of the block's pcs,
before it runs; a match is kept, and a mismatch retires the page's set
and leaves that pc to the interpreter this time, so the page's next set
compiles from current code. A pc that no longer fetches is left to the
interpreter too, which raises what it raises, and the set is kept. A
`fence.i` moves no count, so another hart keeps a page's blocks
already in its lookaside until it misses on the page's retired set, a
code write to the page, its own `fence.i`, a run on another RAM, or
until its lookaside, or the store at its miss, reaches the JIT's cap on
compiled blocks (`BLOCKS_MAX`). Software must not rely on the
invalidation. A kernel that writes code on one hart and runs it on
another has the running hart run `fence.i` after the hand-over (isa.md
5.6, Remote flushes). trylobite does, when a hart first sees a slot's
new epoch (trylobite#278, trylobite#359).

### Waiting

In parallel mode `wfi` and `wrs` put the hart's host thread to sleep, so
a waiting hart costs no host core for long. A `wrs` first keeps looking
at what would end it for 20 microseconds, and parks only if nothing has:
the lock a `wrs` waits on is most often let go within that, and a park
costs a host wake of tens of microseconds. A `wfi`, which most often waits
far longer, parks at once. What wakes it:

- **An interrupt** coming pending and enabled. A mailbox send, a device
  raising its interrupt, a write to the interrupt controller that makes
  one pending for the hart (ENABLE, ROUTE or COMPLETE) or a hot-plug
  event wakes the hart's thread explicitly, and a sleeping thread wakes
  by itself when `time` reaches its timer compare.
- **For `wrs`**, its deadline, or its reservation being gone. A store
  that finds an epoch in the word it overwrites (a store to a reserved
  word) wakes every hart sleeping in `wrs`; a store to a word nobody
  reserved wakes nobody, so a plain store pays nothing for it. A store
  that races the `lr` can overwrite the epoch without seeing it, and
  then wakes nobody; so a sleeping `wrs` also looks at its word again
  about every 50 microseconds.

What a guest may rely on:

- **A wake-up is not lost, in practice.** Once a condition holds, the
  wait ends. The one exception is the epoch case under Reservations: a
  `wrs` may sleep through a store that left its word with the same
  trytes and epoch. The harm is bounded: the next store to the word, an
  interrupt, or the deadline still ends the wait.
- **It may come late**: within its first 20 microseconds a `wrs` sees
  the change as it comes, the time of one look. After that, and in a
  `wfi`, by the time the host takes to wake a thread, and where only
  the `wrs` look again finds the change, by that look's 50 microsecond
  sleep and the host's lateness in ending it, typically
  60 to 90 microseconds in all, now and then over 1 ms on a busy host.
  None of it is a bound: on an arm64 Mac a thread asked to sleep 50
  microseconds woke after a median of 66 to 80, 78 to 133 at the 99th
  percentile, and up to 1,827 with the host busy (MEASURED, CONTEXT.md
  #114). To wake a hart promptly, send it a message: the doorbell is an
  interrupt.
- **It may come early**, as isa.md 7.9 allows, so a `wrs` stays in a
  loop that checks the word again.
- **There is no time skip.** `time` is the host's, so a machine whose
  harts all wait sleeps in real time, as a live rounds run does.

In rounds mode a waiting hart sits rounds out, and wakes in the round
its condition comes to hold or the next one (Time, above).

### Options

`run --threads` selects parallel mode; `--harts`, `--plug` and
`--unplug` keep their meaning.

- **Refused with it:** `--max-steps`, which counts rounds, `--trace`,
  `--mix` and `--profile`, which read one recorded stream of every
  instruction in the order it ran. Parallel mode has neither rounds nor one order.
  Also refused: `--ram tryte`, as parallel mode runs on packed RAM.
- **The JIT** is on unless `--no-jit`, as in rounds mode, with one store
  of compiled code for the machine and a lookaside on it for each
  hart's thread: a block is compiled once, by the hart whose visit makes
  it hot, and every hart runs it, a hart started later included. A code
  write drops only what was compiled from the page written, for every
  hart; a `fence.i` clears the running hart's lookaside and keeps the
  store, and a block the hart then finds there is checked against its
  code before it runs (Code written at run time).
- **`--input`** is there from the start, and the console is then
  closed, as in rounds mode.
- **When every hart has stopped** and nothing has powered off, the run
  ends with a message and status 124, the status rounds mode gives at
  its step limit, where such a run would end.
- **`--stats`** reports, on a power-off, the wall time, `exit N` as
  rounds mode's line has it, and the `instret` of each hart number that
  ran, summed across that number's starts (a hart stopped and started
  again begins at 0 each time), instead of a count of rounds; then, for
  the same hart numbers, how many of those instructions compiled code
  ran, which shows whether the JIT ran, and how many blocks the hart's
  JIT compiled (a block another hart's JIT compiled counts for none) and
  how many compiled blocks it dropped from its lookaside, its own or
  found in the store, which shows what code writes and `fence.i` cost
  it; all 0 with `--no-jit`:
  `detrytus: 0.512 s, exit 0, instret -1:7 0:245 1:7, compiled -1:0 0:0 1:0, compiles -1:0 0:0 1:0, drops -1:0 0:0 1:0`.
- **Not live only.** `--live` is not needed. Without a terminal, or
  with `--input`, a `--threads` run closes the console once the input
  is read, as rounds mode does. At a terminal with no `--input` the
  console is live, as in rounds mode.
- **`debug` and the WebAssembly module** (docs/wasm.md) run rounds
  only: the debugger is worth most as a session that repeats a run
  exactly, and the module runs on a page's one thread.
- **Rounds stay the default**, and stay deterministic.

`run --ram tryte|packed` picks the RAM layout a rounds run uses.
`tryte`, the default, keeps a tryte to a host 16-bit value and the
reservations in a table beside them. `packed` is parallel mode's layout
(Reservations, above), here run one round at a time: a diagnostic, so
that the layout is tried on every program before any thread shares it.
A run on it gives what the default gives, output, steps and exit status
alike, except where isa.md 7.9 lets an `sc` fail and only `packed`
takes the leave: after the reserving hart's own store to the word, and
on a word a page table change moved. The JIT runs on it as on the
default, unless `--no-jit`: compiled code loads and stores the packed
words in place. A tryte store, a binary one's included, swaps its tryte
alone and clears a reservation in that same host access, as the
core's does; compiled code leaves to the interpreter's code a word store
to a word that holds a reservation, and a store to a word some hart
has decoded, so a compiled run gives what an interpreted one does. `debug` and the WebAssembly
module run on the default layout only.

`run --device-latency realistic|none`, in either mode, sets how long a
block command or a network send takes. `realistic`, the default, is
each device's stated latency in the mode's own figures: rounds mode's
in rounds (The block device and The network device, below), parallel
mode's in microseconds of host time (Time and devices, above). The
two are different figures, not one figure in two units. `none` drops
it: in rounds mode a command finishes in the next round, so a run
stays deterministic and shows only the machine's own cost; in parallel
mode it finishes when the host's work is done. Either way a guest
still waits for STATUS or the interrupt, so a correct driver works
under both. Both modes have it (`debug` takes it too, and `restart`
keeps it, as for `--clock`).

- **No BUSY under `none`, in rounds mode.** A command stored in a
  round finishes at the start of the next, before the issuing hart's
  next instruction, so that hart never reads BUSY: its first STATUS
  read already says done. Only a hart later in the same round's order
  can. A driver that registers its waiter after issuing the command,
  or asserts BUSY, works under `realistic` because the command takes at
  least 100 rounds, and can fail under `none`; so `none` also exposes
  that mistake. In parallel mode a command takes 1 microsecond under
  `none`, so the issuing hart can read BUSY. In parallel mode a
  command takes at least 6 microseconds (a send) or 30 (a block)
  under `realistic`, so the issuing hart usually reads BUSY, but one
  the host deschedules for longer than that reads DONE at once; a
  driver cannot rely on BUSY.
- **Not for `--live`, in rounds mode.** `none` does not speed up a
  rounds `--live` run, which already skips device waits without
  waiting in real time (Time, above); it changes only what the guest sees. Parallel mode
  skips no device wait, live or not, so `none` shortens them there.
- **The link is still looked at every 1,000 rounds** in a rounds run
  that is not live. `none` covers a command and a send, not the look
  for arriving frames, so a loopback round trip there still waits for
  the next look. A live rounds run also looks as each send finishes,
  so there it waits for no look (The network device, below). In
  parallel mode the link is looked at as each send finishes,
  so a loopback round trip waits for no look, and when the link
  announces a frame the outside world sent on its own (`--net user`,
  `udp:`), so those wait for no look either.

`run --strict-fence-i`, in rounds mode only and with `--no-jit`, makes a
hart keep every word it decoded until its own `fence.i` or the decode
cache's cap, whoever wrote over it: itself, another hart or a device. A
word it never decoded is read from RAM. The staleness survives remapping
and `fence.vm`, as a physically indexed cache's would. It is for testing
a kernel's `fence.i` (trylobite#278), where the default run shows every
store at once and so hides a missing one. The JIT is refused, since its
lookaside is shared by all harts and ignores a hart's `fence.i`;
`--threads` is refused, since the host's schedule decides when a stale
word shows. `debug` does not take it.

## Device interrupts and a block device

Two devices that isa.md 12.3 lists. With them a kernel can sleep until
console input arrives instead of polling, and has storage for a file
system. Neither changes the ISA: devices raise the existing external
interrupt, cause −2. CONTEXT.md gives the reasoning and what was
rejected.

### Device interrupts (page −13)

A small interrupt controller gathers device interrupts and raises
cause −2 on the hart each is routed to. It is a pared-down RISC-V PLIC:
no priorities, one target hart per source, claim and complete.

**Sources** are numbered from +1; source 0 means none, which is safe
because no device is source 0.

| Source | Device | Pending while |
|--------|--------|---------------|
| 1 | console input | a read of console in would not return `CONSOLE_EMPTY` |
| 2 | block device | a command has finished, with no ACK or reset since |
| 3 | network device | a send or receive has finished, with no ACK or reset since |

Page −13 is centred on `I = −255879`. Source `s` has a three-word group
centred on `I + 9·s`; group 0, at `I`, holds the per-hart registers.
Every register is one word, centred on the address given.

| Address | Register | Access | Behaviour |
|---------|----------|--------|-----------|
| I−3 | CLAIM | ro, per hart | takes the lowest-numbered source that is pending, enabled, routed to the reading hart and not in service; marks it in service and returns its number, or 0 if there is none |
| I | COMPLETE | wo, per hart | ends service of the source written; if it is still pending it can be claimed again. Writing a source not in service does nothing |
| I+3 | SOURCES | ro | the highest source number on this platform: 3 |
| I+9·s−3 | PENDING(s) | ro | +1 while source `s` wants attention, else 0 |
| I+9·s | ENABLE(s) | rw | +1 lets source `s` interrupt, 0 masks it; 0 at reset. Other values are stored as 0 |
| I+9·s+3 | ROUTE(s) | rw | the hart source `s` interrupts; 0 at reset |

Groups of sources this platform does not have read 0 and ignore
writes.

- **Raising the interrupt.** Hart `h`'s cause −2 is pending while some
  source is pending, enabled, routed to `h` and not in service, or, as
  now, while `h` is EVENT_HART and hot-plug events are queued. It
  appears in ring +1's `ip`, or ring 0's when `ideleg` trit 2 is `+`.
- **Handling.** A handler reads CLAIM until it reads 0, serves each
  source it gets, and writes each to COMPLETE. A source in service does
  not interrupt again until it is completed, so a handler is not
  re-entered for the source it is serving.
- **Level-triggered.** A source stays pending until the device's
  condition clears, so nothing is lost between a claim and a complete.
  A source that is still pending at COMPLETE can be claimed again at
  once.
- **Routing to an absent or stopped hart** is allowed; the source
  simply interrupts nobody until it is routed elsewhere or the hart
  runs.
- **Hot-plug stays outside the controller** for now, on the same cause,
  so existing hot-plug handlers keep working. A handler for cause −2
  checks EVENT as well as CLAIM.

### Console input states

Console in reads one of three things. The two "no character" states
are named; code compares with the names, never with the numbers.

| Console in reads | Name | Meaning |
|------------------|------|---------|
| 0 or more | | the next code point, taken from the input |
| −1 | `CONSOLE_EMPTY` | nothing yet: more may come |
| −2 | `CONSOLE_CLOSED` | closed: nothing more will come |

- **Test the sign** for "is there a character": any negative read is
  none. Only code that sleeps until input arrives needs to tell the two
  apart.
- **`run` closes the console** once its `--input` is used up, or from
  the start without `--input`, since nothing can type into a run;
  except with a live console, which closes at Ctrl-D (on a terminal) or
  when the pipe ends.
- **`debug` keeps it open**, so `input` can add more; the debugger's
  `eof` command closes it, and `restart` opens it again.
- **Source 1** is pending while input is waiting or the console is
  closed. Closed is a lasting condition, so a kernel masks source 1 once
  it has seen `CONSOLE_CLOSED`, and whenever nobody is reading.

### The block device (page −14)

A disk that moves whole blocks between itself and RAM on its own, then
raises source 2. **A block is one page**, 19,683 trytes, so each block
fills or empties exactly one physical page. One command moves a run of
consecutive blocks, so a large transfer is one command and one
interrupt.

Page −14 is centred on `D = −275562`.

| Address | Register | Access | Behaviour |
|---------|----------|--------|-----------|
| D−9 | BLOCKS | ro | how many blocks the disk has; 0 with no disk |
| D−6 | BLOCK | rw | the first block to move |
| D−3 | COUNT | rw | how many consecutive blocks to move; 1 at reset |
| D | LIST | rw | the physical address of COUNT words: block BLOCK + i moves to or from the page whose number is word i |
| D+3 | COMMAND | wo | `BLOCK_READ` (+1) copies the blocks into the pages, `BLOCK_WRITE` (−1) copies the pages to the blocks; ignored while busy, and other values are ignored |
| D+6 | STATUS | ro | `BLOCK_BUSY` (+1), `BLOCK_DONE` (0) or `BLOCK_FAILED` (−1) |
| D+9 | ACK | wo | any write clears the finished state, which ends source 2's interrupt |
| D+21 | RESET | rw | any write resets the device (Resetting a device, below); reads 0 |

- **The sign of COMMAND is the direction**, as the sign of a cause is
  its kind.
- **Scatter list.** LIST is read without translation when the command
  starts, so the pages need not be next to each other. A kernel builds
  the list in RAM and points LIST at it.
- **Timing.** In rounds mode, with the default `--device-latency
  realistic`, a command finishes 1,000 + 100·COUNT rounds after it is
  given, and copies everything at that moment. Eight blocks in one
  command take 1,800 rounds instead of 8,000, much as a seek dominates
  on a real disk, so gathering a large transfer into one command pays,
  while a small one is still a single block. Runs stay deterministic,
  and a kernel has a real wait to fill with other work. With
  `--device-latency none` it finishes in the next round instead. A
  program that touches the pages while the command is busy sees them
  change, or has its changes written, only when it finishes; in
  parallel mode what it sees or writes then is not defined. Parallel
  mode's command takes 20 + 10·COUNT microseconds instead (Time and
  devices).
- **Failure.** A command fails, and STATUS reads `BLOCK_FAILED`, when
  COUNT is below 1, a block in the run is not on the disk, or a list
  word is not a RAM page (the boot page and device pages are not). A
  failed command moves nothing, takes no time, and is finished at once,
  so it still raises source 2.
- **Finished state.** A command that finishes, by success or failure,
  sets the finished state; source 2 is pending until ACK or a
  reset. STATUS keeps the outcome until the next command or a reset.
- **Ordering.** The registers are MMIO, so a driver orders RAM against
  them with fences (isa.md 5.5). Before the COMMAND store, of either
  kind, it runs `fence rw, o`: the device reads LIST, and a write
  command's pages, after the stores before that fence, and a read
  command does not overwrite pages the hart is still using. After the
  STATUS read or interrupt claim that shows the command done, it runs
  `fence i, rw` before it reads the pages a read filled or stores into
  pages a write took. The scatter list may be reused after a `fence o,
  w` that follows COMMAND. Rounds mode orders all of this anyway; the
  fences are what parallel mode needs.

**The backing file.** `run --disk FILE` and `debug --disk FILE` attach
a disk. Each tryte is two bytes, a little-endian signed 16-bit number
from −9,841 to 9,841, so block `n` starts at byte `n × 39,366` and the
file can be read and patched with ordinary tools. BLOCKS is the file's
length in blocks, rounded up; `--disk-blocks N` sets it instead,
creating the file if it is missing. Past the file's end, blocks read as
zeros, and writes extend it. A run refuses a file holding a value that
is not a tryte. A command's blocks reach the file in one host write
when it finishes, so a crash keeps whole commands, never half of one.
The debugger's `restart` does not undo writes already made to the file.

### Resetting a device

The block device and the network device write RAM on their own, so a
kernel must be able to take back what a driver gave them: when a driver
dies, its pages may be reused only once no device will write them. Each
has a RESET register for this, **21 past its page's centre on both**, so
one store resets the device of either source and a kernel needs to know
nothing else about it. A later device that writes RAM keeps its RESET
there too. The console has none, and ignores a store there.

Any write to RESET puts the device back as it was at machine reset,
except for what is outside it: the disk and its blocks, the link, and
the interface's address.

| | Block device | Network device |
|---|---|---|
| In flight | the command is dropped whole: no page and no block changes | the send is dropped, and its frame never reaches the link |
| Given | the page list is forgotten | the receive buffer is taken back, unwritten |
| Waiting | | the frames that wait, up to nine, are dropped |
| Registers | BLOCK 0, COUNT 1, LIST 0, STATUS `BLOCK_DONE` | addresses, sizes, RX_LEN and DROPPED 0, both statuses `NET_DONE` |
| Finished state | cleared | cleared on both channels |

- **What was due by the time of the write has already happened**, so a
  command happens entirely or not at all.
- **The source stops being pending** with the finished state. ENABLE,
  ROUTE and a source in service are the interrupt controller's, and stay:
  a handler that has claimed the source still completes it. If a driver
  that claims its own source dies before it completes it, the kernel must
  write COMPLETE for it, or the source never interrupts again.
- **Frames still on the link stay there**, and arrive as usual.
- **Ordering.** A read of RESET after the write shows every command given
  before it done, in the sense of isa.md 5.5. So a kernel stores to
  RESET, loads it, and runs `fence i, rw`; after that the pages are its
  own again. The dead driver's last command must come before the store
  to RESET: a lock that orders the driver's hart before the kernel's does
  that.

## Booting from a disk

`run --disk FILE` and `debug --disk FILE` with no program put the boot
ROM in the boot page instead: a small program, `rust/cli/src/boot.s`,
that loads an image from the disk and starts it, much as a PC's
firmware reads a boot sector. A disk does not say what is on it, so a
**boot record** in block 0 does.

**The boot record** is words 3 to 8 of block 0, the trytes at offsets
−9,832 .. −9,815 from the block's centre. Words 0 to 2 and everything
after word 8 are left to whatever else uses block 0, such as a
filesystem's header.

| Offset | Word | Name | Contents |
|--------|------|------|----------|
| −9,831 | 3 | `BOOT_MAGIC` | 20,261,128: a disk without it is not bootable |
| −9,828 | 4 | `BOOT_FIRST` | the image's first block |
| −9,825 | 5 | `BOOT_COUNT` | how many blocks it has, 1 to 6,561 |
| −9,822 | 6 | `BOOT_PAGE` | the RAM page its first block goes to; block `BOOT_FIRST + i` goes to page `BOOT_PAGE + i` |
| −9,819 | 7 | `BOOT_ENTRY` | the physical address to start it at |
| −9,816 | 8 | | reserved: 0 |

**The prompt.** With someone at the console, the ROM asks before it
boots, as OpenBSD's boot loader does:

```text
>> Detrytus BOOT 1.0
boot> machine
memory: 59049 pages
harts: 1
disk0: 243 blocks
net0: no link
boot>
booting disk0: 17 blocks at 1
```

| Command | Does |
|---------|------|
| `boot`, or just Enter | boots the disk, as below |
| `boot -s` | the same, asking the image to start single-user (`a2` = 1) |
| `machine` | says what the machine has: RAM pages, harts present, the disk's blocks, whether the network device has a link |
| `help` | lists the commands |
| `halt` | powers off with exit status 0 |

With nothing typed for 5 seconds, by the monotonic clock, it boots by
itself; any key ends that countdown, and then it
waits for good. Backspace takes back a character and Ctrl-U the line,
which holds 72 characters of printable ASCII.

Someone is at the console when its size is known (console rows is not 0)
and no input waits (`PENDING(1)` is 0). So a terminal gets the prompt,
and so does a page that gives the WebAssembly module a size before its
first turn. Everything unattended boots at once and prints nothing of
the ROM's: a run with `--input`, whose input the ROM never reads, a run
with nothing to type into it, `--live` from a pipe without
`--console-size`, and `debug`. If the console closes at the prompt, the
ROM drops what was typed since the last Enter and boots as if there had
been none.

A pipe given a size (`--live --console-size`) counts as someone. If it
has sent something by the time the ROM looks there is no prompt, and all
it sends is the image's; if not, what it sends is typed at the prompt. A
script that drives one should wait for `boot> `, or leave the size out.

**What the ROM does to boot.** It reads block 0 into page 1, checks the
record, reads the image's blocks into their pages with one command, and
jumps to `BOOT_ENTRY` in ring +1, untranslated, with `a0` = 0, as a
program loaded at address 0 starts, and in `a2` how it was asked to
boot: 0 as usual, 1 (`boot -s`) single-user. What single-user means is
the image's to say, and one that does not look at `a2` boots as usual;
other values are reserved. A program loaded at address 0 finds 0 there
too, as reset left it. The ROM polls the devices rather
than take their interrupts, so the interrupt controller, the trap CSRs and
the other harts are as reset left them, and the block device has no
command in flight and nothing to acknowledge, and its BLOCK, COUNT and
LIST registers read 0, 1 and 0 again, as at reset. Page 1
is its scratch: the line typed, block 0 and the scatter list. An image
may load over it, and RAM it does not load stays zero. Other registers hold what
the ROM left in them.

**When it cannot boot**, it prints `boot: ` and why on the console,
and powers off with exit status `BOOT_FAILED` (1), or, if it had asked,
asks again:

| Message | Why |
|---------|-----|
| `no disk` | the disk has no blocks |
| `no boot record in block 0` | word 3 of block 0 is not `BOOT_MAGIC` |
| `the boot record is not valid` | `BOOT_COUNT` is below 1 or above 6,561, or `BOOT_PAGE` is not a RAM page |
| `the image does not fit in RAM` | its last page is past the machine's RAM (`--ram-pages`) |
| `reading the disk failed` | a block it reads is not on the disk |

The boot page holds an image that needs nothing of page 0, so the same
image boots this way and loads directly when its pages are given as a
program file, if it also puts something at address 0 that jumps to
`BOOT_ENTRY`. trylobite's disks are built this way.

## The binary floating point coprocessor (page −15)

IEEE 754 binary32 and binary64 arithmetic beside the ternary core, for
programs whose floats are binary, such as Rust's `f32` and `f64`
(`docs/rust.md`). The core's own floats are ternary (`isa.md` 7.11);
binary ones belong to a coprocessor on the bus, as the 8087 sat beside
the 8086, so the instruction set stays ternary. CONTEXT.md gives the
reasoning.

Page −15 is centred on `F = −295245`. Each hart has its own bank of
registers, so harts never see each other's operands. Every register is
one word.

| Address | Register | Access | Behaviour |
|---------|----------|--------|-----------|
| F−12 | PRESENT | ro | `FPU_VERSION`, 1: the coprocessor is here |
| F−9, F−6 | A_LO, A_HI | rw | operand A |
| F−3, F | B_LO, B_HI | rw | operand B |
| F+3, F+6 | C_LO, C_HI | rw | operand C (`FPU_FMA` only) |
| F+9 | OP | wo | computes the operation written from A, B and C into R at once; other values are ignored |
| F+12, F+15 | R_LO, R_HI | rw | the result; writable so that a kernel can restore a bank |

- **Values are bits.** A binary32 value or a 32-bit integer is one
  word, LO, holding the bit pattern as a number from 0 to 2³² − 1; HI
  is not read, and a 32-bit result leaves R_HI 0. A binary64 value or
  a 64-bit integer is two such words, low bits in LO. A word is read
  modulo 2³², so a negative 32-bit integer can also be written as its
  balanced value. This is how `detrytus ll` holds `float`, `double`,
  `i32` and `i64` already.
- **The sign of OP is the precision**: +n works on binary64, −n on
  binary32.

| n | Name | R |
|---|------|---|
| 1 | `FPU_ADD` | A + B |
| 2 | `FPU_SUB` | A − B |
| 3 | `FPU_MUL` | A × B |
| 4 | `FPU_DIV` | A / B |
| 5 | `FPU_SQRT` | √A |
| 6 | `FPU_FMA` | A × B + C, rounded once |
| 7 | `FPU_MIN` | minimumNumber(A, B): a NaN is ignored, −0 is below +0 |
| 8 | `FPU_MAX` | maximumNumber(A, B) |
| 9 | `FPU_CMP` | −1, 0 or +1 as A is below, equal to or above B; `FPU_UNORDERED` (2) when either is a NaN |
| 10 | `FPU_CVT` | A in the other precision: −10 binary32 to binary64, +10 binary64 to binary32 |
| 11, 12 | `FPU_TO_I32`, `FPU_TO_U32` | A as a signed or unsigned 32-bit integer |
| 13, 14 | `FPU_TO_I64`, `FPU_TO_U64` | A as a 64-bit integer |
| 15, 16 | `FPU_FROM_I32`, `FPU_FROM_U32` | the 32-bit integer in A as a float |
| 17, 18 | `FPU_FROM_I64`, `FPU_FROM_U64` | the 64-bit integer in A as a float |

- **Rounding** is to nearest, ties to even, the IEEE default and the
  only mode Rust uses. Conversions to integers truncate toward zero and
  saturate, a NaN giving 0, as Rust's `as` does.
- **NaNs.** A NaN result is the canonical quiet NaN, `0x7fc00000` or
  `0x7ff8000000000000`, as on RISC-V.
- **No flags and no other rounding modes** in this version: nothing
  Rust compiles reads them. They can come later behind a new
  `FPU_VERSION`.
- **Timing.** The result is ready when the OP store completes, so a
  binary64 add is four stores of operands, one of OP and two loads.
- **Context switches.** A bank is state like registers: a kernel that
  lets several processes use the coprocessor saves and restores A, B,
  C and R, eight words, when it switches between them, since a process
  can be interrupted between writing OP and reading R.

## The network device (page −16)

An Ethernet interface that moves whole frames between itself and RAM on
its own, then raises source 3. It is the wire under a network stack:
the kernel's driver sends and receives frames, and everything above
Ethernet (ARP, IP, TCP) is software. CONTEXT.md gives the reasoning.

**A frame is octets, one per tryte.** Each tryte of a frame in RAM holds
one octet, 0 to 255, in wire order: destination address, source address,
type, payload. There is no preamble and no frame check sequence, which
the device adds and checks itself, as real interfaces do. A frame is
`FRAME_MIN` (14, the header) to `FRAME_MAX` (19,683) octets: at its
longest it fills one page of RAM, so a driver can give a page to each
frame. That is longer than Ethernet's 1,514, or a jumbo frame's 9,000
or so; the interface is limited by RAM, not by a wire's errors.

Page −16 is centred on `N = −314928`. Every register is one word.

| Address | Register | Access | Behaviour |
|---------|----------|--------|-----------|
| N−27 | PRESENT | ro | `NET_VERSION`, 2: the device is here (1 had no RESET) |
| N−24 | LINK | ro | +1 with a link attached (`--net`), 0 without |
| N−21, N−18 | MAC_HI, MAC_LO | ro | the interface's address, 24 bits each, high half first: `02:00:00:00:00:01` (MAC_HI 131072, MAC_LO 1) unless `--mac` sets another |
| N−15 | DROPPED | ro | frames dropped on arrival since the machine or the device was reset (below) |
| N−12 | TX_ADDR | rw | the physical address of the frame to send |
| N−9 | TX_LEN | rw | its length in octets |
| N−6 | TX_COMMAND | wo | `NET_SEND` (+1) sends the frame; ignored while a send is busy, and other values are ignored |
| N−3 | TX_STATUS | ro | `NET_BUSY` (+1), `NET_DONE` (0) or `NET_FAILED` (−1) |
| N | TX_ACK | wo | any write clears the send's finished state |
| N+3 | RX_ADDR | rw | the physical address of a receive buffer |
| N+6 | RX_SIZE | rw | its size in trytes |
| N+9 | RX_COMMAND | wo | `NET_RECEIVE` (+1) gives the buffer to the device for the next frame; ignored while a buffer is given, and other values are ignored |
| N+12 | RX_STATUS | ro | `NET_BUSY` (+1) while the buffer waits for a frame, `NET_DONE` (0) once one is in it, `NET_FAILED` (−1) |
| N+15 | RX_LEN | ro | the length of the frame received |
| N+18 | RX_ACK | wo | any write clears the receive's finished state |
| N+21 | RESET | rw | any write resets the device (Resetting a device, above); reads 0 |

- **Two channels.** Sending and receiving are independent, each with
  its own command, status and finished state, so a driver keeps a
  buffer given for the next frame while it sends.
- **Sending.** TX_COMMAND reads the frame at once, without
  translation, so the buffer may be reused as soon as the command is
  written.
  The send fails, and is finished at once, when there is no link,
  TX_LEN is outside `FRAME_MIN`..`FRAME_MAX`, a tryte of the frame is
  not RAM, or a tryte is not an octet. Otherwise it finishes 100 +
  TX_LEN rounds later in rounds mode with the default `--device-latency
  realistic`, when the frame leaves on the link; with `none`, in the next
  round. In parallel mode it takes 5 + ⌈(TX_LEN + 24) / 125⌉
  microseconds, a gigabit link's time (Time and devices).
- **Receiving.** RX_COMMAND checks the buffer: if any of its RX_SIZE
  trytes is not RAM, or RX_SIZE is below 1, the receive fails at once.
  The next frame to arrive is then written into it, RX_LEN is set and
  the receive is finished; trytes past the frame are left alone. One
  frame per buffer: the driver gives a buffer again for the next.
- **Waiting frames.** Frames that arrive while no buffer is given wait
  in the device, up to `RX_QUEUE` (9), and fill the next buffers in the
  order they came. A frame that arrives when nine wait, is not a frame
  (shorter than `FRAME_MIN` or longer than `FRAME_MAX`), or is longer
  than the buffer it would fill, is dropped and counted in DROPPED; a
  too-long frame leaves the buffer given for the one after.
- **The link** is looked at for arriving frames every 1,000 rounds
  (when `time` is a multiple of 1,000), so a socket is not asked on
  every step. When every hart waits and a frame could arrive, time
  moves to the next look rather than skipping further. Parallel mode
  looks as each send finishes, and when a link announces frames
  (Rounds and parallel mode, above). So does a live rounds run (Time,
  above), whatever the round's number: in the round after the link
  announces, in the round a send finishes in, and in the first round.
  While every hart waits it plans no look for a link that announces,
  and waits for the announcement in real time instead.
- **Finished state.** A send or receive that finishes, by success or
  failure, sets its channel's finished state; source 3 is pending while
  either channel's is set. The status keeps the outcome until the
  channel's next command or a reset. A reset ends the finished state too.
- **Ordering.** The registers are MMIO (isa.md 5.5). A driver runs
  `fence rw, o` before RX_COMMAND or TX_COMMAND, so the device reads a
  frame to send after the stores that wrote it, and a buffer given back
  for receiving is not read by the hart any more. After the RX_STATUS
  read or interrupt claim that shows a frame done, it runs `fence i, rw`
  before it reads the frame. A send buffer may be reused after a `fence
  o, w` that follows TX_COMMAND. Rounds mode orders all of this anyway;
  the fences are what parallel mode needs.

**The link.** `run --net loop` attaches a loopback link, which hands
every frame sent straight back, as a cable from the interface to
itself; a run with it stays deterministic. `run --net udp:LOCAL,PEER`
carries each frame as one UDP datagram, sent from the local address to
the peer and received from the peer alone. LOCAL and PEER are
`HOST:PORT`, or a bare port on 127.0.0.1. The framing is QEMU's
(`-netdev dgram` and `-netdev socket,udp=`), so the peer can be another
detrytus, a QEMU guest, or a small bridge to a host TAP device. A
datagram that cannot be sent is lost, as on a wire with nothing at the
other end. Frames come from outside the machine at no particular step,
so a run with a UDP link is not deterministic. `--mac` sets MAC_HI and
MAC_LO, for two machines on one wire.

`run --net user` attaches a link that is a small network: the machine
and a gateway, 10.0.0.1 (MAC 02:00:00:00:00:fe), which the emulator
plays, translating the machine's traffic to the host's own sockets as
QEMU's user networking (slirp) does. The gateway answers ARP for its
address and pings to it. Past it, an ICMP echo request goes out on a
host ping socket (an unprivileged ICMP datagram socket where the host
allows one, else a raw socket, which needs root; with neither, it goes
unanswered); each UDP port of the machine's gets a host UDP socket, and
what comes back to that socket comes back to the port; a TCP
connection becomes a host TCP connection, the emulator ending the
machine's TCP itself: its SYN is answered once the host's connect
succeeds, and reset if that fails. Packets to 10.0.0.1 go to the host's
127.0.0.1, so the machine reaches the host's own servers there. The
machine takes any address on 10.0.0.0/24 (10.0.0.2 by convention); the
gateway answers whichever it uses. A name server, 10.0.0.3 (same
MAC), answers ARP and pings too, and DNS queries on UDP port 53: a
standard query for one name's A records is looked up with the host's
own resolver (its hosts file and DNS, on a thread so the machine never
waits) and answered with every IPv4 address found, TTL 60, or with
NXDOMAIN (rcode 3) if the lookup fails; a query for any other type is
answered with no records. Other traffic to it is dropped.

The gateway is the network's DHCP server too (RFC 2131), on UDP port
67, as slirp's is: a DISCOVER gets an offer of 10.0.0.15, a REQUEST for
that address (naming the gateway as its server, or no server) an ACK,
a REQUEST for any other a NAK, and an INFORM an ACK with the options
alone; the options are the gateway as server identifier and router,
mask 255.255.255.0, 10.0.0.3 as the name server, and a lease of 86,400
seconds. Answers go to everyone (MAC ff:ff:ff:ff:ff:ff, address
255.255.255.255, port 68), since the machine may have no address yet.
A frame to everyone carrying IPv4 is taken only if it is UDP to
255.255.255.255, and only DHCP is answered.

Nothing outside can open a connection to the machine, except through
a forwarded port: `--forward HOST:GUEST` (with `--net user`, as often
as wanted) listens on the host's 127.0.0.1 port HOST, and makes each
connection there a TCP connection from the gateway (from a port of
32,768 or more) to the machine's port GUEST, the emulator playing the
connecting side: it sends the SYN, and carries data both ways once the
machine's SYN+ACK comes. A machine that refuses it (RST) closes the
host's connection. The host keeps real time, so a machine on
this link wants `--live`; without it, its idle time is skipped and its
timeouts run out before the host answers.

## Emulator behaviour outside the ISA

- A trap aimed at a ring whose `tvec` is 0 stops the emulator with an
  "unhandled trap" message (exit status 70), naming the cause, `pc` and
  `tval`. Address 0 is the reset vector, so no real handler lives there.
- `run` gives up after `--max-steps` steps (default 10 million, exit
  status 124). Parallel mode refuses the option, and ends with
  status 124 and "every hart has stopped" when every hart has stopped
  and nothing has powered off.
- Features not implemented yet stop the emulator with a message (exit
  status 69): debug triggers.
- An unhandled trap on a hart other than 0 names the hart: "... tval 21
  on hart 1".
- With more than one hart, `run --trace` puts the hart's number first
  on each line.
- The debugger steps a round at a time and looks at one hart, the one
  in focus (`docs/debugger.md`, Several harts).

## Paging

The TLB keeps every successful translation until `fence.vm` removes it
and never evicts one on its own, the strictest behaviour `isa.md` 9.7
allows. A kernel that forgets a `fence.vm` after changing an entry sees
the stale translation at once, rather than on a machine whose TLB
happens to evict sooner. A walk that faulted is never kept, so an
entry made valid from `V` 0 needs no `fence.vm` (isa.md 9.7, since
0.19). `examples/paging.s` builds a page table and
runs a user program through it.
