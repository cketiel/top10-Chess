//! Ventana del widget: sin bordes, fuera de la barra de tareas y siempre por debajo de las demás.

use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::model::Snapshot;
use crate::render::{self, Hit, Renderer, View};
use crate::{autostart, sources, store};

const WM_FETCH_DONE: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_ID: usize = 1;
const REATTACH_TIMER_ID: usize = 2;
/// Cada cuánto se comprueba si toca descargar (también cubre la vuelta de la suspensión).
const TIMER_MS: u32 = 15 * 60 * 1000;
const REFRESH_EVERY: u64 = 12 * 60 * 60;
const RETRY_AFTER_ERROR: u64 = 30 * 60;
/// Tiempo mínimo entre dos actualizaciones manuales, para no cargar a 2700chess.
const MANUAL_COOLDOWN: u64 = 30;

const MENU_REFRESH: usize = 1;
const MENU_AUTOSTART: usize = 2;
const MENU_EXIT: usize = 3;

struct FetchDone {
    result: std::result::Result<Snapshot, String>,
    build_id: Option<String>,
    photos_seeded: bool,
}

struct App {
    hwnd: HWND,
    state: store::State,
    renderer: Renderer,
    dpi: u32,
    fetching: bool,
    error: Option<String>,
    last_manual: u64,
    /// Elemento pulsable bajo el ratón (para el resaltado y el tooltip).
    hover: Option<Hit>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Hora GMT (HH:MM) de un instante Unix, en la misma zona que la hora de 2700chess.
fn gmt_time(unix: u64) -> String {
    format!("{:02}:{:02}", unix / 3600 % 24, unix / 60 % 60)
}

fn scale(dip: f32, dpi: u32) -> i32 {
    (dip * dpi as f32 / 96.0).round() as i32
}

fn lparam_point(lparam: LPARAM) -> POINT {
    POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 }
}

impl App {
    fn to_dip(&self, x: i32, y: i32) -> (f32, f32) {
        let k = 96.0 / self.dpi as f32;
        (x as f32 * k, y as f32 * k)
    }

