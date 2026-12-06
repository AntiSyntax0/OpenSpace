//! Per-frame entry point and shared UI helpers (theme, HUD, toasts).

use super::game::*;
use super::textures::Textures;
use bevy_egui::egui::{self, Color32, RichText};
use openspace_data::Resources;

pub fn apply_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::from_rgb(10, 13, 24);
    v.window_fill = Color32::from_rgb(14, 18, 32);
    v.extreme_bg_color = Color32::from_rgb(6, 8, 16);
    v.faint_bg_color = Color32::from_rgb(18, 23, 40);
    v.override_text_color = Some(Color32::from_rgb(205, 218, 235));
    let accent = Color32::from_rgb(40, 150, 210);
    v.selection.bg_fill = accent;
    v.hyperlink_color = Color32::from_rgb(110, 200, 255);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = Color32::from_rgb(16, 21, 38);
    w.inactive.bg_fill = Color32::from_rgb(26, 34, 58);
    w.inactive.weak_bg_fill = Color32::from_rgb(26, 34, 58);
    w.hovered.bg_fill = Color32::from_rgb(38, 62, 100);
    w.hovered.weak_bg_fill = Color32::from_rgb(38, 62, 100);
    w.active.bg_fill = accent;
    w.active.weak_bg_fill = accent;
    v.window_stroke = egui::Stroke::new(1.0, Color32::from_rgb(40, 60, 95));
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
    });
}

pub fn res_color(i: usize) -> Color32 {
    [
        Color32::from_rgb(235, 140, 80),
        Color32::from_rgb(100, 205, 255),
        Color32::from_rgb(220, 110, 245),
    ][i % 3]
}

/// Draw a resource triple as "icon amount" chips, red if `have` can't cover.
pub fn cost_label(
    ui: &mut egui::Ui,
    tex: Option<&Textures>,
    cost: &Resources,
    have: Option<&Resources>,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (i, (v, key)) in [
            (cost.ferrite, "icon_ferrite"),
            (cost.helium3, "icon_helium3"),
            (cost.plasma, "icon_plasma"),
        ]
        .into_iter()
        .enumerate()
        {
            if v == 0 {
                continue;
            }
            if let Some(t) = tex.and_then(|t| t.get(key)) {
                ui.image((t.handle.id(), egui::vec2(14.0, 14.0)));
            }
            let short = have.is_some_and(|h| [h.ferrite, h.helium3, h.plasma][i] < v);
            let col = if short {
                Color32::from_rgb(255, 100, 90)
            } else {
                res_color(i)
            };
            ui.label(RichText::new(crate::econ::fmt_num(v)).color(col));
        }
    });
}

