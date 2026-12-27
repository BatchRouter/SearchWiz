use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui::{
    self, Align, Color32, Frame, Id, Key, Layout, Margin, Modifiers, Rect, Response, RichText,
    Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, WidgetType, vec2,
};
use searchwiz::index::{EntryKind, KindFilter, SearchHit};
use searchwiz::service::{self, Settings};

use super::desktop_options::{DesktopOptions, RESULT_LIMITS};
use super::drives::{self, DriveKind, DriveRoot};
use super::worker::FolderPicker;
use super::{SearchWiz, SourceSelection, matches_drive};

use wiz_ui::settings::SettingsWindow;
use wiz_ui::{Button, Dropdown, Empty, Header, Icon, Notice, Product, SearchField, metrics, theme};

const AMBER: Color32 = Color32::from_rgb(246, 180, 95);
const SEARCH_ID: &str = "searchwiz_query";

pub(super) fn configure(context: &egui::Context) {
    wiz_ui::configure_product(context, Product::SearchWiz);
}

enum ResultAction {
    Open(usize),
    Reveal(usize),
}

enum SettingsAction {
    Sources(SourceAction),
    Storage(StorageAction),
    Save(Settings),
    SetLogin(bool),
    SetDesktop(DesktopOptions),
}

enum SourceAction {
    PickFolder,
    RefreshDrives,
}

enum StorageAction {
    Browse,
    Default,
}

struct SourceOptions<'a> {
    drives: Option<&'a [DriveRoot]>,
    suggested: &'a [PathBuf],
    unavailable: &'a [(PathBuf, String)],
    picker_open: bool,
    show_drive_paths: bool,
}

