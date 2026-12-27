// Separate native windows share this process and move the DocumentTab itself, not a PDF path.
struct FloatingWindow {
    view: ViewportId,
    tabs: Vec<DocumentTab>,
    active: usize,
    capture: Option<eframe::egui_glow::CallbackFn>,
    full: bool,
    initial_position: Option<Pos2>,
    last_follow_position: Option<Pos2>,
    snap_preview: bool,
    pending_maximize: Option<Pos2>,
    maximized: bool,
}

impl FloatingWindow {
    fn viewport(&self) -> ViewportId {
        self.view
    }

    fn current(&self) -> &DocumentTab {
        &self.tabs[self.active]
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn select(&mut self, index: usize, ctx: &egui::Context) {
        if index == self.active || index >= self.tabs.len() {
            return;
        }
        self.tabs[self.active].drag = None;
        self.tabs[self.active].suspend_view();
        self.active = index;
        let tab = &mut self.tabs[index];
        tab.refresh_editor_font = tab.edit.is_some();
        tab.edit_focus = tab.edit.is_some();
        ctx.request_repaint_of(self.view);
    }

    fn remove(&mut self, index: usize, ctx: &egui::Context) -> DocumentTab {
        if self.active == index && self.tabs.len() > 1 {
            self.select(
                if index + 1 < self.tabs.len() {
                    index + 1
                } else {
                    index - 1
                },
                ctx,
            );
        }
        let tab = self.tabs.remove(index);
        if self.active > index {
            self.active -= 1;
        }
        tab
    }

    fn can_close(&mut self, indices: impl Iterator<Item = usize>) -> Result<bool> {
        for i in indices {
            ensure!(self.tabs[i].job.is_none(), "변환을 마친 뒤 닫아 주세요.");
            if !self.tabs[i].leave()? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl DocumentTab {
    fn moving_between_windows(mut self) -> Self {
        self.drag = None;
        self.cmd = None;
        self.release_page_textures();
        self.refresh_editor_font = self.edit.is_some();
        self.edit_focus = self.edit.is_some();
        self
    }
}

impl TabLabel {
    fn from_tab(tab: &DocumentTab, detached: bool, split: bool) -> Self {
        let title = tab.title();
        let detail = tab
            .path()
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
    Grouped(u64),
    TornFrom(u64, ViewportId),
}

impl DragSource {
    fn id(self) -> u64 {
        match self {
            Self::Main(id)
            | Self::Floating(id)
            | Self::TornOff(id)
            | Self::Grouped(id)
            | Self::TornFrom(id, _) => id,
        }
    }
}

fn strip_id(view: ViewportId) -> Id {
    Id::new(("simplepdf_tab_strip", view))
}

fn register_tab_strip(ctx: &egui::Context, rect: Rect) {
    let viewport = ctx.input(|i| {
        i.viewport()
            .inner_rect
            .filter(|_| i.viewport().minimized != Some(true))
    });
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

fn follow_position(cursor: Pos2, window_scale: f32, anchor: Vec2) -> Pos2 {
    (cursor.to_vec2() / window_scale).to_pos2() - anchor
}

// A drag owns one preview across all native viewports. Document ownership
// stays with the source until release, even after the animation settles.
#[derive(Clone)]
struct DockPreview {
    view: ViewportId,
    id: u64,
    title: String,
    slot: usize,
    empty: bool,
    origin_x: f32,
    previous_slot: Option<usize>,
    started: Instant,
}

const PREVIEW_ID: &str = "simplepdf_dock_preview";

fn dock_preview(ctx: &egui::Context) -> Option<DockPreview> {
    ctx.data(|d| d.get_temp(Id::new(PREVIEW_ID)))
}

fn clear_dock_preview(ctx: &egui::Context) {
    if let Some(p) = dock_preview(ctx) {
        ctx.data_mut(|d| d.remove::<DockPreview>(Id::new(PREVIEW_ID)));
        ctx.request_repaint_of(p.view);
        ctx.request_repaint();
    }
}

fn dock_index(ctx: &egui::Context, view: ViewportId, id: u64, len: usize) -> usize {
    dock_preview(ctx)
        .filter(|p| p.view == view && p.id == id)
        .map_or(len, |p| p.slot.min(len))
}

impl DockPreview {
    fn paint(&self, ui: &Ui, area: Rect, labels: &[TabLabel], original: &TabLayout) {
        let len = if self.empty { 0 } else { labels.len() };
        let slot = self.slot.min(len);
        let next = TabLayout::new(area, len + 1, slot);
        let previous = self
            .previous_slot
            .map(|i| (i, TabLayout::new(area, len + 1, i.min(len))));
        let t = (self.started.elapsed().as_secs_f32() / DOCK_DURATION as f32).min(1.);
        let y = area.center().y;
        let draw_area = Rect::from_min_max(
            pos2(next.start, area.top()),
            pos2(next.start + next.width * next.count as f32, area.bottom()),
        );
        for (n, label) in labels.iter().take(len).enumerate() {
            let end = next.rect(n + usize::from(n >= slot), y);
            let start = previous.as_ref().map_or_else(
                || original.rect(n, y),
                |(i, layout)| layout.rect(n + usize::from(n >= *i), y),
            );
            let r = dock_frame(start, end, t);
            if draw_area.intersects(r) {
                paint_tab(
                    ui,
                    ui.painter(),
                    draw_area,
                    r,
                    &label.title,
                    false,
                    false,
                    false,
                );
            }
        }
        if next.list_width > 0. {
            ui.painter().text(
                pos2(draw_area.right() + 14., y),
                Align2::CENTER_CENTER,
                "···",
                TextStyle::Button.resolve(ui.style()),
                Color32::BLACK,
            );
        }
        let end = next.rect(slot, y);
        let start = previous.map_or_else(
            || {
                let size = end.size() + vec2(16., 8.);
                let limit = ((area.width() - size.x) * 0.5).max(0.);
                let x = area.center().x + (self.origin_x - area.width() * 0.5).clamp(-limit, limit);
                Rect::from_center_size(pos2(x, y + 48.), size)
            },
            |(i, layout)| layout.rect(i, y),
        );
        let r = dock_frame(start, end, t);
        let painter = ui
            .ctx()
            .layer_painter(LayerId::new(Order::Foreground, Id::new(PREVIEW_ID)));
        painter.rect_filled(
            r.translate(vec2(0., 3.)),
            5.,
            Color32::from_black_alpha((36. * (1. - t)) as u8),
        );
        paint_tab(ui, &painter, r, r, &self.title, true, false, false);
        painter.rect_stroke(
            r,
            5.,
            Stroke::new(1_f32, Color32::from_rgb(74, 133, 203)),
            StrokeKind::Inside,
        );
        if t < 1. {
            ui.ctx().request_repaint();
        }
    }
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
        if let Some(tab) = self.take_main_tab(index, ctx) {
            self.create_floating(tab, position, ctx);
        }
        Ok(())
    }

    fn take_main_tab(&mut self, index: usize, ctx: &egui::Context) -> Option<DocumentTab> {
        self.tabs.get(index)?.doc.as_ref()?;
        let id = self.tabs[index].id;
        let sibling = self.remove_from_split(id);
        if index == self.active && self.tabs.len() > 1 {
            let next = sibling.unwrap_or_else(|| if index > 0 { index - 1 } else { index + 1 });
            self.select(next, ctx);
        }
        let tab = self.tabs.remove(index).moving_between_windows();
        if self.tabs.is_empty() {
            self.tabs
                .push(DocumentTab::new(self.next_id, tab.base_fonts.clone()));
            self.next_id += 1;
            self.active = 0;
        } else if self.active > index {
            self.active -= 1;
        }
        Some(tab)
    }

    fn create_floating(&mut self, tab: DocumentTab, position: Option<Pos2>, ctx: &egui::Context) {
        // A tab may leave its original window while other documents remain there.
        let view = ViewportId::from_hash_of(("simplepdf_floating", self.next_id));
        self.next_id += 1;
        let float = FloatingWindow {
            view,
            tabs: vec![tab],
            active: 0,
            capture: None,
            full: false,
            initial_position: position,
            last_follow_position: position,
            snap_preview: false,
            pending_maximize: None,
            maximized: false,
        };
        self.floating.push(float);
        ctx.send_viewport_cmd_to(view, ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn take_floating_tab(&mut self, id: u64, ctx: &egui::Context) -> Option<DocumentTab> {
        let (w, i) = self
            .floating
            .iter()
            .enumerate()
            .find_map(|(w, f)| f.index(id).map(|i| (w, i)))?;
        let tab = self.floating[w].remove(i, ctx);
        if self.floating[w].tabs.is_empty() {
            let f = self.floating.remove(w);
            ctx.send_viewport_cmd_to(f.view, ViewportCommand::Close);
        }
        ctx.request_repaint();
        Some(tab.moving_between_windows())
    }

    fn dock_in_window(&mut self, id: u64, view: ViewportId, ctx: &egui::Context) {
        if !self
            .floating
            .iter()
            .any(|f| f.view == view && f.index(id).is_none())
        {
            return;
        }
        let tab = if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.take_main_tab(i, ctx)
        } else {
            self.take_floating_tab(id, ctx)
        };
        let Some(tab) = tab else { return };
        let dest = self.floating.iter_mut().find(|f| f.view == view).unwrap();
        let slot = dock_index(ctx, view, id, dest.tabs.len());
        dest.tabs.insert(slot, tab);
        dest.active += usize::from(slot <= dest.active);
        dest.select(slot, ctx);
        ctx.send_viewport_cmd_to(view, ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn rejoin(&mut self, id: u64, ctx: &egui::Context) {
        let Some(tab) = self.take_floating_tab(id, ctx) else {
            return;
        };
        if self.tabs.is_empty() || (self.tabs.len() == 1 && !self.tabs[0].occupied()) {
            self.tabs.clear();
            self.tabs.push(tab);
            self.active = 0;
        } else {
            let slot = dock_index(ctx, ViewportId::ROOT, id, self.tabs.len());
            self.tabs.insert(slot, tab);
            self.active += usize::from(slot <= self.active);
            self.select(slot, ctx);
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    // eframe requires a root viewport. When closing it, keep the surviving
    // window's whole tab group together, including its active selection.
    fn promote_floating(&mut self, ctx: &egui::Context) {
        let window = self.floating.remove(0);
        ctx.send_viewport_cmd_to(window.view, ViewportCommand::Close);
        self.split = None;
        self.tabs = window
            .tabs
            .into_iter()
            .map(DocumentTab::moving_between_windows)
            .collect();
        self.active = window.active;
        self.full = window.full;
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn draw_floating(&mut self, ctx: &egui::Context) {
        let mut close = vec![];
        let mut merge = vec![];
        let mut cancel = false;
        let preview = dock_preview(ctx);
        for entry in &mut self.floating {
            let id = entry.current().id;
            let view = entry.viewport();
            let mut builder = ViewportBuilder::default()
                .with_visible(
                    !preview
                        .as_ref()
                        .is_some_and(|p| p.id == id && entry.tabs.len() == 1),
                )
                .with_title(entry.current().title())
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
            let mut close_window = false;
            let mut native_strip_visible = false;
            ctx.data_mut(|d| d.remove::<(Rect, f32)>(strip_id(view)));
            ctx.show_viewport_immediate(view, builder, |view_ctx, class| {
                if class == ViewportClass::Embedded {
                    return;
                }
                if let Some(pos) = entry.pending_maximize.take() {
                    view_ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
                    view_ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
                }
                entry.maximized = view_ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                for tab in &mut entry.tabs {
                    tab.poll_job(view_ctx);
                }
                let dragging_here = self
                    .tab_drag
                    .is_some_and(|src| entry.index(src.id()).is_some());
                if (dragging_here || preview.as_ref().is_some_and(|p| p.view == view))
                    && view_ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
                {
                    cancel = true;
                    ctx.request_repaint();
                    return;
                }
                if view_ctx.input(|i| i.viewport().close_requested()) {
                    view_ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    close_window = true;
                    return;
                }
                let shortcut = view_ctx.input_mut(|i| {
                    let n = entry.tabs.len();
                    if i.consume_key(Modifiers::COMMAND, Key::W) {
                        Some(Cmd::CloseCurrent)
                    } else if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab) {
                        Some(Cmd::SelectTab((entry.active + n - 1) % n))
                    } else if i.consume_key(Modifiers::COMMAND, Key::Tab) {
                        Some(Cmd::SelectTab((entry.active + 1) % n))
                    } else {
                        None
                    }
                });
                let captions: Vec<_> = entry
                    .tabs
                    .iter()
                    .map(|tab| TabLabel::from_tab(tab, true, false))
                    .collect();
                let tab = &mut entry.tabs[entry.active];
                tab.draw(view_ctx, &captions, entry.active, &mut entry.full);
                if let Some(callback) = entry.capture.take() {
                    view_ctx
                        .layer_painter(LayerId::new(Order::Debug, Id::new("workspace_capture")))
                        .add(Shape::Callback(PaintCallback {
                            rect: view_ctx.screen_rect(),
                            callback: std::sync::Arc::new(callback),
                        }));
                }
                if entry.snap_preview {
                    Area::new(Id::new(("snap_preview", id)))
                        .interactable(false)
                        .anchor(Align2::CENTER_TOP, vec2(0., 49.))
                        .show(view_ctx, |ui| {
                            Frame::popup(ui.style())
                                .fill(Color32::from_rgb(231, 240, 255))
                                .show(ui, |ui| {
                                    ui.label("놓으면 최대화");
                                });
                        });
                }
                native_strip_visible = native_strip(view_ctx).is_some();
                let cmd = tab.cmd.take();
                if tab.error.is_empty() && tab.prompt.is_none() && !tab.workspace_open() {
                    requested = shortcut.or(cmd);
                }
                self.pending.extend(view_ctx.input(|i| {
                    i.raw
                        .dropped_files
                        .iter()
                        .filter_map(|f| f.path.as_ref())
                        .filter(|p| can_open_document(p))
                        .cloned()
                        .collect::<Vec<_>>()
                }));
            });
            if close_window {
                match entry.can_close(0..entry.tabs.len()) {
                    Ok(true) => close.push(view),
                    Ok(false) => (),
                    Err(err) => entry.tabs[entry.active].error = err.to_string(),
                }
            }
            if let Some(cmd) = requested {
                let handled = match cmd {
                    Cmd::CloseCurrent | Cmd::CloseTab(_) => {
                        let i = if let Cmd::CloseTab(i) = cmd {
                            i
                        } else {
                            entry.active
                        };
                        entry.can_close(std::iter::once(i)).map(|ok| {
                            if ok {
                                if entry.tabs.len() == 1 {
                                    close.push(view);
                                } else {
                                    entry.remove(i, ctx);
                                    ctx.request_repaint();
                                }
                            }
                        })
                    }
                    Cmd::ReturnTab(i) => {
                        merge.push(entry.tabs[i].id);
                        Ok(())
                    }
                    Cmd::DragTab(i, grab) => {
                        if native_strip_visible && self.tab_drag.is_none() {
                            self.tab_grab = grab;
                            self.tab_drag = Some(if entry.tabs.len() > 1 {
                                DragSource::Grouped(entry.tabs[i].id)
                            } else {
                                if entry.maximized {
                                    ctx.send_viewport_cmd_to(
                                        view,
                                        ViewportCommand::Maximized(false),
                                    );
                                }
                                entry.last_follow_position = None;
                                DragSource::Floating(id)
                            });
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
                    Cmd::SelectTab(i) => {
                        entry.select(i, ctx);
                        Ok(())
                    }
                    other => entry.tabs[entry.active].execute(other),
                };
                if let Err(err) = handled {
                    entry.tabs[entry.active].error = err.to_string();
                }
            }
        }
        if cancel {
            self.cancel_tab_drag(ctx);
        }
        let closed_any = !close.is_empty();
        for view in close {
            self.floating.retain(|f| f.view != view);
            ctx.send_viewport_cmd_to(view, ViewportCommand::Close);
        }
        if closed_any
            && self.floating.is_empty()
            && self.tabs.len() == 1
            && !self.tabs[0].occupied()
        {
            self.begin_shutdown(ctx, false);
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        for id in merge {
            self.rejoin(id, ctx);
        }
    }

    fn cancel_tab_drag(&mut self, ctx: &egui::Context) {
        clear_dock_preview(ctx);
        let Some(source) = self.tab_drag.take() else {
            return;
        };
        match source {
            DragSource::TornOff(id) => self.rejoin(id, ctx),
            DragSource::TornFrom(id, view) => self.dock_in_window(id, view, ctx),
            _ => (),
        }
        for f in &mut self.floating {
            f.snap_preview = false;
        }
    }

    fn floating_target(
        &self,
        id: u64,
        cursor: Pos2,
        ctx: &egui::Context,
    ) -> Option<(ViewportId, Rect, f32)> {
        let snap = native_snap_target(cursor).is_some();
        self.floating
            .iter()
            .rev()
            .filter(|f| f.index(id).is_none())
            .find_map(|f| {
                let (rect, scale) = ctx.data(|d| d.get_temp::<(Rect, f32)>(strip_id(f.view)))?;
                (rect.contains(cursor) || (!snap && rect.expand(9. * scale).contains(cursor)))
                    .then_some((f.view, rect, scale))
            })
    }

    fn finish_tab_drag(&mut self, ctx: &egui::Context) {
        if self.tab_drag.is_none() {
            return;
        }
        // The new native viewport can take focus during the drag.
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.cancel_tab_drag(ctx);
            return;
        }
        let Some((physical, held)) = native_drag_cursor() else {
            self.cancel_tab_drag(ctx);
            return;
        };
        let (target, scale) = native_strip(ctx).unwrap_or((Rect::NOTHING, ctx.pixels_per_point()));
        if let Err(e) = self.advance_tab_pointer(physical, held, target, scale, ctx) {
            self.cancel_tab_drag(ctx);
            self.tabs[self.active].error = e.to_string();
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
        let id = source.id();
        let initial = follow_position(cursor, scale, self.tab_grab.estimate());
        if let DragSource::Main(_) = source {
            if !target.expand2(vec2(10., 7.) * scale).contains(cursor) {
                if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
                    self.detach(index, Some(initial), ctx)?;
                    self.tab_drag = Some(DragSource::TornOff(id));
                }
            }
        } else if let DragSource::Grouped(_) = source {
            if let Some(view) = self.group_origin_outside(id, cursor, ctx) {
                if let Some(tab) = self.take_floating_tab(id, ctx) {
                    self.create_floating(tab, Some(initial), ctx);
                    self.tab_drag = Some(DragSource::TornFrom(id, view));
                }
            }
        } else {
            if let Some(entry) = self.floating.iter_mut().find(|f| f.current().id == id) {
                let view = entry.viewport();
                let key = strip_id(view);
                let child_scale = ctx
                    .data(|d| d.get_temp::<(Rect, f32)>(key))
                    .map_or(scale, |(_, px)| px);
                let child_key = child_tab_id(view);
                let bounds = ctx.data(|d| d.get_temp::<Rect>(child_key));
                let anchor =
                    bounds.map_or_else(|| self.tab_grab.estimate(), |r| self.tab_grab.in_tab(r));
                let pos = follow_position(cursor, child_scale, anchor);
                entry.snap_preview = native_snap_target(cursor).is_some();
                if entry
                    .last_follow_position
                    .is_none_or(|old| old.distance_sq(pos) > 0.2)
                {
                    entry.last_follow_position = Some(pos);
                    ctx.send_viewport_cmd_to(view, ViewportCommand::OuterPosition(pos));
                }
            }
        }
        self.preview_tab_drag(id, cursor, target, scale, ctx);
        ctx.request_repaint_after(Duration::from_millis(16));
        Ok(())
    }

    fn preview_tab_drag(
        &mut self,
        id: u64,
        cursor: Pos2,
        target: Rect,
        scale: f32,
        ctx: &egui::Context,
    ) {
        let Some(source) = self
            .floating
            .iter()
            .find(|f| f.tabs.len() == 1 && f.current().id == id)
        else {
            clear_dock_preview(ctx);
            return;
        };
        let (view, rect, px, tabs, active) = if let Some((view, r, px)) =
            self.floating_target(id, cursor, ctx)
        {
            let dest = self.floating.iter().find(|f| f.view == view).unwrap();
            (view, r, px, &dest.tabs, dest.active)
        } else if target.contains(cursor)
            || (native_snap_target(cursor).is_none() && target.expand(9. * scale).contains(cursor))
        {
            (ViewportId::ROOT, target, scale, &self.tabs, self.active)
        } else {
            clear_dock_preview(ctx);
            return;
        };
        let empty = tabs.len() == 1 && !tabs[0].occupied();
        let area = Rect::from_min_size(Pos2::ZERO, rect.size() / px);
        let x = (cursor.x - rect.left()) / px;
        // Use the unshifted positions so opening the gap cannot change its own hit test.
        let slot = if empty {
            0
        } else {
            TabLayout::new(area, tabs.len(), active).insertion(x)
        };
        let old = dock_preview(ctx).filter(|p| p.id == id && p.view == view);
        if old
            .as_ref()
            .is_some_and(|p| p.slot == slot && p.empty == empty)
        {
            return;
        }
        let preview = DockPreview {
            view,
            id,
            title: source.current().title(),
            slot,
            empty,
            origin_x: x,
            previous_slot: old.map(|p| p.slot),
            started: Instant::now(),
        };
        if preview.previous_slot.is_none() {
            ctx.send_viewport_cmd_to(view, ViewportCommand::Focus);
        }
        ctx.data_mut(|d| d.insert_temp(Id::new(PREVIEW_ID), preview));
        ctx.request_repaint_of(view);
        ctx.request_repaint();
    }

    fn group_origin_outside(
        &self,
        id: u64,
        cursor: Pos2,
        ctx: &egui::Context,
    ) -> Option<ViewportId> {
        let f = self.floating.iter().find(|f| f.index(id).is_some())?;
        let (r, scale) = ctx.data(|d| d.get_temp::<(Rect, f32)>(strip_id(f.view)))?;
        (!r.expand2(vec2(10., 7.) * scale).contains(cursor)).then_some(f.view)
    }

    fn drop_tab(
        &mut self,
        source: DragSource,
        screen: Pos2,
        target: Rect,
        scale: f32,
        ctx: &egui::Context,
    ) -> Result<()> {
        let id = source.id();
        if let Some(f) = self.floating.iter_mut().find(|f| f.index(id).is_some()) {
            f.snap_preview = false;
        }
        if let Some((view, _, _)) = self.floating_target(id, screen, ctx) {
            self.dock_in_window(id, view, ctx);
            clear_dock_preview(ctx);
            return Ok(());
        }
        let snap = native_snap_target(screen);
        let can_dock = target.contains(screen)
            || (snap.is_none() && target.expand(9. * scale).contains(screen));
        if source != DragSource::Main(id) && can_dock {
            if dock_preview(ctx).is_some_and(|p| p.view == ViewportId::ROOT && p.id == id) {
                self.rejoin(id, ctx);
            } else {
                self.animated_rejoin(id, screen, target, scale, ctx);
            }
            clear_dock_preview(ctx);
            return Ok(());
        }
        clear_dock_preview(ctx);
        // Fast releases can skip the intermediate tear-off frame.
        let pos = follow_position(screen, scale, self.tab_grab.estimate());
        match source {
            DragSource::Main(_) => {
                if target.expand2(vec2(10., 7.) * scale).contains(screen) {
                    return Ok(());
                }
                if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
                    self.detach(index, Some(pos), ctx)?;
                }
            }
            DragSource::Grouped(_) => {
                if self.group_origin_outside(id, screen, ctx).is_none() {
                    return Ok(());
                }
                if let Some(tab) = self.take_floating_tab(id, ctx) {
                    self.create_floating(tab, Some(pos), ctx);
                }
            }
            _ => (),
        }
        if let Some(work) = snap {
            self.maximize_floating(id, work, scale, ctx);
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
        if let Some(float) = self.floating.iter().find(|f| f.index(id).is_some()) {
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

    fn maximize_floating(&mut self, id: u64, work: Rect, root_scale: f32, ctx: &egui::Context) {
        if let Some(f) = self.floating.iter_mut().find(|f| f.index(id).is_some()) {
            let key = strip_id(f.viewport());
            let scale = ctx
                .data(|d| d.get_temp::<(Rect, f32)>(key))
                .map_or(root_scale, |(_, scale)| scale);
            // Move to the intended monitor before applying the native maximized state.
            f.pending_maximize = Some(((work.min.to_vec2() + vec2(20., 20.)) / scale).to_pos2());
            ctx.request_repaint();
        }
    }
}
