use std::path::PathBuf;
use std::ptr::null;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Frame, Key, Margin, Modifiers, RichText, ViewportCommand, ViewportId};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, FindWindowW, GetCursorPos, GetForegroundWindow, GetWindowRect,
    GetWindowThreadProcessId, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
    SetWindowPos,
};
use windows_sys::core::w;
use wiz_ui::{Button, CONTROL_HEIGHT, icons::Icon};

use super::{SearchWiz, view, worker::SearchResult};

const TITLE: &str = "SearchWiz Quick Search";
const WIDTH: f32 = 530.0;
const BAR_HEIGHT: f32 = CONTROL_HEIGHT + 22.0;
const MAX_HEIGHT: f32 = 332.0;
/// Keep asking Windows for the foreground this long after opening.
const ACTIVATION_WINDOW: Duration = Duration::from_secs(3);
const ACTIVATION_RETRY: Duration = Duration::from_millis(120);
/// Focus that Windows takes back right after activation is not a dismissal.
const SETTLE_TIME: Duration = Duration::from_millis(600);

#[derive(Default)]
pub(super) struct QuickSearch {
    session: Option<Arc<Mutex<Session>>>,
}

enum Action {
    Query(String),
    Open(PathBuf),
    Dismiss,
    Settings,
}

struct Session {
    first_draw: Option<Instant>,
    work_area: Option<RECT>,
    styled: bool,
    last_activation: Option<Instant>,
    focused_at: Option<Instant>,
    request_focus: bool,
    had_focus: bool,
    closing: bool,
    query: String,
    results: Option<Arc<SearchResult>>,
    selected: usize,
    scroll_to_selected: bool,
    searching: bool,
    has_index_scope: bool,
    indexing: bool,
    opening: bool,
    error: Option<String>,
    actions: Vec<Action>,
}

fn viewport_id() -> ViewportId {
    ViewportId::from_hash_of("searchwiz_quick_search")
}

impl QuickSearch {
    pub(super) fn is_open(&self) -> bool {
        self.session.is_some()
    }

    /// Returns false when it was open already.
    pub(super) fn open(&mut self, query: &str, from_tray: bool) -> bool {
        if let Some(session) = &self.session {
            let mut session = session.lock().unwrap_or_else(|error| error.into_inner());
            if !session.closing {
                session.first_draw = None;
                session.last_activation = None;
                session.request_focus = true;
                return false;
            }
        }
        self.session = Some(Arc::new(Mutex::new(Session {
            first_draw: None,
            work_area: monitor_work_area(from_tray),
            styled: false,
            last_activation: None,
            focused_at: None,
            request_focus: true,
            had_focus: false,
            closing: false,
            query: query.into(),
            results: None,
            selected: 0,
            scroll_to_selected: false,
            searching: false,
            has_index_scope: false,
            indexing: false,
            opening: false,
            error: None,
            actions: Vec::new(),
        })));
        true
    }

    pub(super) fn dismiss(&mut self, context: &egui::Context) {
        if let Some(session) = self.session.take() {
            session
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .closing = true;
            context.send_viewport_cmd_to(viewport_id(), ViewportCommand::Close);
        }
    }
}

impl SearchWiz {
    pub(super) fn dismiss_quick_search(&mut self, context: &egui::Context) {
        let filtered = self.quick_search.is_open() && self.result_kind.is_some();
        self.quick_search.dismiss(context);
        if filtered {
            // The window's filter applies again.
            self.schedule_search(Duration::ZERO);
        }
    }

    pub(super) fn show_quick_search(&mut self, context: &egui::Context) {
        let Some(session) = self.quick_search.session.clone() else {
            return;
        };
        let actions = std::mem::take(
            &mut session
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .actions,
        );
        for action in actions {
            match action {
                Action::Query(query) => {
                    if self.query != query {
                        self.query = query;
                        self.error = None;
                        self.schedule_search(Duration::from_millis(65));
                        context.request_repaint_after(Duration::from_millis(65));
                    }
                }
                Action::Open(path) => {
                    self.open_path(path, false);
                    self.dismiss_quick_search(context);
                    return;
                }
                Action::Dismiss => {
                    self.dismiss_quick_search(context);
                    return;
                }
                Action::Settings => {
                    self.reveal_desktop(context, String::new());
                    self.open_preferences();
                    return;
                }
            }
        }
        let height = {
            let mut session = session.lock().unwrap_or_else(|error| error.into_inner());
            session.searching = self.search.is_some() || self.due.is_some();
            session.has_index_scope = self.has_index_scope();
            session.indexing = self.progress.is_some() || self.awaiting_update.is_some();
            session.opening = self.file_action_pending;
            session.error = self
                .search_error
                .as_ref()
                .or(self.index_error.as_ref())
                .or(self.error.as_ref())
                .cloned();
            session.show_results(self.results.as_ref());
            session.height()
        };
        let builder = egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([WIDTH, height])
            .with_clamp_size_to_monitor_size(true)
            .with_resizable(false)
            .with_decorations(false)
            .with_taskbar(false)
            .with_always_on_top();
        let builder = wiz_ui::start::fit(builder);
        context.show_viewport_deferred(viewport_id(), builder, move |ui, _| {
            session
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .show(ui);
        });
        context.request_repaint_of(viewport_id());
    }
}