impl SearchWiz {
    pub(super) fn show(&mut self, root_ui: &mut Ui, context: &egui::Context) {
        if self.preferences.is_none()
            && !self.picker_open
            && context.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Comma))
        {
            self.open_preferences();
        }
        let palette = wiz_ui::palette(context);
        // An open list has the arrows, Enter and Escape.
        let keyboard_action = if self.preferences.is_none()
            && self.has_index_scope()
            && !egui::Popup::is_any_open(context)
        {
            self.keyboard(context)
                .map(|action| (self.generation, action))
        } else {
            None
        };
        egui::Panel::bottom("searchwiz_status")
            .frame(
                Frame::new()
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0_f32, palette.line))
                    .inner_margin(Margin::symmetric(20, 10)),
            )
            .show_inside(root_ui, |ui| self.status(ui));
        self.header(root_ui);
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(palette.bg)
                    .inner_margin(Margin::symmetric(20, 15)),
            )
            .show_inside(root_ui, |ui| {
                if let Some(error) = self
                    .error
                    .as_ref()
                    .or(self.search_error.as_ref())
                    .or(self.index_error.as_ref())
                {
                    let _ = Notice::error(error).show(ui);
                }
                if self.has_index_scope() {
                    self.search_field(ui);
                    if let Some((generation, action)) = keyboard_action
                        && generation == self.generation
                        && self.preferences.is_none()
                    {
                        self.perform(action);
                    }
                    self.search_body(ui);
                } else if self.directory.is_some() {
                    self.first_run(ui);
                }
            });
        if self.preferences.is_some() {
            self.show_preferences(context);
        }
    }

    pub(super) fn has_index_scope(&self) -> bool {
        !self.settings.roots.is_empty()
            || (self.awaiting_update.is_none()
                && self.report.as_ref().is_none_or(|report| report.roots != 0)
                && self
                    .overview
                    .as_ref()
                    .is_some_and(|overview| overview.stats.roots > 0))
    }

    fn keyboard(&mut self, context: &egui::Context) -> Option<ResultAction> {
        let query_id = Id::new(SEARCH_ID);
        if context.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::F)) {
            context.memory_mut(|memory| memory.request_focus(query_id));
        }
        if context.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
            if !self.query.is_empty() {
                self.query.clear();
                self.error = None;
                self.schedule_search(Duration::ZERO);
            }
            self.focus_query = true;
        }
        if context.egui_wants_keyboard_input()
            && !context.memory(|memory| memory.has_focus(query_id))
        {
            return None;
        }
        let len = self
            .results
            .as_ref()
            .map_or(0, |results| results.hits.len());
        if len == 0 {
            return None;
        }
        let previous = self.selected;
        let (down, up, reveal, open) = context.input_mut(|input| {
            (
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::COMMAND, Key::Enter),
                input.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        if down {
            self.selected = (self.selected + 1).min(len - 1);
        } else if up {
            self.selected = self.selected.saturating_sub(1);
        }
        self.scroll_to_selected |= previous != self.selected;
        if reveal {
            Some(ResultAction::Reveal(self.selected))
        } else if open {
            Some(ResultAction::Open(self.selected))
        } else {
            None
        }
    }

    fn header(&mut self, root_ui: &mut Ui) {
        Header::new(Product::SearchWiz)
            .window()
            .show_inside(root_ui, |bar| {
                bar.trailing(|ui| {
                    if ui
                        .add_enabled(!self.picker_open, Button::quiet(Icon::Settings, "Settings"))
                        .on_hover_text("Settings (Ctrl+, / Cmd+,)")
                        .clicked()
                    {
                        self.open_preferences();
                    }
                    if !self.settings.roots.is_empty()
                        && ui
                            .add_enabled(
                                !self.settings_pending
                                    && !self.refresh_pending
                                    && self.awaiting_update.is_none()
                                    && self.checking.is_none()
                                    && self.progress.is_none(),
                                Button::secondary(Icon::Index, "Rebuild index"),
                            )
                            .clicked()
                    {
                        self.request_rebuild();
                    }
                });
            });
    }

    fn search_field(&mut self, ui: &mut Ui) {
        const KIND_WIDTH: f32 = 110.0;
        let previous_kind = self.result_kind;
        let response = ui
            .horizontal(|ui| {
                let width = ui.available_width() - KIND_WIDTH - ui.spacing().item_spacing.x;
                let field = SearchField::new(&mut self.query, "Search for a file or folder")
                    .id(Id::new(SEARCH_ID))
                    .width(width);
                let response = ui.add(field);
                let kinds = [
                    (None, "All"),
                    (Some(KindFilter::Files), "Files"),
                    (Some(KindFilter::Folders), "Folders"),
                ];
                ui.add(
                    Dropdown::new("Result type", &mut self.result_kind, &kinds).width(KIND_WIDTH),
                )
                .on_hover_text("Show files, folders or both");
                response
            })
            .inner;
        if self.focus_query && self.preferences.is_none() {
            response.request_focus();
            self.focus_query = false;
        }
        if self.result_kind != previous_kind {
            self.error = None;
            self.schedule_search(Duration::ZERO);
            ui.ctx().request_repaint();
        } else if response.changed() {
            self.error = None;
            self.schedule_search(Duration::from_millis(65));
            ui.ctx().request_repaint();
        }
    }

    fn first_run(&mut self, ui: &mut Ui) {
        let palette = wiz_ui::palette(ui.ctx());
        egui::ScrollArea::vertical()
            .id_salt("first_run")
            .show(ui, |ui| {
                ui.label(wiz_ui::fonts::heading(ui.ctx(), "Choose where to search").size(23.0));
                ui.label(
                    RichText::new(
                        "Select the drives and folders SearchWiz should search. The index stays on this device.",
                    )
                    .color(palette.muted),
                );
                ui.add_space(6.0);
                let source_action = ui
                    .add_enabled_ui(!self.settings_pending, |ui| {
                        source_controls(
                            ui,
                            &mut self.onboarding,
                            SourceOptions {
                                drives: self.drives.as_deref(),
                                suggested: &self.suggested,
                                unavailable: &[],
                                picker_open: self.picker_open,
                                show_drive_paths: false,
                            },
                            |_, _| {},
                        )
                    })
                    .inner;
                if let Some(action) = source_action {
                    self.apply_source_action(action);
                }
                ui.separator();
                if let Some(action) =
                    self.index_storage_controls(ui, self.onboarding_index_directory.as_deref())
                {
                    self.apply_storage_action(action, self.onboarding_index_directory.clone());
                }
                ui.separator();
                if let Some(enabled) = self.login_controls(ui) {
                    self.set_login(enabled);
                }
                if ui
                    .add_enabled(
                        !self.onboarding.roots.is_empty()
                            && !self.settings_pending
                            && !self.picker_open,
                        primary("Start indexing"),
                    )
                    .clicked()
                {
                    self.save_settings(Settings {
                        roots: self.onboarding.roots.clone(),
                        index_directory: self.onboarding_index_directory.clone(),
                        ignore: self.settings.ignore.clone(),
                    });
                }
            });
    }

    fn search_body(&mut self, ui: &mut Ui) {
        let palette = wiz_ui::palette(ui.ctx());
        if self.query.trim().is_empty() {
            Empty::new(
                Icon::Search,
                "Type a name to search your indexed folders.",
                "",
            )
            .show(ui);
            return;
        }
        if self.results.is_none() && (self.search.is_some() || self.due.is_some()) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Searching…").color(palette.muted));
            });
            return;
        }
        let Some(results) = &self.results else {
            return;
        };
        if results.hits.is_empty() {
            let indexing = self.progress.is_some() || self.awaiting_update.is_some();
            let (title, sentence) = if let Some(kind) = self.active_result_kind() {
                let title = match kind {
                    KindFilter::Files => "No matching files",
                    KindFilter::Folders => "No matching folders",
                };
                (title, "Choose All to search files and folders.")
            } else if indexing {
                ("No matches in the indexed entries yet.", "")
            } else {
                (
                    "No matches",
                    "Try a shorter name or check your search sources.",
                )
            };
            Empty::new(Icon::Search, title, sentence).show(ui);
            return;
        }
        let count = results.hits.len();
        let summary = if results.limited {
            format!("First {count} matches")
        } else if count == 1 {
            "1 match".into()
        } else {
            format!("{count} matches")
        };
        let mut action = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(summary).color(palette.muted).small());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.file_action_pending, egui::Button::new("Open"))
                    .clicked()
                {
                    action = Some(ResultAction::Open(self.selected));
                }
                if ui
                    .add_enabled(!self.file_action_pending, egui::Button::new("Reveal"))
                    .clicked()
                {
                    action = Some(ResultAction::Reveal(self.selected));
                }
            });
        });
        egui::ScrollArea::vertical()
            .id_salt("searchwiz_results")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for (index, hit) in results.hits.iter().enumerate() {
                    let row = result_row(ui, hit, self.selected == index, index);
                    if self.scroll_to_selected && self.selected == index {
                        row.scroll_to_me(Some(Align::Center));
                    }
                    if row.clicked() || row.secondary_clicked() {
                        self.selected = index;
                    }
                    if row.double_clicked() {
                        action = Some(ResultAction::Open(index));
                    }
                    row.context_menu(|ui| {
                        if ui.button("Open").clicked() {
                            action = Some(ResultAction::Open(index));
                            ui.close();
                        }
                        if ui.button("Reveal in file manager").clicked() {
                            action = Some(ResultAction::Reveal(index));
                            ui.close();
                        }
                        if ui.button("Copy path").clicked() {
                            ui.ctx().copy_text(hit.path.to_string_lossy().into_owned());
                            ui.close();
                        }
                    });
                }
                self.scroll_to_selected = false;
            });
        if let Some(action) = action {
            self.perform(action);
        }
    }

    fn perform(&mut self, action: ResultAction) {
        match action {
            ResultAction::Open(index) => self.open_item(index, false),
            ResultAction::Reveal(index) => self.open_item(index, true),
        }
    }

    fn status(&mut self, ui: &mut Ui) {
        let palette = wiz_ui::palette(ui.ctx());
        ui.horizontal_wrapped(|ui| {
            if self.settings_pending {
                ui.spinner();
                ui.label(self.settings_status());
            } else if self.checking.is_some() {
                ui.spinner();
                ui.label("Checking source…");
            } else if let Some(progress) = &self.progress {
                ui.label(format!(
                    "Indexing · {} entries · {} folders · {} skipped",
                    count(progress.entries),
                    count(progress.directories),
                    count(progress.skipped),
                ));
            } else if self.awaiting_update.is_some() {
                ui.label("Waiting for index update…");
            } else if let Some(overview) = &self.overview {
                let stats = &overview.stats;
                let source_label = if stats.roots == 1 {
                    "source"
                } else {
                    "sources"
                };
                let text = format!(
                    "{} indexed entries · {} {source_label}",
                    count(stats.entries),
                    stats.roots
                );
                ui.label(RichText::new(text).color(palette.muted));
                if let Some(report) = &self.report
                    && (report.skipped > 0 || !report.issues.is_empty())
                {
                    ui.menu_button(format!("{} skipped", count(report.skipped)), |ui| {
                        ui.set_width(300.0);
                        egui::ScrollArea::vertical()
                            .max_height(240.0)
                            .show(ui, |ui| {
                                for issue in &report.issues {
                                    ui.label(issue);
                                }
                            });
                    });
                }
            } else {
                let status = if self.error.is_some() || self.index_error.is_some() {
                    "Index unavailable"
                } else {
                    "Loading index…"
                };
                ui.label(RichText::new(status).color(palette.muted));
            }
            if !self.unavailable_sources.is_empty() {
                ui.menu_button(
                    RichText::new(format!("{} offline", self.unavailable_sources.len()))
                        .color(AMBER),
                    |ui| {
                        ui.set_width(300.0);
                        ui.label("Reconnect these sources or remove them in Settings.");
                        egui::ScrollArea::vertical()
                            .max_height(180.0)
                            .show(ui, |ui| {
                                for (root, error) in &self.unavailable_sources {
                                    ui.label(RichText::new(root.to_string_lossy()).strong());
                                    ui.label(RichText::new(error).small().color(palette.muted));
                                }
                            });
                    },
                );
            }
            if self.progress.is_none()
                && ui.available_width() > 290.0
                && self
                    .results
                    .as_ref()
                    .is_some_and(|found| !found.hits.is_empty())
            {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let command = if cfg!(target_os = "macos") {
                        "Cmd+"
                    } else {
                        "Ctrl+"
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "Up/Down Select · Enter Open · {command}Enter Reveal"
                            ))
                            .color(palette.muted)
                            .small(),
                        )
                        .truncate(),
                    );
                });
            }
        });
        if self.checking.is_some() || self.progress.is_some() || self.awaiting_update.is_some() {
            wiz_ui::activity_bar(ui);
        }
        if let Some(path) = self.checking.as_ref().or_else(|| {
            self.progress
                .as_ref()
                .and_then(|progress| progress.current_path.as_ref())
        }) {
            let path = path.to_string_lossy();
            ui.add(
                egui::Label::new(RichText::new(path.as_ref()).small().color(palette.muted))
                    .truncate(),
            )
            .on_hover_text(path.as_ref());
        }
        if let Some(error) = &self.watch_error {
            ui.colored_label(AMBER, error);
        }
        if let Some(path) = self
            .overview
            .as_ref()
            .and_then(|overview| overview.retained_copy.as_deref())
        {
            let note = format!("The previous index copy is still at {}", path.display());
            ui.add(egui::Label::new(RichText::new(&note).color(AMBER)).truncate())
                .on_hover_text(note);
        }
    }

    fn show_preferences(&mut self, context: &egui::Context) {
        let mut action = None;
        let close = SettingsWindow::new()
            .size(880.0, 640.0)
            // Escape while recording a shortcut cancels the recording only.
            .keep_open(self.shortcut_recording())
            .busy(self.picker_open || self.settings_pending)
            .show(context, |ui| action = self.preferences_content(ui));
        match action {
            Some(SettingsAction::Sources(action)) => self.apply_source_action(action),
            Some(SettingsAction::Storage(action)) => {
                let initial = self
                    .preferences
                    .as_ref()
                    .and_then(|prefs| prefs.index_directory.clone());
                self.apply_storage_action(action, initial);
            }
            Some(SettingsAction::Save(settings)) => self.save_settings(settings),
            Some(SettingsAction::SetLogin(enabled)) => self.set_login(enabled),
            Some(SettingsAction::SetDesktop(options)) => self.save_desktop_options(options),
            None if close => self.close_preferences(),
            None => {}
        }
    }

    fn preferences_content(&mut self, ui: &mut Ui) -> Option<SettingsAction> {
        // Leave room for the status line and the save button.
        let footer = wiz_ui::CONTROL_HEIGHT * 2.0 + 24.0;
        let body = vec2(
            ui.available_width(),
            (ui.available_height() - footer).max(160.0),
        );
        let mut nav = std::mem::take(&mut self.preferences.as_mut()?.nav);
        let mut action = ui
            .allocate_ui_with_layout(body, Layout::top_down(Align::Min), |ui| {
                wiz_ui::settings::settings_view(ui, &mut nav, &SETTINGS_PAGES, |ui, page| {
                    self.settings_page(ui, page)
                })
                .flatten()
            })
            .inner;
        // Leaving the page hides the recorder, which would stay recording.
        #[cfg(windows)]
        if nav
            .selected(&SETTINGS_PAGES)
            .is_none_or(|page| page.id != "launch")
            && let Some(tray) = &mut self.tray
        {
            tray.finish_shortcut_edit();
        }
        if let Some(prefs) = &mut self.preferences {
            prefs.nav = nav;
        }
        ui.separator();
        if self.settings_pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(self.settings_status());
            });
        } else if let Some(error) = &self.error {
            ui.colored_label(AMBER, error);
        }
        let prefs = self.preferences.as_ref()?;
        let roots = &prefs.sources.roots;
        let sources_changed = self.settings.roots != *roots;
        let storage_changed = self.settings.index_directory != prefs.index_directory;
        let ignore_changed = self.settings.ignore != prefs.ignore;
        let label = match (sources_changed, storage_changed, ignore_changed) {
            (true, false, false) if roots.is_empty() => "Clear index",
            (true, false, false) => "Save sources",
            (false, true, false) => "Save storage",
            (false, false, true) => "Save ignore list",
            _ => "Save changes",
        };
        let changed = sources_changed || storage_changed || ignore_changed;
        if !changed && !self.settings_pending {
            ui.label(
                RichText::new(
                    "Shortcut, startup, appearance, and result changes apply right away.",
                )
                .small()
                .color(wiz_ui::palette(ui.ctx()).muted),
            );
        } else if ui
            .add_enabled(
                changed && !self.settings_pending && !self.picker_open && self.directory.is_some(),
                primary(label),
            )
            .clicked()
        {
            action = Some(SettingsAction::Save(Settings {
                roots: roots.clone(),
                index_directory: prefs.index_directory.clone(),
                ignore: prefs.ignore.clone(),
            }));
        }
        action
    }

    fn settings_page(&mut self, ui: &mut Ui, page: &str) -> Option<SettingsAction> {
        use wiz_ui::settings::settings_card;
        match page {
            "sources" => {
                let prefs = self.preferences.as_mut()?;
                let source_action = ui
                    .add_enabled_ui(!self.settings_pending, |ui| {
                        source_controls(
                            ui,
                            &mut prefs.sources,
                            SourceOptions {
                                drives: self.drives.as_deref(),
                                suggested: &self.suggested,
                                unavailable: &self.unavailable_sources,
                                picker_open: self.picker_open,
                                show_drive_paths: cfg!(windows),
                            },
                            |ui, root| {
                                #[cfg(windows)]
                                windows_search_controls(
                                    ui,
                                    root,
                                    &prefs.windows_search,
                                    &mut prefs.windows_pending,
                                    &self.workers,
                                );
                                #[cfg(not(windows))]
                                let _ = (ui, root);
                            },
                        )
                    })
                    .inner;
                #[cfg(windows)]
                if !prefs.sources.roots.is_empty() {
                    ui.label(
                        RichText::new(
                            "Windows Search uses its own index and decides when files appear.",
                        )
                        .color(wiz_ui::palette(ui.ctx()).muted)
                        .small(),
                    );
                }
                source_action.map(SettingsAction::Sources)
            }
            "ignore" => {
                ui.add_enabled_ui(!self.settings_pending, |ui| self.ignore_page(ui));
                None
            }
            "storage" => {
                let draft = self.preferences.as_ref()?.index_directory.clone();
                settings_card(
                    ui,
                    "Index location",
                    Some("Where SearchWiz keeps its index. Moving it compacts the index and checks the copy first."),
                    |ui| self.index_storage_controls(ui, draft.as_deref()),
                )
                .map(SettingsAction::Storage)
            }
            "launch" => {
                #[cfg(windows)]
                self.launch_shortcut(ui);
                let (title, description) = if cfg!(windows) {
                    (
                        "Start at sign-in",
                        "Keeps SearchWiz in the notification area so quick search and live updates are ready.",
                    )
                } else {
                    (
                        "Background indexing",
                        "Keeps the index up to date after you sign in, without opening the window.",
                    )
                };
                settings_card(ui, title, Some(description), |ui| self.login_controls(ui))
                    .map(SettingsAction::SetLogin)
            }
            "advanced" => self.result_controls(ui).map(SettingsAction::SetDesktop),
            "appearance" => {
                let prefs = self.preferences.as_mut()?;
                settings_card(
                    ui,
                    "Shared palette",
                    Some(
                        "Choose one color palette for the Wiz suite, or use each app's own colors.",
                    ),
                    |ui| {
                        let current = theme::selected(ui.ctx());
                        let mut selected = current;
                        wiz_ui::radio_value(ui, &mut selected, None, "Use app colors");
                        let columns = ((ui.available_width() / 132.0).floor() as usize).clamp(1, 4);
                        let column_width =
                            (ui.available_width() / columns as f32 - 12.0).clamp(44.0, 120.0);
                        egui::Grid::new("shared_palette_choices")
                            .num_columns(columns)
                            .min_col_width(column_width)
                            .max_col_width(column_width)
                            .show(ui, |ui| {
                                for (index, product) in Product::ALL.into_iter().enumerate() {
                                    wiz_ui::radio_value(
                                        ui,
                                        &mut selected,
                                        Some(product),
                                        product.name(),
                                    );
                                    if (index + 1) % columns == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                        if selected != current {
                            match theme::write(selected) {
                                Ok(()) => {
                                    prefs.appearance_error = None;
                                    theme::apply(ui.ctx(), Product::SearchWiz, selected);
                                }
                                Err(error) => {
                                    prefs.appearance_error =
                                        Some(format!("Could not save palette: {error}"));
                                }
                            }
                        }
                        if let Some(error) = &prefs.appearance_error {
                            ui.colored_label(AMBER, error);
                        }
                    },
                );
                None
            }
            _ => None,
        }
    }

    fn result_controls(&self, ui: &mut Ui) -> Option<DesktopOptions> {
        let mut options = self.desktop_options;
        wiz_ui::settings::settings_card(
            ui,
            "Search results",
            Some("The most matches one search shows, here and in quick search."),
            |ui| {
                ui.add_enabled_ui(self.directory.is_some(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = metrics::GAP;
                        ui.label("Maximum results");
                        let labels = RESULT_LIMITS.map(|limit| limit.to_string());
                        let limits: Vec<_> = RESULT_LIMITS
                            .into_iter()
                            .zip(labels.iter().map(String::as_str))
                            .collect();
                        wiz_ui::dropdown(ui, "Maximum results", &mut options.result_limit, &limits);
                    });
                });
                if let Some(error) = &self.desktop_options_error {
                    ui.colored_label(AMBER, error);
                }
            },
        );
        (options != self.desktop_options).then_some(options)
    }

    fn ignore_page(&mut self, ui: &mut Ui) {
        use searchwiz::index::ignore::{self, PATTERN_EXAMPLES};
        use wiz_ui::settings::settings_card;
        let picker_open = self.picker_open;
        let muted = wiz_ui::palette(ui.ctx()).muted;
        let mut pick = false;
        let Some(prefs) = self.preferences.as_mut() else {
            return;
        };
        settings_card(
            ui,
            "Built-in rules",
            Some("Operating system folders, caches and temporary files that people rarely search."),
            |ui| {
                wiz_ui::checkbox(
                    ui,
                    &mut prefs.ignore.use_defaults,
                    "Skip system folders and caches",
                );
                let rules = ignore::default_rules();
                egui::CollapsingHeader::new(format!("Show the {} built-in rules", rules.len()))
                    .id_salt("searchwiz_default_ignores")
                    .show(ui, |ui| {
                        for rule in rules {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(rule.rule.label()).monospace().small());
                                ui.label(RichText::new(rule.reason).small().color(muted));
                            });
                        }
                    });
            },
        );
        settings_card(
            ui,
            "Folders to skip",
            Some(
                "Everything inside these folders stays out of the index. A search source you added is always indexed.",
            ),
            |ui| {
                let mut remove = None;
                for (index, path) in prefs.ignore.paths.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.small_button("Remove").clicked() {
                            remove = Some(index);
                        }
                        ui.add(egui::Label::new(path.display().to_string()).truncate());
                    });
                }
                if let Some(index) = remove {
                    prefs.ignore.paths.remove(index);
                }
                ui.horizontal(|ui| {
                    let hint = if cfg!(windows) {
                        r"D:\Builds"
                    } else {
                        "/srv/builds"
                    };
                    let field = wiz_ui::text_edit(ui, &mut prefs.ignore_path)
                        .hint_text(hint)
                        .desired_width((ui.available_width() - 170.0).max(120.0))
                        .show(ui)
                        .response;
                    let submitted =
                        field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    let text = prefs.ignore_path.trim().to_owned();
                    if (ui
                        .add_enabled(!text.is_empty(), egui::Button::new("Add"))
                        .clicked()
                        || submitted)
                        && !text.is_empty()
                    {
                        let path = PathBuf::from(&text);
                        if !path.is_absolute() {
                            prefs.ignore_error = Some("Enter a full folder path.".into());
                        } else {
                            if !prefs.ignore.paths.contains(&path) {
                                prefs.ignore.paths.push(path);
                            }
                            prefs.ignore_path.clear();
                            prefs.ignore_error = None;
                        }
                    }
                    pick = ui
                        .add_enabled(!picker_open, egui::Button::new("Browse…"))
                        .clicked();
                });
            },
        );
        settings_card(
            ui,
            "Patterns to skip",
            Some(
                "Regular expressions matched against each full path, ignoring case. A matching folder is skipped with its contents.",
            ),
            |ui| {
                let mut remove = None;
                for (index, pattern) in prefs.ignore.patterns.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.small_button("Remove").clicked() {
                            remove = Some(index);
                        }
                        ui.label(RichText::new(pattern).monospace());
                    });
                }
                if let Some(index) = remove {
                    prefs.ignore.patterns.remove(index);
                }
                ui.horizontal(|ui| {
                    let field = wiz_ui::text_edit(ui, &mut prefs.ignore_pattern)
                        .font(egui::TextStyle::Monospace)
                        .hint_text(PATTERN_EXAMPLES[0].0)
                        .desired_width((ui.available_width() - 70.0).max(120.0))
                        .show(ui)
                        .response;
                    let submitted =
                        field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    let text = prefs.ignore_pattern.trim().to_owned();
                    if (ui
                        .add_enabled(!text.is_empty(), egui::Button::new("Add"))
                        .clicked()
                        || submitted)
                        && !text.is_empty()
                    {
                        match ignore::validate_pattern(&text) {
                            Ok(()) => {
                                if !prefs.ignore.patterns.contains(&text) {
                                    prefs.ignore.patterns.push(text);
                                }
                                prefs.ignore_pattern.clear();
                                prefs.ignore_error = None;
                            }
                            Err(error) => prefs.ignore_error = Some(error),
                        }
                    }
                });
                ui.label(
                    RichText::new("Examples. Click one to use it.")
                        .small()
                        .color(muted),
                );
                for (example, meaning) in PATTERN_EXAMPLES {
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(example).monospace().small())
                                    .frame(false),
                            )
                            .on_hover_text("Put this example in the field")
                            .clicked()
                        {
                            prefs.ignore_pattern = example.to_owned();
                        }
                        ui.label(RichText::new(meaning).small().color(muted));
                    });
                }
            },
        );
        if let Some(error) = &prefs.ignore_error {
            ui.colored_label(AMBER, error);
        }
        ui.label(
            RichText::new(
                "Saving the ignore list rescans your sources and removes newly skipped entries.",
            )
            .small()
            .color(muted),
        );
        if pick {
            self.pick_folder(FolderPicker::Ignore, None);
        }
    }

    fn apply_source_action(&mut self, action: SourceAction) {
        match action {
            SourceAction::PickFolder => self.pick_folder(FolderPicker::Source, None),
            SourceAction::RefreshDrives => {
                self.drives = None;
                self.workers.discover_drives();
            }
        }
    }

    fn settings_status(&self) -> &'static str {
        let selected = self
            .preferences
            .as_ref()
            .map_or(&self.onboarding_index_directory, |preferences| {
                &preferences.index_directory
            });
        if self.storage_detached {
            if self.pending_storage_save.is_some() {
                "Preparing to move the index…"
            } else if !self.settings.roots.is_empty()
                || self
                    .overview
                    .as_ref()
                    .is_some_and(|overview| overview.disk_bytes.is_some())
            {
                "Moving and compacting the index…"
            } else {
                "Preparing index storage…"
            }
        } else if *selected != self.settings.index_directory {
            "Checking index folder…"
        } else {
            "Saving settings…"
        }
    }

    fn index_storage_controls(&self, ui: &mut Ui, draft: Option<&Path>) -> Option<StorageAction> {
        let palette = wiz_ui::palette(ui.ctx());
        let mut action = None;
        let enabled = self.directory.is_some() && !self.settings_pending && !self.picker_open;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Index storage").strong());
            if ui
                .add_enabled(enabled, egui::Button::new("Choose index folder…").small())
                .clicked()
            {
                action = Some(StorageAction::Browse);
            }
            if draft.is_some()
                && ui
                    .add_enabled(enabled, egui::Button::new("Use default").small())
                    .clicked()
            {
                action = Some(StorageAction::Default);
            }
        });
        let database = self.directory.as_ref().map(|directory| {
            service::db_path_for(
                directory,
                &Settings {
                    index_directory: draft.map(Path::to_path_buf),
                    ..Settings::default()
                },
            )
        });
        if let Some(path) = database.as_deref().and_then(Path::parent) {
            let path = path.to_string_lossy();
            ui.add(egui::Label::new(RichText::new(path.as_ref()).color(palette.muted)).truncate())
                .on_hover_text(path.as_ref());
        }
        if draft == self.settings.index_directory.as_deref()
            && let Some(bytes) = self
                .overview
                .as_ref()
                .and_then(|overview| overview.disk_bytes)
        {
            ui.label(
                RichText::new(format!("{} bytes on disk", count(bytes)))
                    .small()
                    .color(palette.muted),
            );
        }
        if self.preferences.is_some()
            && draft.is_some()
            && draft == self.settings.index_directory.as_deref()
            && let Some(error) = &self.index_error
        {
            ui.colored_label(AMBER, error);
        }
        action
    }

    fn apply_storage_action(&mut self, action: StorageAction, initial: Option<PathBuf>) {
        match action {
            StorageAction::Browse => self.pick_folder(
                FolderPicker::IndexStorage,
                initial.or_else(|| self.directory.clone()),
            ),
            StorageAction::Default => self.set_index_directory(None),
        }
    }

    fn login_controls(&self, ui: &mut Ui) -> Option<bool> {
        let palette = wiz_ui::palette(ui.ctx());
        if service::has_state_dir_override() {
            ui.label(
                RichText::new("Startup settings are unavailable for this profile.")
                    .color(palette.muted),
            );
            return None;
        }
        let mut enabled = self.login.unwrap_or(false);
        let label = if cfg!(windows) {
            "Start SearchWiz when I sign in"
        } else {
            "Keep the index updated after I sign in"
        };
        let changed = ui
            .add_enabled_ui(!self.login_pending, |ui| {
                wiz_ui::switch(ui, &mut enabled, label)
            })
            .inner
            .changed();
        if self.login_pending {
            ui.label(
                RichText::new("Checking startup status…")
                    .small()
                    .color(palette.muted),
            );
        } else if let Some(error) = &self.login_error {
            ui.colored_label(AMBER, error);
        }
        changed.then_some(enabled)
    }

    fn set_login(&mut self, enabled: bool) {
        self.login_pending = true;
        self.workers.set_login(enabled);
    }
}

