//! Main menu, settings, connecting and login screens.

use super::frame::starfield;
use super::game::*;
use bevy_egui::egui::{self, Color32, RichText};
use openspace_proto::{Request, ServerInfo};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn title(ui: &mut egui::Ui) {
    ui.add_space(30.0);
    ui.label(
        RichText::new("OPENSPACE")
            .size(54.0)
            .strong()
            .color(Color32::from_rgb(110, 205, 255)),
    );
    ui.label(
        RichText::new("build a base. command a fleet. claim a sector.")
            .italics()
            .color(Color32::from_rgb(130, 150, 185)),
    );
    ui.add_space(24.0);
}

fn footer(ui: &mut egui::Ui) {
    ui.add_space(20.0);
    ui.label(
        RichText::new(format!("OpenSpace v{VERSION}"))
            .small()
            .color(Color32::GRAY),
    );
    ui.label(
        RichText::new("Free software under the GNU AGPL-3.0-or-later. You may use, study, share and modify it; network users are entitled to the source.")
            .small()
            .color(Color32::from_rgb(120, 130, 150)),
    );
}

fn big_button(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add_sized(
        [280.0, 38.0],
        egui::Button::new(RichText::new(text).size(18.0)),
    )
    .clicked()
}

pub fn server_info_ui(ui: &mut egui::Ui, s: &ServerInfo) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.label(
            RichText::new(&s.name)
                .strong()
                .size(18.0)
                .color(Color32::from_rgb(130, 215, 255)),
        );
        if !s.motd.is_empty() {
            ui.label(RichText::new(&s.motd).italics());
        }
        ui.label(format!(
            "Version {} | {} online / {} registered | time x{:.1}",
            s.version,
            s.players_online,
            s.players_total,
            s.time_scale_pct as f32 / 100.0
        ));
        if !s.open_registration {
            ui.label(
                RichText::new("Registration is closed on this server.")
                    .color(Color32::from_rgb(250, 190, 90)),
            );
        }
    });
}

