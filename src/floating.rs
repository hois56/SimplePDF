// Separate native windows share this process and move the DocumentTab itself, not a PDF path.
struct FloatingTab {
    tab: DocumentTab,
    full: bool,
    initial_position: Option<Pos2>,
    last_follow_position: Option<Pos2>,
    shell_started: bool,
}

impl FloatingTab {
    fn viewport(&self) -> ViewportId {
        ViewportId::from_hash_of(("simplepdf_floating", self.tab.id))
    }
}

impl TabLabel {
    fn from_tab(tab: &DocumentTab, detached: bool, split: bool) -> Self {
        let title = tab.title();
        let detail = tab
            .doc
            .as_ref()
            .and_then(|s| s.path.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| title.clone());
        Self {
            id: tab.id,
            title,
            detail,
            movable: tab.doc.is_some(),
            detached,
            split,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragSource {
    Main(u64),
    Floating(u64),
    TornOff(u64),
}

fn strip_id(view: ViewportId) -> Id {
    Id::new(("simplepdf_tab_strip", view))
}

fn register_tab_strip(ctx: &egui::Context, rect: Rect) {
    let viewport = ctx.input(|i| i.viewport().inner_rect);
    if let Some(window) = viewport {
        let px = ctx.pixels_per_point();
        let global = rect.translate(window.min.to_vec2());
        let area = Rect::from_min_max(
            (global.min.to_vec2() * px).to_pos2(),
            (global.max.to_vec2() * px).to_pos2(),
        );
        let key = strip_id(ctx.viewport_id());
        ctx.data_mut(|d| d.insert_temp(key, (area, px)));
    }
}

fn native_strip(ctx: &egui::Context) -> Option<(Rect, f32)> {
    let key = strip_id(ctx.viewport_id());
    ctx.data(|d| d.get_temp(key))
}

#[cfg(windows)]
fn native_drag_cursor() -> Option<(Pos2, bool)> {
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn GetCursorPos(point: *mut Point) -> i32;
        fn GetAsyncKeyState(virtual_key: i32) -> i16;
        fn GetSystemMetrics(index: i32) -> i32;
    }
    let mut pt = Point { x: 0, y: 0 };
    // Query only the current pointer and the drag button during an in-app tab gesture.
    let valid = unsafe { GetCursorPos(&mut pt) } != 0;
    let primary = if unsafe { GetSystemMetrics(23) } != 0 {
        2
    } else {
        1
    };
    valid.then(|| {
        (
            pos2(pt.x as f32, pt.y as f32),
            unsafe { GetAsyncKeyState(primary) } < 0,
        )
    })
}
#[cfg(not(windows))]
fn native_drag_cursor() -> Option<(Pos2, bool)> {
    None
}

fn follow_position(
    cursor: Pos2,
    drop_strip: Rect,
    root_scale: f32,
    window_scale: f32,
    anchor: Vec2,
) -> Pos2 {
    let mut pos = (cursor.to_vec2() / window_scale).to_pos2() - anchor;
    if drop_strip.expand(9. * root_scale).contains(cursor) {
        // Keep the primary tab strip visible as a drop target beneath the pointer.
        pos.y = (drop_strip.bottom() + 8. * root_scale) / window_scale;
    }
    pos
}

impl App {
    fn start_split(&mut self, left: usize, right: usize, ctx: &egui::Context) -> Result<()> {
        ensure!(left != right, "서로 다른 PDF를 선택하세요.");
        let id = |i: usize| self.tabs.get(i).filter(|t| t.doc.is_some()).map(|t| t.id);
        let (Some(a), Some(b)) = (id(left), id(right)) else {
            return Ok(());
        };
        self.split = Some([a, b]);
        self.split_ratio = 0.5;
        self.select(left, ctx);
        ctx.request_repaint();
        Ok(())
    }

    fn split_panes(&self) -> Option<(usize, u64)> {
        let [left, right] = self.split?;
        let current = self.tabs.get(self.active)?.id;
        let other = if current == left {
            right
        } else if current == right {
            left
        } else {
            return None;
        };
        self.tabs
            .iter()
            .position(|t| t.id == other)
            .map(|i| (i, left))
    }

    fn remove_from_split(&mut self, id: u64) -> Option<usize> {
        let pair = self.split?;
        if !pair.contains(&id) {
            return None;
        }
        self.split = None;
        self.tabs
            .iter()
            .position(|t| t.id != id && pair.contains(&t.id))
    }

    fn detach(&mut self, index: usize, position: Option<Pos2>, ctx: &egui::Context) -> Result<()> {
        if !self.tabs.get(index).is_some_and(|t| t.doc.is_some()) {
            return Ok(());
        }
        let id = self.tabs[index].id;
        let sibling = self.remove_from_split(id);
        if index == self.active && self.tabs.len() > 1 {
            let next = sibling.unwrap_or_else(|| if index > 0 { index - 1 } else { index + 1 });
            self.select(next, ctx);
        }
        let mut tab = self.tabs.remove(index);
        tab.drag = None;
        tab.cmd = None;
        tab.surfaces.clear();
        tab.refresh_editor_font = tab.edit.is_some();
        tab.edit_focus = tab.edit.is_some();
        if self.tabs.is_empty() {
            self.tabs
                .push(DocumentTab::new(self.next_id, tab.base_fonts.clone()));
            self.next_id += 1;
            self.active = 0;
        } else if self.active > index {
            self.active -= 1;
        }
        let float = FloatingTab {
            tab,
            full: false,
            initial_position: position,
            last_follow_position: position,
            shell_started: false,
        };
        let view = float.viewport();
        self.floating.push(float);
        ctx.send_viewport_cmd_to(view, ViewportCommand::Focus);
        ctx.request_repaint();
        Ok(())
    }

    fn rejoin(&mut self, id: u64, ctx: &egui::Context) {
        let Some(index) = self.floating.iter().position(|f| f.tab.id == id) else {
            return;
        };
        let float = self.floating.remove(index);
        ctx.send_viewport_cmd_to(float.viewport(), ViewportCommand::Close);
        let mut tab = float.tab;
        tab.drag = None;
        tab.cmd = None;
        tab.surfaces.clear();
        tab.refresh_editor_font = tab.edit.is_some();
        tab.edit_focus = tab.edit.is_some();
        if self.tabs.is_empty() || (self.tabs.len() == 1 && self.tabs[0].doc.is_none()) {
            self.tabs.clear();
            self.tabs.push(tab);
            self.active = 0;
        } else {
            self.tabs.push(tab);
            self.select(self.tabs.len() - 1, ctx);
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn draw_floating(&mut self, ctx: &egui::Context) {
        let mut close = vec![];
        let mut merge = vec![];
        let root_dock = native_strip(ctx);
        for entry in &mut self.floating {
            let id = entry.tab.id;
            let view = entry.viewport();
            let mut builder = ViewportBuilder::default()
                .with_title(entry.tab.title())
                .with_maximized(false)
                .with_inner_size([960., 700.])
                .with_min_inner_size([620., 360.])
                .with_decorations(false);
            // Position is used only at creation so later drag/resize choices are respected.
            if let Some(pos) = entry.initial_position {
                builder = builder.with_position(pos);
            }
            if let Ok(icon) =
                eframe::icon_data::from_png_bytes(include_bytes!("../icon_pdf_preview.png"))
            {
                builder = builder.with_icon(icon);
            }
            let mut requested = None;
            let mut native_strip_visible = false;
            ctx.show_viewport_immediate(view, builder, |view_ctx, class| {
                if class == ViewportClass::Embedded {
                    return;
                }
                entry.tab.poll_job(view_ctx);
                let dragging_here = matches!(self.tab_drag, Some(DragSource::Floating(tab) | DragSource::TornOff(tab)) if tab == id);
                if dragging_here && view_ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                    if self.tab_drag.take() == Some(DragSource::TornOff(id)) {
                        requested = Some(Cmd::ReturnTab);
                    }
                    ctx.request_repaint();
                    return;
                }
                if view_ctx.input(|i| i.viewport().close_requested()) {
                    view_ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    requested = Some(Cmd::CloseCurrent);
                    return;
                }
                let cmd_w = view_ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W));
                let captions = [TabLabel::from_tab(&entry.tab, true, false)];
                entry.tab.draw(view_ctx, &captions, 0, &mut entry.full);
                if dragging_here && !entry.shell_started && view_ctx.input(|i| i.viewport().focused == Some(true)) {
                    if let Some((cursor, true)) = native_drag_cursor() {
                        if let Some((target, _)) = root_dock {
                            // Let a freshly detached tab follow in normal window mode until
                            // the pointer leaves the top snap zone, even from a maximized root.
                            if !target.contains(cursor)
                                && (self.tab_drag != Some(DragSource::TornOff(id))
                                    || native_tab_move::can_begin_torn_off(cursor))
                            {
                                // Do not let Windows take over against a pre-creation or
                                // pre-move viewport origin: its native hold offset persists.
                                let key = child_tab_id(view);
                                let tab_bounds = view_ctx.data(|d| d.get_temp::<Rect>(key));
                                let inner = view_ctx.input(|i| i.viewport().inner_rect);
                                if let (Some(tab_bounds), Some(inner)) = (tab_bounds, inner) {
                                    let px = view_ctx.pixels_per_point();
                                    let anchor = self.tab_grab.in_tab(tab_bounds);
                                    let under_pointer = (inner.min.to_vec2() + anchor) * px;
                                    if (under_pointer - cursor.to_vec2()).length() <= 3.0 {
                                        entry.shell_started = native_tab_move::start(view_ctx, cursor, target);
                                    } else {
                                        let aligned = (cursor.to_vec2() / px - anchor).to_pos2();
                                        view_ctx.send_viewport_cmd(ViewportCommand::OuterPosition(aligned));
                                        ctx.request_repaint_after(Duration::from_millis(12));
                                    }
                                }
                            }
                        }
                    }
                }
                native_strip_visible = native_strip(view_ctx).is_some();
                let cmd = entry.tab.cmd.take();
                if cmd_w {
                    requested = Some(Cmd::CloseCurrent);
                } else if entry.tab.error.is_empty() && entry.tab.prompt.is_none() {
                    requested = cmd;
                }
                self.pending.extend(view_ctx.input(|i| {
                    i.raw
                        .dropped_files
                        .iter()
                        .filter_map(|f| f.path.as_ref())
                        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
                        .cloned()
                        .collect::<Vec<_>>()
                }));
            });
            if let Some(cmd) = requested {
                let handled = match cmd {
                    Cmd::CloseCurrent | Cmd::CloseTab(_) => {
                        if entry.tab.job.is_some() {
                            Err(anyhow::anyhow!("변환을 마친 뒤 닫아 주세요."))
                        } else {
                            entry.tab.leave().map(|ok| {
                                if ok {
                                    close.push((id, view));
                                }
                            })
                        }
                    }
                    Cmd::ReturnTab => {
                        merge.push(id);
                        Ok(())
                    }
                    Cmd::DragTab(_, grab) => {
                        if native_strip_visible && self.tab_drag.is_none() {
                            self.tab_grab = grab;
                            self.tab_drag = Some(DragSource::Floating(id));
                            entry.last_follow_position = None;
                            ctx.request_repaint();
                        }
                        Ok(())
                    }
                    Cmd::Open | Cmd::New => {
                        // Opening more documents uses the main window's tab workspace.
                        self.tabs[self.active].cmd = Some(cmd);
                        ctx.request_repaint();
                        Ok(())
                    }
                    Cmd::Unlock(path, _) => {
                        self.pending.push_back(path);
                        Ok(())
                    }
                    Cmd::SelectTab(_) => Ok(()),
                    other => entry.tab.execute(other),
                };
                if let Err(err) = handled {
                    entry.tab.error = err.to_string();
                }
            }
        }
        for (id, view) in close {
            self.floating.retain(|f| f.tab.id != id);
            ctx.send_viewport_cmd_to(view, ViewportCommand::Close);
        }
        for id in merge {
            self.rejoin(id, ctx);
        }
    }

    fn finish_tab_drag(&mut self, ctx: &egui::Context) {
        if self.tab_drag.is_none() {
            return;
        }
        // The new native viewport can take focus during the drag.
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if let Some(DragSource::TornOff(id)) = self.tab_drag.take() {
                self.rejoin(id, ctx);
            }
            return;
        }
        match native_tab_move::state() {
            native_tab_move::MoveStatus::Armed | native_tab_move::MoveStatus::Moving => {
                ctx.request_repaint_after(Duration::from_millis(16));
                return;
            }
            native_tab_move::MoveStatus::Dock => {
                native_tab_move::clear();
                if let Some(DragSource::Floating(id) | DragSource::TornOff(id)) = self.tab_drag.take() {
                    if let (Some((target, scale)), Some((cursor, _))) = (native_strip(ctx), native_drag_cursor()) {
                        self.animated_rejoin(id, cursor, target, scale, ctx);
                    } else {
                        self.rejoin(id, ctx);
                    }
                    if native_drag_cursor().is_some_and(|(_, held)| held) {
                        self.tab_drag = Some(DragSource::Main(id));
                    }
                }
                return;
            }
            native_tab_move::MoveStatus::Ended => {
                native_tab_move::clear();
                self.tab_drag = None;
                return;
            }
            native_tab_move::MoveStatus::Idle => {}
        }
        let Some((physical, held)) = native_drag_cursor() else {
            self.tab_drag = None;
            return;
        };
        if let Some((target, scale)) = native_strip(ctx) {
            if let Err(e) = self.advance_tab_pointer(physical, held, target, scale, ctx) {
                self.tab_drag = None;
                self.tabs[self.active].error = e.to_string();
            }
        } else if held {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            self.tab_drag = None;
        }
    }