fn source_controls(
    ui: &mut Ui,
    sources: &mut SourceSelection,
    options: SourceOptions<'_>,
    mut root_actions: impl FnMut(&mut Ui, &Path),
) -> Option<SourceAction> {
    let palette = wiz_ui::palette(ui.ctx());
    let drives = options.drives.unwrap_or_default();
    let mut action = drive_controls(ui, sources, &options);
    ui.add_space(5.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Folders and shares").strong());
        if ui
            .add_enabled(
                !options.suggested.is_empty(),
                egui::Button::new("Suggested folders").small(),
            )
            .on_hover_text(
                options
                    .suggested
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .clicked()
        {
            for path in options.suggested {
                sources.add(path.clone(), drives);
            }
        }
    });

    let mut remove = None;
    for (index, root) in sources.roots.iter().enumerate() {
        if !options.show_drive_paths && drives.iter().any(|drive| matches_drive(root, drive)) {
            continue;
        }
        let path = root.to_string_lossy();
        let offline = options
            .unavailable
            .iter()
            .find(|(source, _)| drives::same_root(root, source));
        ui.push_id(root, |ui| {
            card()
                .fill(palette.surface)
                .inner_margin(Margin::symmetric(9, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(17.0), Sense::hover());
                        glyph(ui, rect, Icon::Folder, palette.accent);
                        let width = (ui.available_width() - 84.0).max(70.0);
                        // `add_sized` would put a short path in the middle.
                        let row = Layout::left_to_right(Align::Center);
                        ui.allocate_ui_with_layout(vec2(width, 25.0), row, |ui| {
                            ui.set_width(width);
                            ui.add(egui::Label::new(path.as_ref()).truncate())
                                .on_hover_text(path.as_ref());
                        });
                        if ui.button("Remove").clicked() {
                            remove = Some(index);
                        }
                    });
                    if let Some((_, error)) = offline {
                        ui.label(RichText::new("Offline").small().color(AMBER))
                            .on_hover_text(error);
                    }
                    root_actions(ui, root);
                });
        });
    }
    if let Some(index) = remove {
        sources.roots.remove(index);
    }

    ui.horizontal(|ui| {
        let hint = if cfg!(windows) {
            r"Folder path or \\server\share"
        } else {
            "Folder or mounted share path"
        };
        let input = ui.add(
            wiz_ui::text_edit(ui, &mut sources.new_path)
                .hint_text(hint)
                .desired_width((ui.available_width() - 154.0).max(100.0)),
        );
        if input.changed() {
            sources.root_error = None;
        }
        let entered = input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        let has_path = !sources.new_path.trim().is_empty();
        if ui.add_enabled(has_path, egui::Button::new("Add")).clicked() || (entered && has_path) {
            match drives::manual_root(&sources.new_path) {
                Ok(root) => {
                    sources.add(root.path, drives);
                    sources.new_path.clear();
                    sources.root_error = None;
                }
                Err(error) => sources.root_error = Some(error),
            }
        }
        if ui
            .add_enabled(!options.picker_open, egui::Button::new("Browse…"))
            .clicked()
        {
            action = Some(SourceAction::PickFolder);
        }
    });
    if let Some(error) = &sources.root_error {
        ui.colored_label(AMBER, error);
    }
    action
}

