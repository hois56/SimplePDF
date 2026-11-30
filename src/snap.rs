// Physical units throughout: do not scale the eight-pixel trigger with egui DPI.
const SNAP_BAND_PX: f32 = 8.;

fn snap_work_area(cursor: Pos2, monitor: Rect, work_area: Rect) -> Option<Rect> {
    // RECT right/bottom are exclusive in Win32. This also prevents activation in
    // a gap between staggered monitors or on the wrong side of a shared border.
    if !cursor.is_finite()
        || !monitor.is_finite()
        || !work_area.is_finite()
        || !monitor.is_positive()
        || cursor.x < monitor.left()
        || cursor.x >= monitor.right()
        || cursor.y < monitor.top()
        || cursor.y >= monitor.bottom()
        || cursor.y - monitor.top() >= SNAP_BAND_PX
    {
        return None;
    }
    let target = monitor.intersect(work_area);
    target.is_positive().then_some(target)
}

#[cfg(windows)]
fn native_monitor_geometry(cursor: Pos2) -> Option<(Rect, Rect)> {
    use std::{ffi::c_void, mem::size_of};

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct NativeRect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    impl NativeRect {
        fn area(&self) -> Rect {
            Rect::from_min_max(
                pos2(self.left as f32, self.top as f32),
                pos2(self.right as f32, self.bottom as f32),
            )
        }
    }
    #[repr(C)]
    struct MonitorInfo {
        cb_size: u32,
        monitor: NativeRect,
        work_area: NativeRect,
        flags: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn MonitorFromPoint(point: Point, flags: u32) -> *mut c_void;
        fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
    }

    let physical_coord = |value: f32| {
        let scaled = f64::from(value).floor();
        (scaled.is_finite() && scaled >= f64::from(i32::MIN) && scaled <= f64::from(i32::MAX))
            .then(|| scaled as i32)
    };
    let point = Point {
        x: physical_coord(cursor.x)?,
        y: physical_coord(cursor.y)?,
    };
    // No nearest-monitor fallback: gaps and off-desktop positions cannot snap.
    const MONITOR_DEFAULTTONULL: u32 = 0;
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) };
    if monitor.is_null() {
        return None;
    }
    let mut info = MonitorInfo {
        cb_size: size_of::<MonitorInfo>() as u32,
        monitor: NativeRect::default(),
        work_area: NativeRect::default(),
        flags: 0,
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return None;
    }
    Some((info.monitor.area(), info.work_area.area()))
}

#[cfg(windows)]
fn native_snap_target(cursor: Pos2) -> Option<Rect> {
    let (monitor, work) = native_monitor_geometry(cursor)?;
    snap_work_area(cursor, monitor, work)
}

#[cfg(not(windows))]
fn native_snap_target(_cursor: Pos2) -> Option<Rect> {
    None
}

pub fn verify_snap_geometry() -> Result<()> {
    let screen = Rect::from_min_max(pos2(-2560., -500.), pos2(0., 940.));
    let work = Rect::from_min_max(pos2(-2499., -460.), pos2(0., 940.));
    ensure!(
        snap_work_area(pos2(-2560., -500.), screen, work) == Some(work),
        "음수 모니터 왼쪽 위와 작업 표시줄 제외 영역"
    );
    ensure!(
        snap_work_area(pos2(-0.5, -492.01), screen, work) == Some(work),
        "마지막 위쪽 물리 픽셀"
    );
    for cursor in [
        pos2(-12., -501.),
        pos2(-12., -492.),
        pos2(0., -500.),
        pos2(-2561., -500.),
        pos2(-10., 939.),
        pos2(f32::NAN, -500.),
    ] {
        ensure!(
            snap_work_area(cursor, screen, work).is_none(),
            "경계 밖에서 끌기 스냅: {cursor:?}"
        );
    }
    let lower = Rect::from_min_max(pos2(960., 940.), pos2(2600., 2000.));
    let lower_work = Rect::from_min_max(pos2(960., 940.), pos2(2600., 1960.));
    ensure!(
        snap_work_area(pos2(1082., 945.), lower, lower_work) == Some(lower_work)
            && snap_work_area(pos2(6., 945.), lower, lower_work).is_none(),
        "엇갈린 다중 모니터의 고유 상단과 하단 작업 표시줄"
    );
    ensure!(
        snap_work_area(pos2(1082., 945.), lower, Rect::NOTHING).is_none(),
        "잘못된 작업 영역 차단"
    );
    Ok(())
}