impl Game {
    pub fn frame(&mut self, ctx: &egui::Context, dt: f32) {
        if !self.started {
            self.started = true;
            apply_theme(ctx);
            self.script_init();
            if self.args.solo_autostart {
                #[allow(unused_mut)]
                let mut started = false;
                #[cfg(feature = "solo")]
                if self.args.script.as_deref() == Some("alliance") {
                    started = self.start_script_server();
                }
                if !started {
                    self.start_solo();
                }
            }
        }
        self.process_net();
        if self.tex_dirty || self.textures.is_none() {
            let dirs = self.dirs.sprite_dirs();
            self.textures = Some(std::rc::Rc::new(Textures::build(ctx, self.content, &dirs)));
            self.tex_dirty = false;
        }
        ctx.set_zoom_factor(self.settings.ui_scale.clamp(0.6, 2.5));
        if self.screen == Screen::Battle {
            self.advance_battle(dt);
        }
        self.global_keys(ctx);
        self.periodic();
        self.script_tick();

        let mut root = egui::Ui::new(
            ctx.clone(),
            egui::Id::new("root"),
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::background())
                .max_rect(ctx.viewport_rect()),
        );
        match self.screen {
            Screen::Menu => self.ui_menu(&mut root),
            Screen::Settings => self.ui_settings(&mut root),
            Screen::Connecting => self.ui_connecting(&mut root),
            Screen::Login => self.ui_login(&mut root),
            Screen::Game => self.ui_game(&mut root),
            Screen::Battle => self.ui_battle(&mut root),
        }
        self.ui_toasts(ctx);
        if self.quit {
            std::process::exit(0);
        }
    }

    /// Keyboard shortcuts: Esc closes/cancels, B build menu, M sector map.
    /// (Space in battle is handled by the battle screen.) Ignored while a
    /// text field has focus.
    fn global_keys(&mut self, ctx: &egui::Context) {
        if self.screen != Screen::Game || ctx.egui_wants_keyboard_input() {
            return;
        }
        let (esc, b, m) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::B),
                i.key_pressed(egui::Key::M),
            )
        });
        if esc {
            if self.base.placing.is_some() || self.base.moving.is_some() {
                self.base.placing = None;
                self.base.moving = None;
            } else if self.map.scout.is_some() {
                self.map.scout = None;
            } else if self.base.confirm_demolish.is_some() {
                self.base.confirm_demolish = None;
            } else if self.chat.open {
                self.chat.open = false;
            } else if self.base.selected.is_some() {
                self.base.selected = None;
            } else if self.tab != Tab::Base {
                self.tab = Tab::Base;
            }
        }
        if b {
            if self.tab == Tab::Base {
                self.base.menu_open = !self.base.menu_open;
            } else {
                self.tab = Tab::Base;
                self.base.menu_open = true;
            }
            self.base.moving = None;
        }
        if m {
            self.tab = if self.tab == Tab::Map {
                Tab::Base
            } else {
                Tab::Map
            };
            self.base.placing = None;
            self.base.moving = None;
        }
    }

    /// Timers that run regardless of the screen.
    fn periodic(&mut self) {
        if self.screen != Screen::Game && self.screen != Screen::Battle {
            return;
        }
        // Refresh when a queue item should have completed but no push arrived.
        let now = self.server_now();
        let overdue = self
            .player
            .as_ref()
            .is_some_and(|p| p.queues.iter().any(|q| q.finish_at + 1 < now));
        if overdue && self.now - self.last_refresh > 4.0 {
            self.last_refresh = self.now;
            self.request(openspace_proto::Request::GetPlayer, Tag::Action("Refresh"));
        }
        // --auto-attack test hook
        if self.args.auto_attack && self.screen == Screen::Game {
            match self.auto_attack_state {
                10 => {
                    self.request(
                        openspace_proto::Request::Train {
                            unit: "trooper".into(),
                            count: 6,
                        },
                        Tag::Action("Train"),
                    );
                    self.auto_attack_state = 11;
                    self.last_refresh = self.now;
                }
                11 if self.now - self.last_refresh > 1.5 => {
                    self.last_refresh = self.now;
                    let (qid, has_army) = self
                        .player
                        .as_ref()
                        .map(|p| {
                            (
                                p.queues.first().map(|q| q.id),
                                p.army.iter().any(|e| e.count > 0),
                            )
                        })
                        .unwrap_or((None, false));
                    if let Some(id) = qid {
                        self.request(
                            openspace_proto::Request::SpeedUp { item: id },
                            Tag::Action("Speed up"),
                        );
                    } else if has_army {
                        self.auto_attack_state = 0;
                    } else {
                        self.auto_attack_state = 10;
                    }
                }
                0 => {
                    self.request(openspace_proto::Request::ListSectors, Tag::Sectors);
                    if let Some(p) = &self.player {
                        let s = p.sector;
                        self.request(
                            openspace_proto::Request::GetSector { sector: s },
                            Tag::Sector,
                        );
                    }
                    self.auto_attack_state = 1;
                    self.last_refresh = self.now;
                }
                1 if self.now - self.last_refresh > 1.0 => {
                    let target = self.map.sector.as_ref().and_then(|s| {
                        s.slots
                            .iter()
                            .filter_map(|x| x.base.as_ref())
                            .find(|b| b.attackable)
                            .map(|b| b.base)
                    });
                    if let Some(t) = target {
                        self.request(
                            openspace_proto::Request::StartAttack { base: t },
                            Tag::Attack,
                        );
                        self.auto_attack_state = 2;
                    } else {
                        self.last_refresh = self.now;
                    }
                }
                _ => {}
            }
        }
    }

    fn ui_toasts(&mut self, ctx: &egui::Context) {
        let now = self.now;
        self.toasts.retain(|t| now - t.born < 7.0);
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::new("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-14.0, -14.0))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                for t in self.toasts.iter().rev().take(5) {
                    let age = (now - t.born) as f32;
                    let fade = (1.0 - ((age - 5.5) / 1.5).clamp(0.0, 1.0)).max(0.0);
                    let col = text_color(t.kind);
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(
                            12,
                            16,
                            30,
                            (230.0 * fade) as u8,
                        ))
                        .stroke(egui::Stroke::new(1.0, col.gamma_multiply(fade)))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_max_width(340.0);
                            ui.label(RichText::new(&t.text).color(col.gamma_multiply(fade)));
                        });
                }
            });
    }
}

