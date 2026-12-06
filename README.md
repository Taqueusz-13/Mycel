# Mycel

A native app for CachyOS that takes in as much data as the machine can handle, gathers it
through a node graph, and shows it live. Version 0.1 is the engine: generators, a memory cap,
the graph, Arrow snapshots, the graphics card for point density, and a benchmark. The UI is
deliberately plain; the visualisation overhaul is the next stage.

```
./run.sh          # update, build and open the app
./run.sh bench    # run the benchmark and compare with the last version
./run.sh test     # run the tests
```

The first build takes a few minutes.

## Using it

Right-click the canvas to add a node. Drag from an output dot to an input dot to wire them;
click the dot in the middle of a wire to cut it. Select a node to change its settings on the
right. The examples menu has ready-made graphs, and the graph menu saves and loads your own
(`~/.config/mycel/graphs`). The last graph reopens on start.

Sources make data: `walk` (random-walk series), `blobs` (points around moving clusters),
`field` (an animated noise grid), `sorter` (a huge array being sorted, at a speed you set)
and `file` (streams any Arrow file). Transforms filter, compute, window, group, bin and thin
it. `store` keeps history; `chart` shows whatever reaches it in the panel at the bottom.

## Memory

The RAM and VRAM caps in the toolbar (20 GB and 10 GB to start) are hard limits on what
Mycel counts. Sources reserve memory before making data and skip a tick's rows when there's
no room. Stores keep history until the cap, then the oldest data goes first. The readout
shows rows dropped, counted memory, and the real size of the process.

`snapshot` writes every store's data to `~/.local/share/mycel/snapshots/<time>/` as Arrow
files. A `file` node can stream them, or any Arrow file larger than RAM, back through a graph.

## Power

`full` uses every thread. `polite` uses a quarter of them at low priority and 30 ticks a
second, for when you're gaming.

## Benchmark

`./run.sh bench` (or the button) runs fixed suites: a stream pipeline, point density on the
CPU and graphics card, a 2048² grid, every sorting algorithm, and an out-of-core test that
writes a 4 GB file and streams it back under a 1 GB cap. Results go to
`~/.local/share/mycel/bench/history.toml` with the version and commit, and each run prints
the change against the previous version. Options: `--seconds N`, `--out-of-core GB`,
`--sort-items N`, `--rate R`, `--no-gpu`, `--no-save`.

## Layout

| crate | job |
|---|---|
| `mycel-core` | data model, memory budget, node API, graph engine |
| `mycel-nodes` | built-in nodes |
| `mycel-io` | Arrow files |
| `mycel-gpu` | wgpu compute |
| `mycel-bench` | benchmark |
| `mycel-app` | the test UI |

The design is in `docs/superpowers/specs/2026-12-06-mycel-v1-design.md`.