impl Session {
    fn height(&self) -> f32 {
        if self.query.trim().is_empty() && self.error.is_none() {
            return BAR_HEIGHT;
        }
        let count = self
            .results
            .as_ref()
            .map_or(0, |results| results.hits.len());
        (BAR_HEIGHT + 55.0 * count.clamp(1, 5) as f32 + 3.0).min(MAX_HEIGHT)
    }

    fn show_results(&mut self, next: Option<&Arc<SearchResult>>) {
        if let (Some(previous), Some(next)) = (&self.results, next)
            && Arc::ptr_eq(previous, next)
        {
            return;
        }
        let previous_hit = self
            .results
            .as_ref()
            .and_then(|r| r.hits.get(self.selected));
        self.selected = next
            .zip(previous_hit)
            .and_then(|(next, hit)| next.hits.iter().position(|item| item.path == hit.path))
            .unwrap_or(0);
        self.results = next.cloned();
        self.scroll_to_selected = true;
    }

    fn send(&mut self, context: &egui::Context, action: Action) {
        self.closing = !matches!(action, Action::Query(_));
        self.actions.push(action);
        context.request_repaint_of(ViewportId::ROOT);
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        let palette = wiz_ui::palette(ui.ctx());
        if self.closing {
            ui.memory_mut(|memory| {
                if let Some(focused) = memory.focused() {
                    memory.surrender_focus(focused);
                }
            });
            return;
        }
        let context = ui.ctx().clone();
        let (told, should_close) =
            ui.input(|input| (input.focused, input.viewport().close_requested()));
        // The first focus message can get lost while the window is new, so ask Windows too.
        let window = launcher_window();
        let focused = told || window.is_some_and(|hwnd| hwnd == unsafe { GetForegroundWindow() });
        if ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.send(&context, Action::Settings);
            return;
        }
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        let now = Instant::now();
        if focused {
            self.focused_at.get_or_insert(now);
        }
        // Losing focus after the launcher settled means the user moved on.
        // Windows can briefly hand focus back to the previous window right
        // after activation; that case reactivates instead of closing.
        let settled = self
            .focused_at
            .is_some_and(|since| now.duration_since(since) >= SETTLE_TIME);
        let moved_on = !focused && self.had_focus && !self.request_focus && settled;
        if should_close || escape || moved_on {
            ui.memory_mut(|memory| {
                if let Some(focused) = memory.focused() {
                    memory.surrender_focus(focused);
                }
            });
            self.send(&context, Action::Dismiss);
            return;
        }
        if !focused && self.had_focus && !settled {
            self.had_focus = false;
            self.focused_at = None;
            self.request_focus = true;
        }
        let opened = *self.first_draw.get_or_insert(now);
        if let Some(hwnd) = window {
            if !self.styled {
                round_corners(hwnd, wiz_ui::palette(&context).line);
                self.styled = true;
            }
            if let Some(work_area) = self.work_area.take() {
                position_window(hwnd, work_area, context.pixels_per_point());
            }
            // A shortcut can arrive while another app owns the foreground.
            // When the focus command below is not enough, retry for a few
            // seconds, and never close the launcher only because Windows
            // kept it in the background.
            let last = self.last_activation.unwrap_or(opened);
            let due = now.duration_since(last) >= ACTIVATION_RETRY;
            if !focused && due && now.duration_since(opened) < ACTIVATION_WINDOW {
                self.last_activation = Some(now);
                activate(hwnd);
            }
        }
        if !focused {
            context.send_viewport_cmd(ViewportCommand::Focus);
        }
        if !told {
            context.request_repaint_after(ACTIVATION_RETRY);
        }
        self.had_focus |= focused;
        let arrows = ui.input_mut(|input| {
            (
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                input.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(palette.bg)
                    .stroke(egui::Stroke::new(1.0_f32, palette.line))
                    .inner_margin(Margin::same(10)),
            )
            .show_inside(ui, |ui| {
                self.search_bar(ui);
                if self.closing {
                    return;
                }
                if let Some(error) = &self.error {
                    ui.colored_label(egui::Color32::from_rgb(246, 180, 95), error);
                } else if !self.query.trim().is_empty() {
                    self.results(ui, arrows);
                }
            });
    }

    fn search_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut edit = wiz_ui::text_edit(ui, &mut self.query)
                .id(egui::Id::new("searchwiz_quick_query"))
                .hint_text("Search for a file or folder")
                .desired_width((ui.available_width() - CONTROL_HEIGHT - 9.0).max(0.0))
                .show(ui);
            edit.response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::TextEdit,
                    true,
                    "Search for a file or folder",
                )
            });
            if edit.response.changed() {
                self.request_focus = false;
            }
            if self.request_focus {
                edit.response.request_focus();
                edit.state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(self.query.chars().count()),
                    )));
                edit.state.store(ui.ctx(), edit.response.id);
                // Keep the text selected until the window itself has focus
                // or the first letter arrives.
                self.request_focus = !self.had_focus;
            }
            if edit.response.changed() {
                self.error = None;
                self.results = None;
                self.searching = true;
                self.send(ui.ctx(), Action::Query(self.query.clone()));
            }
            if ui
                .add(Button::icon(Icon::Settings, "SearchWiz settings"))
                .clicked()
            {
                self.send(ui.ctx(), Action::Settings);
            }
        });
    }

    fn results(&mut self, ui: &mut egui::Ui, (up, down, enter): (bool, bool, bool)) {
        let palette = wiz_ui::palette(ui.ctx());
        if !self.has_index_scope {
            ui.label(RichText::new("Choose search sources in SearchWiz").color(palette.muted));
            return;
        }
        let Some(results) = &self.results else {
            if self.searching {
                ui.spinner();
            }
            return;
        };
        if results.hits.is_empty() {
            let text = if self.indexing {
                "No matches in the indexed entries yet"
            } else {
                "No matches"
            };
            ui.label(RichText::new(text).color(palette.muted));
            return;
        }
        if up || down {
            self.selected = if up {
                self.selected.saturating_sub(1)
            } else {
                (self.selected + 1).min(results.hits.len() - 1)
            };
            self.scroll_to_selected = true;
        }
        let mut open = (enter && !self.opening).then_some(self.selected);
        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for (index, hit) in results.hits.iter().enumerate() {
                    let row = view::result_row(ui, hit, self.selected == index, index);
                    if self.scroll_to_selected && self.selected == index {
                        row.scroll_to_me(Some(egui::Align::Center));
                    }
                    if row.clicked() {
                        self.selected = index;
                    }
                    if row.double_clicked() && !self.opening {
                        open = Some(index);
                    }
                }
                self.scroll_to_selected = false;
            });
        if let Some(hit) = open.and_then(|index| results.hits.get(index)) {
            self.send(ui.ctx(), Action::Open(hit.path.clone()));
        }
    }
}

