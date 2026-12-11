# Memory and speed

Two sets of measurements: this crate beside the Python package it began
as (`cml-pam` 0.4.0), and this crate alone on populations too big for the
Python package to load on the test machine.

## In short

- **Memory**: 10 to 20 MB whatever the size of the population. The Python
  package needs 7 to 35 MB for every thousand people, depending on the
  command and on how much each plan carries, so the gap widens with size:
  23x to 35x at 12 thousand people, 109x to 242x at 115 thousand.
- **Time**: 4 to 13 times faster on plans with routes, 7 to 27 times on
  lean plans, on two cores.
- **Scattered households** (people of a household apart in the file) cost
  a regrouping pass on disk: a fixed 140 MB or so at the default chunk
  size, less with smaller chunks, and about twice the time.

## Against the Python package

Run on 2026-12-11: Linux x86_64, 2 cores, 8 GB of memory. One run of each; times vary by a few percent from run to run.

Each cell is the time taken and the most memory used. "Faster" and "less memory" compare the Python package with this crate at its default settings.

### 11,526 people, with network routes and one unselected plan each (like MATSim output)

A 26 MB plans file.

| Command | Python | Rust | Rust, 1 thread | Faster | Less memory |
| --- | --- | --- | --- | --- | --- |
| summary | 3.5 s, 320 MB | 0.6 s, 14 MB | 0.9 s, 10 MB | 5.6x | 23x |
| benchmarks | 3.8 s, 357 MB | 0.4 s, 14 MB | 0.6 s, 10 MB | 9.0x | 26x |
| sample 50% | 9.5 s, 551 MB | 0.7 s, 16 MB | 1.0 s, 11 MB | 13x | 35x |
| combine | 7.5 s, 442 MB | 0.8 s, 15 MB | 1.2 s, 11 MB | 9.1x | 29x |
| crop | 4.6 s, 438 MB | 0.9 s, 15 MB | 1.2 s, 11 MB | 5.3x | 29x |
| wipe links | 4.6 s, 421 MB | 0.5 s, 14 MB | 0.7 s, 11 MB | 9.4x | 31x |
| snap | 5.8 s, 479 MB | 1.0 s, 20 MB | 1.3 s, 16 MB | 5.8x | 24x |

### 57,792 people, with network routes and one unselected plan each (like MATSim output)

A 128 MB plans file.

| Command | Python | Rust | Rust, 1 thread | Faster | Less memory |
| --- | --- | --- | --- | --- | --- |
| summary | 15.6 s, 944 MB | 3.6 s, 15 MB | 4.7 s, 11 MB | 4.3x | 63x |
| benchmarks | 16.9 s, 1,125 MB | 2.7 s, 14 MB | 3.0 s, 11 MB | 6.3x | 78x |
| sample 50% | 47.7 s, 2,108 MB | 4.0 s, 16 MB | 5.4 s, 11 MB | 12x | 130x |
| combine | 41.1 s, 1,565 MB | 5.0 s, 16 MB | 6.5 s, 11 MB | 8.3x | 97x |
| crop | 23.8 s, 1,318 MB | 4.9 s, 16 MB | 6.4 s, 11 MB | 4.9x | 82x |
| wipe links | 21.3 s, 1,437 MB | 3.1 s, 14 MB | 3.5 s, 10 MB | 6.9x | 101x |
| snap | 23.8 s, 1,636 MB | 4.7 s, 20 MB | 5.9 s, 15 MB | 5.0x | 81x |

### 115,267 people, with network routes and one unselected plan each (like MATSim output)

A 256 MB plans file.

| Command | Python | Rust | Rust, 1 thread | Faster | Less memory |
| --- | --- | --- | --- | --- | --- |
| summary | 27.9 s, 1,716 MB | 7.8 s, 16 MB | 9.4 s, 10 MB | 3.6x | 109x |
| benchmarks | 33.6 s, 2,078 MB | 4.7 s, 15 MB | 6.0 s, 10 MB | 7.1x | 139x |
| sample 50% | 94.7 s, 4,039 MB | 8.4 s, 17 MB | 10.5 s, 11 MB | 11x | 242x |
| combine | 71.2 s, 2,958 MB | 8.9 s, 17 MB | 11.5 s, 11 MB | 8.0x | 178x |
| crop | 39.4 s, 2,358 MB | 7.0 s, 17 MB | 9.6 s, 11 MB | 5.7x | 141x |
| wipe links | 35.9 s, 2,697 MB | 4.7 s, 14 MB | 6.5 s, 11 MB | 7.7x | 186x |
| snap | 45.1 s, 3,072 MB | 9.2 s, 21 MB | 11.5 s, 15 MB | 4.9x | 146x |

