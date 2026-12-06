//! Battle view: live attacks and replays.

use super::base::camera_controls;
use super::frame::cost_label;
use super::game::*;
use super::world::*;
use crate::iso::Camera;
use crate::sprites::{self, FX_FRAMES, Tint, UNIT_ANCHOR_FROM_BOTTOM};
use bevy_egui::egui::{self, Color32, PointerButton, RichText, Sense, Stroke};
use openspace_data::{BASE_SIZE, TICKS_PER_SEC, TILE};
use openspace_proto::*;
use openspace_sim::Team;

/// Units are drawn this much larger than their native sprite so they read at
/// the default battle zoom.
const UNIT_SCALE: f32 = 1.5;

impl Game {
    pub fn ui_battle(&mut self, root: &mut egui::Ui) {
        let Some(mut b) = self.battle.take() else {
            self.screen = Screen::Game;
            return;
        };
        let Some(tex) = self.textures.clone() else {
            self.battle = Some(b);
            return;
        };
        let content = self.content;
        let live = b.replay.is_none();
        let mut leave = false;

        // ---- top bar
        egui::Panel::top("battle_top").show(root, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&b.target_name)
                        .strong()
                        .size(16.0)
                        .color(tint_color(b.tint)),
                );
                ui.separator();
                let left = b.battle.setup.max_ticks.saturating_sub(b.battle.tick) / TICKS_PER_SEC;
                ui.label(
                    RichText::new(format!("{}:{:02}", left / 60, left % 60))
                        .monospace()
                        .size(18.0),
                );
                ui.separator();
                let outcome = b.battle.outcome();
                ui.label(
                    RichText::new(format!("{}%", b.battle.destruction_pct()))
                        .size(18.0)
                        .strong(),
                );
                ui.label(
                    RichText::new(star_text(outcome.stars))
                        .size(20.0)
                        .color(Color32::from_rgb(255, 215, 80)),
                );
                ui.separator();
                if live {
                    let finished = b.battle.is_finished();
                    if ui
                        .add_enabled(
                            !finished,
                            egui::Button::new(
                                RichText::new("End battle (Space)")
                                    .color(Color32::from_rgb(255, 150, 130)),
                            ),
                        )
                        .clicked()
                    {
                        b.confirm_end = true;
                    }
                    ui.label(RichText::new("Loot at stake:").small());
                    cost_label(ui, Some(&tex), &b.lootable, None);
                } else if let Some(r) = b.replay.as_mut() {
                    for (s, l) in [(1.0, "1x"), (2.0, "2x"), (4.0, "4x")] {
                        if ui.selectable_label(r.speed == s, l).clicked() {
                            r.speed = s;
                        }
                    }
                    if ui.button(if r.paused { "Play" } else { "Pause" }).clicked() {
                        r.paused = !r.paused;
                    }
                    if ui.button("Restart").clicked() {
                        let setup = b.battle.setup.clone();
                        let (cmds, end, speed, summary) =
                            (r.cmds.clone(), r.end_tick, r.speed, r.summary.clone());
                        let mut nb = self.new_battle_state(
                            setup,
                            None,
                            b.target_name.clone(),
                            b.tint,
                            Default::default(),
                        );
                        nb.replay = Some(ReplayState {
                            cmds,
                            idx: 0,
                            end_tick: end,
                            speed,
                            paused: false,
                            summary,
                        });
                        b = nb;
                        return;
                    }
                    if ui.button("Close replay").clicked() {
                        leave = true;
                    }
                }
            });
        });

        // ---- deploy palette
        if live {
            egui::Panel::bottom("palette").show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Deploy").strong());
                    let entries: Vec<((String, u8), u32)> = b
                        .battle
                        .remaining()
                        .iter()
                        .map(|(k, v)| (k.clone(), *v))
                        .collect();
                    for (key, n) in entries {
                        let left = n.saturating_sub(b.pending_used.get(&key).copied().unwrap_or(0));
                        let sel = b.selected.as_ref() == Some(&key);
                        let name = content
                            .unit(&key.0)
                            .map(|u| u.name.as_str())
                            .unwrap_or(&key.0);
                        ui.scope(|ui| {
                            let r = ui
                                .add_enabled_ui(left > 0, |ui| {
                                    ui.horizontal(|ui| {
                                        if let Some(t) =
                                            tex.get(&sprites::unit_key(&key.0, Tint::Player))
                                        {
                                            ui.image((t.handle.id(), t.size * 1.5));
                                        }
                                        ui.label(format!("{name} L{}  x{left}", key.1));
                                    })
                                    .response
                                })
                                .inner;
                            let r = ui.interact(r.rect, ui.id().with(&key), Sense::click());
                            if sel {
                                ui.painter().rect_stroke(
                                    r.rect.expand(3.0),
                                    4.0,
                                    Stroke::new(2.0, Color32::from_rgb(90, 200, 255)),
                                    egui::StrokeKind::Outside,
                                );
                            }
                            if r.clicked() && left > 0 {
                                b.selected = Some(key.clone());
                            }
                        });
                        ui.add_space(10.0);
                    }
                });
            });
        }

        // ---- keyboard: Space ends the battle (with confirmation), Esc backs out
        let ctx0 = root.ctx().clone();
        if live && !b.battle.is_finished() {
            let script_space = std::mem::take(&mut self.sptr.space);
            let (space, esc, enter) = ctx0.input(|i| {
                (
                    i.key_pressed(egui::Key::Space) || script_space,
                    i.key_pressed(egui::Key::Escape),
                    i.key_pressed(egui::Key::Enter),
                )
            });
            if b.confirm_end {
                if space || enter {
                    b.confirm_end = false;
                    b.manual_end = true;
                    b.battle.end();
                } else if esc {
                    b.confirm_end = false;
                }
            } else if space {
                b.confirm_end = true;
            }
        } else {
            b.confirm_end = false;
        }
        if b.confirm_end {
            egui::Window::new("End battle?")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .order(egui::Order::Foreground)
                .show(&ctx0, |ui| {
                    ui.label("Stop attacking now? Units still alive are lost with the battle.");
                    ui.horizontal(|ui| {
                        if ui
                            .button(
                                RichText::new("End battle (Space)")
                                    .color(Color32::from_rgb(255, 150, 130)),
                            )
                            .clicked()
                        {
                            b.confirm_end = false;
                            b.manual_end = true;
                            b.battle.end();
                        }
                        if ui.button("Keep fighting (Esc)").clicked() {
                            b.confirm_end = false;
                        }
                    });
                });
        }

        // ---- world
        let now = self.now;
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(root, |ui| {
                let rect = ui.available_rect_before_wrap();
                let resp = ui.allocate_rect(rect, Sense::click_and_drag());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 0.0, Color32::from_rgb(5, 7, 15));
                let dt = ui.input(|i| i.stable_dt);
                camera_controls(
                    &mut b.cam,
                    ui,
                    &resp,
                    rect,
                    self.settings.edge_pan,
                    false,
                    dt,
                );
                let view = View {
                    painter: &painter,
                    centre: rect.center(),
                    cam: b.cam,
                    tex: &tex,
                };
                view.ground(BASE_SIZE);

                // deploy-zone shading
                let destroyed = b.battle.buildings.iter().filter(|s| s.destroyed).count();
                let show_zone = live && !b.battle.is_finished();
                if show_zone {
                    if b.mask_key != destroyed || b.deploy_mask.is_empty() {
                        b.mask_key = destroyed;
                        b.deploy_mask = (0..BASE_SIZE * BASE_SIZE)
                            .map(|i| {
                                b.battle.can_deploy_at(
                                    (i % BASE_SIZE) * TILE + TILE / 2,
                                    (i / BASE_SIZE) * TILE + TILE / 2,
                                )
                            })
                            .collect();
                    }
                    for (i, ok) in b.deploy_mask.iter().enumerate() {
                        let (x, y) = ((i as i32 % BASE_SIZE) as f32, (i as i32 / BASE_SIZE) as f32);
                        let col = if *ok {
                            Color32::from_rgba_unmultiplied(70, 200, 255, 38)
                        } else {
                            Color32::from_rgba_unmultiplied(255, 40, 40, 52)
                        };
                        view.diamond(x, y, 1.0, 1.0, col, Stroke::NONE);
                    }
                }

                // sorted draw list
                enum Item {
                    Building(usize),
                    Unit(usize),
                }
                let layout = b.battle.setup.defender_layout.clone();
                let masks = wall_masks(content, &layout.buildings);
                let alpha = (b.acc / (1.0 / TICKS_PER_SEC as f32)).clamp(0.0, 1.0);
                let unit_pos = |u: &openspace_sim::battle::SimUnit,
                                prev: &std::collections::HashMap<u32, (i32, i32)>|
                 -> (f32, f32) {
                    let (px, py) = prev.get(&u.id).copied().unwrap_or((u.x, u.y));
                    let a = alpha;
                    (
                        ((px as f32) + (u.x - px) as f32 * a) / TILE as f32,
                        ((py as f32) + (u.y - py) as f32 * a) / TILE as f32,
                    )
                };
                let mut items: Vec<(f32, Item)> = Vec::new();
                for (i, pb) in layout.buildings.iter().enumerate() {
                    items.push((depth_of(pb, content), Item::Building(i)));
                }
                for (i, u) in b.battle.units.iter().enumerate() {
                    if u.alive {
                        let p = unit_pos(u, &b.prev);
                        items.push((p.0 + p.1 + 0.5, Item::Unit(i)));
                    }
                }
                items.sort_by(|a, c| c.0.total_cmp(&a.0));
                // rubble is flat: draw it before everything else
                for pb in &layout.buildings {
                    if b.battle
                        .buildings
                        .iter()
                        .any(|s| s.id == pb.id && s.destroyed)
                    {
                        let size = content.building(&pb.def).map(|d| d.size).unwrap_or(1);
                        view.sprite(
                            &format!("rubble_{size}"),
                            view.pos(pb.x as f32, pb.y as f32),
                            Color32::WHITE,
                        );
                    }
                }
                for (_, it) in &items {
                    match it {
                        Item::Building(i) => {
                            let pb = &layout.buildings[*i];
                            let Some(sb) = b.battle.buildings.iter().find(|s| s.id == pb.id) else {
                                continue;
                            };
                            if sb.destroyed {
                                continue;
                            }
                            draw_building(&view, content, pb, b.tint, &masks, None, false, false);
                            if sb.hp < sb.max_hp {
                                let s = content
                                    .building(&pb.def)
                                    .map(|d| d.size as f32)
                                    .unwrap_or(1.0);
                                let c = view.pos(pb.x as f32 + s / 2.0, pb.y as f32 + s / 2.0);
                                let frac = sb.hp as f32 / sb.max_hp.max(1) as f32;
                                view.bar(
                                    egui::pos2(c.x, c.y - (20.0 + 10.0 * s) * view.cam.zoom),
                                    8.0 + 14.0 * s,
                                    frac,
                                    hp_color(frac),
                                );
                            }
                        }
                        Item::Unit(i) => {
                            let u = &b.battle.units[*i];
                            let p = unit_pos(u, &b.prev);
                            let tint = if u.team == Team::Attacker {
                                Tint::Player
                            } else {
                                b.tint
                            };
                            let at = view.pos(p.0, p.1);
                            view.sprite_scaled(
                                &sprites::unit_key(&u.unit, tint),
                                at,
                                UNIT_SCALE,
                                -UNIT_ANCHOR_FROM_BOTTOM,
                                Color32::WHITE,
                            );
                            if u.hp < u.max_hp {
                                let frac = u.hp as f32 / u.max_hp.max(1) as f32;
                                let lift = if u.domain == openspace_data::Domain::Air {
                                    44.0
                                } else {
                                    34.0
                                } * UNIT_SCALE;
                                view.bar(
                                    egui::pos2(at.x, at.y - lift * view.cam.zoom),
                                    24.0,
                                    frac,
                                    hp_color(frac),
                                );
                            }
                        }
                    }
                }
                // effects
                for f in &b.fx {
                    let t = ((now - f.born) / f.dur).clamp(0.0, 1.0) as f32;
                    match &f.kind {
                        FxKind::Shot { from, to } => {
                            let (a, c) = (view.pos(from.0, from.1), view.pos(to.0, to.1));
                            let lift = egui::vec2(0.0, -12.0 * view.cam.zoom);
                            painter.line_segment(
                                [a + lift, c],
                                Stroke::new(
                                    1.6,
                                    Color32::from_rgba_unmultiplied(
                                        255,
                                        235,
                                        140,
                                        (230.0 * (1.0 - t)) as u8,
                                    ),
                                ),
                            );
                            view.sprite_centered(
                                "fx_shot",
                                c,
                                0.8,
                                Color32::from_white_alpha((255.0 * (1.0 - t)) as u8),
                            );
                        }
                        FxKind::Explosion { at, scale } => {
                            let frame = ((t * FX_FRAMES as f32) as usize).min(FX_FRAMES - 1);
                            view.sprite_centered(
                                &format!("fx_explosion_{frame}"),
                                view.pos(at.0, at.1) - egui::vec2(0.0, 10.0 * view.cam.zoom),
                                *scale,
                                Color32::WHITE,
                            );
                        }
                        FxKind::Ring { at, radius_tiles } => {
                            let w = (radius_tiles * 2.0 * 64.0 / 64.0).max(0.5) * (0.4 + 0.6 * t);
                            view.sprite_centered(
                                "fx_ring",
                                view.pos(at.0, at.1),
                                w,
                                Color32::from_white_alpha((255.0 * (1.0 - t)) as u8),
                            );
                        }
                    }
                }

                // input: deploy
                if live && !b.battle.is_finished() {
                    let ptr = self
                        .sptr
                        .tile
                        .map(|t| view.pos(t.0, t.1))
                        .or(resp.hover_pos());
                    if let Some(h) = ptr.filter(|_| !b.confirm_end) {
                        let t = view.tile_at(h);
                        let (mx, my) = ((t.0 * TILE as f32) as i32, (t.1 * TILE as f32) as i32);
                        let ok = b.battle.can_deploy_at(mx, my);
                        if let Some(sel) = b.selected.clone() {
                            let left = b
                                .battle
                                .remaining()
                                .get(&sel)
                                .copied()
                                .unwrap_or(0)
                                .saturating_sub(b.pending_used.get(&sel).copied().unwrap_or(0));
                            let tintc = if ok {
                                Color32::from_white_alpha(150)
                            } else {
                                Color32::from_rgba_unmultiplied(255, 90, 90, 120)
                            };
                            view.sprite_scaled(
                                &sprites::unit_key(&sel.0, Tint::Player),
                                h,
                                UNIT_SCALE,
                                -UNIT_ANCHOR_FROM_BOTTOM,
                                tintc,
                            );
                            let pressed = (resp.is_pointer_button_down_on()
                                && ui.input(|i| i.pointer.button_down(PointerButton::Primary)))
                                || self.sptr.down;
                            if pressed && ok && left > 0 && now - b.last_drop > 0.14 {
                                b.last_drop = now;
                                let cmd = DeployCmd {
                                    tick: b.battle.tick,
                                    unit: sel.0.clone(),
                                    level: sel.1,
                                    x: mx,
                                    y: my,
                                };
                                b.pending.push(cmd.clone());
                                b.cmds.push(cmd);
                                *b.pending_used.entry(sel).or_insert(0) += 1;
                            }
                        }
                    }
                    // keep a unit selected
                    let sel_ok = b.selected.as_ref().is_some_and(|s| {
                        b.battle.remaining().get(s).copied().unwrap_or(0)
                            > b.pending_used.get(s).copied().unwrap_or(0)
                    });
                    if !sel_ok {
                        b.selected = b
                            .battle
                            .remaining()
                            .iter()
                            .find(|(k, v)| **v > b.pending_used.get(*k).copied().unwrap_or(0))
                            .map(|(k, _)| k.clone());
                    }
                    // --auto-attack test hook: drop everything along the edge
                    if b.autoplay
                        && b.battle.tick >= 3
                        && b.battle.tick % 2 == 0
                        && b.pending.is_empty()
                    {
                        if let Some(sel) = b.selected.clone() {
                            b.auto_idx += 1;
                            let k = b.auto_idx as i32;
                            let (px, py) = (
                                (1 + (k * 3) % 38) * TILE,
                                TILE / 2 + (k / 13 % 2) * (BASE_SIZE - 1) * TILE,
                            );
                            if b.battle.can_deploy_at(px, py) {
                                let cmd = DeployCmd {
                                    tick: b.battle.tick,
                                    unit: sel.0.clone(),
                                    level: sel.1,
                                    x: px,
                                    y: py,
                                };
                                b.pending.push(cmd.clone());
                                b.cmds.push(cmd);
                                *b.pending_used.entry(sel).or_insert(0) += 1;
                            }
                        }
                    }
                }
            });

        // ---- result windows
        let ctx = root.ctx().clone();
        if live && b.battle.is_finished() {
            let tex2 = tex.clone();
            match &b.result {
                None => {
                    egui::Window::new("Battle over")
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .show(&ctx, |ui| {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(if b.sent {
                                    "Reporting the result to the server..."
                                } else {
                                    "Battle finished. Reporting again shortly..."
                                });
                            });
                            if !b.sent && ui.button("Retry report now").clicked() {
                                b.report_at = -100.0;
                            }
                        });
                }
                Some(r) => {
                    let mut back = false;
                    egui::Window::new("Battle results")
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                        .show(&ctx, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(star_text(r.outcome.stars))
                                        .size(48.0)
                                        .color(Color32::from_rgb(255, 215, 80)),
                                );
                                ui.label(
                                    RichText::new(if r.outcome.stars > 0 {
                                        "Victory"
                                    } else {
                                        "Defeat"
                                    })
                                    .size(22.0)
                                    .strong(),
                                );
                            });
                            egui::Grid::new("res")
                                .num_columns(2)
                                .spacing([16.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label("Destruction");
                                    ui.label(format!("{}%", r.outcome.destruction_pct));
                                    ui.end_row();
                                    ui.label("Loot");
                                    cost_label(ui, Some(&tex2), &r.loot, None);
                                    ui.end_row();
                                    ui.label("Aether Shards");
                                    ui.label(format!("+{}", r.shards));
                                    ui.end_row();
                                    ui.label("Experience");
                                    ui.label(format!("+{} xp", r.xp));
                                    ui.end_row();
                                    ui.label("Units lost");
                                    ui.label(units_lost(&r.outcome).to_string());
                                    ui.end_row();
                                    ui.label("Server verification");
                                    if r.hash_matched {
                                        ui.label(
                                            RichText::new("matched")
                                                .color(Color32::from_rgb(120, 230, 140)),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new("DESYNC (hash mismatch)")
                                                .color(Color32::from_rgb(255, 120, 100)),
                                        );
                                    }
                                    ui.end_row();
                                });
                            ui.add_space(8.0);
                            ui.vertical_centered(|ui| {
                                if ui.button("Return to base").clicked() {
                                    back = true;
                                }
                            });
                        });
                    if back {
                        leave = true;
                    }
                }
            }
        } else if !live && b.battle.is_finished() {
            let o = b.battle.outcome();
            egui::Window::new("Replay finished")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(&ctx, |ui| {
                    ui.label(
                        RichText::new(star_text(o.stars))
                            .size(32.0)
                            .color(Color32::from_rgb(255, 215, 80)),
                    );
                    ui.label(format!(
                        "{}% destroyed, {} ticks",
                        o.destruction_pct, o.ticks
                    ));
                    if ui.button("Close replay").clicked() {
                        leave = true;
                    }
                });
        }

        if leave {
            self.leave_battle(live);
        } else {
            self.battle = Some(b);
        }
    }

    /// Return from a battle (or replay) to the base screens.
    pub fn leave_battle(&mut self, live: bool) {
        if live {
            self.request(Request::GetPlayer, Tag::Action("Refresh"));
            self.log.requested = false;
        } else {
            self.tab = Tab::Log;
        }
        self.screen = Screen::Game;
        self.battle = None;
    }
}

fn units_lost(o: &BattleOutcome) -> u32 {
    let deployed: u32 = o.deployed.iter().map(|e| e.count).sum();
    let alive: u32 = o.survivors.iter().map(|e| e.count).sum();
    deployed.saturating_sub(alive)
}

#[allow(dead_code)]
fn _camera_type_check(_: Camera) {}
