# Mycel v1 design

Agreed with Matti in the planning session of 6 December 2026. Changing any of this is fine; say so first.

## Why

Matti loves large datasets and the ways they can be visualised, most of all when the visualisation is live. Mycel is a native app for his CachyOS PC that takes in as much data as the hardware can handle, gathers and processes it live, and shows it. The long-term picture has three parts, built in this order:

1. **Baseline (v1):** the data engine. Taking data in, holding it under a cap, aggregating it through a node graph, as fast as the machine allows.
2. **Visualisation:** a GPU-heavy graphics overhaul with many animated and static views, and panels that flow and merge like organisms.
3. **Dynamics:** machines (ball mixers, crushers and so on) that generate data physically, like the "every ball crushed splits into 3" videos.

Inspiration for later stages: Obsidian's graph view, F1 data analytics pages, lists of LLM weights, sorting algorithm visualisations.

## Goals for v1

- A solid, modular baseline for the whole project. New data types, node types, file readers and views must be addable without rewriting the core.
- Use the PC fully: Intel Core i7-12700K (20 threads), 32 GB DDR5-5600, RTX 5070 12 GB.
- Data comes from built-in generators, including sorting algorithms running on huge lists.
- The core is designed for four shapes of data: streams (timed rows), grids (big 2D arrays of numbers), lists (arrays being reordered) and networks (nodes and edges). v1 ships generators and nodes for streams, grids and lists; networks have their data layout defined so they can flow through generic nodes, with generators and views later.
- Aggregation (filter, group, average and so on) through a node graph that Matti wires together.
- An adjustable hard cap on memory, starting at 20 GB RAM and 10 GB graphics memory. At the cap the oldest data is dropped and a counter shows how much.
- Files bigger than RAM work from day one, by reading them off the NVMe drive in chunks.
- A Full / Polite switch: Full takes everything, Polite leaves room for gaming.
- A benchmark button reporting rows per second, memory and frame time, saved per version so each version can be compared with the last.

## Non-goals for v1

- Looks. The UI is plain and only there to prove every part works: a node graph, a few test charts, a performance readout. Ugly is acceptable.
- Reproducibility. Runs are random; there is no rewind or seeding.
- Importing outside files (Obsidian vaults, model weights, CSV, Parquet) and live online feeds. These come after v1, in that order.
- Dynamics and the visualisation overhaul.
- Laptop support, other platforms, the browser.

## Anti-goals

- A core that only fits tables, so networks or endless streams have to be bolted on later.
- Memory growth past the cap, or the PC grinding into swap.
- Hiding where time goes: every node reports its cost.

## Constraints

- CachyOS, KDE Plasma on Wayland, single 2560×1440 165 Hz monitor.
- Rust, compiled for the native CPU (AVX2 on the 12700K).
- Claude builds and maintains it; Matti runs it and reports back.
- Delivered through the private repo `Taqueusz-13/Mycel` with a `run.sh`, like Harepin.

## Approaches considered

- **All our own engine.** Full control, most work, most room for bugs.
- **Built on Polars.** Fastest start and out-of-core table queries for free, but centred on tables, so networks and endless live data would fit awkwardly.
- **Hybrid (chosen).** Our own core for memory, the cap, the node graph, live aggregation and GPU work, with borrowed libraries where they save real work: Apache Arrow's in-memory format and its IPC file format, so data can move to Polars, DuckDB or DataFusion later without conversion. Matti chose hybrid with speed and modularity first.

## The design

### Crates

A Cargo workspace, one crate per concern, so later stages add crates rather than reshape old ones:

| crate | job |
|---|---|
| `mycel-core` | data model, kinds, memory budget, parameters, the `Node` trait, node registry, graph, scheduler and engine, power modes |
| `mycel-nodes` | the built-in nodes; each registers itself with the registry |
| `mycel-io` | Arrow IPC snapshot writer and chunked reader (later: CSV, Parquet, Polars) |
| `mycel-gpu` | wgpu compute context, graphics memory accounting and kernels |
| `mycel-bench` | benchmark suites, saved history, the `mycel-bench` command |
| `mycel-app` | the plain eframe test UI |

Modules are compiled in, not loaded at run time, and pass data in large batches, so the joins between modules cost close to nothing.

### Data

Everything that flows is a `Batch`: an Arrow `RecordBatch` plus its kind, an optional shape, and a sequence number. Batches are shared by reference counting and never copied when passed between nodes.

| kind | layout |
|---|---|
| Table | any columns |
| Stream | rows with a `t` column (seconds since the run started) |
| Grid | one `value` column of f32 holding width × height cells row by row, with the shape on the batch |
| List | an `index` and a `value` column: a sampled view of a large array |
| Network | an edges batch with `src`, `dst` and optional `weight`; node attributes as a Table |

