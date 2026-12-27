#[path = "tray_shortcut.rs"]
mod shortcut;

use std::cell::Cell;
use std::io;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_HOTKEY_ALREADY_REGISTERED, GetLastError, HANDLE, HWND,
    LPARAM, LRESULT, POINT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION, NIN_SELECT,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

use super::{Launch, SearchWiz};
use shortcut::Shortcut;

const WINDOW_CLASS: *const u16 = w!("io.github.linkek.findwiz.resident");
const INSTANCE_NAME: *const u16 = w!(r"Local\io.github.linkek.findwiz.resident");
const COPY_SEARCH: usize = 0x4657_5152;
const MAX_QUERY_BYTES: usize = 128 * 1024;
const NIN_KEY_SELECT: u32 = NIN_SELECT + 1;
const TRAY_MESSAGE: u32 = WM_APP + 1;
const CHANGE_SHORTCUT: u32 = WM_APP + 2;
const STOP_RESIDENT: u32 = WM_APP + 3;
const RETRY_ICON: usize = 1;
const MENU_SEARCH: usize = 1;
const MENU_OPEN: usize = 2;
const MENU_QUIT: usize = 3;

/// Requests from the app to the notification thread, which owns the hotkey.
enum Change {
    Set(Shortcut),
    /// Release the hotkey while the user records a new one, so the keys
    /// reach the recorder instead of opening quick search.
    Suspend,
    Resume,
}

enum Event {
    QuickSearch { from_tray: bool },
    Open(String),
    Quit,
    Shortcut(Shortcut, Option<String>),
    Icon(bool),
}

pub(super) struct Resident {
    hwnd: usize,
    thread: Option<JoinHandle<()>>,
    _instance: Instance,
    events: Receiver<Event>,
    context: Arc<Mutex<Option<egui::Context>>>,
    changes: Sender<Change>,
    quitting: bool,
    hide_after_first_paint: bool,
    shortcut: Shortcut,
    shortcut_error: Option<String>,
    shortcut_pending: bool,
    recorder: wiz_ui::settings::ShortcutRecorder,
    icon_ready: bool,
}

/// Returns None after handing the launch request to the existing session resident.
pub(super) fn launch(launch: &Launch) -> io::Result<Option<Resident>> {
    let Some(instance) = Instance::claim(launch)? else {
        return Ok(None);
    };
    let path = searchwiz::service::state_dir()?.join("shortcut.json");
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let (event_tx, event_rx) = mpsc::channel();
    let (change_tx, change_rx) = mpsc::channel();
    let context = Arc::new(Mutex::new(None));
    let thread_context = Arc::clone(&context);
    let thread = thread::Builder::new()
        .name("searchwiz-tray".into())
        .spawn(move || {
            run_native(path, ready_tx, event_tx, change_rx, thread_context);
        })?;
    let hwnd = ready_rx
        .recv()
        .map_err(|_| io::Error::other("The SearchWiz notification icon could not start."))??;
    Ok(Some(Resident {
        hwnd,
        thread: Some(thread),
        _instance: instance,
        events: event_rx,
        context,
        changes: change_tx,
        quitting: false,
        hide_after_first_paint: matches!(launch, Launch::Background),
        shortcut: Shortcut::DEFAULT,
        shortcut_error: None,
        shortcut_pending: false,
        recorder: Default::default(),
        icon_ready: false,
    }))
}

impl Resident {
    pub(super) fn attach(&self, context: &egui::Context) {
        *self
            .context
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(context.clone());
        context.request_repaint();
    }

    fn change(&mut self, change: Change) -> bool {
        let sent = self.changes.send(change).is_ok()
            && unsafe { PostMessageW(self.hwnd as HWND, CHANGE_SHORTCUT, 0, 0) } != 0;
        if !sent {
            self.shortcut_error = Some("The notification icon is unavailable.".into());
        }
        sent
    }

    pub(super) fn is_recording(&self) -> bool {
        self.recorder.is_recording()
    }

