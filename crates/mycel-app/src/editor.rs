//! A small node editor drawn with egui's painter. egui-snarl doesn't support egui 0.38 yet.

use std::collections::HashMap;

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2, epaint::CubicBezierShape, pos2, vec2};
use mycel_core::{Command, EdgeDesc, GraphDesc, Registry, Stats};

use crate::theme::*;

const W: f32 = 176.0;
const HEAD: f32 = 22.0;
const ROW: f32 = 18.0;
const FOOT: f32 = 20.0;

#[derive(Default)]
pub struct Editor {
    pan: Vec2,
    pub selected: Option<u32>,
    /// Positions being dragged, before the engine has them.
    moving: HashMap<u32, Pos2>,
    wire: Option<(u32, usize)>,
}

fn node_rect(origin: Pos2, pos: Pos2, ins: usize, outs: usize) -> Rect {
    let h = HEAD + ins.max(outs).max(1) as f32 * ROW + FOOT;
    Rect::from_min_size(origin + pos.to_vec2(), vec2(W, h))
}

fn in_port(r: Rect, i: usize) -> Pos2 {
    pos2(r.left(), r.top() + HEAD + ROW * (i as f32 + 0.5))
}

fn out_port(r: Rect, i: usize) -> Pos2 {
    pos2(r.right(), r.top() + HEAD + ROW * (i as f32 + 0.5))
}

fn wire(p: &egui::Painter, a: Pos2, b: Pos2, color: Color32) {
    let dx = ((b.x - a.x).abs() * 0.5).max(40.0);
    let pts = [a, a + vec2(dx, 0.0), b - vec2(dx, 0.0), b];
    p.add(Shape::CubicBezier(CubicBezierShape::from_points_stroke(pts, false, Color32::TRANSPARENT, Stroke::new(1.6, color))));
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { s.chars().take(n - 1).collect::<String>() + "…" }
}

impl Editor {
    pub fn ui(&mut self, ui: &mut egui::Ui, graph: &GraphDesc, reg: &Registry, stats: &Stats, send: &mut Vec<Command>) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let area = resp.rect;
        painter.rect_filled(area, 0.0, BG);
        // Dotted grid so panning has something to move against.
        let step = 24.0;
        let off = vec2(self.pan.x.rem_euclid(step), self.pan.y.rem_euclid(step));
        let mut y = area.top() + off.y;
        while y < area.bottom() {
            let mut x = area.left() + off.x;
            while x < area.right() {
                painter.circle_filled(pos2(x, y), 0.7, GRID_DOT);
                x += step;
            }
            y += step;
        }
        if resp.dragged() {
            self.pan += resp.drag_delta();
        }
        if resp.clicked() {
            self.selected = None;
        }
        let origin = area.min + self.pan;
        let pointer = ui.ctx().pointer_interact_pos();

        resp.context_menu(|ui| {
            ui.label(egui::RichText::new("add node").color(DIM));
            let at = ui.ctx().pointer_interact_pos().unwrap_or(area.center()) - origin;
            let mut cats: Vec<&str> = reg.types().iter().map(|t| t.category).collect();
            cats.dedup();
            for cat in cats {
                ui.menu_button(cat, |ui| {
                    for t in reg.types().iter().filter(|t| t.category == cat) {
                        if ui.button(t.type_name).on_hover_text(t.help).clicked() {
                            send.push(Command::AddNode { type_name: t.type_name.into(), pos: [at.x, at.y] });
                            ui.close();
                        }
                    }
                });
            }
        });

        let rects: HashMap<u32, Rect> = graph
            .nodes
            .iter()
            .filter_map(|n| {
                let info = reg.get(&n.type_name)?;
                let pos = self.moving.get(&n.id).copied().unwrap_or(pos2(n.pos[0], n.pos[1]));
                Some((n.id, node_rect(origin, pos, info.inputs.len(), info.outputs.len())))
            })
            .collect();

        let painter = painter.with_clip_rect(area);
        for e in &graph.edges {
            let (Some(a), Some(b)) = (rects.get(&e.from), rects.get(&e.to)) else { continue };
            let (pa, pb) = (out_port(*a, e.from_port), in_port(*b, e.to_port));
            let hot = self.selected == Some(e.from) || self.selected == Some(e.to);
            wire(&painter, pa, pb, if hot { ACCENT } else { WIRE });
            // A dot halfway along: click it to cut the wire.
            let mid = pa.lerp(pb, 0.5);
            let r = ui.interact(Rect::from_center_size(mid, vec2(10.0, 10.0)), ui.scope_id().with(("cut", *e)), Sense::click());
            painter.circle_filled(mid, if r.hovered() { 4.5 } else { 2.5 }, if r.hovered() { WARN } else { WIRE });
            if r.on_hover_text("click to disconnect").clicked() {
                send.push(Command::Disconnect(*e));
            }
        }

