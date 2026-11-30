// Separate native windows share this process and move the DocumentTab itself, not a PDF path.
struct FloatingTab {
    tab: DocumentTab,
    full: bool,
    initial_position: Option<Pos2>,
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
        for entry in &mut self.floating {
            let id = entry.tab.id;
            let view = entry.viewport();
            let mut builder = ViewportBuilder::default()
                .with_title(entry.tab.title())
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
                if view_ctx.input(|i| i.viewport().close_requested()) {
                    view_ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    requested = Some(Cmd::CloseCurrent);
                    return;
                }
                let cmd_w = view_ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W));
                let captions = [TabLabel::from_tab(&entry.tab, true, false)];
                entry.tab.draw(view_ctx, &captions, 0, &mut entry.full);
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
                    Cmd::DragTab(_) => {
                        if native_strip_visible {
                            self.tab_drag = Some(DragSource::Floating(id));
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
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.tab_drag = None;
            return;
        }
        let Some((physical, held)) = native_drag_cursor() else {
            self.tab_drag = None;
            return;
        };
        if held {
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }
        let source = self.tab_drag.take().unwrap();
        if let Some((target, scale)) = native_strip(ctx) {
            if let Err(e) = self.drop_tab(source, physical, target, scale, ctx) {
                self.tabs[self.active].error = e.to_string();
            }
        }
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
            DragSource::Floating(id) if target.expand(9. * scale).contains(screen) => {
                self.rejoin(id, ctx)
            }
            DragSource::Main(id) if !target.expand2(vec2(14., 20.) * scale).contains(screen) => {
                if let Some(index) = self.tabs.iter().position(|t| t.id == id) {
                    // Use the platform's default placement when coordinates are not available.
                    // The hint is in monitor-scaled points, independent of document page zoom.
                    let location = (screen.to_vec2() / scale - vec2(170., 16.)).to_pos2();
                    self.detach(index, Some(location), ctx)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