fn drive_controls(
    ui: &mut Ui,
    sources: &mut SourceSelection,
    options: &SourceOptions<'_>,
) -> Option<SourceAction> {
    let palette = wiz_ui::palette(ui.ctx());
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Available drives").strong());
        if ui
            .add_enabled(
                options.drives.is_some(),
                egui::Button::new("Refresh drives").small(),
            )
            .clicked()
        {
            action = Some(SourceAction::RefreshDrives);
        }
    });
    let Some(drives) = options.drives else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Looking for drives…").color(palette.muted));
        });
        return action;
    };
    if drives.is_empty() {
        ui.label(
            RichText::new("No drives detected. Browse or enter a folder or share below.")
                .color(palette.muted),
        );
        return action;
    }
    let gap = 9.0;
    let available = ui.available_width();
    let columns = ((available + gap) / (150.0 + gap)).floor().max(1.0) as usize;
    let width = ((available + gap) / columns as f32 - gap)
        .floor()
        .min(224.0);
    for row in drives.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for drive in row {
                let selected = sources.roots.iter().any(|root| matches_drive(root, drive));
                let offline = options
                    .unavailable
                    .iter()
                    .find(|(source, _)| matches_drive(source, drive));
                if drive_card(
                    ui,
                    drive,
                    width,
                    selected,
                    offline.map(|(_, error)| error.as_str()),
                ) {
                    sources.toggle_drive(drive);
                }
            }
        });
    }
    action
}

