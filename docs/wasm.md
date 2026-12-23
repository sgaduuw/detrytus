# detrytus in a web page

`rust/wasm` (the `detrytus-wasm` crate) builds the machine as a
WebAssembly module that a page can boot a disk in, as `detrytus run
--live --disk FILE` does with no program: the boot ROM in page 0, the disk
as the block device, the console as the page's terminal. There is no
network device link and no JIT (Cranelift compiles for the host it runs
on, not for WebAssembly). The harts are as many as `boot` asks for; they
run in turns on the page's one thread, as they do in `detrytus run`'s
rounds mode. The module has no parallel mode (platform.md, Rounds and
parallel mode).

```sh
rustup target add wasm32-unknown-unknown
cargo build --release -p detrytus-wasm --target wasm32-unknown-unknown
# target/wasm32-unknown-unknown/release/detrytus_wasm.wasm
```

The module imports nothing and needs no generated glue.

## The exports

| Export | Does |
|--------|------|
| `memory` | the module's memory |
| `buffer(len) -> ptr` | a buffer of `len` bytes for the next `boot` or `feed` argument |
| `boot(seed, harts) -> i32` | boot the disk in the buffer (a `--disk` file's bytes: two per tryte, little-endian) on `harts` harts (1 to 729, as `--harts`); `seed` seeds the entropy CSR. 0, or -1 with the reason in the output buffer |
| `feed()` | type the UTF-8 text in the buffer |
| `resize(rows, columns)` | the console's size registers. Set before the first `run`, they make the boot ROM stop at its `boot>` prompt for up to five seconds (platform.md, Booting from a disk); a page that wants none sets the size later. Text typed (`feed`) before the first `run` skips the prompt too, but the ROM leaves it for the system it boots |
| `run(micros, mono_nanos, budget) -> i32` | one turn: the time now, then up to `budget` steps. 0 busy, 1 idle, 2 powered off, 3 failed, -1 with nothing booted |

A step is a round: every running hart executes once. With several busy
harts a turn of the same budget does that many times the work, so a page
that wants its turns to take the same time divides the budget by the
harts.
| `exit_code() -> i64` | how a machine that powered off exited |
| `output_ptr()`, `output_len()` | the output buffer: what the console printed in the last turn, or a message |

## Driving it

The page keeps the time. A browser's `std::time` has no clock, so the
machine's real-time clock uses `Source::Told` (rust/core/src/clock.rs):
each `run` passes `Date.now() * 1000` as `micros` and the nanoseconds since
boot, from `performance.now()`, as `mono_nanos`. The clocks stand still
within a turn.

A turn ends early when the machine is idle: every hart waits on the
outside (a key), or an idle skip has covered a frame's worth of ticks
(16,667, at the live console's million ticks a second). Run the next
turn on the next animation frame after an idle one, and at once after a
busy one; run one at once when a key is typed. Then a sleeping program
sleeps in real time, a busy one runs as fast as the budget allows, and an
idle machine costs a turn per frame.

What a terminal sends needs what `run --live` gets from its terminal's
`icrnl`: a carriage return (Enter) typed as a newline. The console's
output has bare newlines, so a terminal that does not add the carriage
return itself needs it added.

The seed should come from the browser's random source
(`crypto.getRandomValues`). It is 32 bits, so keys made inside the page
(`ssh-keygen`) are not secret; the module is for showing the machine, not
for keeping anything.

The `/try/` page of the detrytus site
([sgaduuw/detrytus-site](https://github.com/sgaduuw/detrytus-site),
`static/try/try.js`) is a whole driver in about 150 lines, with xterm.js
as the terminal.
