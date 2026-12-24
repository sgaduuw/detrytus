# Device reset: a driver's end takes its buffers back

Date: 2026-12-24. Status: accepted by Eelco, 2026-12-24, with both
recommendations at the end.

## The problem

The block and network devices write RAM on their own, and nothing can
tell them to stop. When a driver dies, its kernel frees the driver's
pages, but the device keeps their addresses:

- **Network.** A receive buffer waits with no time limit, and
  RX_COMMAND is ignored while one is given. The next frame goes into the
  old page, whoever has it by then. A new driver's first buffer is
  ignored too.
- **Block.** A read command in flight fills its pages when it finishes,
  1,000 + 100·COUNT rounds or 20 + 10·COUNT microseconds after it was
  given.

What this does to trylobite (pinned at `4b53dc1`):

- MEASURED, on 1 and 3 harts: `netd` is killed, a frame arrives, a
  process takes memory, and the kernel panics (`trap in the kernel,
  cause 3`). The frame overwrote a free-list link.
- MEASURED, on 1 and 3 harts: `netd` is killed and started again, and
  its first receive reports the right length with the wrong contents.
- The disk's case is TRACED, not reproduced: 627 parallel runs with
  kills at random moments showed no damage. In rounds mode the kernel's
  "process killed" message happens to outlast the command.

## Goals

- A kernel can make a device forget everything a driver gave it, at
  once and without waiting.
- Afterwards the device writes no RAM until it is given a new command,
  so the pages can be reused.
- The kernel needs no knowledge of either device's commands.
- A new driver finds the device as at machine reset.

## Non-goals

- **Confining a live driver.** One that gives the device a wrong address
  can still overwrite any page. Preventing that takes an IOMMU, a much
  larger design.
- **Resetting the interrupt controller, the coprocessor or the
  console.** None of them writes RAM.
- **Any change to the ISA.** `docs/isa.md` stays at 0.18.

## Design

### The register

Both devices get one more register, at the same offset from their page's
centre:

| Address | Register | Access | Behaviour |
|---------|----------|--------|-----------|
| D+21, N+21 | RESET | rw | any write resets the device; reads 0 once it is reset |

- **Any write**, as with ACK. There is only one thing to ask for.
- **One offset, +21**: the first free one on the network page, and free
  on the block page. A kernel can then reset the device of any source
  with the same store. The console page ignores a store there, so even
  source 1 needs no exception. `platform.md` reserves the offset for
  RESET on later devices that write RAM.
- **`NET_VERSION` becomes 2**, since a register was added. trylobite does
  not read it. The block device has no version register, and gets none.
- On an older machine the store is ignored and RESET reads 0, so a
  kernel cannot tell from RESET alone that it did nothing. trylobite
  pins its detrytus, so the pin moves before the kernel relies on this.

### What a reset does

The device goes back to its state at machine reset, except for what is
outside it: the disk and its contents, the link, and the MAC address.

| | Block | Network |
|---|---|---|
| Work in flight | the command is dropped whole: no page and no block changes | the send is dropped, and the frame never reaches the link |
| Buffers | the page list is forgotten | the receive buffer is taken back, unwritten |
| Waiting in the device | nothing | up to nine frames, dropped |
| Registers | BLOCK 0, COUNT 1, LIST 0, STATUS `BLOCK_DONE` | addresses, sizes, RX_LEN and DROPPED 0, both statuses `NET_DONE` |
| Finished state | cleared | cleared on both channels |

- **Work due by the time of the store has already finished**, by the
  existing rule that devices are brought up to date first. A reset drops
  only what is still to come, so a command happens entirely or not at
  all.
- **The interrupt line falls** with the finished state. ENABLE, ROUTE
  and a source in service belong to the controller and do not change: a
  handler that claimed the source still completes it.
- **Frames still in the link stay there** and arrive as usual, so a new
  driver can receive a frame that was sent before it started.
- A reset of an idle device is allowed, and takes no time.

### Ordering

isa.md 5.5 already puts a device's accesses for a command before any
register read that shows the command done. `platform.md` adds that **a
read of RESET after the write shows every earlier command done**. So a
kernel runs:

```
        sw    zero, RESET(t0)
        lw    t1, RESET(t0)
        fence i, rw                   # now the pages may be reused
```

The dead driver's own last COMMAND must also come before the RESET. If
it ran on another hart, the kernel's lock gives that order: its release
follows the driver's stores, and its acquire precedes the RESET.

Parallel mode needs nothing new. Every device access and every DMA
already happens under one lock, so no DMA can overlap a reset.

## Implementation in detrytus

- `block.rs`, `net.rs`: the register, and a `reset` that starts from
  `Default` and carries over `disk`, or `link` and `mac`.
- **`net.rs` must also carry over `announces`.** It is the emulator's,
  not the program's, and is set once, when the run begins. Losing it
  would leave a live run that waits planning looks at the link on a
  schedule.
- `bus.rs` and `rust/parallel`: no change expected. The device thread may
  wake once for dropped work and find nothing to do.
- `docs/platform.md` and a CONTEXT.md entry.

## What changes in trylobite

A separate pull request, after a pin bump:

- `rk_drv_ended` resets the device of each source the driver had. The
  kernel already reaches both register pages through its direct map.
- For a whole process, `rk_release` calls it **before** `free_space`.
  Today it runs after, from `wait::bury`. A thread's end already has the
  right order.

`netd` and `diskd` need no change.

## Tests

Each is first seen to fail.

**detrytus**

- Conformance, block: reset during a read leaves the pages unchanged,
  and during a write leaves the block unchanged, past the time the
  command was due. The registers read as at reset, no interrupt is
  pending, and the next command works.
- Conformance, network, on loopback: a buffer given before a reset stays
  unwritten when a frame comes, and a buffer given after it gets the
  frame. A send in flight and frames waiting are dropped.
- Unit: `link`, `mac` and `announces` survive a reset.
- Live run: one that waits after a reset still plans no scheduled look.
- Parallel mode: while a link brings frames on its own, a guest gives a
  buffer, resets at varying moments, reuses the memory at once and finds
  it untouched by the frames that follow. The same for a disk read.

**trylobite**

- The two failing tests on the local branch `fix/dead-driver-dma` pass.
- For the disk, whose damage could not be reproduced: kill `diskd` after
  it has used the disk, then drive the device from the test and read
  BLOCK, COUNT and LIST. They must read 0, 1 and 0. This fails without
  the reset and depends on no timing.

## Alternatives

- **An RX_COMMAND value that withdraws the buffer.** Smaller, but it
  covers only the network. The kernel would have to know each device's
  protocol, and wait for the disk while holding its lock.
- **A reset per source in the interrupt controller.** Drivers could not
  reach it, but each source's group of three words is full, and the
  controller would have to reach into other devices.
- **Only in trylobite: keep the pages while the device has them.** No
  platform change, but it loses a page each time `netd` dies, and the
  new `netd` still loses its first frame. A stopgap.

## Decisions for the owner

Both accepted as recommended.

1. **A disk write in flight is dropped.** Recommended: it keeps one rule
   for both devices, and is what a crash at that moment does. `diskd`
   answers a request only when its command finishes, so no client was
   told the write succeeded. The alternative is to let writes finish,
   which would need the kernel to keep their pages until then.
2. **Frames waiting in the device are dropped.** Recommended, for the
   same single rule. Ethernet allows the loss, and TCP sends again. The
   alternative gives a new driver up to nine frames meant for the old
   one.