    fn set_shortcut(&mut self, shortcut: Shortcut) {
        self.shortcut_pending = self.change(Change::Set(shortcut));
    }

    /// Stop an unfinished recording and restore the current shortcut.
    pub(super) fn finish_shortcut_edit(&mut self) {
        if self.recorder.is_recording() {
            self.recorder.cancel();
            self.change(Change::Resume);
        }
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
        unsafe {
            PostMessageW(self.hwnd as HWND, STOP_RESIDENT, 0, 0);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Instance(HANDLE);

impl Instance {
    fn claim(launch: &Launch) -> io::Result<Option<Self>> {
        let handle = unsafe { CreateMutexW(null(), 1, INSTANCE_NAME) };
        let error = unsafe { GetLastError() };
        if handle.is_null() {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        if error != ERROR_ALREADY_EXISTS {
            return Ok(Some(Self(handle)));
        }
        // A concurrent launcher may have created the mutex just before its
        // message window, or that process may be in the middle of quitting.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let wait = unsafe { WaitForSingleObject(handle, 40) };
            if matches!(wait, WAIT_OBJECT_0 | WAIT_ABANDONED) {
                return Ok(Some(Self(handle)));
            }
            if matches!(launch, Launch::Background) {
                break;
            }
            let hwnd = unsafe { FindWindowW(WINDOW_CLASS, null()) };
            if !hwnd.is_null()
                && let Launch::Desktop(query) = launch
                && forward(hwnd, query)
            {
                unsafe { CloseHandle(handle) };
                return Ok(None);
            }
            if Instant::now() >= deadline {
                unsafe { CloseHandle(handle) };
                return Err(io::Error::other("The running SearchWiz did not respond."));
            }
        }
        unsafe { CloseHandle(handle) };
        Ok(None)
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

fn forward(hwnd: HWND, query: &str) -> bool {
    let copy = COPYDATASTRUCT {
        dwData: COPY_SEARCH,
        cbData: query.len() as u32,
        lpData: query.as_ptr().cast_mut().cast(),
    };
    let mut result = 0;
    let mut process = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut process);
        if process != 0 {
            AllowSetForegroundWindow(process);
        }
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            0,
            &copy as *const COPYDATASTRUCT as LPARAM,
            SMTO_ABORTIFHUNG,
            500,
            &mut result,
        ) != 0
            && result != 0
    }
}

struct Native {
    hwnd: HWND,
    icon: NOTIFYICONDATAW,
    taskbar_created: u32,
    events: Sender<Event>,
    changes: Receiver<Change>,
    context: Arc<Mutex<Option<egui::Context>>>,
    path: PathBuf,
    registered: Cell<Option<i32>>,
    shortcut: Cell<Shortcut>,
    icon_present: Cell<bool>,
}

fn run_native(
    path: PathBuf,
    ready: mpsc::SyncSender<io::Result<usize>>,
    events: Sender<Event>,
    changes: Receiver<Change>,
    context: Arc<Mutex<Option<egui::Context>>>,
) {
    let module = unsafe { GetModuleHandleW(null()) };
    let hwnd = match create_window(module) {
        Ok(hwnd) => hwnd,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let (shortcut, error) = match Shortcut::load(&path) {
        Ok(shortcut) => (shortcut, None),
        Err(error) => (
            Shortcut::DEFAULT,
            Some(format!("Could not load the saved shortcut. {error}")),
        ),
    };
    let state = Native {
        hwnd,
        icon: icon(hwnd, module),
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        events,
        changes,
        context,
        path,
        registered: Cell::new(None),
        shortcut: Cell::new(shortcut),
        icon_present: Cell::new(false),
    };
    // The state remains at this address until the message window is destroyed.
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, &state as *const Native as isize) };
    let error = state
        .register(shortcut, false)
        .err()
        .map(|error| error.to_string())
        .or(error);
    state.send(Event::Shortcut(shortcut, error));
    state.add_icon();
    if ready.send(Ok(hwnd as usize)).is_ok() {
        let mut message = MSG::default();
        while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &state.icon);
        if let Some(id) = state.registered.get() {
            UnregisterHotKey(hwnd, id);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
        UnregisterClassW(WINDOW_CLASS, module);
    }
}

fn create_window(module: windows_sys::Win32::Foundation::HINSTANCE) -> io::Result<HWND> {
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_message),
        hInstance: module,
        lpszClassName: WINDOW_CLASS,
        ..Default::default()
    };
    unsafe {
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error());
        }
        // A regular hidden window receives the shell's TaskbarCreated broadcast.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            WINDOW_CLASS,
            WINDOW_CLASS,
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if hwnd.is_null() {
            let error = io::Error::last_os_error();
            UnregisterClassW(WINDOW_CLASS, module);
            return Err(error);
        }
        Ok(hwnd)
    }
}

