mod native_tab_move {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum MoveStatus { Idle, Armed, Moving, Dock, Ended }

    #[cfg(windows)]
    mod win {
        use super::*;
        use std::cell::Cell;
        #[repr(C)]
        struct Point { x: i32, y: i32 }
        #[repr(C)]
        struct MonitorInfo { size: u32, monitor: [i32; 4], work: [i32; 4], flags: u32 }
        pub fn can_begin_torn_off(cursor: Pos2) -> bool {
            let monitor = unsafe { MonitorFromPoint(Point { x: cursor.x as i32, y: cursor.y as i32 }, 2) };
            let mut info = MonitorInfo { size: std::mem::size_of::<MonitorInfo>() as u32,
                monitor: [0; 4], work: [0; 4], flags: 0 };
            if monitor == 0 || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 { return true; }
            clear_of_top(cursor.y, info.monitor[1].max(info.work[1]) as f32)
        }

        #[derive(Clone, Copy)]
        struct MoveWatch {
            hook: isize,
            window: isize,
            dock: Rect,
            phase: MoveStatus,
            cancel_for_dock: bool,
            armed_at: Instant,
        }
        thread_local! { static WATCH: Cell<Option<MoveWatch>> = const { Cell::new(None) }; }

        #[repr(C)]
        struct CallWindowMessage { lparam: isize, wparam: usize, message: u32, window: isize }

        #[link(name="user32")]
        extern "system" {
            fn SetWindowsHookExW(id: i32, callback: Option<unsafe extern "system" fn(i32, usize, isize) -> isize>, instance: isize, thread: u32) -> isize;
            fn UnhookWindowsHookEx(hook: isize) -> i32;
            fn CallNextHookEx(hook: isize, code: i32, wp: usize, lp: isize) -> isize;
            fn MonitorFromPoint(point: Point, flags: u32) -> isize;
            fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
            fn GetForegroundWindow() -> isize;
            fn GetActiveWindow() -> isize;
            fn ReleaseCapture() -> i32;
            fn PostMessageW(window: isize, message: u32, wp: usize, lp: isize) -> i32;
        }
        #[link(name="kernel32")]
        extern "system" { fn GetCurrentThreadId() -> u32; }

        unsafe extern "system" fn observe(code: i32, wp: usize, lp: isize) -> isize {
            if code >= 0 && lp != 0 {
                let message = unsafe { &*(lp as *const CallWindowMessage) };
                let _ = WATCH.try_with(|cell| {
                    let Some(mut w) = cell.get() else { return; };
                    if message.window != w.window { return; }
                    match message.message {
                        0x0231 => { // WM_ENTERSIZEMOVE
                            w.phase = MoveStatus::Moving;
                            cell.set(Some(w));
                        }
                        0x0216 if w.phase == MoveStatus::Moving && !w.cancel_for_dock => { // WM_MOVING
                            if native_drag_cursor().is_some_and(|(p, held)| held && w.dock.contains(p)) {
                                w.cancel_for_dock = true;
                                cell.set(Some(w));
                                // Terminate only this window's system drag. Rejoin after WM_EXITSIZEMOVE.
                                unsafe {
                                    PostMessageW(w.window, 0x001F, 0, 0); // WM_CANCELMODE
                                    ReleaseCapture();
                                }
                            }
                        }
                        0x0232 => { // WM_EXITSIZEMOVE
                            w.phase = if w.cancel_for_dock || native_drag_cursor().is_some_and(|(p, held)| !held && w.dock.contains(p)) {
                                MoveStatus::Dock
                            } else { MoveStatus::Ended };
                            cell.set(Some(w));
                        }
                        _ => {}
                    }
                });
            }
            unsafe { CallNextHookEx(0, code, wp, lp) }
        }

        pub fn clear() {
            WATCH.with(|cell| {
                if let Some(w) = cell.take() { unsafe { UnhookWindowsHookEx(w.hook); } }
            });
        }
        pub fn state() -> MoveStatus {
            let mut phase = WATCH.with(|cell| cell.get().map_or(MoveStatus::Idle, |w| {
                if w.phase == MoveStatus::Armed && w.armed_at.elapsed() > Duration::from_millis(550) {
                    MoveStatus::Idle
                } else { w.phase }
            }));
            if phase == MoveStatus::Idle {
                clear();
                phase = MoveStatus::Idle;
            }
            phase
        }

        pub fn start(ctx: &egui::Context, cursor: Pos2, dock: Rect) -> bool {
            if state() != MoveStatus::Idle || !ctx.input(|i| i.viewport().focused == Some(true)) {
                return false;
            }
            let window = unsafe { GetActiveWindow() };
            if window == 0 || window != unsafe { GetForegroundWindow() } { return false; }
            let hook = unsafe { SetWindowsHookExW(4, Some(observe), 0, GetCurrentThreadId()) };
            if hook == 0 { return false; }
            let x = cursor.x as i16 as u16 as u32;
            let y = cursor.y as i16 as u16 as u32;
            let packed = (x | (y << 16)) as isize;
            WATCH.with(|cell| cell.set(Some(MoveWatch {
                hook, window, dock, phase: MoveStatus::Armed, cancel_for_dock: false, armed_at: Instant::now(),
            })));
            unsafe { ReleaseCapture(); }
            if unsafe { PostMessageW(window, 0x00A1, 2, packed) } == 0 { // WM_NCLBUTTONDOWN, HTCAPTION
                clear();
                return false;
            }
            true
        }
    }

    #[cfg(windows)]
    pub use win::{can_begin_torn_off, clear, start, state};
    #[cfg(not(windows))]
    pub fn can_begin_torn_off(_: Pos2) -> bool { true }

    pub(super) fn clear_of_top(cursor_y: f32, top: f32) -> bool { cursor_y - top >= 64. }

    #[cfg(not(windows))]
    pub fn start(_: &egui::Context, _: Pos2, _: Rect) -> bool { false }
    #[cfg(not(windows))]
    pub fn state() -> MoveStatus { MoveStatus::Idle }
    #[cfg(not(windows))]
    pub fn clear() {}
}

