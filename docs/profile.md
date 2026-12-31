# Profiling a run

`detrytus run --profile FILE` counts how many steps each function ran
and writes the table to FILE when the run ends, however it ended. Use
`/dev/stdout` to read it in the terminal. It keeps a count per pc and
writes nothing before the end, so a suite-sized run needs no trace.
Steps are the unit, not time: they are what the benchmarks and tests
count, and they are the same on every host.

A profiled run takes one step at a time, as `--trace` does, so it is
about twenty times slower than an interpreted one (some 300 ns a step on
an M-series laptop). A run without `--profile` is not affected.

```sh
detrytus run --profile /dev/stdout examples/hello.s
```

`--profile` implies `--no-jit`: compiled code does not report each
step. `--threads` refuses it, as it refuses `--mix` (parallel mode has no
one order of instructions).

## The table

```
profile: 63 steps

       steps   share  mode  name
          32   50.8%  r+1   g
          18   28.6%  r+1   again
          12   19.0%  r+1   f
           1    1.6%  r+1   start

       steps   share  mode
          63  100.0%  r+1

       steps  hart
          63  0
```

- **Rows** are sorted by steps, most first, then by name. Each gives the
  steps, its share of all steps, the mode and the name.
- **Self steps only.** A call's callee takes its own steps; there is no
  call graph and no steps including callees.
- **Mode** is the ring the step ran in, tagged as `--trace` prints it:
  `r+1` machine, `r+0` supervisor, `r-1` user (docs/isa.md 8.1).
- **A totals line per mode**, then one per hart. The harts are merged
  into the one table above.

## Names

A step belongs to the nearest label at or below its pc, from the image's
labels. The compilers' local labels are not functions, so the code after one
belongs to the function before it: `f$L3`, `f$S1`, `f$ret`, `f$12`, an inlined
`callee$12_3` or `callee$ret_3`, and rustc's `.L3.0`. A name such as `ll$udiv64`
is a function.

An instance of a generic Tryst function that is called, not inlined, has a
row of its own, under its symbol, with the type arguments in it:
`deep$$0Word$5Word$1` is `deep` for a `(Word, Word)`. That ends in `$1` and is
no local label, since what is before the `$1` is no label.

Code before the first label has no name and shows as its address, in hex.

User code is different. Each process has its own virtual addresses, so a
step in ring -1 with translation on is counted by address space as well
as by pc: the **translation root**, the physical page number that
`ptbr` names (docs/isa.md 9.2). Its rows start with the space:
`space 7, 0x4cec`. Ring +1 never translates, rings 0 and -1 translate
only once `ptbr` enables it; code that runs with translation off is
named like the kernel's, from the labels of the files the run loaded.

`--symbols ROOT=FILE` names user code. FILE is anything `run` can load,
normally the `.dti` that a trylobite build makes of a program, whose
labels are the program's virtual addresses. ROOT is required: programs
share link addresses, so a file without one would name other processes'
code without saying so. It names that address space only.

Two runs, then. The first, without `--symbols`, shows rows such as
`space 7, 0x4cec`. The second passes `7=FILE` for each program. One `--symbols`
per program; naming one space twice is a usage error.

N is the page the kernel chose for the process's root table, so it is the
same on identical runs of a deterministic machine (`--seed`, a fixed
`--clock`; tests hold this for `examples/paging.s`) but moves if the kernel's
allocation changes, with the kernel, the program mix or its entropy. Read it
again after a change.

```
detrytus run --profile /dev/stdout --symbols 2=examples/paging.s examples/paging.s
```

Kernel names come from the labels of the files the run loads. A disk boot
loads none, so pass the kernel's image or source as the program (for
trylobite, `detrytus run shell.s --disk disk.img --profile ...`).

A wrong ROOT names plausibly, so check one. Several programs can run in the
same session; the right space is the one whose rows land on the program's
functions with no hex rows left. A trylobite session of `ls`, `echo`, a
pipeline and `ps`, run with `--symbols 149=sh.dti`, gave rows like
`space 149, _RNvMNtCsl6cQT47HgRT_2sh3runNtB4_5Shell8pipeline`. Names are
printed as the image holds them (mangled, not demangled).