fn icon(hwnd: HWND, module: windows_sys::Win32::Foundation::HINSTANCE) -> NOTIFYICONDATAW {
    let resource = std::ptr::without_provenance::<u16>(1);
    let mut handle = unsafe { LoadIconW(module, resource) };
    if handle.is_null() {
        handle = unsafe { LoadIconW(null_mut(), IDI_APPLICATION) };
    }
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: TRAY_MESSAGE,
        hIcon: handle,
        ..Default::default()
    };
    for (out, ch) in icon.szTip.iter_mut().zip("SearchWiz".encode_utf16()) {
        *out = ch;
    }
    icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    icon
}

impl Native {
    fn send(&self, event: Event) {
        if self.events.send(event).is_ok()
            && let Some(context) = self
                .context
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_ref()
        {
            context.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    fn add_icon(&self) {
        unsafe {
            let added = Shell_NotifyIconW(NIM_ADD, &self.icon) != 0;
            if added {
                Shell_NotifyIconW(NIM_SETVERSION, &self.icon);
                KillTimer(self.hwnd, RETRY_ICON);
            } else {
                SetTimer(self.hwnd, RETRY_ICON, 2000, None);
            }
            if self.icon_present.replace(added) != added {
                self.send(Event::Icon(added));
            }
        }
    }

    fn register(&self, shortcut: Shortcut, persist: bool) -> io::Result<()> {
        let old = self.registered.get();
        if old.is_some() && self.shortcut.get() == shortcut {
            return if persist {
                self.save_shortcut(shortcut)
            } else {
                Ok(())
            };
        }
        let id = if old == Some(1) { 2 } else { 1 };
        if unsafe {
            RegisterHotKey(
                self.hwnd,
                id,
                shortcut.modifiers | MOD_NOREPEAT,
                shortcut.key,
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_HOTKEY_ALREADY_REGISTERED as i32) {
                return Err(io::Error::other(format!(
                    "{shortcut} is already in use. Choose another shortcut."
                )));
            }
            return Err(io::Error::other(format!(
                "Could not register {shortcut}. {error}"
            )));
        }
        if persist && let Err(error) = self.save_shortcut(shortcut) {
            unsafe { UnregisterHotKey(self.hwnd, id) };
            return Err(error);
        }
        if let Some(old) = old {
            unsafe { UnregisterHotKey(self.hwnd, old) };
        }
        self.registered.set(Some(id));
        self.shortcut.set(shortcut);
        Ok(())
    }

    fn suspend(&self) {
        if let Some(id) = self.registered.take() {
            unsafe { UnregisterHotKey(self.hwnd, id) };
        }
    }

    fn save_shortcut(&self, shortcut: Shortcut) -> io::Result<()> {
        shortcut
            .save(&self.path)
            .map_err(|error| io::Error::other(format!("Could not save the shortcut. {error}")))
    }

    fn menu(&self) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, MENU_SEARCH, w!("Quick search"));
            AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open SearchWiz"));
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit SearchWiz"));
            let mut cursor = POINT::default();
            GetCursorPos(&mut cursor);
            SetForegroundWindow(self.hwnd);
            TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON,
                cursor.x,
                cursor.y,
                0,
                self.hwnd,
                null(),
            );
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
        }
    }
}

