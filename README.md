# Mycel

A native app for CachyOS that takes in as much data as the machine can handle, gathers it
through a node graph, and shows it live. Version 0.2 adds the first real views, drawn by
Mycel's own GPU renderer: a sorter with a history waterfall, density heatmaps that can carry
a second field, line, point and bar streams, and a memory view. They read data at the
screen's rate and glide between values, with bloom you can switch off. Watch mode shows
the views alone, and the Import tab brings in your own Arrow files.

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
it. `store` keeps history; `chart` shows whatever reaches it as a view at the bottom. A
sorter shows its own view without a chart.

## Views and watch mode

Each view is a box with its title on the frame. Small switches sit on the right of the
frame: bars or dots for a sorter, log scale for a heatmap, and `+ chart N` to lay a second
density field over the first in green. `effects` in the toolbar turns bloom, glow and the
vignette on and off. Press `F` (or `watch`) for watch mode: views only, with corner
readouts when `HUD` is on. `Esc` comes back, `F11` toggles fullscreen.

The views run on the window's graphics device, which compute shares when it can (the
readout says "shared"). Under `polite`, compute hands the card back to drawing between
chunks. The readout shows frame time and its p99: the target is under 6.5 ms at 165 Hz.

## Importing

Drop `.arrow` files on the window, use `pick files…` on the Import tab, or type a path.
Each file shows its columns, first rows, row count and size against your RAM cap before you
add it. Set the kind if the file doesn't say, give grids a size, and rename columns
(`time=t, val=value`) so they match what the views expect. `add to graph` puts in a file
node with a chart.

The Import tab also watches a folder (`~/mycel-in` to start). New files appear in the list,
or join the graph on their own if you tick the box. When a file a node is reading changes,
the node reopens it, so an exporter that overwrites the same file keeps the view fresh.

Files are Arrow IPC *file* format (`.arrow`, also called Feather v2). `mycel.kind` in the
schema metadata (`table`, `stream`, `grid`, `list`, `network`) and `mycel.shape` (`WxH`) for
grids save setting them by hand. From a web page with no build step:

```html
<script type="module">
import { tableFromArrays, tableToIPC } from 'https://cdn.jsdelivr.net/npm/apache-arrow@21.2.0/+esm';
const table = tableFromArrays({ t: new Float64Array(times), value: new Float32Array(values) });
table.schema.metadata.set('mycel.kind', 'stream');
const blob = new Blob([tableToIPC(table, 'file')]);
// download it as something.arrow into ~/mycel-in
</script>
```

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
| `mycel-view` | view models and the GPU renderer (bloom, eased fields, waterfall) |
| `mycel-bench` | benchmark |
| `mycel-app` | the app |

The v1 design is in `docs/superpowers/specs/2026-12-06-mycel-v1-design.md`; the 0.2 plan is
in `docs/plans/2026-12-14-v0.2-first-pixels.md`. JetBrains Mono is bundled under the SIL
Open Font License (`crates/mycel-app/assets`).