fn monitor_work_area(from_tray: bool) -> Option<RECT> {
    unsafe {
        let foreground = GetForegroundWindow();
        let monitor = if from_tray || foreground.is_null() {
            let mut cursor = POINT::default();
            (GetCursorPos(&mut cursor) != 0)
                .then(|| MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST))?
        } else {
            MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST)
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        (GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcWork)
    }
}

fn launcher_window() -> Option<HWND> {
    unsafe {
        let hwnd = FindWindowW(null(), w!("SearchWiz Quick Search"));
        let mut process = 0;
        (!hwnd.is_null()
            && GetWindowThreadProcessId(hwnd, &mut process) != 0
            && process == std::process::id())
        .then_some(hwnd)
    }
}

/// Windows 11 rounds the launcher like other flyouts and draws its border in
/// the Wiz line color. Earlier versions ignore both attributes.
fn round_corners(hwnd: HWND, line: egui::Color32) {
    let corner = DWMWCP_ROUND;
    let border = u32::from(line.r()) | u32::from(line.g()) << 8 | u32::from(line.b()) << 16;
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const corner).cast(),
            size_of_val(&corner) as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            (&raw const border).cast(),
            size_of_val(&border) as u32,
        );
    }
}

/// Bring the launcher to the foreground and give it keyboard focus. Windows
/// lets only the process that received the last input take the foreground;
/// sharing the foreground thread's input state for the call satisfies that
/// rule when the shortcut's key release went to the previous window.
fn activate(hwnd: HWND) {
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground == hwnd {
            return;
        }
        let current = GetCurrentThreadId();
        let owner = if foreground.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, std::ptr::null_mut())
        };
        let attached = owner != 0 && owner != current && AttachThreadInput(current, owner, 1) != 0;
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        if attached {
            AttachThreadInput(current, owner, 0);
        }
    }
}

fn position_window(hwnd: HWND, work: RECT, pixels_per_point: f32) {
    unsafe {
        let mut bounds = RECT::default();
        if GetWindowRect(hwnd, &mut bounds) == 0 {
            return;
        }
        let width = bounds.right - bounds.left;
        let height = (MAX_HEIGHT * pixels_per_point).round() as i32;
        let x = work.left + (work.right - work.left - width).max(0) / 2;
        let y = work.top + (work.bottom - work.top - height).max(0) / 3;
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            x,
            y,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
        );
    }
}
