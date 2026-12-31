# Performance measurements

Every number here was measured; how to repeat it is given with it.

## Terminal throughput (`cat` of 100 MB, headless)

`cargo run --release -p wharfterm-term --example feed_throughput [MiB]` feeds
100 MiB of a colored `ls -l`-like listing (SGR color changes on every line)
through `wharfterm_term::Terminal` (120x40, 10000 lines of scrollback) in 64 KiB
chunks, as the pane reader does. This is the parser and grid only: no
transport, no drawing.

| Date       | Machine                          | Build   | Result                          |
|------------|----------------------------------|---------|---------------------------------|
| 2026-11-19 | Linux, Intel i7-1360P (16 threads) | release | 0.86 s, 1.04 s, 1.07 s: 94-117 MiB/s |

So the terminal itself handles `cat` of 100 MB in about 1 s on this machine.
What drawing adds is not measured yet (below).

## Not measured yet (needs a display)

- Cold start of the window: time from `wharfterm` to the first frame with the
  shell prompt.
- `cat` of a 100 MB file in the window, end to end (transport + terminal +
  drawing): `time cat big.txt` inside `wharfterm`.
- Idle CPU: `wharfterm` open with an idle shell for a minute, CPU from `top` or
  `pidstat -p <pid> 10 6`.

The build machine has no display, so these are measured by hand.