unsafe extern "system" fn window_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Native;
    if let Some(state) = unsafe { state.as_ref() } {
        match message {
            WM_HOTKEY if state.registered.get() == Some(wparam as i32) => {
                state.send(Event::QuickSearch { from_tray: false });
                return 0;
            }
            TRAY_MESSAGE => {
                match lparam as u16 as u32 {
                    NIN_SELECT | NIN_KEY_SELECT | WM_LBUTTONUP => {
                        state.send(Event::QuickSearch { from_tray: true });
                    }
                    WM_CONTEXTMENU | WM_RBUTTONUP => state.menu(),
                    _ => {}
                }
                return 0;
            }
            WM_COMMAND if lparam == 0 => {
                match wparam {
                    MENU_SEARCH => state.send(Event::QuickSearch { from_tray: true }),
                    MENU_OPEN => state.send(Event::Open(String::new())),
                    MENU_QUIT => state.send(Event::Quit),
                    _ => {}
                }
                return 0;
            }
            WM_COPYDATA => {
                // Windows owns the marshalled data until this message returns.
                let Some(copy) = (unsafe { (lparam as *const COPYDATASTRUCT).as_ref() }) else {
                    return 0;
                };
                if copy.dwData != COPY_SEARCH || copy.cbData as usize > MAX_QUERY_BYTES {
                    return 0;
                }
                let query = if copy.cbData == 0 {
                    ""
                } else {
                    if copy.lpData.is_null() {
                        return 0;
                    }
                    let bytes = unsafe {
                        std::slice::from_raw_parts(copy.lpData.cast::<u8>(), copy.cbData as usize)
                    };
                    let Ok(query) = std::str::from_utf8(bytes) else {
                        return 0;
                    };
                    query
                };
                state.send(Event::Open(query.to_owned()));
                return 1;
            }
            CHANGE_SHORTCUT => {
                while let Ok(change) = state.changes.try_recv() {
                    match change {
                        Change::Set(shortcut) => {
                            let error = state
                                .register(shortcut, true)
                                .err()
                                .map(|error| error.to_string());
                            if error.is_some() && state.registered.get().is_none() {
                                // A failed change during recording keeps the
                                // previous shortcut working.
                                let _ = state.register(state.shortcut.get(), false);
                            }
                            state.send(Event::Shortcut(state.shortcut.get(), error));
                        }
                        Change::Suspend => state.suspend(),
                        Change::Resume => {
                            let error = state
                                .register(state.shortcut.get(), false)
                                .err()
                                .map(|error| error.to_string());
                            state.send(Event::Shortcut(state.shortcut.get(), error));
                        }
                    }
                }
                return 0;
            }
            WM_TIMER if wparam == RETRY_ICON => {
                state.add_icon();
                return 0;
            }
            STOP_RESIDENT => {
                unsafe {
                    EndMenu();
                    PostQuitMessage(0);
                }
                return 0;
            }
            other if state.taskbar_created != 0 && other == state.taskbar_created => {
                state.add_icon();
                return 0;
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

impl SearchWiz {
    pub(super) fn resident_logic(&mut self, context: &egui::Context) {
        let Some(resident) = &mut self.tray else {
            return;
        };
        if resident.quitting {
            return;
        }
        let mut activation = None;
        while let Ok(event) = resident.events.try_recv() {
            match event {
                event @ (Event::QuickSearch { .. } | Event::Open(_)) => activation = Some(event),
                Event::Quit => {
                    resident.quitting = true;
                    self.quick_search.dismiss(context);
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                Event::Shortcut(shortcut, error) => {
                    resident.shortcut = shortcut;
                    if error.is_none() {
                        resident.finish_shortcut_edit();
                    }
                    resident.shortcut_error = error;
                    resident.shortcut_pending = false;
                }
                Event::Icon(ready) => resident.icon_ready = ready,
            }
        }
        let close_to_tray =
            context.input(|input| input.viewport().close_requested()) && resident.icon_ready;
        if close_to_tray {
            resident.finish_shortcut_edit();
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        // Eframe shows the root after its initial Glow frame regardless of its
        // builder's visibility. Viewport visibility commands apply after that.
        let first_paint = resident.hide_after_first_paint
            && context.input(|input| input.viewport().visible() != Some(false));
        if first_paint || close_to_tray {
            resident.hide_after_first_paint = false;
            context.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        match activation {
            Some(Event::QuickSearch { from_tray }) => {
                // Search again without the window's filter.
                if self.quick_search.open(&self.query, from_tray) && self.result_kind.is_some() {
                    self.schedule_search(Duration::ZERO);
                }
            }
            Some(Event::Open(query)) => self.reveal_desktop(context, query),
            _ => {}
        }
        self.show_quick_search(context);
    }

    pub(super) fn reveal_desktop(&mut self, context: &egui::Context, query: String) {
        let Some(resident) = &mut self.tray else {
            return;
        };
        resident.finish_shortcut_edit();
        resident.hide_after_first_paint = false;
        self.dismiss_quick_search(context);
        use egui::ViewportCommand as Command;
        context.send_viewport_cmd(Command::Visible(true));
        context.send_viewport_cmd(Command::Minimized(false));
        context.send_viewport_cmd(Command::Focus);
        if !query.is_empty() {
            self.close_preferences();
            self.query = query;
            self.schedule_search(Duration::ZERO);
            context.request_repaint();
        }
        self.focus_query = true;
    }

    /// The Launch shortcut card: click the field, press the keys, done.
    pub(super) fn launch_shortcut(&mut self, ui: &mut egui::Ui) {
        use wiz_ui::settings::{Recording, settings_card, shortcut_recorder};
        let warning = egui::Color32::from_rgb(246, 180, 95);
        settings_card(
            ui,
            "Launch shortcut",
            Some("Opens quick search from any app. Click the field, then press the new keys."),
            |ui| {
                let Some(resident) = &mut self.tray else {
                    if let Some(error) = &self.tray_error {
                        ui.colored_label(
                            warning,
                            format!("Could not start the notification icon. {error}"),
                        );
                    } else {
                        ui.label("The launch shortcut is unavailable for this profile.");
                    }
                    return;
                };
                ui.horizontal(|ui| {
                    let current = resident.shortcut.to_string();
                    let enabled = !resident.shortcut_pending;
                    match shortcut_recorder(ui, &mut resident.recorder, &current, enabled) {
                        Some(Recording::Started) => {
                            resident.shortcut_error = None;
                            if !resident.change(Change::Suspend) {
                                resident.recorder.cancel();
                            }
                        }
                        Some(Recording::Recorded(recorded)) => {
                            match Shortcut::from_recording(&recorded) {
                                Some(shortcut) => resident.set_shortcut(shortcut),
                                None => {
                                    resident.change(Change::Resume);
                                    resident.shortcut_error = Some(format!(
                                        "{} can't be a launch shortcut. Use Ctrl or Alt with a letter, number, function key, Space or a navigation key.",
                                        wiz_ui::settings::format_shortcut(&recorded)
                                    ));
                                }
                            }
                        }
                        Some(Recording::Cancelled) => {
                            resident.change(Change::Resume);
                        }
                        None => {}
                    }
                    if resident.shortcut_pending {
                        ui.spinner();
                    } else if resident.shortcut != Shortcut::DEFAULT
                        && !resident.recorder.is_recording()
                        && ui
                            .button(format!("Reset to {}", Shortcut::DEFAULT))
                            .clicked()
                    {
                        resident.set_shortcut(Shortcut::DEFAULT);
                    }
                });
                if resident.recorder.is_recording() {
                    ui.label(
                        egui::RichText::new("Press Escape to keep the current shortcut.")
                            .small()
                            .color(wiz_ui::palette(ui.ctx()).muted),
                    );
                }
                if let Some(error) = &resident.shortcut_error {
                    ui.colored_label(warning, error);
                }
            },
        );
    }
}
