//! Chat panel and leaderboards.

use super::game::*;
use bevy_egui::egui::{self, Color32, RichText};
use openspace_proto::*;

fn clock(at: i64) -> String {
    let s = at.rem_euclid(86_400);
    format!("{:02}:{:02}", s / 3600, (s % 3600) / 60)
}

impl Game {
    pub fn ui_chat_panel(&mut self, root: &mut egui::Ui) {
        let has_alliance = self.player.as_ref().is_some_and(|p| p.alliance.is_some());
        if !has_alliance && self.chat.channel == ChatChannel::Alliance {
            self.chat.channel = ChatChannel::Global;
        }
        egui::Panel::bottom("chat")
            .resizable(true)
            .default_size(170.0)
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.chat.channel, ChatChannel::Global, "Global");
                    ui.add_enabled_ui(has_alliance, |ui| {
                        ui.selectable_value(
                            &mut self.chat.channel,
                            ChatChannel::Alliance,
                            "Alliance",
                        );
                    });
                });
                let ch = self.chat.channel;
                let msgs = match ch {
                    ChatChannel::Global => &self.chat.global,
                    ChatChannel::Alliance => &self.chat.alliance,
                };
                let h = (ui.available_height() - 34.0).max(40.0);
                egui::ScrollArea::vertical()
                    .max_height(h)
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for m in msgs {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(RichText::new(clock(m.at)).small().color(Color32::GRAY));
                                if m.is_npc {
                                    ui.label(
                                        RichText::new("[NPC]")
                                            .small()
                                            .strong()
                                            .color(Color32::from_rgb(190, 130, 255)),
                                    );
                                }
                                let col = if m.is_npc {
                                    Color32::from_rgb(200, 160, 255)
                                } else {
                                    Color32::from_rgb(130, 215, 255)
                                };
                                ui.label(RichText::new(format!("{}:", m.from)).strong().color(col));
                                ui.label(&m.text);
                            });
                        }
                    });
                ui.horizontal(|ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.chat.input)
                            .desired_width(ui.available_width() - 70.0)
                            .hint_text("Say something..."),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.button("Send").clicked() || enter) && !self.chat.input.trim().is_empty()
                    {
                        let text = std::mem::take(&mut self.chat.input);
                        self.act("Chat", Request::Chat { channel: ch, text });
                        r.request_focus();
                    }
                });
            });
    }

    pub fn ui_leaders_tab(&mut self, root: &mut egui::Ui) {
        if !self.leaders.requested {
            self.leaders.requested = true;
            self.request(
                Request::Leaderboard {
                    kind: self.leaders.kind,
                },
                Tag::Leaders,
            );
        }
        egui::CentralPanel::default().show(root, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Leaderboards");
                for (k, l) in [
                    (LeaderboardKind::Players, "Players"),
                    (LeaderboardKind::Alliances, "Alliances"),
                ] {
                    if ui.selectable_label(self.leaders.kind == k, l).clicked() {
                        self.leaders.kind = k;
                        self.leaders.rows.clear();
                        self.leaders.requested = false;
                    }
                }
                if ui.button("Refresh").clicked() {
                    self.leaders.requested = false;
                }
            });
            ui.separator();
            if self.leaders.rows.is_empty() {
                ui.label(RichText::new("No entries yet.").color(Color32::GRAY));
            }
            let me = self
                .player
                .as_ref()
                .map(|p| p.name.clone())
                .unwrap_or_default();
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("leaders")
                    .striped(true)
                    .num_columns(5)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        for h in ["#", "Name", "Tag", "Level", "Score"] {
                            ui.label(RichText::new(h).strong());
                        }
                        ui.end_row();
                        for r in &self.leaders.rows {
                            ui.label(r.rank.to_string());
                            ui.horizontal(|ui| {
                                let mine = r.name == me;
                                ui.label(RichText::new(&r.name).color(if mine {
                                    Color32::from_rgb(120, 230, 140)
                                } else {
                                    Color32::from_rgb(205, 218, 235)
                                }));
                                if r.is_npc {
                                    ui.label(
                                        RichText::new(" NPC ")
                                            .small()
                                            .background_color(Color32::from_rgb(110, 60, 170))
                                            .color(Color32::WHITE),
                                    );
                                }
                            });
                            ui.label(r.tag.clone().map(|t| format!("[{t}]")).unwrap_or_default());
                            ui.label(r.level.to_string());
                            ui.label(r.score.to_string());
                            ui.end_row();
                        }
                    });
            });
        });
    }
}