/// Deterministic starfield for menu backgrounds.
pub fn starfield(ui: &egui::Ui, time: f64) {
    let rect = ui.max_rect();
    let p = ui.painter();
    p.rect_filled(rect, 0.0, Color32::from_rgb(4, 6, 14));
    for i in 0..160u32 {
        let h = i.wrapping_mul(2654435761);
        let x = (h & 0xFFFF) as f32 / 65535.0;
        let y = ((h >> 8).wrapping_mul(40503) & 0xFFFF) as f32 / 65535.0;
        let tw = ((time * (0.5 + (i % 7) as f64 * 0.2) + i as f64).sin() * 0.5 + 0.5) as f32;
        let a = (70.0 + 150.0 * tw) as u8;
        let r = 0.6 + (i % 3) as f32 * 0.5;
        p.circle_filled(
            egui::pos2(
                rect.left() + x * rect.width(),
                rect.top() + y * rect.height(),
            ),
            r,
            Color32::from_rgba_unmultiplied(190, 215, 255, a),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Game {
        let dir = std::env::temp_dir().join(format!("openspace-test-{}", std::process::id()));
        let args = Args {
            data_dir: Some(dir),
            ..Default::default()
        };
        let mut g = Game::new(args);
        g.screen = Screen::Game;
        g
    }

    fn press(g: &mut Game, key: egui::Key) {
        let ctx = egui::Context::default();
        let ev = egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput {
            events: vec![ev],
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            g.global_keys(ui.ctx());
        });
        out.textures_delta.clear();
    }

    #[test]
    fn escape_cancels_placement_then_selection_then_tab() {
        let mut g = game();
        g.tab = Tab::Army;
        g.base.placing = Some("ferrite_drill".into());
        g.base.selected = Some(3);
        press(&mut g, egui::Key::Escape);
        assert!(g.base.placing.is_none());
        assert_eq!(g.base.selected, Some(3));
        press(&mut g, egui::Key::Escape);
        assert!(g.base.selected.is_none());
        assert_eq!(g.tab, Tab::Army);
        press(&mut g, egui::Key::Escape);
        assert_eq!(g.tab, Tab::Base);
    }

    #[test]
    fn b_opens_build_menu_and_m_the_map() {
        let mut g = game();
        g.tab = Tab::Army;
        g.base.menu_open = false;
        press(&mut g, egui::Key::B);
        assert_eq!(g.tab, Tab::Base);
        assert!(g.base.menu_open);
        press(&mut g, egui::Key::B);
        assert!(!g.base.menu_open, "B toggles on the base tab");
        press(&mut g, egui::Key::M);
        assert_eq!(g.tab, Tab::Map);
        press(&mut g, egui::Key::M);
        assert_eq!(g.tab, Tab::Base);
    }

    #[test]
    fn keys_ignored_outside_game_screen() {
        let mut g = game();
        g.screen = Screen::Menu;
        press(&mut g, egui::Key::M);
        assert_eq!(g.tab, Tab::Base);
    }
}