    fn hit_at_screen(&self, mut pt: POINT) -> Hit {
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut pt);
        }
        let (x, y) = self.to_dip(pt.x, pt.y);
        self.hit(x, y)
    }

    /// Qué hay en (x, y): el logo de la FIDE se mueve con el ancho del título; el resto es fijo.
    fn hit(&self, x: f32, y: f32) -> Hit {
        if self.renderer.on_fide(x, y) { Hit::Fide } else { render::hit_test(x, y) }
    }

    /// Abre una dirección en el navegador predeterminado.
    fn open_url(&mut self, url: &str) {
        self.hover = None;
        self.invalidate();
        unsafe {
            ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL);
        }
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn start_fetch(&mut self) {
        if self.fetching {
            return;
        }
        self.fetching = true;
        self.invalidate();
        let mut build_id = self.state.build_id.clone();
        let mut photos_seeded = self.state.photos_seeded;
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let result = sources::fetch(&mut build_id).map(|(snapshot, getter)| {
                store::download_flags(&snapshot);
                if let Some(get) = getter {
                    // Solo se piden las fotos que no están en la caché: normalmente ninguna.
                    store::cache_photos(store::snapshot_avatars(&snapshot), get);
                    // La primera vez, además, las del Top 100 de Standard.
                    if !photos_seeded {
                        if let Ok(top) = sources::top100_avatars(get) {
                            store::cache_photos(top.iter().map(|(id, a)| (*id, a.as_str())), get);
                            photos_seeded = true;
                        }
                    }
                }
                snapshot
            });
            let done = Box::into_raw(Box::new(FetchDone { result, build_id, photos_seeded }));
            unsafe {
                if PostMessageW(Some(HWND(hwnd as _)), WM_FETCH_DONE, WPARAM(0), LPARAM(done as isize)).is_err() {
                    drop(Box::from_raw(done));
                }
            }
        });
    }

    fn manual_refresh(&mut self) {
        let now = store::now();
        if now.saturating_sub(self.last_manual) >= MANUAL_COOLDOWN {
            self.last_manual = now;
            self.start_fetch();
        }
    }

    fn fetch_done(&mut self, done: FetchDone) {
        self.fetching = false;
        self.state.build_id = done.build_id;
        self.state.photos_seeded = done.photos_seeded;
        match done.result {
            Ok(snapshot) => {
                self.state.snapshot = Some(snapshot);
                self.state.last_check = store::now();
                self.state.next_fetch = self.state.last_check + REFRESH_EVERY;
                self.error = None;
                self.renderer.forget_missing_images();
            }
            Err(e) => {
                self.state.next_fetch = store::now() + RETRY_AFTER_ERROR;
                self.error = Some(e);
            }
        }
        store::save(&self.state);
        self.invalidate();
    }

    fn paint(&mut self) {
        let category = self.state.category;
        let mut title = format!("Ranking {}", category.label());
        if self.fetching {
            title.push_str("  ·  updating…");
        }
        let (subtitle, alert) = match (&self.state.snapshot, &self.error) {
            (Some(s), None) if self.state.last_check > 0 => {
                (format!("{} · checked {}", s.updated, gmt_time(self.state.last_check)), false)
            }
            (Some(s), None) => (s.updated.clone(), false),
            (Some(s), Some(_)) => (format!("Offline · {}", s.updated), true),
            (None, Some(e)) => (format!("Error: {e}"), true),
            (None, None) => ("Loading…".to_string(), false),
        };
        let players = self.state.snapshot.as_ref().map_or(&[][..], |s| &s.lists[category.index()][..]);
        let refresh_tip = if self.fetching {
            "Updating…"
        } else if store::now().saturating_sub(self.last_manual) < MANUAL_COOLDOWN {
            "Just refreshed"
        } else {
            "Refresh now"
        };
        let view = View { title, subtitle, alert, busy: self.fetching, category, players, hover: self.hover, refresh_tip };
        self.renderer.draw(self.hwnd, &view);
        unsafe {
            let _ = ValidateRect(Some(self.hwnd), None);
        }
    }

    fn save_position(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut rc);
        }
        self.state.x = Some(rc.left);
        self.state.y = Some(rc.top);
        store::save(&self.state);
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_PAINT => self.paint(),
            WM_SIZE => {
                let (w, h) = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
                self.renderer.resize(w, h);
            }
            WM_NCHITTEST => {
                // Los botones son «cliente»; el resto arrastra la ventana.
                let hit = match self.hit_at_screen(lparam_point(lparam)) {
                    Hit::Body => HTCAPTION,
                    _ => HTCLIENT,
                };
                return Some(LRESULT(hit as isize));
            }
            WM_SETCURSOR => {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                }
                // Mano sobre los botones; flecha de mover en el resto, que arrastra el widget.
                let shape = match self.hit_at_screen(pt) {
                    Hit::Body => IDC_SIZEALL,
                    _ => IDC_HAND,
                };
                unsafe {
                    if let Ok(cursor) = LoadCursorW(None, shape) {
                        SetCursor(Some(cursor));
                    }
                }
                return Some(LRESULT(1));
            }
            WM_LBUTTONDOWN => {
                let pt = lparam_point(lparam);
                let (x, y) = self.to_dip(pt.x, pt.y);
                match self.hit(x, y) {
                    Hit::Refresh => self.manual_refresh(),
                    // DestroyWindow reentra en wndproc: se cierra con un mensaje para no tener APP prestado.
                    Hit::Close => unsafe {
                        let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    },
                    Hit::Github => self.open_url(render::GITHUB_URL),
                    Hit::Fide => self.open_url(render::FIDE_URL),
                    Hit::Column(category) if category != self.state.category => {
                        self.state.category = category;
                        store::save(&self.state);
                        self.invalidate();
                    }
                    _ => {}
                }
            }
            WM_MOUSEMOVE => {
                let pt = lparam_point(lparam);
                let (x, y) = self.to_dip(pt.x, pt.y);
                let hover = match self.hit(x, y) {
                    h @ (Hit::Refresh | Hit::Close | Hit::Github | Hit::Fide) => Some(h),
                    _ => None,
                };
                if hover != self.hover {
                    self.hover = hover;
                    self.invalidate();
                }
                // Avisa con WM_MOUSELEAVE cuando el ratón salga de los elementos pulsables.
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut track);
                }
            }
            WM_MOUSELEAVE | WM_NCMOUSEMOVE if self.hover.is_some() => {
                self.hover = None;
                self.invalidate();
            }
            WM_EXITSIZEMOVE => self.save_position(),
            WM_DPICHANGED => {
                self.dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
                self.renderer.set_dpi(self.dpi as f32);
                let suggested = unsafe { &*(lparam.0 as *const RECT) };
                let (w, h) = (scale(render::WIDTH, self.dpi), scale(render::HEIGHT, self.dpi));
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        w,
                        h,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                // WM_SIZE llega mientras APP está prestado y se pierde: se redimensiona aquí.
                self.renderer.resize(w as u32, h as u32);
                self.invalidate();
            }
            WM_TIMER if wparam.0 == REATTACH_TIMER_ID => unsafe {
                let _ = KillTimer(Some(self.hwnd), REATTACH_TIMER_ID);
                send_to_back(self.hwnd);
            },
            WM_TIMER if wparam.0 == TIMER_ID => {
                if store::now() >= self.state.next_fetch {
                    self.start_fetch();
                }
            }
            WM_FETCH_DONE => {
                let done = unsafe { Box::from_raw(lparam.0 as *mut FetchDone) };
                self.fetch_done(*done);
            }
            WM_DESTROY => {
                self.save_position();
                unsafe { PostQuitMessage(0) };
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

/// El menú abre su propio bucle de mensajes: se muestra sin tener APP prestado.
fn show_menu(hwnd: HWND, lparam: LPARAM) {
    let mut pt = lparam_point(lparam);
    if lparam.0 == -1 {
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
    }
    let command = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let autostart_flag = if autostart::is_enabled() { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING, MENU_REFRESH, w!("Actualizar ahora"));
        let _ = AppendMenuW(menu, MF_STRING | autostart_flag, MENU_AUTOSTART, w!("Iniciar con Windows"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("Salir"));
        let _ = SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        command.0 as usize
    };
    match command {
        MENU_REFRESH => {
            with_app(|app| app.manual_refresh());
        }
        MENU_AUTOSTART => autostart::set(!autostart::is_enabled()),
        MENU_EXIT => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        _ => {}
    }
}

/// Win+D («Mostrar escritorio») minimiza las ventanas normales, pero no las que tienen como
/// propietario al escritorio: es lo que hacen Rainmeter y los antiguos gadgets.
fn attach_to_desktop(hwnd: HWND) {
    extern "system" fn find_icons_host(candidate: HWND, found: LPARAM) -> windows::core::BOOL {
        unsafe {
            if FindWindowExW(Some(candidate), None, w!("SHELLDLL_DefView"), PCWSTR::null()).is_ok() {
                *(found.0 as *mut HWND) = candidate;
                return false.into();
            }
        }
        true.into()
    }
    unsafe {
        let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) else { return };
        let mut owner = progman;
        // Antes de Windows 11 24H2 los iconos (SHELLDLL_DefView) pueden vivir en un WorkerW aparte.
        if FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), PCWSTR::null()).is_err() {
            let mut found = HWND::default();
            let _ = EnumWindows(Some(find_icons_host), LPARAM(&mut found as *mut HWND as isize));
            if !found.is_invalid() {
                owner = found;
            }
        }
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner.0 as isize);
    }
}

