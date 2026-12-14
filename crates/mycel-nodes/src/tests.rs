use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::types::Float64Type;
use arrow_array::{Array, ArrayRef, Float32Array};
use mycel_core::{Batch, EdgeDesc, Engine, EngineConfig, Kind, Node, ParamValue, Power, Tap};

use crate::testkit::Kit;
use crate::util::*;
use crate::*;

fn f64col(p: &mycel_core::Packet, name: &str) -> Vec<f64> {
    p.data.column_by_name(name).unwrap().as_primitive::<Float64Type>().values().to_vec()
}

fn set(n: &mut dyn Node, name: &str, v: ParamValue) {
    assert!(n.params_mut().set(name, v), "bad param {name}");
}

#[test]
fn walk_rate_scales_with_dt() {
    let k = Kit::new(1 << 30);
    let mut w = walk::Walk::new();
    set(&mut w, "rate", ParamValue::F(10_000.0));
    set(&mut w, "series", ParamValue::I(7));
    let (o, _) = k.run_dt(&mut w, &[], 0.1).unwrap();
    assert_eq!(o[0][0].rows(), 1000);
    let (o, _) = k.run_dt(&mut w, &[], 0.25).unwrap();
    assert_eq!(o[0][0].rows(), 2500);
    assert_eq!(o[0][0].kind, Kind::Stream);
    let ts = f64col(&o[0][0], "t");
    assert!(ts.iter().all(|t| *t > 0.1 && *t <= 0.35 + 1e-9));
}

#[test]
fn generators_respect_the_cap() {
    let k = Kit::new(10_000);
    let mut w = walk::Walk::new();
    set(&mut w, "rate", ParamValue::F(1e7));
    let (o, status) = k.run_dt(&mut w, &[], 0.1).unwrap();
    assert!(o[0].is_empty());
    assert!(status.unwrap().contains("capped"));
    assert!(k.budget.dropped_rows() >= 1_000_000);
    assert!(k.budget.ram_used() <= 10_000);
}