Kinds are open: a new one is a new variant plus its layout convention. Ports say which kinds they accept and the UI refuses wrong connections.

### Memory

One `Budget` holds the RAM and graphics memory caps and atomic counters. Every batch carries a ticket that counts its bytes while it is alive and releases them when the last reference drops.

- Anything that creates data in bulk (generators, the sorter's array, the file reader) reserves bytes first. A reservation that would cross the cap is refused, so accounted memory never passes it; the node then shrinks or skips its output and the refused rows are counted as dropped.
- Nodes that keep history (Store, rolling windows) can be asked to give up their oldest data. Between ticks the engine evicts oldest-first across all of them until usage is below the cap minus headroom for the next tick. Evicted rows and bytes go on the dropped counter.
- The readout shows accounted memory against the cap and the process's real resident size from `/proc`, so any gap is visible.
- Graphics memory works the same way through the GPU context; kernels process data in chunks sized to fit.
- Caps are adjustable while running and saved in settings.

### Node graph

A node declares input and output ports, parameters (number ranges, integers, choices, toggles, text, and one-shot buttons) and a `process` step that turns this tick's input batches into output batches. Nodes that hold memory also report it and support eviction. Parameters are described generically, so the UI builds controls for any node without knowing it.

The engine runs on its own thread. Each tick it sorts the graph into levels; nodes in a level run in parallel, and nodes also split their own work across threads. Rate parameters are per second, so the tick rate doesn't change how much data flows. Graph edits, parameter changes and commands arrive on a channel and apply between ticks. Cycles are refused. Graphs save and load as RON files.

Per node the engine records rows in and out, bytes held, and time spent, and publishes totals: rows per second, MB per second, tick time, memory, dropped rows.

### Built-in nodes for v1

- **Sources:** random walk streams, point clouds (moving clusters), animated grids (layered noise), the sorter, Arrow file reader.
- **Sorter:** holds a large array (default 1 million, up to what the cap allows) and runs a sorting algorithm on its own thread with counted compares and writes, at a speed you set. Algorithms: quicksort, merge sort, heapsort, shellsort, LSD radix, insertion, bubble. Start data: random, nearly sorted, reversed, few unique. Outputs a sampled view of the array (List) and a stream of compares, writes and sortedness.
- **Transforms:** filter, math, rolling window, group-by, histogram, 2D density (GPU when available), downsample, stats, merge, sample, grid reduce, grid pool.
- **Sinks:** Store (keeps history under the cap, passes data through, saved by snapshots) and Chart (feeds a test chart in the UI).

### Files and snapshots

A snapshot writes every Store's data to Arrow IPC files in `~/.local/share/mycel/snapshots/<time>/`. The file reader streams any Arrow IPC file back batch by batch at a set rate, so a file larger than RAM passes through the graph while memory stays under the cap. The benchmark can write and read back a file of any size to prove it.

### Power modes

Full uses a thread pool with every hardware thread and an uncapped tick rate where nodes ask for it. Polite uses about a quarter of the threads at lower priority (nice 10) and caps the tick rate at 30 Hz. Switching rebuilds the pool between ticks.

### GPU

`mycel-gpu` opens a high-performance Vulkan adapter through wgpu 30 (the version eframe 0.38 uses) and tracks its buffers against the graphics memory cap. v1 kernels: 2D density binning and min/max/sum reduction. Each has a CPU fallback, and tests check the two agree when a GPU is present.

### Benchmark

`mycel-bench` (and a button in the app) runs fixed suites for a set time: stream pipeline, point density on CPU and GPU, grid generation and reduction, each sorting algorithm, snapshot write and chunked read. It reports rows per second, MB per second, peak memory and tick times (median and 99th percentile), appends the run to `~/.local/share/mycel/bench/history.toml` with the version and commit, and prints the change against the previous version. Targets are set after the first measurements on Matti's PC.

### Test UI

Plain eframe: a toolbar (run/pause, Full/Polite, snapshot, benchmark, caps, load/save graph, example graphs), a node editor (add, drag, wire and delete nodes), a parameter panel for the selected node, chart panels for Chart nodes (lines for streams and tables, an image for grids, points for lists) and the performance readout. A custom node editor is used because egui-snarl does not yet support egui 0.38.

## Left to the builder

Internal module layout, exact default values, tick headroom, chunk sizes, which example graphs ship, and the benchmark durations.

## Calls made by Claude, not yet confirmed by Matti

- Arrow as the in-memory format and Arrow IPC for snapshots.
- A snapshot button and the out-of-core file test.
- Network generators wait until after v1.
- Polite mode's quarter of threads, nice 10 and 30 Hz cap.