/// Ventana del widget, para el aviso de cambio de primer plano (que no recibe parámetros propios).
static WIDGET: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// En Windows 11 23H2, Win+D mueve los iconos del escritorio de `Progman` a un `WorkerW` y lo pone
/// delante, tapando el widget. Cada vez que cambia la ventana en primer plano se vuelve a enganchar
/// el widget a quien tenga los iconos y, si el escritorio pasó a primer plano, se coloca encima.
extern "system" fn on_foreground(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    foreground: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let widget = HWND(WIDGET.load(std::sync::atomic::Ordering::Relaxed) as _);
    if widget.is_invalid() {
        return;
    }
    attach_to_desktop(widget);
    let mut class = [0u16; 32];
    let len = unsafe { GetClassNameW(foreground, &mut class) } as usize;
    let class = String::from_utf16_lossy(&class[..len]);
    unsafe {
        if class == "WorkerW" || class == "Progman" {
            let _ = SetWindowPos(widget, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        } else {
            // Al volver a una aplicación, Windows devuelve los iconos a Progman un momento después:
            // se espera un poco para reengancharlo y mandarlo al fondo, detrás de las aplicaciones.
            SetTimer(Some(widget), REATTACH_TIMER_ID, 400, None);
        }
    }
}

fn send_to_back(hwnd: HWND) {
    attach_to_desktop(hwnd);
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

fn watch_desktop(hwnd: HWND) {
    use windows::Win32::UI::Accessibility::SetWinEventHook;
    WIDGET.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
    unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
    }
}

/// Mensaje que Explorer difunde al reiniciarse: hay que volver a enganchar el widget al escritorio.
fn taskbar_created() -> u32 {
    static MSG: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == taskbar_created() {
        attach_to_desktop(hwnd);
        return LRESULT(0);
    }
    match msg {
        // Sin forzar HWND_BOTTOM: al ser propiedad del escritorio, el sistema ya lo mantiene justo encima
        // de él (por debajo de las aplicaciones). Forzarlo al fondo lo escondía tras el escritorio con Win+D.
        WM_CONTEXTMENU => {
            show_menu(hwnd, lparam);
            return LRESULT(0);
        }
        _ => {}
    }
    if let Some(Some(result)) = with_app(|app| app.handle(msg, wparam, lparam)) {
        return result;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn initial_position(state: &store::State, width: i32) -> (i32, i32) {
    if let (Some(x), Some(y)) = (state.x, state.y) {
        let visible = unsafe { !MonitorFromPoint(POINT { x: x + 20, y: y + 10 }, MONITOR_DEFAULTTONULL).is_invalid() };
        if visible {
            return (x, y);
        }
    }
    let mut work = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut _), Default::default());
    }
    (work.right - width - 24, work.top + 24)
}