fn drive_card(
    ui: &mut Ui,
    drive: &DriveRoot,
    width: f32,
    selected: bool,
    offline: Option<&str>,
) -> bool {
    let palette = wiz_ui::palette(ui.ctx());
    let (_, rect) = ui.allocate_space(vec2(width, 65.0));
    let response = ui.interact(rect, ui.make_persistent_id(&drive.path), Sense::click());
    let (icon, kind) = match drive.kind {
        DriveKind::Local => (Icon::Drive, "Local drive"),
        DriveKind::Network => (Icon::Network, "Network drive"),
    };
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            ui.is_enabled(),
            selected,
            format!("{} · {kind}", drive.label),
        )
    });
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    if ui.is_rect_visible(rect) {
        let highlighted = response.hovered() || response.has_focus();
        let border = if highlighted || selected {
            palette.accent
        } else {
            palette.line
        };
        let fill = if selected {
            palette.active
        } else {
            palette.surface
        };
        ui.painter().rect(
            rect,
            9,
            fill,
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
        glyph(
            ui,
            Rect::from_min_size(rect.min + vec2(10.0, 20.0), Vec2::splat(24.0)),
            icon,
            palette.accent,
        );
        let detail = if offline.is_some() {
            RichText::new("Offline").small().color(AMBER)
        } else {
            RichText::new(kind).small().color(palette.muted)
        };
        paint_labels(
            ui,
            Rect::from_min_max(rect.min + vec2(43.0, 10.0), rect.max - vec2(23.0, 8.0)),
            RichText::new(&drive.label).strong(),
            detail,
        );
        if selected {
            let origin = rect.right_top() + vec2(-19.0, 12.0);
            ui.painter().add(Shape::line(
                vec![origin, origin + vec2(3.0, 4.0), origin + vec2(9.0, -3.0)],
                Stroke::new(1.7_f32, palette.accent),
            ));
        }
    }
    let tooltip = if let Some(error) = offline {
        format!("{}\n{error}", drive.path.display())
    } else {
        drive
            .network_path
            .as_ref()
            .unwrap_or(&drive.path)
            .display()
            .to_string()
    };
    response
        .on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

#[cfg(windows)]
fn windows_search_controls(
    ui: &mut Ui,
    root: &std::path::Path,
    status: &std::collections::HashMap<PathBuf, Result<bool, String>>,
    pending: &mut Option<PathBuf>,
    workers: &super::Workers,
) {
    let palette = wiz_ui::palette(ui.ctx());
    let current = status.get(root);
    let include = matches!(current, Some(Ok(false)));
    if matches!(current, Some(Ok(true))) {
        ui.label(
            RichText::new("Included in Windows Search")
                .color(Color32::from_rgb(111, 226, 189))
                .small(),
        );
    } else {
        let label = if include {
            "Include in Windows Search"
        } else {
            "Check Windows Search"
        };
        if ui
            .add_enabled(pending.is_none(), egui::Button::new(label).small())
            .clicked()
        {
            *pending = Some(root.to_path_buf());
            workers.windows_search(root.to_path_buf(), include);
        }
        if pending.as_deref() == Some(root) {
            ui.label(
                RichText::new("Waiting for Windows Search…")
                    .color(palette.muted)
                    .small(),
            );
        }
    }
    if let Some(Err(error)) = current {
        ui.label(RichText::new(error).color(AMBER).small());
    }
}

pub(super) fn result_row(ui: &mut Ui, hit: &SearchHit, selected: bool, index: usize) -> Response {
    let palette = wiz_ui::palette(ui.ctx());
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 52.0));
    let row = ui.interact(rect, ui.make_persistent_id(index), Sense::click());
    let path = hit.path.to_string_lossy();
    let name = hit
        .path
        .file_name()
        .map_or_else(|| path.clone(), |name| name.to_string_lossy());
    let location = hit
        .path
        .parent()
        .map_or_else(|| path.clone(), |parent| parent.to_string_lossy());
    let (icon, tone) = match hit.kind {
        EntryKind::Directory => (Icon::Folder, palette.accent),
        _ => (Icon::File, palette.muted),
    };
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            palette.active
        } else if row.hovered() {
            palette.surface
        } else {
            palette.panel
        };
        let border = if selected {
            palette.accent.gamma_multiply(0.5)
        } else {
            palette.line
        };
        ui.painter().rect(
            rect,
            8,
            fill,
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
        glyph(
            ui,
            Rect::from_min_size(rect.min + vec2(10.0, 16.0), Vec2::splat(20.0)),
            icon,
            tone,
        );
        paint_labels(
            ui,
            Rect::from_min_max(rect.min + vec2(41.0, 7.0), rect.max - vec2(10.0, 5.0)),
            RichText::new(name.as_ref()).strong(),
            RichText::new(location.as_ref())
                .small()
                .color(palette.muted),
        );
    }
    row.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, path.as_ref()));
    row.on_hover_text(path.as_ref())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_labels(ui: &Ui, rect: Rect, title: RichText, detail: RichText) {
    let painter = ui.painter().with_clip_rect(rect);
    let layout = |text| {
        egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            rect.width(),
            egui::TextStyle::Body,
        )
    };
    let title = layout(title);
    let detail_position = rect.min + vec2(0.0, title.rect.height() + 3.0);
    let color = ui.visuals().text_color();
    painter.galley(rect.min, title, color);
    painter.galley(detail_position, layout(detail), color);
}