        let mut drop_on: Option<(u32, usize)> = None;
        for n in &graph.nodes {
            let (Some(info), Some(&r)) = (reg.get(&n.type_name), rects.get(&n.id)) else { continue };
            let st = stats.node(n.id);
            let selected = self.selected == Some(n.id);
            painter.rect_filled(r, 2.0, PANEL);
            painter.rect_stroke(r, 2.0, Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { ACCENT } else { RULE }), StrokeKind::Inside);
            let head = Rect::from_min_size(r.min, vec2(W, HEAD));
            painter.line_segment([pos2(r.left(), head.bottom()), pos2(r.right(), head.bottom())], Stroke::new(1.0, RULE));
            painter.text(head.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, info.type_name, FontId::monospace(12.5), TEXT);
            if let Some(s) = st {
                painter.text(head.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, format!("{:.2} ms", s.ms), FontId::monospace(10.5), DIM);
            }
            let hr = ui.interact(head, ui.scope_id().with(("head", n.id)), Sense::click_and_drag());
            if hr.dragged() {
                let p = self.moving.get(&n.id).copied().unwrap_or(pos2(n.pos[0], n.pos[1]));
                self.moving.insert(n.id, p + hr.drag_delta());
            }
            if hr.drag_stopped()
                && let Some(p) = self.moving.get(&n.id)
            {
                send.push(Command::MoveNode { id: n.id, pos: [p.x, p.y] });
            }
            if hr.clicked() || hr.drag_started() {
                self.selected = Some(n.id);
            }
            let body = ui.interact(r.shrink2(vec2(8.0, 0.0)).intersect(Rect::everything_below(head.bottom())), ui.scope_id().with(("body", n.id)), Sense::click());
            if body.clicked() {
                self.selected = Some(n.id);
            }
            for (i, p) in info.inputs.iter().enumerate() {
                let c = in_port(r, i);
                painter.circle(c, 4.5, BG, Stroke::new(1.2, PORT));
                painter.text(c + vec2(9.0, 0.0), Align2::LEFT_CENTER, p.name, FontId::monospace(11.0), DIM);
                if self.wire.is_some() && pointer.is_some_and(|q| q.distance(c) < 12.0) {
                    drop_on = Some((n.id, i));
                    painter.circle_stroke(c, 7.0, Stroke::new(1.2, ACCENT));
                }
            }
            for (i, p) in info.outputs.iter().enumerate() {
                let c = out_port(r, i);
                painter.circle_filled(c, 4.5, PORT);
                painter.text(c - vec2(9.0, 0.0), Align2::RIGHT_CENTER, format!("{} {}", p.name, p.kinds.names()), FontId::monospace(11.0), DIM);
                let pr = ui.interact(Rect::from_center_size(c, vec2(14.0, 14.0)), ui.scope_id().with(("out", n.id, i)), Sense::drag());
                if pr.drag_started() {
                    self.wire = Some((n.id, i));
                }
            }
            let (line, color) = match st {
                Some(s) if s.error.is_some() => (s.error.clone().unwrap_or_default(), WARN),
                Some(s) => (s.status.clone().unwrap_or_else(|| format!("{} in · {} out", human(s.rows_in), human(s.rows_out))), DIM),
                None => (String::new(), DIM),
            };
            let foot = pos2(r.left() + 8.0, r.bottom() - FOOT / 2.0);
            let fr = ui.interact(Rect::from_min_max(pos2(r.left(), r.bottom() - FOOT), r.max), ui.scope_id().with(("foot", n.id)), Sense::hover());
            painter.text(foot, Align2::LEFT_CENTER, short(&line, 27), FontId::monospace(10.0), color);
            if line.chars().count() > 27 {
                fr.on_hover_text(line);
            }
        }

        if let Some((from, port)) = self.wire {
            if let (Some(r), Some(p)) = (rects.get(&from), pointer) {
                wire(&painter, out_port(*r, port), p, ACCENT);
            }
            if ui.input(|i| i.pointer.any_released()) {
                if let Some((to, to_port)) = drop_on {
                    send.push(Command::Connect(EdgeDesc::new(from, port, to, to_port)));
                }
                self.wire = None;
            }
        }

        // Forget local positions once the engine has caught up.
        self.moving.retain(|id, p| graph.nodes.iter().any(|n| n.id == *id && (n.pos[0] != p.x || n.pos[1] != p.y)));

        if let Some(id) = self.selected
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
            && !ui.ctx().egui_wants_keyboard_input()
        {
            send.push(Command::RemoveNode(id));
            self.selected = None;
        }

        if graph.nodes.is_empty() {
            painter.text(area.center(), Align2::CENTER_CENTER, "right-click to add a node, or pick an example", FontId::monospace(13.0), DIM);
        }
    }
}

pub fn human(n: u64) -> String {
    mycel_bench::human(n as f64)
}