### 57,575 people, selected plans only, no routes (like MATSim input)

A 43 MB plans file.

| Command | Python | Rust | Rust, 1 thread | Faster | Less memory |
| --- | --- | --- | --- | --- | --- |
| summary | 11.2 s, 420 MB | 1.2 s, 13 MB | 1.9 s, 8 MB | 9.1x | 32x |
| benchmarks | 13.8 s, 600 MB | 1.1 s, 12 MB | 1.5 s, 8 MB | 12x | 49x |
| sample 50% | 41.1 s, 726 MB | 1.5 s, 15 MB | 2.4 s, 8 MB | 27x | 48x |
| combine | 30.8 s, 727 MB | 2.0 s, 15 MB | 2.7 s, 8 MB | 16x | 48x |
| crop | 17.8 s, 606 MB | 1.5 s, 15 MB | 2.2 s, 8 MB | 12x | 41x |
| wipe links | 15.1 s, 671 MB | 1.3 s, 14 MB | 1.9 s, 8 MB | 11x | 47x |
| snap | 17.3 s, 460 MB | 2.4 s, 20 MB | 2.8 s, 15 MB | 7.1x | 23x |

### 57,792 people, as the first, with each household's people apart in the file

A 128 MB plans file.

| Command | Python | Rust | Rust, 1 thread | Faster | Less memory |
| --- | --- | --- | --- | --- | --- |
| summary | 13.6 s, 944 MB | 5.8 s, 142 MB | 6.9 s, 138 MB | 2.3x | 6.7x |
| benchmarks | 15.9 s, 1,125 MB | 2.1 s, 14 MB | 2.8 s, 10 MB | 7.5x | 80x |
| sample 50% | 47.3 s, 2,107 MB | 6.8 s, 143 MB | 8.0 s, 138 MB | 6.9x | 15x |
| combine | 35.7 s, 1,567 MB | 7.1 s, 143 MB | 8.7 s, 138 MB | 5.1x | 11x |
| crop | 21.1 s, 1,318 MB | 6.5 s, 143 MB | 7.8 s, 138 MB | 3.3x | 9.2x |
| wipe links | 18.8 s, 1,437 MB | 2.5 s, 14 MB | 3.2 s, 11 MB | 7.4x | 103x |
| snap | 22.6 s, 1,636 MB | 5.0 s, 20 MB | 6.2 s, 15 MB | 4.5x | 80x |

In the scattered tables, benchmarks, wipe links and snap work on each
person alone, so they need no regrouping. The others use the default
128 MB chunks; `--regroup_chunk_mb 32` brings them to about 48 MB.

## At scale

Scattered input, the hardest case, with `--regroup_chunk_mb 32`:

| People | Plans file | Command | Most memory | Time |
| --- | --- | --- | --- | --- |
| 1 million | 1.3 GB | regroup | 48 MB | 72 s |
| 9 million | 11.7 GB (read gzipped) | summary, after regrouping | 48 MB | 876 s |

Memory did not move between one and nine million people. 60 million has
not been run: by these figures it would take the same memory, about 80 GB
of uncompressed input and twice that in free disk while regrouping, and
somewhat under two hours on this two core machine. Input that is already
grouped by household skips the regrouping and its disk.

## What these figures are and are not

- One run of each on a shared two core machine; expect a few percent
  either way. More cores help this crate (reading and writing use up to
  8) and not the Python package, so the time gap here is the small end.
- The populations are synthetic (`examples/make_population.rs`):
  households of one to five, days of two to six activities, routes on a
  grid network. Real plans with longer routes weigh more per person in
  both tools.
- The two tools do not give identical output files: see
  [CHANGES.md](CHANGES.md) for where this crate chose the correct number
  over the Python one. They do the same work.
- "Most memory" is the peak resident memory of the whole process, the
  Python interpreter and its libraries included (about 150 MB before any
  population is read).

## Repeating them

```sh
cargo build --release --features all-formats --bins --examples
python3 -m venv pyref && pyref/bin/pip install cml-pam==0.4.0
python3 tools/benchmark/run.py --out bench --households 5000,25000,50000 \
    --python-pam pyref/bin/pam
```

`bench/RESULTS.md` and `bench/results.csv` hold the results.
`tools/perf_check.sh` is the short version that runs in continuous
testing and fails if this crate exceeds its limits.