fn card() -> Frame {
    let palette = wiz_ui::theme::current(Product::SearchWiz);
    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0_f32, palette.line))
        .corner_radius(10)
}

fn primary(text: &str) -> egui::Button<'_> {
    let palette = wiz_ui::theme::current(Product::SearchWiz);
    egui::Button::new(RichText::new(text).strong().color(palette.ink)).fill(palette.accent)
}

fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut formatted = String::new();
    for (index, digit) in digits.bytes().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(char::from(digit));
    }
    formatted
}

/// Settings pages, in sidebar order. Keywords let the sidebar search find
/// settings by the words people use for them.
const SETTINGS_PAGES: [wiz_ui::settings::SettingsPage<'static>; 6] = [
    wiz_ui::settings::SettingsPage {
        id: "sources",
        title: "Search sources",
        keywords: &[
            "drives",
            "folders",
            "shares",
            "network",
            "windows search",
            "add",
            "remove",
        ],
    },
    wiz_ui::settings::SettingsPage {
        id: "ignore",
        title: "Ignore list",
        keywords: &[
            "exclude",
            "skip",
            "hide",
            "pattern",
            "regex",
            "system folders",
            "caches",
            "node_modules",
        ],
    },
    wiz_ui::settings::SettingsPage {
        id: "storage",
        title: "Index storage",
        keywords: &["location", "move", "compact", "folder", "disk", "database"],
    },
    wiz_ui::settings::SettingsPage {
        id: "launch",
        title: if cfg!(windows) {
            "Launch and startup"
        } else {
            "Startup"
        },
        keywords: if cfg!(windows) {
            &[
                "launch shortcut",
                "global shortcut",
                "hotkey",
                "keys",
                "quick search",
                "sign in",
                "login",
                "startup",
                "notification",
            ]
        } else {
            &["sign in", "login", "startup", "background"]
        },
    },
    wiz_ui::settings::SettingsPage {
        id: "advanced",
        title: "Advanced",
        keywords: &[
            "search results",
            "maximum results",
            "matches",
            "limit",
            "quick search",
        ],
    },
    wiz_ui::settings::SettingsPage {
        id: "appearance",
        title: "Appearance",
        keywords: &["theme", "palette", "colors", "colours", "shellwiz"],
    },
];