pub fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let instance = GetModuleHandleW(None)?;
        let class = w!("ChessTop10Widget");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let state = store::load();
        let (x, y) = initial_position(&state, scale(render::WIDTH, 96));
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            &HSTRING::from("Chess Top 10"),
            WS_POPUP,
            x,
            y,
            scale(render::WIDTH, 96),
            scale(render::HEIGHT, 96),
            None,
            None,
            Some(instance.into()),
            None,
        )?;

        // Tamaño real según los DPI del monitor donde quedó la ventana.
        let dpi = GetDpiForWindow(hwnd).max(96);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            scale(render::WIDTH, dpi),
            scale(render::HEIGHT, dpi),
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        attach_to_desktop(hwnd);
        watch_desktop(hwnd);
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );

        let renderer = Renderer::new(dpi as f32)?;
        let needs_fetch = state.snapshot.is_none() || store::now() >= state.next_fetch;
        APP.with(|cell| {
            *cell.borrow_mut() = Some(App {
                hwnd,
                state,
                renderer,
                dpi,
                fetching: false,
                error: None,
                last_manual: 0,
                hover: None,
            })
        });

        SetTimer(Some(hwnd), TIMER_ID, TIMER_MS, None);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        send_to_back(hwnd);
        if needs_fetch {
            with_app(|app| app.start_fetch());
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}