impl Game {
    pub fn ui_menu(&mut self, root: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(root, |ui| {
                starfield(ui, self.now);
                ui.vertical_centered(|ui| {
                    title(ui);
                    if big_button(ui, "Play Solo") {
                        self.start_solo();
                    }
                    ui.add_space(8.0);
                    ui.label("Join a server");
                    ui.horizontal(|ui| {
                        ui.add_space((ui.available_width() - 390.0).max(0.0) / 2.0);
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.addr_input)
                                .desired_width(220.0)
                                .hint_text("host, host:port or wss://host"),
                        );
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("Join Server").clicked() || enter {
                            let a = self.addr_input.trim().to_string();
                            if !a.is_empty() {
                                self.auto_resume = true;
                                self.connect_to(&a, false);
                            }
                        }
                        egui::ComboBox::from_id_salt("recent")
                            .selected_text("Recent")
                            .width(80.0)
                            .show_ui(ui, |ui| {
                                for s in self.settings.recent_servers.clone() {
                                    if ui.selectable_label(false, &s).clicked() {
                                        self.addr_input = s;
                                    }
                                }
                            });
                    });
                    ui.add_space(8.0);
                    if big_button(ui, "Settings") {
                        self.screen = Screen::Settings;
                    }
                    ui.add_space(8.0);
                    if big_button(ui, "Quit") {
                        self.quit = true;
                    }
                    if let Some(e) = &self.menu_error {
                        ui.add_space(14.0);
                        ui.label(RichText::new(e).color(Color32::from_rgb(255, 120, 110)));
                    }
                    footer(ui);
                });
            });
    }

    pub fn ui_settings(&mut self, root: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(root, |ui| {
                starfield(ui, self.now);
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(RichText::new("Settings").size(32.0).strong());
                    ui.add_space(16.0);
                    let mut changed = false;
                    egui::Grid::new("settings")
                        .num_columns(2)
                        .spacing([20.0, 12.0])
                        .show(ui, |ui| {
                            ui.label("UI scale");
                            changed |= ui
                                .add(
                                    egui::Slider::new(&mut self.settings.ui_scale, 0.75..=2.0)
                                        .step_by(0.05),
                                )
                                .changed();
                            ui.end_row();
                            ui.label("Fullscreen");
                            changed |= ui.checkbox(&mut self.settings.fullscreen, "").changed();
                            ui.end_row();
                            ui.label("Volume (audio not implemented yet)");
                            changed |= ui
                                .add(egui::Slider::new(&mut self.settings.volume, 0.0..=1.0))
                                .changed();
                            ui.end_row();
                            ui.label("Edge scrolling");
                            changed |= ui.checkbox(&mut self.settings.edge_pan, "").changed();
                            ui.end_row();
                        });
                    if changed {
                        self.settings.save(&self.dirs);
                    }
                    ui.add_space(20.0);
                    ui.label(
                        RichText::new(format!("Config: {}", self.dirs.config.display()))
                            .small()
                            .color(Color32::GRAY),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Data: {}{}",
                            self.dirs.data.display(),
                            if self.dirs.portable {
                                "  (portable mode)"
                            } else {
                                ""
                            }
                        ))
                        .small()
                        .color(Color32::GRAY),
                    );
                    ui.add_space(20.0);
                    if big_button(ui, "Back") {
                        self.screen = if self.player.is_some() {
                            Screen::Game
                        } else {
                            Screen::Menu
                        };
                    }
                });
            });
    }

    pub fn ui_connecting(&mut self, root: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(root, |ui| {
                starfield(ui, self.now);
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.35);
                    ui.spinner();
                    ui.label(RichText::new(&self.status).size(18.0));
                    ui.add_space(12.0);
                    if ui.button("Cancel").clicked() {
                        self.disconnect_to_menu(None);
                    }
                });
            });
    }

    pub fn ui_login(&mut self, root: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(root, |ui| {
                starfield(ui, self.now);
                ui.vertical_centered(|ui| {
                    title(ui);
                    ui.set_max_width(460.0);
                    ui.label(format!("Server: {}", self.server_addr));
                    if let Some(s) = &self.server {
                        server_info_ui(ui, s);
                    }
                    ui.add_space(12.0);
                    let open_reg = self
                        .server
                        .as_ref()
                        .map(|s| s.open_registration)
                        .unwrap_or(true);
                    egui::Grid::new("login")
                        .num_columns(2)
                        .spacing([10.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Commander name");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.user_input)
                                    .desired_width(220.0),
                            );
                            ui.end_row();
                            ui.label("Password");
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut self.pass_input)
                                    .password(true)
                                    .desired_width(220.0),
                            );
                            ui.end_row();
                            let enter =
                                r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if enter && !self.user_input.is_empty() {
                                self.do_login(false);
                            }
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_space((ui.available_width() - 300.0).max(0.0) / 2.0);
                        if ui
                            .add_sized([90.0, 30.0], egui::Button::new("Log in"))
                            .clicked()
                        {
                            self.do_login(false);
                        }
                        if ui
                            .add_enabled(
                                open_reg,
                                egui::Button::new("Register").min_size(egui::vec2(90.0, 30.0)),
                            )
                            .clicked()
                        {
                            self.do_login(true);
                        }
                        if ui
                            .add_sized([90.0, 30.0], egui::Button::new("Back"))
                            .clicked()
                        {
                            self.disconnect_to_menu(None);
                        }
                    });
                    if let Some(s) = self.settings.session_for(&self.server_addr).cloned() {
                        ui.add_space(6.0);
                        if ui.button(format!("Resume as {}", s.username)).clicked() {
                            self.login_error = None;
                            self.request(Request::Resume { token: s.token }, Tag::Resume);
                        }
                    }
                    if let Some(e) = &self.login_error {
                        ui.add_space(10.0);
                        ui.label(RichText::new(e).color(Color32::from_rgb(255, 120, 110)));
                    }
                });
            });
    }

    fn do_login(&mut self, register: bool) {
        let username = self.user_input.trim().to_string();
        let password = self.pass_input.clone();
        if register && !openspace_proto::valid_name(&username, 3, 20) {
            self.login_error = Some("Names are 3-20 letters, digits, space, _ or -.".into());
            return;
        }
        if username.is_empty() || password.is_empty() {
            self.login_error = Some("Enter a name and a password.".into());
            return;
        }
        self.login_error = None;
        let req = if register {
            Request::Register { username, password }
        } else {
            Request::Login { username, password }
        };
        self.request(req, Tag::Auth);
    }
}