fn glyph(ui: &Ui, rect: Rect, icon: Icon, color: Color32) {
    wiz_ui::icons::paint(ui.painter(), rect, icon, color, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Pos2, pos2};

    #[test]
    fn drive_cards_wrap_without_overlapping_and_select_from_their_full_rectangles() {
        let drives: Vec<_> = (0..8)
            .map(|index| DriveRoot {
                path: std::env::temp_dir().join(format!("test-drive-{index}")),
                label: format!("Long drive label that is truncated within the card {index}"),
                kind: if index % 2 == 0 {
                    DriveKind::Local
                } else {
                    DriveKind::Network
                },
                network_path: None,
            })
            .collect();
        let options = SourceOptions {
            drives: Some(&drives),
            suggested: &[],
            unavailable: &[],
            picker_open: false,
            show_drive_paths: false,
        };
        for (window_width, columns, theme) in [(480.0, 2, None), (900.0, 5, Some(Product::CopyWiz))]
        {
            let context = egui::Context::default();
            wiz_ui::configure_product_local(&context, Product::SearchWiz);
            wiz_ui::theme::apply(&context, Product::SearchWiz, theme);
            let palette = wiz_ui::palette(&context);
            let mut sources = SourceSelection::default();
            let draw = |sources: &mut SourceSelection, events| {
                context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            vec2(window_width, 540.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show_inside(ui, |ui| {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                drive_controls(ui, sources, &options);
                            });
                        });
                    },
                )
            };
            draw(&mut sources, Vec::new());
            let output = draw(&mut sources, Vec::new());
            let cards: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Rect(shape)
                        if shape.fill == palette.surface && shape.rect.height() == 65.0 =>
                    {
                        Some(shape.rect)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(cards.len(), drives.len());
            for (index, card) in cards.iter().enumerate() {
                let column = index % columns;
                let row_start = index - column;
                assert_eq!(card.top(), cards[row_start].top());
                assert_eq!(card.left(), cards[column].left());
                assert!(card.right() <= window_width);
                for previous in &cards[..index] {
                    assert!(
                        !card.intersects(*previous),
                        "{card:?} intersects {previous:?}"
                    );
                }
            }
            for index in [0, 1, columns] {
                let card = cards[index];
                let pos = pos2(card.right() - 8.0, card.center().y);
                for pressed in [true, false] {
                    draw(
                        &mut sources,
                        vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: Modifiers::NONE,
                            },
                        ],
                    );
                }
                assert_eq!(sources.roots.last(), Some(&drives[index].path));
            }
            assert_eq!(sources.roots.len(), 3);
            let selected_cards = draw(&mut sources, Vec::new())
                .shapes
                .into_iter()
                .filter(|shape| matches!(&shape.shape, Shape::Rect(rect) if rect.fill == palette.active && rect.rect.height() == 65.0))
                .count();
            assert_eq!(selected_cards, sources.roots.len());
        }
    }

    #[test]
    fn result_row_labels_do_not_change_interaction_spacing() {
        let context = egui::Context::default();
        let mut rows = Vec::new();
        let _ = context.run_ui(egui::RawInput::default(), |ui| {
            for index in 0..3 {
                let hit = SearchHit {
                    path: PathBuf::from("a long directory name".repeat(4))
                        .join(format!("file-{index}.txt")),
                    kind: EntryKind::File,
                };
                rows.push(result_row(ui, &hit, false, index).rect);
            }
        });
        for pair in rows.windows(2) {
            assert!(pair[0].bottom() < pair[1].top());
        }
    }
}