#[test]
fn sorter_sorts_to_the_end() {
    let k = Kit::new(1 << 30);
    let mut s = sorter::Sorter::new();
    set(&mut s, "size", ParamValue::I(50_000));
    set(&mut s, "speed", ParamValue::F(1e10));
    set(&mut s, "again", ParamValue::B(false));
    let mut last = String::new();
    for _ in 0..200 {
        let (o, st) = k.run_dt(&mut s, &[], 0.016).unwrap();
        last = st.unwrap_or_default();
        if last.contains("sorted 50.0k") {
            let v = o[0][0].data.column_by_name("value").unwrap().as_any().downcast_ref::<Float32Array>().unwrap().values().to_vec();
            assert!(v.windows(2).all(|w| w[0] <= w[1]));
            assert_eq!(o[1][0].kind, Kind::Stream);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("never finished: {last}");
}

#[test]
fn sorter_capped_when_too_big() {
    let k = Kit::new(1 << 20);
    let mut s = sorter::Sorter::new();
    set(&mut s, "size", ParamValue::I(2_000_000_000));
    let (o, st) = k.run_dt(&mut s, &[], 0.1).unwrap();
    assert!(o[0].is_empty());
    assert!(st.unwrap().starts_with("capped"));
    assert_eq!(s.held_bytes(), 0);
    assert_eq!(k.budget.ram_used(), 0);
}

#[test]
fn filter_keeps_matching() {
    let k = Kit::new(1 << 30);
    let mut f = filter::Filter::new();
    set(&mut f, "value", ParamValue::F(2.0));
    let p = k.packet(vec![("value", arr_f64(vec![1.0, 2.0, 3.0, 4.0])), ("other", arr_f64(vec![9.0; 4]))]);
    let o = k.run(&mut f, &[vec![p]]).unwrap();
    assert_eq!(f64col(&o[0][0], "value"), vec![3.0, 4.0]);
    assert_eq!(o[0][0].data.num_columns(), 2);
}

#[test]
fn filter_unknown_column_errors() {
    let k = Kit::new(1 << 30);
    let mut f = filter::Filter::new();
    set(&mut f, "column", ParamValue::T("nope".into()));
    let p = k.packet(vec![("value", arr_f64(vec![1.0]))]);
    let e = k.run(&mut f, &[vec![p]]).unwrap_err();
    assert!(e.0.contains("no column 'nope'"), "{}", e.0);
}

#[test]
fn math_adds_a_column() {
    let k = Kit::new(1 << 30);
    let mut m = math::Math::new();
    let p = k.packet(vec![("value", arr_f64(vec![1.0, 2.0]))]);
    let o = k.run(&mut m, &[vec![p]]).unwrap();
    assert_eq!(f64col(&o[0][0], "result"), vec![2.0, 4.0]);
}

#[test]
fn window_mean_per_group() {
    let k = Kit::new(1 << 30);
    let mut w = window::Window::new();
    set(&mut w, "length", ParamValue::I(2));
    let p = k.packet(vec![("series", arr_f64(vec![0.0, 0.0, 0.0, 1.0])), ("value", arr_f64(vec![1.0, 3.0, 5.0, 10.0]))]);
    let o = k.run(&mut w, &[vec![p]]).unwrap();
    assert_eq!(f64col(&o[0][0], "group"), vec![0.0, 1.0]);
    assert_eq!(f64col(&o[0][0], "mean"), vec![4.0, 10.0]);
    assert_eq!(f64col(&o[0][0], "count"), vec![2.0, 1.0]);
}

#[test]
fn groupby_sum() {
    let k = Kit::new(1 << 30);
    let mut g = groupby::GroupBy::new();
    set(&mut g, "agg", ParamValue::C(0));
    let p = k.packet(vec![("series", arr_f64(vec![2.0, 1.0, 2.0])), ("value", arr_f64(vec![1.0, 5.0, 3.0]))]);
    let o = k.run(&mut g, &[vec![p.clone()]]).unwrap();
    assert_eq!(f64col(&o[0][0], "key"), vec![1.0, 2.0]);
    assert_eq!(f64col(&o[0][0], "sum"), vec![5.0, 4.0]);
    set(&mut g, "running", ParamValue::B(true));
    k.run(&mut g, &[vec![p.clone()]]).unwrap();
    let o = k.run(&mut g, &[vec![p]]).unwrap();
    assert_eq!(f64col(&o[0][0], "sum"), vec![10.0, 8.0]);
}

#[test]
fn histogram_counts_total() {
    let k = Kit::new(1 << 30);
    let mut h = histogram::Histogram::new();
    set(&mut h, "bins", ParamValue::I(10));
    let v: Vec<f64> = (0..1000).map(|i| i as f64).collect();
    let p = k.packet(vec![("value", arr_f64(v))]);
    let o = k.run(&mut h, &[vec![p]]).unwrap();
    let c = f64col(&o[0][0], "count");
    assert_eq!(c.iter().sum::<f64>(), 1000.0);
    assert!(c.iter().all(|&x| x == 100.0), "{c:?}");
}

#[test]
fn density_cpu_total_equals_points_in_range() {
    let k = Kit::new(1 << 30);
    let mut d = density::Density::new();
    set(&mut d, "decay", ParamValue::F(0.0));
    set(&mut d, "width", ParamValue::I(16));
    set(&mut d, "height", ParamValue::I(16));
    let xs: Vec<f32> = (0..100_000).map(|i| (i % 300) as f32 / 100.0 - 1.5).collect();
    let ys: Vec<f32> = vec![0.25; 100_000];
    let inside = xs.iter().filter(|&&x| (-1.0..1.0).contains(&x)).count();
    let p = k.packet(vec![("x", Arc::new(Float32Array::from(xs)) as ArrayRef), ("y", Arc::new(Float32Array::from(ys)) as ArrayRef)]);
    let o = k.run(&mut d, &[vec![p]]).unwrap();
    let g = &o[0][0];
    assert_eq!(g.shape, Some([16, 16]));
    let v = g.data.column(0).as_any().downcast_ref::<Float32Array>().unwrap();
    assert_eq!(v.values().iter().map(|&x| x as f64).sum::<f64>() as usize, inside);
}

#[test]
fn downsample_keeps_extremes() {
    let mut ys: Vec<f64> = (0..100_000).map(|i| (i as f64 * 0.01).sin()).collect();
    ys[31_337] = 50.0;
    ys[77_777] = -50.0;
    let keep = downsample::m4(None, &ys, 100);
    assert!(keep.len() <= 400);
    assert!(keep.contains(&31_337) && keep.contains(&77_777));
    assert!(keep.contains(&0) && keep.contains(&99_999));
}

#[test]
fn stats_mean_std() {
    let k = Kit::new(1 << 30);
    let mut s = stats::Stats::new();
    let v: Vec<f64> = (1..=100_000).map(|i| i as f64).collect();
    let p = k.packet(vec![("value", arr_f64(v))]);
    let o = k.run(&mut s, &[vec![p]]).unwrap();
    assert_eq!(f64col(&o[0][0], "count"), vec![100_000.0]);
    assert!((f64col(&o[0][0], "mean")[0] - 50_000.5).abs() < 1e-6);
    let std = f64col(&o[0][0], "std")[0];
    assert!((std - 28_867.66).abs() < 0.1, "{std}");
    assert_eq!(f64col(&o[0][0], "max"), vec![100_000.0]);
    // Switching to a running total starts from zero, then adds up.
    let one = k.packet(vec![("value", arr_f64(vec![1.0; 10]))]);
    s.params_mut().set("running", ParamValue::B(true));
    k.run(&mut s, &[vec![one.clone()]]).unwrap();
    let o = k.run(&mut s, &[vec![one]]).unwrap();
    assert_eq!(f64col(&o[0][0], "count"), vec![20.0]);
}

#[test]
fn grid_reduce_rows() {
    let k = Kit::new(1 << 30);
    let g: mycel_core::Packet =
        Arc::new(Batch::forced(&k.budget, Kind::Grid, table(vec![("value", arr_f32(vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]))])).shaped(3, 2));
    let mut r = grid_ops::GridReduce::new();
    let o = k.run(&mut r, &[vec![g.clone()]]).unwrap();
    assert_eq!(f64col(&o[0][0], "value"), vec![2.0, 5.0]);
    let mut pool = grid_ops::GridPool::new();
    set(&mut pool, "factor", ParamValue::I(2));
    let o = k.run(&mut pool, &[vec![g]]).unwrap();
    assert_eq!(o[0][0].shape, Some([2, 1]));
}

#[test]
fn chart_publishes_a_rolling_stream() {
    let k = Kit::new(1 << 30);
    let mut w = walk::Walk::new();
    set(&mut w, "series", ParamValue::I(3));
    let mut c = chart::Chart::new();
    for _ in 0..5 {
        let o = k.run(&mut w, &[]).unwrap();
        k.run(&mut c, &[o[0].clone()]).unwrap();
    }
    match k.taps.get(1).as_deref() {
        Some(Tap::Lines { lines, .. }) => {
            assert_eq!(lines.len(), 3);
            assert!(lines.iter().all(|(_, p)| !p.is_empty()));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn file_source_streams_all_rows_under_a_small_cap() {
    let k = Kit::new(1 << 30);
    let dir = std::env::temp_dir().join(format!("mycel-file-test-{}", mycel_io::timestamp()));
    let packets: Vec<_> = (0..20).map(|i| k.packet(vec![("value", arr_f64(vec![i as f64; 10_000]))])).collect();
    mycel_io::write_packets(&dir, "f", &packets).unwrap();
    drop(packets);
    // A cap of ~1 MB with 80 KB batches: the reader has to wait for room, never drop.
    let small = Kit::new(1 << 20);
    let mut f = file_source::FileSource::new();
    set(&mut f, "path", ParamValue::T(dir.join("f.arrow").display().to_string()));
    set(&mut f, "loop", ParamValue::B(false));
    set(&mut f, "rate", ParamValue::F(1e9));
    let mut total = 0;
    let mut held: Vec<mycel_core::Packet> = Vec::new();
    for _ in 0..100 {
        let o = small.run(&mut f, &[]).unwrap();
        total += o[0].iter().map(|p| p.rows()).sum::<usize>();
        held.extend(o[0].iter().cloned());
        assert!(small.budget.ram_used() <= 1 << 20);
        held.clear();
    }
    assert_eq!(total, 200_000);
    assert_eq!(small.budget.dropped_rows(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn every_registered_node_survives_a_tick_in_an_engine() {
    let reg = Arc::new(registry());
    let mut e = Engine::new(reg.clone(), EngineConfig { power: Power::Polite, ..Default::default() });
    let w = e.add_node("walk", [0.0; 2]).unwrap();
    let b = e.add_node("blobs", [0.0; 2]).unwrap();
    let f = e.add_node("field", [0.0; 2]).unwrap();
    for info in reg.types() {
        let id = e.add_node(info.type_name, [0.0; 2]).unwrap();
        if let Some(port) = info.inputs.first() {
            let src = if port.kinds.contains(Kind::Grid) { f } else if info.type_name == "density" { b } else { w };
            e.connect(EdgeDesc::new(src, 0, id, 0)).unwrap();
        }
    }
    for _ in 0..5 {
        e.step(0.02);
    }
    let st = e.stats();
    for n in &st.nodes {
        assert!(n.error.is_none() || n.error.as_deref().unwrap().contains("no column"), "node {} failed: {:?}", n.id, n.error);
    }
    assert!(st.total_rows_gen > 0);
}

#[test]
fn file_source_counts_the_batch_it_holds() {
    let k = Kit::new(1 << 30);
    let dir = std::env::temp_dir().join(format!("mycel-file-count-{}", mycel_io::timestamp()));
    // One big batch of 1M f64 rows, read 1000 rows a tick: most of it waits as a slice.
    let packets = vec![k.packet(vec![("value", arr_f64(vec![1.0; 1_000_000]))])];
    mycel_io::write_packets(&dir, "f", &packets).unwrap();
    drop(packets);
    let kit = Kit::new(1 << 30);
    let mut f = file_source::FileSource::new();
    set(&mut f, "path", ParamValue::T(dir.join("f.arrow").display().to_string()));
    set(&mut f, "rate", ParamValue::F(1000.0));
    let (o, _) = kit.run_dt(&mut f, &[], 1.0).unwrap();
    assert_eq!(o[0][0].rows(), 1000);
    // The 8 MB batch is held and counted, not just the 8 KB piece that was sent.
    assert!(f.held_bytes() >= 8_000_000, "held {}", f.held_bytes());
    assert!(kit.budget.ram_used() >= 8_000_000, "used {}", kit.budget.ram_used());
    drop(o);
    drop(f);
    assert_eq!(kit.budget.ram_used(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn file_source_overrides_kind_shape_and_names() {
    let k = Kit::new(1 << 30);
    let dir = std::env::temp_dir().join(format!("mycel-file-override-{}", mycel_io::timestamp()));
    let packets = vec![k.packet(vec![("time", arr_f64(vec![0.0, 1.0])), ("val", arr_f64(vec![5.0, 6.0]))])];
    mycel_io::write_packets(&dir, "f", &packets).unwrap();
    let mut f = file_source::FileSource::new();
    set(&mut f, "path", ParamValue::T(dir.join("f.arrow").display().to_string()));
    set(&mut f, "kind", ParamValue::C(2));
    set(&mut f, "rename", ParamValue::T("time=t, val=value, bad".into()));
    let (o, _) = k.run_dt(&mut f, &[], 1.0).unwrap();
    assert_eq!(o[0][0].kind, Kind::Stream);
    assert_eq!(f64col(&o[0][0], "t"), vec![0.0, 1.0]);
    assert_eq!(f64col(&o[0][0], "value"), vec![5.0, 6.0]);
    assert_eq!(file_source::parse_shape("64x32"), Some([64, 32]));
    assert_eq!(file_source::parse_shape(" 8 × 4 "), Some([8, 4]));
    assert_eq!(file_source::parse_shape("nope"), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sorter_publishes_a_live_handle() {
    let k = Kit::new(1 << 30);
    let mut s = sorter::Sorter::new();
    set(&mut s, "size", ParamValue::I(10_000));
    set(&mut s, "speed", ParamValue::F(1e10));
    k.run_dt(&mut s, &[], 0.016).unwrap();
    let live = match k.taps.get(1).as_deref() {
        Some(Tap::Live(l)) => l.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(live.len(), 10_000);
    let mut out = vec![0.0; 3];
    assert!(live.sample_into(&[0, 5000, 9999], &mut out));
    assert!(out.iter().all(|v| (0.0..=1.0).contains(v)));
    assert_eq!(live.label(), "quicksort");
    // Stopping the sort frees the array even though the handle lives on.
    s.shutdown();
    drop(s);
    assert!(!live.sample_into(&[0], &mut out));
}
