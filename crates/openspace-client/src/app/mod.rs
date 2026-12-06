//! The Bevy application: window, egui integration and the main loop.

mod alliance;
mod army;
mod base;
mod battle_ui;
mod chat;
mod frame;
mod game;
mod log_ui;
mod map;
mod menu;
pub mod net;
pub mod storage;
mod textures;
pub mod world;

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use bevy::window::{MonitorSelection, PrimaryWindow, WindowMode};
use bevy_egui::{EguiContexts, EguiPlugin, EguiPrimaryContextPass};
pub use game::{Args, Game};

pub fn run() {
    let args = Args::parse(std::env::args().skip(1));
    let game = Game::new(args);
    let mut app = App::new();
    app.insert_resource(ClearColor(Color::srgb(0.03, 0.04, 0.08)))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "OpenSpace".into(),
                resolution: (1280u32, 800u32).into(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(EguiPlugin::default())
        .insert_non_send(game)
        .add_systems(Startup, setup_camera)
        .add_systems(EguiPrimaryContextPass, egui_system)
        .add_systems(Update, (window_system, screenshot_system));
    app.run();
}

fn setup_camera(mut commands: Commands) {
    commands.spawn(Camera2d);
}

fn egui_system(mut contexts: EguiContexts, mut game: NonSendMut<Game>, time: Res<Time>) -> Result {
    let ctx = contexts.ctx_mut()?.clone();
    game.now = time.elapsed_secs_f64();
    game.frame(&ctx, time.delta_secs());
    Ok(())
}

fn window_system(
    game: NonSend<Game>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut last: Local<Option<bool>>,
) {
    if *last == Some(game.settings.fullscreen) {
        return;
    }
    *last = Some(game.settings.fullscreen);
    for mut w in &mut windows {
        w.mode = if game.settings.fullscreen {
            WindowMode::BorderlessFullscreen(MonitorSelection::Current)
        } else {
            WindowMode::Windowed
        };
    }
}

#[derive(Default)]
struct ShotState {
    requested_at: Option<f32>,
}

fn screenshot_system(
    mut commands: Commands,
    time: Res<Time>,
    game: NonSend<Game>,
    mut st: Local<ShotState>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(path) = game.args.screenshot.clone() else {
        return;
    };
    let t = time.elapsed_secs();
    match st.requested_at {
        None if t >= game.args.after_secs => {
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
            st.requested_at = Some(t);
        }
        Some(at) if t - at > 2.0 => {
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}
