use discord_game_displayer::{Discord, Game, load_games, run_spoof_child};
use eframe::egui;
use std::sync::mpsc::{self, Receiver};
use std::thread;

fn main() -> eframe::Result {
    if run_spoof_child() {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([720.0, 560.0])
            .with_min_inner_size([480.0, 360.0]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Discord Game Displayer",
        options,
        Box::new(|cc| Ok(Box::new(DisplayerApp::new(cc)))),
    )
}

struct DisplayerApp {
    games: Vec<Game>,
    filtered: Vec<usize>,
    search: String,
    selected: Option<usize>,
    loading: Option<Receiver<Result<Vec<Game>, String>>>,
    error: Option<String>,
    discord: Option<Discord>,
    current: Option<Game>,
}

impl DisplayerApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self {
            games: Vec::new(),
            filtered: Vec::new(),
            search: String::new(),
            selected: None,
            loading: None,
            error: None,
            discord: None,
            current: None,
        };
        app.start_load(cc.egui_ctx.clone(), false);
        app
    }

    fn start_load(&mut self, ctx: egui::Context, refresh: bool) {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let result = load_games(refresh).map_err(|e| e.to_string());
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.loading = Some(rx);
        self.error = None;
    }

    fn poll_load(&mut self) {
        let Some(rx) = &self.loading else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(games)) => {
                self.games = games;
                self.refilter();
                self.loading = None;
            }
            Ok(Err(e)) => {
                self.error = Some(format!("Could not load games/apps: {e}"));
                self.loading = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.error = Some("Could not load games/apps: loader stopped unexpectedly".into());
                self.loading = None;
            }
        }
    }

    fn refilter(&mut self) {
        let needle = self.search.trim().to_lowercase();
        self.filtered = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| needle.is_empty() || g.matches(&needle))
            .map(|(i, _)| i)
            .collect();
        if let Some(sel) = self.selected {
            if !self.filtered.contains(&sel) {
                self.selected = None;
            }
        }
    }

    fn display(&mut self, index: usize) {
        let Some(game) = self.games.get(index).cloned() else {
            return;
        };
        self.discord = None;
        self.current = None;
        self.error = None;
        match Discord::start(&game) {
            Ok(d) => {
                self.discord = Some(d);
                self.current = Some(game);
            }
            Err(e) => self.error = Some(format!("Could not display \"{}\": {e}", game.name)),
        }
    }

    fn stop(&mut self) {
        self.discord = None;
        self.current = None;
        self.error = None;
    }
}

impl eframe::App for DisplayerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_load();

        let mut refresh_clicked = false;
        egui::Panel::top("header").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("Discord Game Displayer");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(self.loading.is_none(), egui::Button::new("Refresh"))
                        .on_hover_text("Fetch the latest games/apps list from Discord")
                        .clicked()
                    {
                        refresh_clicked = true;
                    }
                });
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label("Search:");
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Type a game or app name...")
                        .desired_width(f32::INFINITY),
                );
                if response.changed() {
                    self.refilter();
                }
            });
            ui.horizontal(|ui| {
                if self.loading.is_some() {
                    ui.spinner();
                    if self.games.is_empty() {
                        ui.label("Loading games/apps...");
                    } else {
                        ui.label("Refreshing games/apps...");
                    }
                } else if !self.games.is_empty() {
                    if self.search.trim().is_empty() {
                        ui.label(format!("All {} games/apps", self.games.len()));
                    } else {
                        ui.label(format!(
                            "{} of {} games/apps",
                            self.filtered.len(),
                            self.games.len()
                        ));
                    }
                }
            });
            ui.add_space(4.0);
        });

        let mut display_index = None;
        let mut stop_clicked = false;
        let mut retry_clicked = false;

        egui::Panel::bottom("footer").show(ui, |ui| {
            ui.add_space(4.0);
            if self.games.is_empty() {
                if let Some(err) = &self.error {
                    ui.colored_label(egui::Color32::from_rgb(255, 120, 120), err);
                }
            }
            ui.horizontal(|ui| {
                if let Some(g) = &self.current {
                    ui.label("Now playing:");
                    ui.strong(&g.name);
                    if self.discord.as_ref().is_some_and(|d| !d.is_real()) {
                        ui.label("(Rich Presence only - no listed executable)");
                    }
                } else {
                    ui.label("Not displaying anything.");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.current.is_some() && ui.button("Stop").clicked() {
                        stop_clicked = true;
                    }
                    let can_display = self.selected.is_some_and(|i| {
                        self.current
                            .as_ref()
                            .is_none_or(|c| c.id != self.games[i].id)
                    });
                    if ui
                        .add_enabled(can_display, egui::Button::new("Display as Playing"))
                        .clicked()
                    {
                        display_index = self.selected;
                    }
                });
            });
            if !self.games.is_empty() {
                if let Some(err) = &self.error {
                    ui.colored_label(egui::Color32::from_rgb(255, 120, 120), err);
                }
            }
            ui.add_space(4.0);
        });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            if self.games.is_empty() {
                if let Some(err) = &self.error {
                    ui.colored_label(egui::Color32::from_rgb(255, 120, 120), err);
                    if ui.button("Retry").clicked() {
                        retry_clicked = true;
                    }
                } else if self.loading.is_some() {
                    ui.centered_and_justified(|ui| {
                        ui.label("Loading games/apps...");
                    });
                }
                return;
            }
            if self.filtered.is_empty() {
                ui.label(format!("No games/apps match \"{}\".", self.search.trim()));
                return;
            }

            let row_height = ui.text_style_height(&egui::TextStyle::Body);
            let mut selected = self.selected;
            let games = &self.games;
            let filtered = &self.filtered;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show_rows(ui, row_height, filtered.len(), |ui, range| {
                    for pos in range {
                        let idx = filtered[pos];
                        let response = ui.selectable_label(selected == Some(idx), &games[idx].name);
                        if response.clicked() {
                            selected = Some(idx);
                        }
                        if response.double_clicked() {
                            display_index = Some(idx);
                        }
                    }
                });
            self.selected = selected;
        });

        if refresh_clicked || retry_clicked {
            self.start_load(ui.ctx().clone(), true);
        }
        if stop_clicked {
            self.stop();
        }
        if let Some(index) = display_index {
            self.display(index);
        }
    }
}