    fn advance_tab_pointer(
        &mut self,
        cursor: Pos2,
        held: bool,
        target: Rect,
        scale: f32,
        ctx: &egui::Context,
    ) -> Result<()> {
        let Some(source) = self.tab_drag else {
            return Ok(());
        };
        if !held {
            self.tab_drag = None;
            return self.drop_tab(source, cursor, target, scale, ctx);
        }
        if let DragSource::Main(id) = source {
            if !target.expand2(vec2(10., 7.) * scale).contains(cursor) {
                if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
                    self.detach(
                        index,
                        Some(follow_position(
                            cursor,
                            target,
                            scale,
                            scale,
                            self.tab_grab.estimate(),
                        )),
                        ctx,
                    )?;
                    self.tab_drag = Some(DragSource::TornOff(id));
                }
            }
        } else if let DragSource::Floating(id) | DragSource::TornOff(id) = source {
            if target.contains(cursor) {
                self.animated_rejoin(id, cursor, target, scale, ctx);
                self.tab_drag = Some(DragSource::Main(id));
                ctx.request_repaint();
                return Ok(());
            }
            if let Some(entry) = self.floating.iter_mut().find(|f| f.tab.id == id) {
                let view = entry.viewport();
                let key = strip_id(view);
                let child_scale = ctx
                    .data(|d| d.get_temp::<(Rect, f32)>(key))
                    .map_or(scale, |(_, px)| px);
                let child_key = child_tab_id(view);
                let bounds = ctx.data(|d| d.get_temp::<Rect>(child_key));
                let anchor =
                    bounds.map_or_else(|| self.tab_grab.estimate(), |r| self.tab_grab.in_tab(r));
                let pos = follow_position(cursor, target, scale, child_scale, anchor);
                if entry
                    .last_follow_position
                    .is_none_or(|old| old.distance_sq(pos) > 0.2)
                {
                    entry.last_follow_position = Some(pos);
                    ctx.send_viewport_cmd_to(view, ViewportCommand::OuterPosition(pos));
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(16));
        Ok(())
    }

    fn drop_tab(
        &mut self,
        source: DragSource,
        screen: Pos2,
        target: Rect,
        scale: f32,
        ctx: &egui::Context,
    ) -> Result<()> {
        match source {
            DragSource::Floating(id) | DragSource::TornOff(id) if target.expand(9. * scale).contains(screen) => self.animated_rejoin(id, screen, target, scale, ctx),
            DragSource::Main(id) if !target.expand2(vec2(10., 7.) * scale).contains(screen) => {
                if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
                    let location = follow_position(screen, target, scale, scale, self.tab_grab.estimate());
                    self.detach(index, Some(location), ctx)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct TabGrab {
    relative: Vec2,
    estimate: Vec2,
}
impl Default for TabGrab {
    fn default() -> Self {
        Self {
            relative: vec2(0.5, 0.5),
            estimate: vec2(430., 20.),
        }
    }
}
impl TabGrab {
    fn new(body: Rect, at: Pos2, strip: Rect, source_width: f32) -> Self {
        let delta = (at - body.min) / body.size().max(vec2(1., 1.));
        let relative = delta.clamp(Vec2::ZERO, Vec2::splat(1.));
        let center = strip.center().x + (960. - source_width) * 0.5;
        // A single default-width tab is centered, with its close affordance excluded.
        let estimate = vec2(
            center - 91. + relative.x * 161.,
            body.top() + relative.y * body.height(),
        );
        Self { relative, estimate }
    }
    fn estimate(&self) -> Vec2 {
        self.estimate
    }
    fn in_tab(&self, body: Rect) -> Vec2 {
        body.min.to_vec2() + self.relative * body.size()
    }
}

fn child_tab_id(view: ViewportId) -> Id {
    Id::new(("simplepdf_floating_tab_body", view))
}

#[derive(Clone)]
struct DockMotion {
    tab_id: u64,
    start: Rect,
    time: f64,
}

const DOCK_MOTION_ID: &str = "simplepdf_dock_motion";
const DOCK_DURATION: f64 = 0.19;

fn dock_frame(start: Rect, end: Rect, progress: f32) -> Rect {
    let t = 1. - (1. - progress.clamp(0., 1.)).powi(3);
    let center = start.center() + (end.center() - start.center()) * t;
    let size = start.size() + (end.size() - start.size()) * t;
    Rect::from_center_size(center, size)
}

fn paint_dock_motion(ui: &Ui, tab_id: u64, end: Rect) {
    let ctx = ui.ctx();
    let id = Id::new(DOCK_MOTION_ID);
    let Some(a) = ctx
        .data(|d| d.get_temp::<DockMotion>(id))
        .filter(|a| a.tab_id == tab_id)
    else {
        return;
    };
    let elapsed = ctx.input(|i| i.time) - a.time;
    if elapsed >= DOCK_DURATION {
        ctx.data_mut(|d| d.remove::<DockMotion>(id));
        return;
    }
    let p = (elapsed.max(0.) / DOCK_DURATION) as f32;
    let r = dock_frame(a.start, end, p);
    let painter = ctx.layer_painter(LayerId::new(Order::Foreground, id));
    painter.rect_filled(
        r.translate(vec2(0., 3. * (1. - p))),
        6.,
        Color32::from_black_alpha((34. * (1. - p)) as u8),
    );
    painter.rect_filled(
        r,
        6.,
        Color32::from_rgba_unmultiplied(174, 211, 250, (210. * (1. - p)) as u8),
    );
    painter.rect_stroke(
        r,
        6.,
        Stroke::new(
            1.5_f32,
            Color32::from_rgba_unmultiplied(40, 102, 178, (220. * (1. - p * p)) as u8),
        ),
        StrokeKind::Inside,
    );
    ctx.request_repaint_after(Duration::from_millis(16));
}

impl App {
    fn animated_rejoin(
        &mut self,
        id: u64,
        cursor: Pos2,
        strip: Rect,
        scale: f32,
        ctx: &egui::Context,
    ) {
        if let Some(float) = self.floating.iter().find(|f| f.tab.id == id) {
            if let Some(root) = ctx.input(|i| i.viewport().inner_rect) {
                let key = strip_id(float.viewport());
                let source = ctx
                    .data(|d| d.get_temp::<(Rect, f32)>(key))
                    .map(|(r, _)| r.center())
                    .unwrap_or(cursor + vec2(0., 40. * scale));
                let local = (source.to_vec2() / scale).to_pos2() - root.min.to_vec2();
                let local_bottom = strip.bottom() / scale - root.top();
                let center = pos2(
                    local.x.clamp(100., (root.width() - 100.).max(100.)),
                    local.y.max(local_bottom + 37.),
                );
                let start = Rect::from_center_size(center, vec2(220., 49.));
                let time = ctx.input(|i| i.time);
                ctx.data_mut(|d| {
                    d.insert_temp(
                        Id::new(DOCK_MOTION_ID),
                        DockMotion {
                            tab_id: id,
                            start,
                            time,
                        },
                    )
                });
            }
        }
        self.rejoin(id, ctx);
    }
}
