struct RowLayout {
    first: usize,
    sizes: Vec<Vec2>,
    scale: f32,
    zoom: f32,
    content: Vec2,
}
#[derive(Clone, Copy)]
struct VisiblePage {
    number: usize,
    rect: Rect,
}

struct EditPreview {
    source: PreviewPage,
    text: String,
    style: Option<Style>,
    pixels: [usize; 2],
    tile: Option<(Rect, TextureHandle)>,
}
impl EditPreview {
    fn new(document: Document, edit: &Edit) -> Self {
        Self {
            source: PreviewPage::new(document, edit),
            text: String::new(),
            style: None,
            pixels: [0, 0],
            tile: None,
        }
    }
}

#[derive(Clone, Copy)]
struct TextSelection {
    // Page and glyph indices in PDF reading order, inclusive of both ends.
    anchor: (usize, usize),
    end: (usize, usize),
    origin: Option<Pos2>,
    row_end: Option<Pos2>,
}

impl TextSelection {
    fn new(anchor: (usize, usize), end: (usize, usize), origin: Option<Pos2>) -> Self {
        Self {
            anchor,
            end,
            origin,
            row_end: None,
        }
    }
    fn glyphs(self, page: usize, glyphs: &[Glyph]) -> std::borrow::Cow<'_, [Glyph]> {
        if page == self.anchor.0 {
            if let (Some(start), Some(end), Some(anchor)) =
                (self.origin, self.row_end, glyphs.get(self.anchor.1))
            {
                if let Some(row) = visual_row(glyphs, anchor.rect, start, end) {
                    return row;
                }
            }
        }
        let first = self.anchor.min(self.end);
        let last = self.anchor.max(self.end);
        if !(first.0..=last.0).contains(&page) {
            return std::borrow::Cow::Borrowed(&[]);
        }
        let from = if page == first.0 { first.1 } else { 0 };
        let to = if page == last.0 {
            last.1.saturating_add(1).min(glyphs.len())
        } else {
            glyphs.len()
        };
        std::borrow::Cow::Borrowed(glyphs.get(from..to).unwrap_or_default())
    }
}

fn on_visual_row(anchor: Rect, candidate: Rect) -> bool {
    let height = anchor.height();
    let overlap = anchor.bottom().min(candidate.bottom()) - anchor.top().max(candidate.top());
    (anchor.center().y - candidate.center().y).abs() <= (height * 0.53).max(1.5)
        && overlap >= height.min(candidate.height()) * 0.28
}

fn horizontal_drag(anchor: Rect, start: Pos2, end: Pos2) -> bool {
    let travel = (end - start).abs();
    travel.y <= (anchor.height() * 0.65).max(2.5) && travel.x >= travel.y * 1.6
}

fn visual_row(
    glyphs: &[Glyph],
    anchor: Rect,
    start: Pos2,
    end: Pos2,
) -> Option<std::borrow::Cow<'_, [Glyph]>> {
    use std::borrow::Cow;
    if !horizontal_drag(anchor, start, end) {
        return None;
    }
    let left = start.x.min(end.x);
    let right = start.x.max(end.x);
    let mut row: Vec<_> = glyphs
        .iter()
        .enumerate()
        .filter(|(_, g)| {
            g.rect.is_positive()
                && !g.ch.is_whitespace()
                && !g.ch.is_control()
                && g.rect.right() >= left
                && g.rect.left() <= right
                && on_visual_row(anchor, g.rect)
        })
        .collect();
    if row.is_empty() {
        return None;
    }
    // Preserve the original text and spacing for a contiguous, normal PDF line, even in RTL.
    // Tables can interleave the same visual row with unrelated PDF text objects.
    let first = row[0].0;
    let last = row[row.len() - 1].0;
    if last - first + 1 == row.len()
        || (glyphs[first..=last]
            .iter()
            .filter(|g| !g.ch.is_whitespace() && !g.ch.is_control())
            .count()
            == row.len()
            && !glyphs[first..=last]
                .iter()
                .any(|g| matches!(g.ch, '\r' | '\n' | '\u{2028}' | '\u{2029}')))
    {
        return Some(Cow::Borrowed(&glyphs[first..=last]));
    }
    row.sort_by(|a, b| a.1.rect.center().x.total_cmp(&b.1.rect.center().x));
    let mut result: Vec<Glyph> = Vec::with_capacity(row.len());
    let mut prev: Option<(usize, &Glyph)> = None;
    for (i, g) in row {
        if let Some((previous, a)) = prev {
            let gap = g.rect.left() - a.rect.right();
            let between = if previous < i {
                &glyphs[previous + 1..i]
            } else {
                &[]
            };
            let source_space =
                !between.is_empty() && between.iter().all(|g| g.ch == ' ' || g.ch == '\t');
            if source_space || gap > (g.rect.height().min(a.rect.height()) * 0.17).max(1.2) {
                result.push(Glyph {
                    ch: ' ',
                    rect: Rect::NOTHING,
                });
            }
        }
        result.push(g.clone());
        prev = Some((i, g));
    }
    Some(Cow::Owned(result))
}

fn nearest_row_start(glyphs: &[Glyph], start: Pos2, end: Pos2) -> Option<usize> {
    let x_min = start.x.min(end.x);
    let x_max = start.x.max(end.x);
    glyphs
        .iter()
        .enumerate()
        .filter(|(_, g)| {
            !g.ch.is_whitespace()
                && !g.ch.is_control()
                && g.rect.is_positive()
                && g.rect.right() >= x_min
                && g.rect.left() <= x_max
                && start.y >= g.rect.top() - 2.
                && start.y <= g.rect.bottom() + 2.
                && horizontal_drag(g.rect, start, end)
        })
        .min_by(|(_, a), (_, b)| {
            a.rect
                .distance_sq_to_pos(start)
                .total_cmp(&b.rect.distance_sq_to_pos(start))
        })
        .map(|(i, _)| i)
}

fn nearest_glyph(glyphs: &[Glyph], point: Pos2, starting: bool) -> Option<usize> {
    glyphs
        .iter()
        .enumerate()
        .filter(|(_, g)| {
            g.rect.is_positive()
                && !g.ch.is_control()
                && (!starting || g.rect.expand(3.).contains(point))
        })
        .min_by(|(_, a), (_, b)| {
            a.rect
                .distance_sq_to_pos(point)
                .total_cmp(&b.rect.distance_sq_to_pos(point))
        })
        .map(|(i, _)| i)
}

struct OcrDrag {
    page: usize,
    start: Pos2,
    end: Pos2,
    result: std::sync::mpsc::Receiver<Result<Vec<Glyph>>>,
}

const SELECTION_COLOR: Color32 = Color32::from_rgba_premultiplied(19, 48, 84, 90);

pub(super) fn selection_bands(glyphs: &[Glyph]) -> Vec<Rect> {
    let mut bands = Vec::new();
    // PDFium supplies line breaks in reading order, even when they have no glyph box.
    for line in glyphs.split(|g| matches!(g.ch, '\r' | '\n' | '\u{2028}' | '\u{2029}')) {
        let mut band = Rect::NOTHING;
        let mut previous = Rect::NOTHING;
        for rect in line.iter().map(|g| g.rect).filter(Rect::is_positive) {
            // Bridge normal spacing, but leave the gutter between separate columns clear.
            let gap = previous.size().max_elem().max(rect.size().max_elem()) * 2.;
            if previous.is_positive() && !previous.expand(gap).intersects(rect) {
                bands.push(band);
                band = Rect::NOTHING;
            }
            band = band.union(rect);
            previous = rect;
        }
        if band.is_positive() {
            bands.push(band);
        }
    }
    bands
}
impl RowLayout {
    fn limit(&self, viewport: Rect) -> Vec2 {
        ((self.content - viewport.size()) * 0.5).max(Vec2::ZERO)
    }
    fn visible_pages(&self, viewport: Rect, pan: Vec2, pixels_per_point: f32) -> Vec<VisiblePage> {
        let mut pages = Vec::with_capacity(self.sizes.len());
        let mut x = viewport.center().x + pan.x - self.content.x * 0.5;
        for (i, size) in self.sizes.iter().enumerate() {
            let size = *size * self.scale;
            let origin = pos2(x, viewport.center().y + pan.y - size.y * 0.5);
            let rect = Rect::from_min_size(
                origin.round_to_pixels(pixels_per_point),
                size.round_to_pixels(pixels_per_point),
            );
            if viewport.intersect(rect).is_positive() {
                pages.push(VisiblePage {
                    number: self.first + i,
                    rect,
                });
            }
            x += size.x + 10.;
        }
        pages
    }
}
impl DocumentTab {
    fn apply_blur(&mut self, page: usize, rect: Rect) -> Result<()> {
        self.doc
            .as_mut()
            .context("PDF를 먼저 여세요.")?
            .blur(page, rect)?;
        self.invalidate();
        self.blur_applied = true;
        Ok(())
    }
    fn start_ocr_drag(&mut self, page: usize, start: Pos2) -> Result<()> {
        if self.ocr_empty.contains(&page) || !self.session()?.doc.extractable() {
            return Ok(());
        }
        if let Some(job) = &mut self.ocr {
            if job.page == page {
                job.start = start;
                job.end = start;
                return Ok(());
            }
        }
        let page_doc = self.session()?.doc.page(page)?;
        let size = page_doc.size;
        let bitmap = page_doc.render(3_f32.min(3000. / size.max_elem()))?;
        drop(page_doc);
        let (tx, result) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("simplepdf-ocr".into())
            .spawn(move || {
                let _ = tx.send(crate::ocr::recognize(bitmap, size));
            })?;
        self.ocr = Some(OcrDrag {
            page,
            start,
            end: start,
            result,
        });
        Ok(())
    }
    fn poll_ocr_drag(&mut self, ctx: &egui::Context) -> Result<()> {
        use std::sync::mpsc::TryRecvError;
        let Some(job) = &self.ocr else {
            return Ok(());
        };
        let result = match job.result.try_recv() {
            Ok(v) => v,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(45));
                return Ok(());
            }
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("텍스트 인식이 중단됐습니다.")),
        };
        let job = self.ocr.take().unwrap();
        let glyphs = result?;
        if glyphs.is_empty() {
            self.ocr_empty.insert(job.page);
            return Ok(());
        }
        self.ensure_layout(job.page)?;
        let layout = self.layouts.get_mut(&job.page).unwrap();
        layout.glyphs = glyphs;
        if self.find.open {
            self.find.scan = 0;
            self.find.found.clear();
            self.find.active = 0;
        }
        if let (Some(a), Some(b)) = (
            nearest_glyph(&layout.glyphs, job.start, true)
                .or_else(|| nearest_row_start(&layout.glyphs, job.start, job.end)),
            nearest_glyph(&layout.glyphs, job.end, false),
        ) {
            let mut selection = TextSelection::new((job.page, a), (job.page, b), Some(job.start));
            selection.row_end = Some(job.end);
            self.selection = Some(selection);
        }
        ctx.request_repaint();
        Ok(())
    }
    fn selection_endpoint(
        &mut self,
        pages: &[VisiblePage],
        pointer: Option<Pos2>,
        starting: bool,
    ) -> Result<Option<(usize, usize)>> {
        let Some(pos) = pointer else {
            return Ok(None);
        };
        let Some(page) = pages.iter().min_by(|a, b| {
            a.rect
                .distance_sq_to_pos(pos)
                .total_cmp(&b.rect.distance_sq_to_pos(pos))
        }) else {
            return Ok(None);
        };
        if starting && !page.rect.intersect(self.view).contains(pos) {
            return Ok(None);
        }
        self.ensure_layout(page.number)?;
        let point = ((pos - page.rect.min) / self.scale).to_pos2();
        Ok(
            nearest_glyph(&self.layouts[&page.number].glyphs, point, starting)
                .map(|i| (page.number, i)),
        )
    }
    fn copy_selection(&mut self, ctx: &egui::Context) -> Result<()> {
        let Some(selection) = self.selection else {
            return Ok(());
        };
        ensure!(
            self.session()?.doc.extractable(),
            "이 PDF는 텍스트 복사 권한이 제한되어 있습니다."
        );
        let mut pages = Vec::new();
        for page in
            selection.anchor.0.min(selection.end.0)..=selection.anchor.0.max(selection.end.0)
        {
            self.ensure_layout(page)?;
            let text: String = selection
                .glyphs(page, &self.layouts[&page].glyphs)
                .iter()
                .map(|g| g.ch)
                .filter(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
                .collect();
            pages.push(text);
        }
        ctx.copy_text(pages.join("\n"));
        Ok(())
    }
    fn search_step(&mut self, delta: isize) -> Result<()> {
        if self.find.found.is_empty() {
            return Ok(());
        }
        self.find.active =
            (self.find.active as isize + delta).rem_euclid(self.find.found.len() as isize) as usize;
        let (p, boxes) = &self.find.found[self.find.active];
        self.dest(Destination {
            page: *p,
            point: boxes
                .first()
                .map(|rect| DestinationPoint::Display(rect.center())),
        })
    }
    fn search_ui(&mut self, ctx: &egui::Context) -> Result<()> {
        let width = (self.view.width() - 33.).clamp(146., 344.);
        Area::new(Id::new(("find_overlay", self.id)))
            .order(Order::Foreground)
            .fixed_pos(pos2(self.view.right() - width - 19., self.view.top() + 7.))
            .show(ctx, |ui| {
                Frame::popup(ui.style()).inner_margin(5).show(ui, |ui| {
                    let mut changed = false;
                    ui.horizontal(|ui| {
                        let res = ui.add(
                            TextEdit::singleline(&mut self.find.query)
                                .return_key(None)
                                .id(Id::new(("search_entry", self.id)))
                                .hint_text("문서 검색")
                                .desired_width((width - 154.).max(32.)),
                        );
                        if self.find.focus {
                            res.request_focus();
                            self.find.focus = false
                        }
                        changed = res.changed();
                        if width > 240. {
                            ui.label(format!(
                                "{} / {}",
                                if self.find.found.is_empty() {
                                    0
                                } else {
                                    self.find.active + 1
                                },
                                self.find.found.len()
                            ));
                        }
                        if icon(ui, "prev", "이전 결과", false).clicked() {
                            if let Err(e) = self.search_step(-1) {
                                self.error = e.to_string()
                            }
                        }
                        if icon(ui, "next", "다음 결과", false).clicked() {
                            if let Err(e) = self.search_step(1) {
                                self.error = e.to_string()
                            }
                        }
                        if icon(ui, "close", "검색 닫기", false).clicked() {
                            self.find.open = false
                        }
                    });
                    if ui
                        .checkbox(&mut self.find.options.match_case, "대소문자 구분")
                        .changed()
                    {
                        changed = true;
                        ui.memory_mut(|m| m.request_focus(Id::new(("search_entry", self.id))));
                    }
                    if changed {
                        self.find.scan = 0;
                        self.find.found.clear();
                        self.find.active = 0;
                        self.find.deadline = Instant::now() + Duration::from_millis(160);
                    }
                });
            });
        if !self.find.query.trim().is_empty() && self.find.scan < self.count() {
            if Instant::now() < self.find.deadline {
                ctx.request_repaint_after(
                    self.find.deadline.saturating_duration_since(Instant::now()),
                );
                return Ok(());
            }
            let start = Instant::now();
            let initial = self.find.found.is_empty();
            while self.find.scan < self.count() {
                let idx = self.find.scan;
                let layout = self.session()?.doc.page(idx)?.layout()?;
                for boxes in session::hits(&layout.glyphs, &self.find.query, self.find.options) {
                    self.find.found.push((idx, boxes))
                }
                self.find.scan += 1;
                if start.elapsed() > Duration::from_millis(8) {
                    break;
                }
            }
            if initial && !self.find.found.is_empty() {
                self.search_step(0)?
            }
            if self.find.scan < self.count() {
                ctx.request_repaint()
            }
        }
        Ok(())
    }
    /// Keyboard navigation belongs to the page, never an editor, menu or tab-focused control.
    fn canvas_keys(&self, ctx: &egui::Context) -> bool {
        self.doc.is_some()
            && self.edit.is_none()
            && self.job.is_none()
            && self.prompt.is_none()
            && self.error.is_empty()
            && !self.font_picker
            && ctx.memory(|m| {
                !m.any_popup_open() && m.focused().is_none_or(|id| id == self.canvas_id())
            })
    }

    fn document_keys(&mut self, ctx: &egui::Context) -> Result<()> {
        if !self.canvas_keys(ctx) {
            return Ok(());
        }
        // Classify each press by its own modifiers, not the last state of the frame:
        // rapid repeats or down/up direction changes may be delivered in a single frame.
        let events = ctx.input_mut(|i| {
            let mut actions = Vec::new();
            i.events.retain(|e| {
                if let Event::Key {
                    key,
                    pressed: true,
                    modifiers: m,
                    ..
                } = e
                {
                    let command = m.command || m.ctrl;
                    if !m.alt
                        && !m.mac_cmd
                        && match key {
                            Key::PageUp | Key::PageDown | Key::Home | Key::End => !m.shift,
                            Key::Space => !command,
                            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight => {
                                !command && !m.shift
                            }
                            Key::Plus | Key::Equals => command,
                            Key::Minus => command && !m.shift,
                            _ => false,
                        }
                    {
                        actions.push((*key, m.shift));
                        return false;
                    }
                }
                true
            });
            actions
        });
        for (key, shift) in events {
            match key {
                Key::Home | Key::End => {
                    let first = key == Key::Home;
                    self.go(if first {
                        0
                    } else {
                        self.count().saturating_sub(1)
                    })?;
                    if self.view.is_positive() {
                        let limit = self
                            .row_layout(self.page / self.group_size(), self.view)?
                            .limit(self.view);
                        self.pan = vec2(limit.x, if first { limit.y } else { -limit.y });
                    }
                }
                Key::PageUp | Key::PageDown => {
                    self.keyboard_page(if key == Key::PageUp { -1 } else { 1 })?
                }
                Key::Plus | Key::Equals => self.change_zoom(self.zoom * 1.25),
                Key::Minus => self.change_zoom(self.zoom / 1.25),
                Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::Space => {
                    if !self.view.is_positive() {
                        continue;
                    }
                    let limits = self
                        .row_layout(self.page / self.group_size(), self.view)?
                        .limit(self.view);
                    let backward = key == Key::ArrowUp
                        || key == Key::ArrowLeft
                        || (key == Key::Space && shift);
                    let dir = if backward { -1 } else { 1 };
                    if matches!(key, Key::ArrowLeft | Key::ArrowRight) && limits.x > 0. {
                        self.pan.x = (self.pan.x - dir as f32 * 54.).clamp(-limits.x, limits.x);
                    } else if matches!(key, Key::ArrowLeft | Key::ArrowRight) {
                        self.keyboard_page(dir)?;
                    } else {
                        let distance = if key == Key::Space {
                            self.view.height() * 0.9
                        } else {
                            54.
                        };
                        let old = self.pan.y.clamp(-limits.y, limits.y);
                        self.pan.y = (old - dir as f32 * distance).clamp(-limits.y, limits.y);
                        if self.pan.y == old {
                            self.keyboard_page(dir)?;
                        }
                    }
                }
                _ => unreachable!(),
            }
            ctx.request_repaint();
        }
        Ok(())
    }

    fn keyboard_page(&mut self, dir: isize) -> Result<()> {
        let group = self.group_size();
        let row = self.page / group;
        let next = row
            .saturating_add_signed(dir)
            .min(self.count().saturating_sub(1) / group);
        if row != next {
            self.go(next * group)?;
            if self.view.is_positive() {
                let limits = self.row_layout(next, self.view)?.limit(self.view);
                self.pan = vec2(limits.x, if dir > 0 { limits.y } else { -limits.y });
            }
        }
        Ok(())
    }

    fn shortcuts(&mut self, ctx: &egui::Context, full: &mut bool) -> Result<()> {
        if self.workspace_open() {
            return Ok(());
        }
        let key = |k| ctx.input(|i| i.key_pressed(k));
        let m = ctx.input(|i| i.modifiers);
        if (self.composing && ctx.memory(|m| m.has_focus(Id::new(("inline_text", self.id)))))
            || ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Ime(_))))
        {
            return Ok(());
        }
        if self.props
            && self.font_picker
            && self.edit.is_some()
            && self.prompt.is_none()
            && self.error.is_empty()
            && (key(Key::Escape) || key(Key::Enter))
        {
            return Ok(());
        }
        if key(Key::Escape) {
            if self.prompt.is_some() {
                self.cancel_prompt();
            } else if self.edit.is_some() {
                self.cancel_edit()
            } else if self.drag.take().is_some() || self.ocr.take().is_some() {
                ctx.request_repaint();
            } else if self.mode == Mode::Blur {
                self.choose_mode(Mode::View)?;
            } else if self.find.open {
                self.find.open = false
            } else if self.selection.take().is_some() {
                ctx.request_repaint()
            } else if *full {
                *full = false;
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false))
            }
            return Ok(());
        }
        if self.prompt.is_some() || !self.error.is_empty() {
            return Ok(());
        }
        if self.mode == Mode::View
            && m.command
            && !m.shift
            && !m.alt
            && key(Key::A)
            && self.canvas_keys(ctx)
        {
            self.selection = Some(TextSelection::new(
                (0, 0),
                // Clamp against each page's glyph count lazily; blank trailing pages are allowed.
                (self.count() - 1, usize::MAX),
                None,
            ));
            ctx.memory_mut(|mem| mem.request_focus(self.canvas_id()));
            return Ok(());
        }
        if self.mode == Mode::View
            && self.selection.is_some()
            && ctx.memory(|m| m.has_focus(self.canvas_id()))
            && (ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy)))
                || (m.command && key(Key::C)))
        {
            return self.copy_selection(ctx);
        }
        if key(Key::F11) {
            *full = !*full;
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(*full))
        }
        if m.command && key(Key::F) {
            self.execute(Cmd::Search)?;
            return Ok(());
        }
        if self.find.open
            && (key(Key::F3)
                || (key(Key::Enter)
                    && ctx.memory(|m| m.has_focus(Id::new(("search_entry", self.id))))))
        {
            self.search_step(if m.shift { -1 } else { 1 })?;
            return Ok(());
        }
        if self.edit.is_some()
            && key(Key::Enter)
            && (m.command
                || (self.mode == Mode::Edit
                    && !m.shift
                    && ctx.memory(|m| m.has_focus(Id::new(("inline_text", self.id))))))
        {
            self.commit()?;
            return Ok(());
        }
        self.document_keys(ctx)?;
        if m.alt {
            return Ok(());
        }
        if m.command {
            if key(Key::N) && !m.shift {
                self.cmd = Some(Cmd::New)
            } else if key(Key::O) {
                self.cmd = Some(Cmd::Open)
            } else if key(Key::S) {
                self.cmd = Some(Cmd::Save)
            } else if key(Key::B) {
                self.book = !self.book
            } else if key(Key::D) {
                if m.shift && self.doc.is_some() {
                    self.cmd = Some(Cmd::Security);
                } else if !m.shift {
                    self.cmd = Some(Cmd::Bookmark(None));
                }
            } else if key(Key::P) && m.shift {
                self.props = !self.props
            } else if key(Key::P) && self.doc.is_some() {
                self.cmd = Some(Cmd::Print)
            } else if (key(Key::L) || key(Key::G)) && !m.shift && self.doc.is_some() {
                ctx.memory_mut(|m| m.request_focus(Id::new(("page_entry", self.id))))
            } else if key(Key::Num2) {
                self.cmd = Some(Cmd::Spread)
            } else if key(Key::Num9) || key(Key::Num1) {
                self.cmd = Some(Cmd::Fit)
            } else if key(Key::Num0) {
                self.cmd = Some(Cmd::Width)
            } else if self.canvas_keys(ctx) {
                if key(Key::Z) {
                    self.cmd = Some(if m.shift { Cmd::Redo } else { Cmd::Undo })
                } else if key(Key::Y) {
                    self.cmd = Some(Cmd::Redo)
                }
            }
        } else if self.canvas_keys(ctx) {
            for (k, mode) in [
                (Key::V, Mode::View),
                (Key::E, Mode::Edit),
                (Key::T, Mode::Text),
                (Key::U, Mode::Blur),
                (
                    Key::I,
                    if m.shift {
                        Mode::AddImage
                    } else {
                        Mode::EditImage
                    },
                ),
            ] {
                if key(k) {
                    self.choose_mode(mode)?
                }
            }
        }
        Ok(())
    }
    fn ensure_layout(&mut self, p: usize) -> Result<()> {
        if !self.layouts.contains_key(&p) {
            let s = self.session()?;
            let page = s.doc.page(p)?;
            let layout = page.layout()?;
            let toc = session::inferred(&layout, page.size.y, &s.doc, &s.bookmarks);
            drop(page);
            if self.layouts.len() > 24 {
                self.layouts.clear();
                self.toc.clear()
            }
            self.toc.insert(p, toc);
            self.layouts.insert(p, layout);
        }
        Ok(())
    }
    fn begin_edit(&mut self, p: usize, point: Pos2, rect: Option<Rect>) -> Result<()> {
        self.commit()?;
        self.ensure_layout(p)?;
        let mut runs = if rect.is_some() {
            vec![]
        } else {
            session::edit_paragraph(&self.layouts[&p], point)
        };
        let mut expanded = None;
        if rect.is_none()
            && runs.is_empty()
            && self.layouts[&p]
                .graphics
                .iter()
                .any(|(_, r, t)| *t == 5 && r.contains(point))
            && self.layouts[&p]
                .glyphs
                .iter()
                .any(|g| g.rect.expand(2.).contains(point))
        {
            let s = self.session()?;
            let bytes = std::sync::Arc::new(crate::forms::page_copy(s.bytes(), &s.password, p)?);
            let doc = Document::open(bytes.clone(), &s.password)?;
            // A page with unsupported transparency or clipping must keep its original appearance.
            let original = s.doc.page(p)?.render(1.)?;
            let normalized = doc.page(p)?.render(1.)?;
            ensure!(
                original == normalized,
                "이 양식의 투명도 또는 자르기 영역을 유지하면서 문구를 변경할 수 없습니다."
            );
            runs = session::edit_paragraph(&doc.page(p)?.layout()?, point);
            self.edit_base = Some(bytes);
            expanded = Some(doc);
        }
        if rect.is_none() && runs.is_empty() {
            self.edit_base = None;
            return Ok(());
        }
        let rect = rect.unwrap_or_else(|| runs.iter().fold(Rect::NOTHING, |b, r| b.union(r.rect)));
        let style = Style {
            size: runs.first().map(|r| r.size).unwrap_or(12.),
            rgb: runs.first().map(|r| r.rgb).unwrap_or([0, 0, 0]),
            font: None,
        };
        self.editor_font = None;
        self.refresh_editor_font = true;
        if !runs.is_empty() {
            let doc = expanded.as_ref().unwrap_or(&self.session()?.doc);
            let page = doc.page(p)?;
            page.measure_edit_runs(&mut runs)?;
        }
        self.inline_lines = run_lines(&runs).map(InlineLine::from_runs).collect();
        if let Some(first) = runs.first() {
            let right = if self.inline_lines.len() > 1 {
                rect.right() + first.em() * 0.15
            } else {
                let layout = &self.layouts[&p];
                let page_width = self.session()?.doc.page(p)?.size.x;
                let text_limit = layout
                    .runs
                    .iter()
                    .filter(|other| other.rect.left() > rect.right() && first.same_line(other))
                    .map(|other| other.rect.left() - 1.);
                let rule_limit = layout
                    .rules
                    .iter()
                    .filter(|(a, b)| {
                        (a.x - b.x).abs() < 0.5
                            && a.x > rect.right()
                            && (a.y.min(b.y)..=a.y.max(b.y)).contains(&rect.center().y)
                    })
                    .map(|(a, _)| a.x - 1.);
                text_limit
                    .chain(rule_limit)
                    .fold(page_width - 1., f32::min)
                    .max(rect.right())
            };
            self.paragraph = Some(InlineParagraph::new(&self.inline_lines, first.em(), right));
        }
        self.cursor_at = Some(InlineLine::cursor_at(&self.inline_lines, point));
        self.font_picker = false;
        self.chosen_face.clear();
        self.page = p;
        self.page_text = (p + 1).to_string();
        let edit = Edit {
            page: p,
            text: self
                .paragraph
                .as_ref()
                .map(|p| p.original.clone())
                .unwrap_or_default(),
            runs,
            rect,
            style,
        };
        if !edit.runs.is_empty() {
            let source = match expanded {
                Some(doc) => doc,
                None => self.session()?.edit_source(None)?,
            };
            self.edit_preview = Some(EditPreview::new(source, &edit));
        }
        self.edit = Some(edit);
        self.edit_focus = true;
        Ok(())
    }
    fn inline(
        &mut self,
        ui: &mut Ui,
        p: usize,
        page_rect: Rect,
        scale: f32,
        active: bool,
    ) -> Result<()> {
        let Some(e) = self.edit.as_mut().filter(|e| e.page == p) else {
            return Ok(());
        };
        let mut r = Rect::from_min_max(
            page_rect.min + e.rect.min.to_vec2() * scale,
            page_rect.min + e.rect.max.to_vec2() * scale,
        );
        let guides = self.inline_lines.as_slice();
        let mut origin = e.rect.min;
        for line in guides {
            origin.x = origin.x.min(line.stops[0]);
            origin.y = origin.y.min(line.bounds.top());
        }
        r.min = page_rect.min + origin.to_vec2() * scale;
        let family = FontFamily::Name("PDFInline".into());
        if std::mem::take(&mut self.refresh_editor_font) {
            if let Some(font) = &self.editor_font {
                let mut defs = self.base_fonts.clone();
                defs.font_data.insert("PDFInline".into(), font.clone());
                let mut names = vec!["PDFInline".into()];
                names.extend(defs.families[&FontFamily::Proportional].clone());
                defs.families.insert(family.clone(), names);
                ui.ctx().set_fonts(defs);
            }
        }
        let family =
            if self.editor_font.is_some() && ui.ctx().fonts(|f| f.families().contains(&family)) {
                family
            } else {
                FontFamily::Proportional
            };
        let transform = e
            .runs
            .first()
            .map(|r| r.matrix.c.hypot(r.matrix.d))
            .unwrap_or(1.);
        let font = FontId::new((e.style.size * transform * scale).clamp(1., 512.), family);
        let id = Id::new(("inline_text", self.id));
        if let Some(at) = self.cursor_at.take_if(|_| active) {
            let mut state = egui::text_edit::TextEditState::default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(
                    egui::text::CCursor::new(at),
                )));
            state.store(ui.ctx(), id);
        }
        let focus_field = active && std::mem::take(&mut self.edit_focus);
        if focus_field {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let step = if e.runs.is_empty() {
            0.
        } else {
            line_step(&e.runs)
        };
        let ratio = e
            .runs
            .first()
            .map_or(1., |first| e.style.size / first.size.max(0.01));
        let [red, green, blue] = e.style.rgb;
        let ink = Color32::from_rgb(red, green, blue);
        let paragraph = self.paragraph.as_ref();
        if !active {
            if paragraph.is_some() {
                return Ok(());
            }
            let galley = inline_galley(
                ui,
                &e.text,
                &font,
                guides,
                origin,
                scale,
                ratio,
                step,
                if paragraph.is_some() {
                    f32::INFINITY
                } else {
                    r.width()
                },
                paragraph,
            );
            if self.has_pending_edit() {
                ui.painter()
                    .with_clip_rect(ui.clip_rect().intersect(page_rect))
                    .add(Shape::galley_with_override_text_color(r.min, galley, ink));
            }
            return Ok(());
        }
        if !ui.memory(|m| m.has_focus(id)) {
            self.composing = false;
        } else {
            ui.input(|i| {
                for event in &i.events {
                    match event {
                        Event::Ime(egui::ImeEvent::Preedit(mark)) => {
                            self.composing = !mark.is_empty()
                        }
                        Event::Ime(egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled)
                        | Event::PointerButton { pressed: true, .. } => self.composing = false,
                        _ => {}
                    }
                }
            });
        }
        let mut plain = None;
        let mut layouter = |ui: &Ui, text: &str, wrap: f32| {
            let wrap = if guides.is_empty() {
                wrap
            } else {
                f32::INFINITY
            };
            let galley = inline_galley(
                ui, text, &font, guides, origin, scale, ratio, step, wrap, paragraph,
            );
            plain = Some(galley.clone());
            galley
        };
        let mut field = TextEdit::multiline(&mut e.text)
            .id(id)
            .margin(Margin::ZERO)
            .frame(false)
            .desired_rows(1)
            .vertical_align(Align::Min)
            .font(if guides.is_empty() {
                font.clone()
            } else {
                FontId::proportional(1.)
            })
            .layouter(&mut layouter)
            .text_color(Color32::TRANSPARENT)
            .desired_width(r.width());
        if !guides.is_empty() {
            field = field.return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
        }
        let draft_text = ui.painter().add(Shape::Noop);
        let output = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(r)
                    .layout(egui::Layout::top_down(Align::Min)),
                |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(page_rect));
                    ui.visuals_mut().text_cursor.preview = false;
                    ui.visuals_mut().text_cursor.stroke = Stroke::new(1_f32, ink);
                    ui.visuals_mut().selection.bg_fill = if self.composing {
                        Color32::TRANSPARENT
                    } else {
                        Color32::from_black_alpha(38)
                    };
                    field.show(ui)
                },
            )
            .inner;
        // A quick click may deliver press and release together. The canvas owned
        // that click before this field existed, so grant focus after hit testing too.
        if focus_field && !output.response.has_focus() {
            output.response.request_focus();
            ui.ctx().request_repaint();
        }
        if self.paragraph.is_none() && self.has_pending_edit() {
            // Use the widget's current layout, including IME and horizontal caret scrolling.
            // The transparent field still paints its selection and caret over the PDF.
            let galley = plain.unwrap();
            ui.painter()
                .with_clip_rect(output.text_clip_rect.intersect(page_rect))
                .set(
                    draft_text,
                    Shape::galley_with_override_text_color(output.galley_pos, galley, ink),
                );
        }
        Ok(())
    }
    fn edit_tile(
        &mut self,
        ctx: &egui::Context,
        page: usize,
        pixels: [usize; 2],
    ) -> Result<Option<(Rect, TextureId)>> {
        let Some(edit) = self
            .edit
            .as_ref()
            .filter(|e| e.page == page && !e.runs.is_empty())
        else {
            return Ok(None);
        };
        if !self.has_pending_edit() {
            return Ok(None);
        }
        // Large virtual page coordinates are safe for clipped display tiles.
        // The edit preview can span an entire selected paragraph.
        let pixels = raster_dimensions(vec2(pixels[0] as f32, pixels[1] as f32), 16_384);
        if self.edit_preview.is_none() {
            self.edit_preview = Some(EditPreview::new(
                self.session()?.edit_source(self.edit_base.as_ref())?,
                edit,
            ));
        }
        let cached = self.edit_preview.as_ref().unwrap();
        if cached.text != edit.text
            || cached.style.as_ref() != Some(&edit.style)
            || cached.pixels != pixels
        {
            let physical = self.physical_edit(edit);
            let cache = self.edit_preview.as_mut().unwrap();
            cache.tile = if let Some((origin, bitmap)) = cache.source.render(&physical, pixels)? {
                let size = [bitmap.width() as usize, bitmap.height() as usize];
                let image = ColorImage::from_rgba_unmultiplied(size, bitmap.as_raw());
                let texture = if let Some((_, mut t)) = cache.tile.take() {
                    t.set(image, TextureOptions::LINEAR);
                    t
                } else {
                    ctx.load_texture("PDF text preview", image, TextureOptions::LINEAR)
                };
                let full = vec2(pixels[0] as f32, pixels[1] as f32);
                let rect = Rect::from_min_size(
                    (vec2(origin[0] as f32, origin[1] as f32) / full).to_pos2(),
                    vec2(size[0] as f32, size[1] as f32) / full,
                );
                Some((rect, texture))
            } else {
                None
            };
            cache.text.clone_from(&edit.text);
            cache.style = Some(edit.style.clone());
            cache.pixels = pixels;
        }
        Ok(self
            .edit_preview
            .as_ref()
            .unwrap()
            .tile
            .as_ref()
            .map(|(area, t)| (*area, t.id())))
    }
    fn page_pictures(&mut self, page: usize) -> Result<&[crate::pictures::Picture], &str> {
        if !self.pictures.contains_key(&page) {
            let found = (|| -> Result<Vec<crate::pictures::Picture>> {
                let session = self.doc.as_ref().context("문서")?;
                if self.picture_source.is_none() {
                    self.picture_source =
                        Some(crate::pictures::open(session.bytes(), &session.password)?);
                }
                crate::pictures::placements(
                    self.picture_source.as_ref().unwrap(),
                    page,
                    &session.doc.page(page)?,
                )
            })();
            self.pictures.insert(
                page,
                found.map_err(|e| format!("이 페이지의 이미지 위치를 읽을 수 없습니다. {e}")),
            );
        }
        self.pictures[&page].as_deref().map_err(String::as_str)
    }
    fn pick_image(title: &str) -> Result<Option<image::DynamicImage>> {
        rfd::FileDialog::new()
            .set_title(title)
            .add_filter("이미지", &["png", "jpg", "jpeg", "bmp", "tif", "tiff"])
            .pick_file()
            .map(image::open)
            .transpose()
            .map_err(Into::into)
    }
    fn group_size(&self) -> usize {
        if self.spread {
            2
        } else {
            1
        }
    }

    fn row_layout(&mut self, row: usize, viewport: Rect) -> Result<RowLayout> {
        self.row_layout_with_zoom(row, viewport, None)
    }

    fn row_layout_with_zoom(
        &mut self,
        row: usize,
        viewport: Rect,
        zoom_override: Option<f32>,
    ) -> Result<RowLayout> {
        let group = self.group_size();
        let first = row * group;
        if !self.page_sizes.contains_key(&first) {
            if let Some(worker) = &self.render_worker {
                self.page_sizes.extend(worker.take_sizes());
            }
        }
        let mut sizes = Vec::with_capacity(group);
        for number in first..(first + group).min(self.count()) {
            let size = if let Some(editor) = &mut self.hwpx {
                editor.paper_size(number)?
            } else if let Some(size) = self.page_sizes.get(&number) {
                *size
            } else {
                let size = self.session()?.doc.page_size(number)?;
                self.page_sizes.insert(number, size);
                size
            };
            sizes.push(size);
        }
        let gap = if sizes.len() > 1 { 10. } else { 0. };
        let w = sizes.iter().map(|s| s.x).sum::<f32>();
        let h = sizes.iter().map(|s| s.y).fold(0., f32::max);
        let width_scale = (viewport.width() - gap - 12.).max(1.) / w;
        let fit = width_scale
            .min((viewport.height() - 8.).max(1.) / h)
            .max(0.001);
        let zoom = if let Some(z) = zoom_override {
            z
        } else if self.width_fit {
            width_scale / fit
        } else {
            self.zoom
        };
        let scale = zoom * fit;
        Ok(RowLayout {
            first,
            sizes,
            scale,
            zoom,
            content: vec2(w * scale + gap, h * scale),
        })
    }
    fn wheel(&mut self, ctx: &egui::Context, viewport: Rect) -> Result<()> {
        if !ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| viewport.contains(p))) {
            return Ok(());
        }
        let group = self.group_size();
        for event in ctx.input(|i| i.events.clone()) {
            let Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } = event
            else {
                continue;
            };
            if modifiers.ctrl || modifiers.command {
                let steps = match unit {
                    MouseWheelUnit::Point => delta.y / 50.,
                    _ => delta.y,
                }
                .clamp(-5., 5.);
                self.change_zoom(self.zoom * 1.30f32.powf(steps));
                continue;
            }
            let row = self.page / group;
            let last_row = self.count().saturating_sub(1) / group;
            let bound = self.row_layout(row, viewport)?.limit(viewport);
            if modifiers.shift {
                let distance = match unit {
                    MouseWheelUnit::Point => 1.,
                    MouseWheelUnit::Line => 54.,
                    MouseWheelUnit::Page => viewport.width() * 0.9,
                };
                self.pan.x = (self.pan.x + (delta.x + delta.y) * distance).clamp(-bound.x, bound.x);
                continue;
            }
            let pixels = delta
                * match unit {
                    MouseWheelUnit::Point => 1.,
                    MouseWheelUnit::Line => 54.,
                    MouseWheelUnit::Page => viewport.height() * 0.9,
                };
            self.pan.x = (self.pan.x + pixels.x).clamp(-bound.x, bound.x);
            if delta.y == 0. {
                continue;
            }
            self.quality = Instant::now() + Duration::from_millis(24);
            if bound.y <= f32::EPSILON {
                let steps = match unit {
                    MouseWheelUnit::Point => -delta.y / viewport.height().max(1.),
                    _ => -delta.y,
                };
                // Keep fractional wheel input between events; only whole rows are painted.
                let position = (row as f64 + self.wheel_fraction + f64::from(steps))
                    .clamp(0., last_row as f64);
                let target = position.round() as usize;
                if target != row {
                    self.commit()?;
                    let target = target.min(self.count().saturating_sub(1) / group);
                    self.page = target * group;
                    self.page_text = (self.page + 1).to_string();
                    self.pending_dest = None;
                    let next_limit = self.row_layout(target, viewport)?.limit(viewport);
                    self.pan.y = if target > row {
                        next_limit.y
                    } else {
                        -next_limit.y
                    };
                    ctx.request_repaint();
                }
                self.wheel_fraction = position - target as f64;
            } else {
                self.wheel_fraction = 0.;
                let old = self.pan.y.clamp(-bound.y, bound.y);
                self.pan.y = (old + pixels.y).clamp(-bound.y, bound.y);
                if self.pan.y != old {
                    continue;
                }
                let down = pixels.y < 0.;
                let next = row
                    .saturating_add_signed(if down { 1 } else { -1 })
                    .min(last_row);
                if next != row {
                    self.go(next * group)?;
                    let edge = self
                        .row_layout(self.page / group, viewport)?
                        .limit(viewport)
                        .y;
                    self.pan.y = if down { edge } else { -edge };
                }
            }
        }
        Ok(())
    }
    fn canvas_id(&self) -> Id {
        Id::new(("pdf_canvas", self.id))
    }

    fn touch_surface(&mut self, page: usize) {
        if let Some(pos) = self.surface_order.iter().position(|p| *p == page) {
            self.surface_order.remove(pos);
        }
        self.surface_order.push(page);
    }

    fn trim_surface_cache(&mut self, page_rects: &[VisiblePage], first: usize, group: usize) {
        const OFFSCREEN_BUDGET: usize = 256 * 1024 * 1024;
        for v in page_rects {
            self.touch_surface(v.number);
        }
        let mut keep: HashSet<usize> = page_rects.iter().map(|v| v.number).collect();
        let mut candidates: Vec<usize> = self
            .surfaces
            .keys()
            .copied()
            .filter(|p| !keep.contains(p))
            .collect();
        // Keep adjacent pages first, then nearby background-restored pages and recently viewed pages.
        candidates.sort_by_key(|p| {
            let adjacent = p.abs_diff(first) <= group;
            let distance = p.abs_diff(first);
            let recency = self
                .surface_order
                .iter()
                .rposition(|q| q == p)
                .unwrap_or(0);
            (
                std::cmp::Reverse(adjacent),
                distance / group.max(1),
                std::cmp::Reverse(recency),
            )
        });
        let mut spare_bytes = 0usize;
        for p in candidates {
            let bytes = self.surfaces[&p].byte_size();
            if spare_bytes.saturating_add(bytes) <= OFFSCREEN_BUDGET {
                spare_bytes += bytes;
                keep.insert(p);
            }
        }
        self.surfaces.retain(|p, _| keep.contains(p));
        self.surface_order.retain(|p| self.surfaces.contains_key(p));
        self.previous_surfaces.retain(|p, texture| {
            if !self.surfaces.contains_key(p) {
                return false;
            }
            let bytes = texture.byte_size();
            if spare_bytes.saturating_add(bytes) > OFFSCREEN_BUDGET {
                return false;
            }
            spare_bytes += bytes;
            true
        });
        self.detail_tiles
            .retain(|p, _| page_rects.iter().any(|v| v.number == *p));
    }

    fn page_link_at(&mut self, i: usize, point: Pos2, load_toc: bool) -> Result<Option<Destination>> {
        if !self.page_links.contains_key(&i) {
            if !load_toc && crate::pdf::pdfium_busy() {
                return Ok(None);
            }
            let links = self.session()?.doc.page(i)?.links();
            if self.page_links.len() > 64 {
                self.page_links.clear();
            }
            self.page_links.insert(i, links);
        }
        if let Some((_, dest)) = self.page_links[&i].iter().find(|(r, _)| r.contains(point)) {
            return Ok(Some(dest.clone()));
        }
        if load_toc {
            self.ensure_layout(i)?;
        }
        Ok(self
            .toc
            .get(&i)
            .and_then(|entries| entries.iter().find(|(r, _)| r.contains(point)))
            .map(|(_, d)| d.clone()))
    }

    fn ensure_render_worker(&mut self, ctx: &egui::Context) {
        if self.render_worker.is_some() || self.hwpx.is_some() {
            return;
        }
        if let Some(s) = &self.doc {
            self.render_worker = Some(crate::render_worker::RenderWorker::spawn(
                s.bytes_arc(),
                s.password.clone(),
                ctx.clone(),
                self.display_cover.clone(),
            ));
        }
    }

    fn show_prefetched(&mut self, ctx: &egui::Context, i: usize, visible: &[VisiblePage]) {
        if !self.surfaces.contains_key(&i) && !self.previews.contains_key(&i) {
            if let Some(image) = self.ahead.get(&i) {
                let reuse = self.previews.iter().find_map(|(&p, tex)| {
                    (!visible.iter().any(|v| v.number == p) && tex.size() == image.size)
                        .then_some(p)
                });
                let reusable = reuse
                    .and_then(|p| self.previews.remove(&p))
                    .or_else(|| self.fit_upload.take().filter(|t| t.size() == image.size));
                let texture = if let Some(mut tex) = reusable {
                    tex.set_partial([0, 0], image.clone(), TextureOptions::LINEAR);
                    tex
                } else {
                    ctx.load_texture("PDF fit", image.clone(), TextureOptions::LINEAR)
                };
                self.previews.insert(i, texture);
            }
        }
    }

    fn apply_rendered_page(
        &mut self,
        ctx: &egui::Context,
        item: crate::render_worker::RenderedPage,
        visible_pages: &[VisiblePage],
    ) {
        let request = item.request;
        let i = request.page;
        if request.is_tile() && !visible_pages.iter().any(|p| p.number == i) {
            return;
        }
        let opts = TextureOptions::LINEAR;
        if request.is_preview() {
            if let Some(size) = item.page_size {
                self.page_sizes.insert(i, size);
            }
            if request.pixels == self.ahead_bounds && !self.surfaces.contains_key(&i) {
                self.ahead.insert(i, std::sync::Arc::new(item.image));
                if visible_pages.iter().any(|p| p.number == i) {
                    self.show_prefetched(ctx, i, visible_pages);
                }
            }
            return;
        }
        if request.is_tile() {
            let uv = Rect::from_min_max(
                pos2(
                    request.offset[0] as f32 / request.full[0].max(1) as f32,
                    request.offset[1] as f32 / request.full[1].max(1) as f32,
                ),
                pos2(
                    (request.offset[0] + request.pixels[0]) as f32 / request.full[0].max(1) as f32,
                    (request.offset[1] + request.pixels[1]) as f32 / request.full[1].max(1) as f32,
                ),
            );
            let texture = ctx.load_texture(format!("page{i}_tile"), item.image, opts);
            let old = self.detail_tiles.insert(
                i,
                DetailTile {
                    texture,
                    full: request.full,
                    uv,
                },
            );
            if let Some(tile) = old {
                self.last_detail = Some((i, tile));
            }
            return;
        }
        self.previews.remove(&i);
        self.ahead.remove(&i);
        if let Some(texture) = self
            .surfaces
            .get_mut(&i)
            .filter(|t| t.size() == request.pixels)
        {
            texture.set(item.image, opts);
        } else {
            let texture = ctx.load_texture(format!("page{i}"), item.image, opts);
            if let Some(old) = self.surfaces.insert(i, texture) {
                self.previous_surfaces.insert(i, old);
            }
        }
        if let Some(links) = item.links {
            if self.page_links.len() > 64 {
                self.page_links.clear();
            }
            self.page_links.insert(i, links);
        }
        let is_visible = visible_pages.iter().any(|v| v.number == i);
        if is_visible {
            self.touch_surface(i);
        } else if !self.surface_order.contains(&i) {
            self.surface_order.insert(0, i);
        }
    }

    fn background_restore_jobs(
        &mut self,
        viewport: Rect,
        row: usize,
        ppp: f32,
        max_side: usize,
    ) -> Result<Vec<crate::render_worker::RenderJob>> {
        const BG_BUDGET: usize = 230 * 1024 * 1024;
        const MAX_BG_JOBS: usize = 64;
        let group = self.group_size();
        let total = self.count();
        if total == 0 {
            return Ok(Vec::new());
        }
        let last_row = total.saturating_sub(1) / group;
        let mut jobs = Vec::new();
        let mut est_bytes = 0usize;
        let mut measured_row = false;
        let max_delta = row.max(last_row.saturating_sub(row));
        for delta in 1..=max_delta {
            for candidate_row in [
                row.checked_add(delta).filter(|r| *r <= last_row),
                row.checked_sub(delta),
            ]
            .into_iter()
            .flatten()
            {
                // Always pre-render offscreen pages at stable fit (zoom = 1.0) base resolution
                // so zooming in/out never invalidates or re-renders the background cache.
                let first = candidate_row * group;
                if (first..(first + group).min(total)).any(|p| !self.page_sizes.contains_key(&p)) {
                    if measured_row || crate::pdf::pdfium_busy() {
                        return Ok(jobs);
                    }
                    measured_row = true;
                }
                let layout = self.row_layout_with_zoom(candidate_row, viewport, Some(1.0))?;
                for page in layout.visible_pages(viewport, Vec2::ZERO, ppp) {
                    let pixels = base_raster_dimensions(page.rect.size() * ppp, max_side);
                    let page_bytes = pixels[0].saturating_mul(pixels[1]).saturating_mul(4);
                    if est_bytes.saturating_add(page_bytes) > BG_BUDGET {
                        jobs.truncate(MAX_BG_JOBS);
                        return Ok(jobs);
                    }
                    est_bytes += page_bytes;
                    let needs_base = match self.surfaces.get(&page.number) {
                        None => true,
                        Some(tex) => tex.size() != pixels,
                    };
                    if needs_base {
                        jobs.push(crate::render_worker::RenderJob {
                            request: ScreenRaster::full_page(page.number, pixels),
                            urgent: false,
                        });
                    }
                    if jobs.len() >= MAX_BG_JOBS {
                        return Ok(jobs);
                    }
                }
            }
        }
        jobs.truncate(MAX_BG_JOBS);
        Ok(jobs)
    }

    fn render_visible_pages(
        &mut self,
        ctx: &egui::Context,
        viewport: Rect,
        row: usize,
        pages: &[VisiblePage],
        ppp: f32,
        max_side: usize,
    ) -> Result<()> {
        const LOOKAHEAD_BYTES: usize = 384 * 1024 * 1024;
        let bounds = [
            ((viewport.width() - 12.) * ppp)
                .ceil()
                .clamp(1., max_side as f32) as usize,
            ((viewport.height() - 8.) * ppp)
                .ceil()
                .clamp(1., max_side as f32) as usize,
        ];
        if self.ahead_bounds == [0; 2]
            || (self.ahead_bounds != bounds && Instant::now() >= self.quality)
        {
            self.discard_ahead();
            self.ahead_bounds = bounds;
        }
        let bounds = self.ahead_bounds;
        let distant_jump = row.abs_diff(self.last_row) > 8;
        if row != self.last_row {
            self.row_stride = row as isize - self.last_row as isize;
            self.last_row = row;
            // A cold bookmark or page-number jump needs the display-sized
            // image first. Don't start with a supersampled background image.
            let delay = if distant_jump { 18 } else { 0 };
            self.quality = self
                .quality
                .max(Instant::now() + Duration::from_millis(delay));
        }
        self.ensure_render_worker(ctx);
        if let Some(worker) = &self.render_worker {
            self.page_sizes.extend(worker.take_sizes());
            let ready = worker.drain_results();
            for item in ready {
                self.apply_rendered_page(ctx, item, pages);
            }
        }
        let mut used = self
            .ahead
            .values()
            .map(|img| img.pixels.len() * 4)
            .sum::<usize>();
        while used > LOOKAHEAD_BYTES || self.ahead.len() > 128 {
            let Some(p) = self
                .ahead
                .keys()
                .max_by_key(|p| p.abs_diff(self.page))
                .copied()
            else {
                break;
            };
            used -= self.ahead.remove(&p).unwrap().pixels.len() * 4;
        }
        for page in pages {
            self.show_prefetched(ctx, page.number, pages);
        }
        self.previews
            .retain(|i, _| pages.iter().any(|p| p.number == *i));
        let mut missing = Vec::new();
        let mut resize_refresh = Vec::new();
        let mut detail_refresh = Vec::new();
        let now = Instant::now();
        let use_fit_base = (self.zoom - 1.0).abs() > 1e-4 || self.width_fit;
        let fit_pages = if use_fit_base {
            Some(
                self.row_layout_with_zoom(row, viewport, Some(1.0))?
                    .visible_pages(viewport, Vec2::ZERO, ppp),
            )
        } else {
            None
        };
        for page in pages {
            let i = page.number;
            let display_pixels = detail_dimensions(page.rect.size() * ppp);
            let base_pixels = if let Some(fit_list) = &fit_pages {
                fit_list
                    .iter()
                    .find(|p| p.number == i)
                    .map(|p| base_raster_dimensions(p.rect.size() * ppp, max_side))
                    .unwrap_or_else(|| base_raster_dimensions(page.rect.size() * ppp, max_side))
            } else {
                base_raster_dimensions(page.rect.size() * ppp, max_side)
            };
            if self.opening_preview
                && self.fit_upload.is_none()
                && self.count() > 1
                && self.group_size() == 1
                && self.surfaces.contains_key(&i)
            {
                // On some GPUs the first allocation of a new texture size
                // blocks the next frame. Reserve the scroll buffer alongside
                // the initial page, then fill it with partial updates.
                if let Some(size) = self.page_sizes.get(&i) {
                    let pixels = ScreenRaster::preview(i, bounds, max_side).preview_pixels(*size);
                    if pixels != base_pixels && pixels[0] * pixels[1] <= 4_000_000 {
                        self.fit_upload = Some(ctx.load_texture(
                            "PDF fit",
                            ColorImage::new(pixels, Color32::WHITE),
                            TextureOptions::LINEAR,
                        ));
                    }
                }
            }
            if !self.surfaces.contains_key(&i)
                && now >= self.quality
                && self
                    .previews
                    .get(&i)
                    .is_some_and(|t| t.size() == base_pixels)
            {
                self.surfaces.insert(i, self.previews.remove(&i).unwrap());
                self.ahead.remove(&i);
                self.touch_surface(i);
            }
            if let Some(current) = self.surfaces.get_mut(&i) {
                if current.size() != base_pixels {
                    if let Some(previous) = self.previous_surfaces.get_mut(&i) {
                        if previous.size() == base_pixels {
                            std::mem::swap(current, previous);
                        }
                    }
                }
                if now >= self.quality && current.size() != base_pixels {
                    resize_refresh.push(crate::render_worker::RenderJob {
                        request: ScreenRaster::full_page(i, base_pixels),
                        urgent: true,
                    });
                }
            } else if now >= self.quality || self.opening_preview {
                missing.push(crate::render_worker::RenderJob {
                    request: ScreenRaster::full_page(i, base_pixels),
                    urgent: true,
                });
            } else if !self.previews.contains_key(&i) {
                missing.push(crate::render_worker::RenderJob {
                    request: ScreenRaster::preview(i, bounds, max_side),
                    urgent: true,
                });
            }

            // Tier 2: Viewport-clipped detail tile when zoomed in beyond base texture resolution.
            let base_size = self
                .surfaces
                .get(&i)
                .map(|t| t.size())
                .unwrap_or(base_pixels);
            let needs_detail = display_pixels[0] > (base_size[0] as f32 * 1.05) as usize
                || display_pixels[1] > (base_size[1] as f32 * 1.05) as usize;
            if !needs_detail {
                if let Some(tile) = self.detail_tiles.remove(&i) {
                    self.last_detail = Some((i, tile));
                }
            } else {
                let vis = page.rect.intersect(viewport);
                if vis.is_positive() && page.rect.width() > 0. && page.rect.height() > 0. {
                    let r = page.rect;
                    let vis_uv = Rect::from_min_max(
                        pos2(
                            ((vis.min.x - r.min.x) / r.width()).clamp(0., 1.),
                            ((vis.min.y - r.min.y) / r.height()).clamp(0., 1.),
                        ),
                        pos2(
                            ((vis.max.x - r.min.x) / r.width()).clamp(0., 1.),
                            ((vis.max.y - r.min.y) / r.height()).clamp(0., 1.),
                        ),
                    );
                    let sufficient = |tile: &DetailTile| {
                        let covers = tile.uv.min.x <= vis_uv.min.x + 1e-4
                            && tile.uv.min.y <= vis_uv.min.y + 1e-4
                            && tile.uv.max.x >= vis_uv.max.x - 1e-4
                            && tile.uv.max.y >= vis_uv.max.y - 1e-4;
                        let sharp_enough = tile.full[0]
                            >= (display_pixels[0] as f32 * 0.90) as usize
                            && tile.full[1] >= (display_pixels[1] as f32 * 0.90) as usize;
                        let not_oversized = tile.full[0]
                            <= (display_pixels[0] as f32 * 2.2) as usize
                            && tile.full[1] <= (display_pixels[1] as f32 * 2.2) as usize;
                        covers && sharp_enough && not_oversized
                    };
                    if !self.detail_tiles.get(&i).is_some_and(sufficient)
                        && self
                            .last_detail
                            .as_ref()
                            .is_some_and(|(p, t)| *p == i && sufficient(t))
                    {
                        let (_, tile) = self.last_detail.take().unwrap();
                        self.last_detail = self.detail_tiles.insert(i, tile).map(|old| (i, old));
                    }
                    if now >= self.quality && !self.detail_tiles.get(&i).is_some_and(sufficient) {
                        let padded = r.intersect(viewport.expand2(viewport.size() * 0.15));
                        if padded.is_positive() {
                            let u0 = ((padded.min.x - r.min.x) / r.width()).clamp(0., 1.);
                            let v0 = ((padded.min.y - r.min.y) / r.height()).clamp(0., 1.);
                            let u1 = ((padded.max.x - r.min.x) / r.width()).clamp(0., 1.);
                            let v1 = ((padded.max.y - r.min.y) / r.height()).clamp(0., 1.);
                            // Keep spare resolution for the next few wheel steps.
                            let mut full = detail_dimensions(r.size() * ppp * 1.13);
                            let mut x0 = (u0 * full[0] as f32).floor() as usize;
                            let mut y0 = (v0 * full[1] as f32).floor() as usize;
                            let mut x1 = (u1 * full[0] as f32).ceil() as usize;
                            let mut y1 = (v1 * full[1] as f32).ceil() as usize;
                            x1 = x1.min(full[0]).max(x0 + 1).min(full[0]);
                            y1 = y1.min(full[1]).max(y0 + 1).min(full[1]);
                            let mut tw = x1.saturating_sub(x0).max(1);
                            let mut th = y1.saturating_sub(y0).max(1);
                            let cap = max_side.min(4096);
                            if tw > cap || th > cap {
                                let ratio = (cap as f32 / tw as f32).min(cap as f32 / th as f32);
                                full = [
                                    ((full[0] as f32 * ratio).round() as usize).max(1),
                                    ((full[1] as f32 * ratio).round() as usize).max(1),
                                ];
                                x0 = ((x0 as f32 * ratio).floor() as usize).min(full[0] - 1);
                                y0 = ((y0 as f32 * ratio).floor() as usize).min(full[1] - 1);
                                tw = ((tw as f32 * ratio).round() as usize).clamp(1, full[0] - x0);
                                th = ((th as f32 * ratio).round() as usize).clamp(1, full[1] - y0);
                            }
                            if self.detail_tiles.get(&i).is_some_and(|tile| {
                                tile.full == full
                                    && tile.texture.size() == [tw, th]
                                    && (tile.uv.min.x * full[0] as f32).round() as usize == x0
                                    && (tile.uv.min.y * full[1] as f32).round() as usize == y0
                            }) {
                                continue;
                            }
                            detail_refresh.push(crate::render_worker::RenderJob {
                                request: ScreenRaster::tile(i, full, [x0, y0], [tw, th]),
                                urgent: true,
                            });
                        }
                    }
                }
            }
        }
        let urgent_targets: Vec<ScreenRaster> = missing
            .iter()
            .chain(resize_refresh.iter())
            .chain(detail_refresh.iter())
            .map(|j| j.request)
            .collect();
        let waiting_for_base = missing
            .iter()
            .any(|j| !self.previews.contains_key(&j.request.page));
        let mut jobs = missing;
        jobs.extend(detail_refresh);
        jobs.extend(resize_refresh);
        // Visible work always comes first. Keep the next two rows at zoom-ready
        // resolution, then fill the working set at the display's physical density.
        if self.hwpx.is_none() {
            let group = self.group_size();
            let first = row * group;
            let mut base_jobs = if !self.opening_preview && now >= self.quality && jobs.is_empty() {
                self.background_restore_jobs(viewport, row, ppp, max_side)?
            } else {
                Vec::new()
            };
            let near = base_jobs
                .iter()
                .take_while(|j| j.request.page.abs_diff(first) <= 2 * group)
                .count();
            jobs.extend(base_jobs.drain(..near));
            let preview_start = jobs.len();
            let mut budget = LOOKAHEAD_BYTES;
            'distance: for distance in 1..=64 {
                for i in [first.checked_add(distance), first.checked_sub(distance)]
                    .into_iter()
                    .flatten()
                    .filter(|i| *i < self.count())
                {
                    if self.surfaces.contains_key(&i)
                        || pages.iter().any(|p| p.number == i)
                        || jobs.iter().any(|j| j.request.page == i)
                    {
                        continue;
                    }
                    let bytes = self.ahead.get(&i).map_or_else(
                        || {
                            let [w, h] = self
                                .page_sizes
                                .get(&i)
                                .map(|s| {
                                    ScreenRaster::preview(i, bounds, max_side).preview_pixels(*s)
                                })
                                .unwrap_or(bounds);
                            w * h * 4
                        },
                        |image| image.pixels.len() * 4,
                    );
                    if bytes > budget {
                        break 'distance;
                    }
                    budget -= bytes;
                    if !self.ahead.contains_key(&i) {
                        jobs.push(crate::render_worker::RenderJob {
                            request: ScreenRaster::preview(i, bounds, max_side),
                            urgent: false,
                        });
                    }
                }
            }
            // When Windows coalesces wheel detents, prepare likely landing
            // rows first without dropping the intervening or reverse rows.
            let stride = self.row_stride.unsigned_abs();
            if (2..=8).contains(&stride) && now < self.quality {
                jobs[preview_start..].sort_by_key(|job| {
                    let d = job.request.page / group;
                    let forward = (d > row) == (self.row_stride > 0);
                    let distance = d.abs_diff(row);
                    let landing = forward && distance <= 6 * stride && distance % stride == 0;
                    (!landing, distance)
                });
            }
            // The fit cache can already be at full base resolution. Don't
            // decode it a second time or upload unseen pages to the GPU.
            base_jobs.retain(|j| {
                let i = j.request.page;
                !self
                    .ahead
                    .get(&i)
                    .is_some_and(|image| image.size == j.request.pixels)
                    && !jobs[preview_start..].iter().any(|p| {
                        p.request.page == i
                            && self.page_sizes.get(&i).is_some_and(|size| {
                                p.request.preview_pixels(*size) == j.request.pixels
                            })
                    })
            });
            if preview_start == 0
                && !self.opening_preview
                && group == 1
                && jobs.iter().all(|job| job.request.page.abs_diff(first) > 8)
                && self.mode == Mode::View
                && !self.width_fit
                && self.pan == Vec2::ZERO
                && (0.99..=1.5).contains(&self.zoom)
                && self.surfaces.contains_key(&first)
                && !self.last_detail.as_ref().is_some_and(|(p, _)| *p == first)
            {
                // A settled single page zooms about its center. Only after
                // nearby pages are ready, use the existing spare tile slot
                // to cover the next common Ctrl+wheel steps at display density.
                let idle = self.quality + Duration::from_millis(700);
                if now < idle {
                    ctx.request_repaint_after(idle - now);
                } else if let Some(page) = pages.first() {
                    let full = detail_dimensions(page.rect.size() * (ppp * 3.12 / self.zoom));
                    let size = viewport.size() * (ppp * 1.8);
                    let pixels = [
                        (size.x.ceil() as usize)
                            .min(full[0])
                            .min(max_side)
                            .min(4096),
                        (size.y.ceil() as usize)
                            .min(full[1])
                            .min(max_side)
                            .min(4096),
                    ];
                    if full[0].max(full[1]) <= crate::screen_cover::LONG_EDGE
                        && pixels[0] * pixels[1] <= 12_000_000
                        && !pixels.contains(&0)
                    {
                        let offset = [(full[0] - pixels[0]) / 2, (full[1] - pixels[1]) / 2];
                        jobs.insert(
                            0,
                            crate::render_worker::RenderJob {
                                request: ScreenRaster::tile(first, full, offset, pixels),
                                urgent: false,
                            },
                        );
                    }
                }
            }
            jobs.extend(base_jobs);
        }
        let was_opening = self.opening_preview;
        if let Some(worker) = &self.render_worker {
            worker.set_plan(jobs);
        }
        if self.render_worker.is_some() && waiting_for_base {
            // Keep the normal scrolling budget small. A single large jump
            // may use the remainder of a 60 Hz frame to avoid a blank flash.
            let budget_ms = match self.row_stride.unsigned_abs() {
                _ if distant_jump => 12,
                2..=8 => 8,
                _ => 4,
            };
            let wait_deadline = Instant::now() + Duration::from_millis(budget_ms);
            let mut got_any = false;
            loop {
                let remaining = wait_deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let ready = {
                    let Some(worker) = self.render_worker.as_ref() else {
                        break;
                    };
                    let Some(first) = worker.wait_for_result(remaining) else {
                        break;
                    };
                    let mut ready = vec![first];
                    ready.extend(worker.drain_results());
                    ready
                };
                for item in ready {
                    got_any = true;
                    self.apply_rendered_page(ctx, item, pages);
                }
                let all_ready = urgent_targets.iter().all(|req| {
                    if req.is_preview() {
                        self.previews.contains_key(&req.page)
                    } else if req.is_tile() {
                        self.detail_tiles
                            .get(&req.page)
                            .is_some_and(|t| t.full == req.full)
                    } else {
                        self.surfaces
                            .get(&req.page)
                            .is_some_and(|t| t.size() == req.pixels)
                    }
                });
                if all_ready {
                    break;
                }
            }
            if got_any {
                ctx.request_repaint();
            }
        }
        if !pages.is_empty()
            && pages
                .iter()
                .all(|page| self.surfaces.contains_key(&page.number))
        {
            self.opening_preview = false;
            if was_opening {
                ctx.request_repaint();
            }
        }
        Ok(())
    }

    fn canvas(&mut self, ui: &mut Ui) -> Result<()> {
        self.canvas_with_overlay(ui, true)
    }
    fn canvas_with_overlay(&mut self, ui: &mut Ui, active: bool) -> Result<()> {
        let viewport = ui.max_rect();
        let ctx = ui.ctx().clone();
        let window_pos = ctx.input(|i| i.viewport().outer_rect.map(|r| r.min));
        if self.last_window_pos.is_some()
            && window_pos.is_some()
            && self.last_window_pos != window_pos
        {
            self.quality = Instant::now() + Duration::from_millis(24);
        }
        self.last_window_pos = window_pos;
        if self.view.is_positive() && (self.view.size() - viewport.size()).abs().max_elem() >= 1. {
            self.quality = Instant::now() + Duration::from_millis(50);
        }
        self.view = viewport;
        if self.doc.is_none() {
            ui.centered_and_justified(|ui| {
                if ui.button("PDF · HWPX 열기").clicked() {
                    self.cmd = Some(Cmd::Open)
                }
            });
            return Ok(());
        }
        let blocked = self.prompt.is_some() || !self.error.is_empty() || self.job.is_some();
        if !blocked && !(self.mode == Mode::Blur && self.drag.is_some()) {
            self.wheel(&ctx, viewport)?;
        }
        let group = self.group_size();
        let row = self.page / group;
        let layout = self.row_layout(row, viewport)?;
        let first = layout.first;
        self.scale = layout.scale;
        self.zoom = layout.zoom;
        self.content = layout.content;
        let limit = layout.limit(viewport);
        if let Some(d) = self.pending_dest.take() {
            if let Some(point) = d.point {
                let point = match point {
                    DestinationPoint::Display(point) => point,
                    DestinationPoint::Pdf(x, y) => self.session()?.doc.page(d.page)?.display(x, y),
                };
                let xoff = if d.page > first {
                    layout.sizes[0].x * self.scale + 10.
                } else {
                    0.
                };
                self.pan = vec2(
                    self.content.x * 0.5 - xoff - point.x * self.scale,
                    (layout.sizes[d.page - first].y * 0.5 - point.y) * self.scale,
                );
            }
        }
        self.pan = self.pan.clamp(-limit, limit);
        let ppp = ctx.pixels_per_point();
        let page_rects = layout.visible_pages(viewport, self.pan, ppp);
        let page_scale = layout.scale;
        let sense = if self.mode == Mode::EditImage {
            Sense::click()
        } else {
            Sense::click_and_drag()
        };
        let bg = ui.interact(viewport, self.canvas_id(), sense);
        if bg.has_focus() {
            ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    bg.id,
                    EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..Default::default()
                    },
                )
            });
        }
        let open_menu = bg.secondary_clicked();
        if open_menu {
            self.picture_menu = None;
        }
        let pointer = if bg.clicked() || open_menu {
            bg.interact_pointer_pos()
        } else {
            ctx.pointer_hover_pos()
        };
        let over = pointer.and_then(|p| {
            page_rects
                .iter()
                .find(|v| viewport.contains(p) && v.rect.contains(p))
                .map(|v| (v.number, ((p - v.rect.min) / page_scale).to_pos2()))
        });
        let drag_end = |p: usize| {
            let screen = bg
                .interact_pointer_pos()
                .or_else(|| ctx.pointer_latest_pos())?;
            let v = page_rects.iter().find(|v| v.number == p)?;
            let visible = v.rect.intersect(viewport);
            Some(((screen.clamp(visible.min, visible.max) - v.rect.min) / page_scale).to_pos2())
        };
        let mut hovered_picture = None;
        if !blocked {
            if self.mode == Mode::Edit && bg.drag_started_by(PointerButton::Primary) {
                if let Some(start) = ctx.input(|i| i.pointer.press_origin()) {
                    if let Some(v) = page_rects
                        .iter()
                        .find(|v| v.rect.intersect(viewport).contains(start))
                    {
                        let anchor = ((start - v.rect.min) / page_scale).to_pos2();
                        self.begin_edit(v.number, anchor, None)?;
                        if self.edit.is_some() {
                            self.drag = Some((v.number, anchor));
                        }
                    }
                }
            }
            if self.mode == Mode::Edit {
                if let Some((page, anchor)) = self.drag {
                    if let Some(end) = drag_end(page) {
                        let id = Id::new(("inline_text", self.id));
                        let mut state = if self.cursor_at.take().is_some() {
                            Default::default()
                        } else {
                            TextEdit::load_state(&ctx, id).unwrap_or_default()
                        };
                        let at = |p| {
                            egui::text::CCursor::new(InlineLine::cursor_at(&self.inline_lines, p))
                        };
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                at(anchor),
                                at(end),
                            )));
                        state.store(&ctx, id);
                    }
                }
            }
            if self.mode == Mode::View {
                if bg.dragged_by(PointerButton::Middle) {
                    self.pan += ctx.input(|i| i.pointer.delta());
                }
                if bg.clicked_by(PointerButton::Primary) {
                    self.selection = None;
                    self.ocr = None;
                }
                if bg.drag_started_by(PointerButton::Primary) {
                    let start = ctx.input(|i| i.pointer.press_origin());
                    let anchor = self.selection_endpoint(&page_rects, start, true)?;
                    self.selection = anchor.and_then(|anchor| {
                        let page = page_rects.iter().find(|v| v.number == anchor.0)?;
                        let origin = ((start? - page.rect.min) / page_scale).to_pos2();
                        Some(TextSelection::new(anchor, anchor, Some(origin)))
                    });
                    if self.selection.is_some() {
                        self.ocr = None;
                        bg.request_focus();
                    } else if let Some((start, v)) = start.and_then(|pos| {
                        page_rects
                            .iter()
                            .find(|v| v.rect.intersect(viewport).contains(pos))
                            .map(|v| (pos, v))
                    }) {
                        self.ensure_layout(v.number)?;
                        if !self.layouts[&v.number]
                            .glyphs
                            .iter()
                            .any(|g| g.rect.is_positive() && !g.ch.is_control())
                        {
                            self.start_ocr_drag(
                                v.number,
                                ((start - v.rect.min) / page_scale).to_pos2(),
                            )?;
                            if self.ocr.is_some() {
                                bg.request_focus();
                            }
                        }
                    }
                }
                if self.selection.is_none()
                    && self.ocr.is_none()
                    && (bg.dragged_by(PointerButton::Primary)
                        || bg.drag_stopped_by(PointerButton::Primary))
                {
                    if let Some((start, v)) =
                        ctx.input(|i| i.pointer.press_origin()).and_then(|pos| {
                            page_rects
                                .iter()
                                .find(|v| v.rect.intersect(viewport).contains(pos))
                                .map(|v| (pos, v))
                        })
                    {
                        if let Some(end) = drag_end(v.number) {
                            let start = ((start - v.rect.min) / page_scale).to_pos2();
                            self.ensure_layout(v.number)?;
                            if let Some(i) =
                                nearest_row_start(&self.layouts[&v.number].glyphs, start, end)
                            {
                                let anchor = (v.number, i);
                                self.selection =
                                    Some(TextSelection::new(anchor, anchor, Some(start)));
                                bg.request_focus();
                            }
                        }
                    }
                }
                if self.selection.is_some()
                    && (bg.dragged_by(PointerButton::Primary)
                        || bg.drag_stopped_by(PointerButton::Primary))
                {
                    let end =
                        self.selection_endpoint(&page_rects, bg.interact_pointer_pos(), false)?;
                    if let (Some(selection), Some(end)) = (&mut self.selection, end) {
                        let pointer = bg.interact_pointer_pos();
                        selection.end = end;
                        selection.row_end = pointer
                            .and_then(|p| {
                                let v =
                                    page_rects.iter().find(|v| v.number == selection.anchor.0)?;
                                // Moving to a different page in a spread is a regular text range.
                                if end.0 != v.number {
                                    return None;
                                }
                                Some(((p - v.rect.min) / page_scale).to_pos2())
                            })
                            .filter(|_| end.0 == selection.anchor.0);
                    }
                }
                if let Some(job) = &mut self.ocr {
                    if bg.dragged_by(PointerButton::Primary)
                        || bg.drag_stopped_by(PointerButton::Primary)
                    {
                        if let Some(end) = drag_end(job.page) {
                            job.end = end;
                        }
                    }
                }
                self.poll_ocr_drag(&ctx)?;
            }
            if matches!(self.mode, Mode::Text | Mode::AddImage | Mode::Blur)
                && bg.drag_started_by(PointerButton::Primary)
            {
                if let Some(start) = ctx.input(|i| i.pointer.press_origin()) {
                    self.drag = page_rects
                        .iter()
                        .find(|v| viewport.contains(start) && v.rect.contains(start))
                        .map(|v| (v.number, ((start - v.rect.min) / page_scale).to_pos2()))
                }
            }
            if let Some((i, point)) = over {
                let clicked = bg.clicked();
                let link = if self.mode == Mode::View
                    && (clicked
                        || (self.surfaces.contains_key(&i) && Instant::now() >= self.quality))
                {
                    if clicked
                        || !self
                            .hover_link
                            .as_ref()
                            .is_some_and(|(page, pos, _)| *page == i && *pos == point)
                    {
                        let link = self.page_link_at(i, point, clicked)?;
                        self.hover_link = Some((i, point, link));
                    }
                    self.hover_link
                        .as_ref()
                        .and_then(|(_, _, link)| link.clone())
                } else {
                    None
                };
                let editing_image = self.mode == Mode::EditImage;
                if open_menu || (editing_image && (bg.hovered() || bg.clicked())) {
                    match self.page_pictures(i) {
                        Ok(pictures) => {
                            if let Some((idx, picture)) = pictures
                                .iter()
                                .enumerate()
                                .rev()
                                .find(|(_, p)| p.contains(point))
                            {
                                if open_menu {
                                    self.picture_menu = Some((i, idx, picture.clone()));
                                } else if editing_image {
                                    hovered_picture = Some((i, idx));
                                    if bg.clicked() {
                                        self.cmd = Some(Cmd::ReplaceImage(i, picture.clone()));
                                    } else if !bg.context_menu_opened() {
                                        let label = picture.label();
                                        egui::show_tooltip_at_pointer(
                                            &ctx,
                                            ui.layer_id(),
                                            Id::new(("picture_pixels", self.id)),
                                            |ui| {
                                                let label = Label::new(label).extend();
                                                let rect = ui.add(label).rect;
                                                // egui positions a tooltip using its previous size.
                                                if !ui.clip_rect().contains_rect(rect) {
                                                    ui.ctx().request_discard(
                                                        "resize image dimensions tooltip",
                                                    );
                                                }
                                            },
                                        );
                                    }
                                }
                            }
                        }
                        Err(err) if bg.clicked() => anyhow::bail!("{err}"),
                        _ => {}
                    }
                }
                if self.mode == Mode::EditImage {
                    if hovered_picture.is_some() {
                        bg.clone().on_hover_cursor(CursorIcon::PointingHand);
                    }
                } else if matches!(self.mode, Mode::AddImage | Mode::Blur) {
                    bg.clone().on_hover_cursor(CursorIcon::Crosshair);
                } else if link.is_some() {
                    bg.clone().on_hover_cursor(CursorIcon::PointingHand);
                } else if self.mode != Mode::View
                    || self
                        .layouts
                        .get(&i)
                        .is_some_and(|layout| layout.glyphs.iter().any(|g| g.rect.contains(point)))
                {
                    bg.clone().on_hover_cursor(CursorIcon::Text);
                }
                if bg.clicked() {
                    let inside = self
                        .edit
                        .as_ref()
                        .is_some_and(|e| e.page == i && e.rect.contains(point));
                    if !inside {
                        self.commit()?;
                        self.wheel_fraction = 0.;
                        self.page = i;
                        self.page_text = (i + 1).to_string();
                        match self.mode {
                            Mode::View => {
                                if let Some(d) = link {
                                    self.dest(d)?;
                                    ctx.request_repaint();
                                    return Ok(());
                                }
                            }
                            Mode::Edit => self.begin_edit(i, point, None)?,
                            Mode::Text => self.begin_edit(
                                i,
                                point,
                                Some(Rect::from_min_size(point, vec2(180., 44.))),
                            )?,
                            Mode::EditImage | Mode::AddImage | Mode::Blur => {}
                        }
                    }
                }
            }
            bg.context_menu(|ui| {
                if self.selection.is_some()
                    && ui
                        .add_enabled(
                            self.session().is_ok_and(|s| s.doc.extractable()),
                            Button::new("텍스트 복사"),
                        )
                        .clicked()
                {
                    if let Err(e) = self.copy_selection(&ctx) {
                        self.error = e.to_string();
                    }
                    ui.close_menu();
                }
                if let Some((page, index, picture)) = &self.picture_menu {
                    let allowed = self.doc.as_ref().is_some_and(|s| s.doc.extractable());
                    if ui
                        .add_enabled(allowed, Button::new("이미지 내보내기…"))
                        .on_disabled_hover_text("이 PDF는 이미지 추출 권한이 제한되어 있습니다.")
                        .clicked()
                    {
                        self.cmd = Some(Cmd::ExportPicture(*page, *index, picture.clone()));
                        ui.close_menu();
                    }
                    ui.separator();
                }
                self.menu(ui);
            });
            if bg.drag_stopped_by(PointerButton::Primary) {
                let active_drag = self.drag.take();
                let endpoint = if self.mode == Mode::Blur {
                    active_drag.and_then(|(p, _)| drag_end(p).map(|end| (p, end)))
                } else {
                    over
                };
                if let (Some((p, start)), Some((i, end))) = (active_drag, endpoint) {
                    if p == i {
                        let rect = Rect::from_two_pos(start, end);
                        if rect.width() > 4. && rect.height() > 4. {
                            if self.mode == Mode::Text {
                                self.begin_edit(p, start, Some(rect))?
                            } else if self.mode == Mode::AddImage {
                                self.cmd = Some(Cmd::InsertImage(p, rect));
                            } else if self.mode == Mode::Blur {
                                self.cmd = Some(Cmd::Blur(p, rect));
                            }
                        }
                    }
                }
            }
        }
        let max_texture_side = ctx.input(|i| i.max_texture_side);
        self.trim_surface_cache(&page_rects, first, group);
        self.render_visible_pages(&ctx, viewport, row, &page_rects, ppp, max_texture_side)?;
        for &VisiblePage { number: i, rect: r } in &page_rects {
            let painter = ui
                .painter()
                .with_clip_rect(ui.clip_rect().intersect(viewport));
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
            let pixels = if let Some(texture) = self.surfaces.get(&i) {
                painter.image(texture.id(), r, uv, Color32::WHITE);
                if let Some(tile) = self.detail_tiles.get(&i) {
                    let display_pixels = detail_dimensions(r.size() * ppp);
                    let base = texture.size();
                    if display_pixels[0] > (base[0] as f32 * 1.05) as usize
                        || display_pixels[1] > (base[1] as f32 * 1.05) as usize
                    {
                        let tile_rect = Rect::from_min_max(
                            r.min + tile.uv.min.to_vec2() * r.size(),
                            r.min + tile.uv.max.to_vec2() * r.size(),
                        );
                        painter.image(tile.texture.id(), tile_rect, uv, Color32::WHITE);
                        tile.full
                    } else {
                        base
                    }
                } else {
                    texture.size()
                }
            } else if let Some(preview) = self.previews.get(&i) {
                painter.image(preview.id(), r, uv, Color32::WHITE);
                raster_dimensions(r.size() * ppp, max_texture_side)
            } else {
                painter.rect_filled(r, 0., Color32::WHITE);
                // Avoid creating a new font texture for a single missed frame.
                // Keep the loading hint for a slow page once navigation settles.
                if Instant::now() >= self.quality {
                    painter.text(
                        r.intersect(viewport).center(),
                        Align2::CENTER_CENTER,
                        "페이지 표시 중…",
                        FontId::proportional(14.),
                        Color32::DARK_GRAY,
                    );
                }
                if !self.edit.as_ref().is_some_and(|e| e.page == i) {
                    continue;
                }
                raster_dimensions(r.size() * ppp, max_texture_side)
            };
            let preview_image = painter.add(Shape::Noop);
            if self.find.open {
                for (index, (_, boxes)) in
                    self.find.found.iter().enumerate().filter(|(_, a)| a.0 == i)
                {
                    for b in boxes {
                        let mark = Rect::from_min_max(
                            r.min + b.min.to_vec2() * page_scale,
                            r.min + b.max.to_vec2() * page_scale,
                        );
                        painter.rect_filled(
                            mark,
                            1.,
                            if index == self.find.active {
                                Color32::from_rgba_unmultiplied(255, 130, 25, 120)
                            } else {
                                Color32::from_rgba_unmultiplied(255, 224, 45, 95)
                            },
                        );
                    }
                }
            }
            if let (Some(selection), Some(layout)) = (self.selection, self.layouts.get(&i)) {
                for band in selection_bands(&selection.glyphs(i, &layout.glyphs)) {
                    let mark = Rect::from_min_max(
                        r.min + band.min.to_vec2() * page_scale,
                        r.min + band.max.to_vec2() * page_scale,
                    );
                    painter.rect_filled(mark, 0., SELECTION_COLOR);
                }
            }
            if self.mode == Mode::EditImage {
                if let Ok(pictures) = self.page_pictures(i) {
                    let to_screen = |p: Pos2| r.min + p.to_vec2() * page_scale;
                    for (idx, pic) in pictures.iter().enumerate() {
                        let bounds = pic.bounds();
                        let clip = Rect::from_min_max(to_screen(bounds.min), to_screen(bounds.max))
                            .expand(1.);
                        if !painter.clip_rect().intersects(clip) {
                            continue;
                        }
                        let stroke = if hovered_picture == Some((i, idx)) {
                            Stroke::new(2_f32, Color32::from_rgb(39, 99, 178))
                        } else {
                            Stroke::new(1_f32, Color32::from_rgba_unmultiplied(64, 116, 180, 135))
                        };
                        painter
                            .with_clip_rect(painter.clip_rect().intersect(clip))
                            .add(Shape::closed_line(
                                pic.corners.map(to_screen).to_vec(),
                                stroke,
                            ));
                    }
                }
            }
            let endpoint = if self.mode == Mode::Blur {
                self.drag.and_then(|(p, _)| drag_end(p).map(|end| (p, end)))
            } else {
                over
            };
            if let (Some((p, start)), Some((q, end))) =
                (self.drag.filter(|_| self.mode != Mode::Edit), endpoint)
            {
                if i == p && i == q {
                    let b = Rect::from_two_pos(
                        r.min + start.to_vec2() * page_scale,
                        r.min + end.to_vec2() * page_scale,
                    );
                    if self.mode == Mode::Blur {
                        painter.rect_filled(
                            b,
                            1.,
                            Color32::from_rgba_unmultiplied(46, 112, 195, 42),
                        );
                    }
                    painter.rect_stroke(
                        b,
                        1.,
                        Stroke::new(1.0_f32, Color32::DARK_BLUE),
                        StrokeKind::Inside,
                    );
                }
            }
            self.inline(
                ui,
                i,
                r,
                page_scale,
                active || (self.mode == Mode::Edit && self.drag.is_some()),
            )?;
            if let Some((area, texture)) = self.edit_tile(&ctx, i, pixels)? {
                let rect = Rect::from_min_max(
                    r.min + area.min.to_vec2() * r.size(),
                    r.min + area.max.to_vec2() * r.size(),
                );
                painter.set(
                    preview_image,
                    Shape::image(texture, rect, uv, Color32::WHITE),
                );
            }
        }
        if Instant::now() < self.quality {
            ctx.request_repaint_after(self.quality.saturating_duration_since(Instant::now()));
        }
        if self.ocr.is_some() || self.mode == Mode::Blur {
            let caption = if self.ocr.is_some() {
                "이 페이지의 글자를 인식하는 중…"
            } else {
                "드래그해서 블러 영역 지정 · Esc로 종료"
            };
            let painter = ui.painter();
            let galley =
                painter.layout_no_wrap(caption.into(), FontId::proportional(12.), Color32::WHITE);
            let origin = pos2(
                viewport.left() + 13.,
                viewport.bottom() - galley.size().y - 13.,
            );
            painter.rect_filled(
                Rect::from_min_size(origin, galley.size()).expand2(vec2(8., 4.)),
                3.,
                Color32::from_rgb(30, 60, 100),
            );
            painter.galley(origin, galley, Color32::WHITE);
        }
        self.page_scrollbar(ui, viewport, row, limit, blocked)
    }

    fn page_scrollbar(
        &mut self,
        ui: &mut Ui,
        viewport: Rect,
        row: usize,
        limit: Vec2,
        blocked: bool,
    ) -> Result<()> {
        let group = self.group_size();
        let groups = self.count().div_ceil(group);
        let thumb_h = (viewport.height() / groups as f32
            * (viewport.height() / self.content.y).min(1.))
        .clamp(24., viewport.height().max(24.));
        if groups > 1 || limit.y > 0. {
            let track =
                Rect::from_min_max(pos2(viewport.right() - 12., viewport.top()), viewport.max);
            let travel = (track.height() - thumb_h).max(1.);
            let local = if limit.y > 0. {
                (limit.y - self.pan.y) / (2. * limit.y)
            } else {
                0.
            };
            let intervals = if limit.y > 0. {
                groups
            } else {
                groups.saturating_sub(1).max(1)
            } as f32;
            let y = track.top() + (row as f32 + local) / intervals * travel;
            let thumb = Rect::from_min_size(pos2(track.left() + 3., y), vec2(6., thumb_h));
            let rb = ui.interact(
                track,
                Id::new(("overlay_scroll", self.id)),
                Sense::click_and_drag(),
            );
            ui.painter().rect_filled(
                thumb,
                3.,
                Color32::from_black_alpha(if rb.hovered() || rb.dragged() {
                    115
                } else {
                    62
                }),
            );
            if !blocked && (rb.clicked() || rb.dragged()) {
                if let Some(pos) = rb.interact_pointer_pos() {
                    let t =
                        ((pos.y - track.top() - thumb_h * 0.5) / travel).clamp(0., 1.) * intervals;
                    let idx = if limit.y > 0. {
                        t.floor() as usize
                    } else {
                        t.round() as usize
                    };
                    let idx = idx.min(groups - 1);
                    self.wheel_fraction = 0.;
                    if idx != row {
                        self.go(idx * group)?;
                    }
                    if limit.y > 0. {
                        self.pan.y = limit.y * (1. - 2. * (t - idx as f32).clamp(0., 1.));
                    }
                    ui.ctx().request_repaint();
                }
            }
        }
        Ok(())
    }
    fn workspace_open(&self) -> bool {
        self.page_panel.is_some() || self.print_preview.is_some()
    }
    fn handle_page_panel(&mut self, ctx: &egui::Context) -> Result<()> {
        use crate::page_panel::Outcome;
        let mut panel = self.page_panel.take().context("페이지 작업 창")?;
        let outcome = panel.show(ctx, &self.session()?.doc, self.id);
        let result = match outcome {
            Some(Outcome::Close) => return Ok(()),
            Some(Outcome::Insert(at)) => self
                .apply(|dest| panel.insert_into(dest, at))
                .and_then(|()| self.go(at))
                .map(|()| true),
            Some(Outcome::Save(bytes, kind)) => (|| -> Result<bool> {
                let session = self.session()?;
                let name = session
                    .path
                    .as_deref()
                    .and_then(Path::file_stem)
                    .map(|p| p.to_string_lossy())
                    .unwrap_or_else(|| "문서".into());
                let mut dialog = rfd::FileDialog::new()
                    .add_filter("PDF", &["pdf"])
                    .set_title(format!("{kind} PDF 저장"))
                    .set_file_name(format!("{name} - {kind}.pdf"));
                if let Some(dir) = session.path.as_deref().and_then(Path::parent) {
                    dialog = dialog.set_directory(dir);
                }
                let Some(path) = dialog.save_file() else {
                    return Ok(false);
                };
                crate::security::save_new_copy(&path, &bytes)?;
                Ok(true)
            })(),
            None => Ok(false),
        };
        if !matches!(result, Ok(true)) {
            self.page_panel = Some(panel);
        }
        result.map(|_| ())
    }
    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.error.is_empty() && self.page_panel.is_some() {
            self.cmd = None;
            if let Err(e) = self.handle_page_panel(ctx) {
                self.error = e.to_string();
            }
            return;
        }
        if self.error.is_empty() && self.print_preview.is_some() {
            self.cmd = None;
            let title = self.title();
            if let (Some(preview), Some(session)) = (&mut self.print_preview, &self.doc) {
                if preview.show(ctx, &session.doc, &title) {
                    self.print_preview = None;
                }
            }
            return;
        }
        if !self.error.is_empty() {
            Window::new("SimplePDF")
                .id(Id::new(("error", self.id)))
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(&self.error);
                    if ui.button("확인").clicked() {
                        self.error.clear()
                    }
                });
            return;
        }
        if let Some(p @ (Prompt::Security | Prompt::OwnerPassword)) = &self.prompt {
            let encrypted = self.doc.as_ref().is_some_and(|s| s.doc.encrypted());
            let signed = encrypted && self.doc.as_ref().is_some_and(|s| !s.doc.unsigned());
            let owner = matches!(p, Prompt::OwnerPassword);
            let mut accept = false;
            let mut cancel = false;
            egui::Modal::new(Id::new(("document_security", self.id))).show(ctx, |ui| {
                ui.set_width(315.);
                ui.heading(if owner {
                    "보안 변경 권한 확인"
                } else {
                    "문서 보안"
                });
                ui.add_space(5.);
                if owner {
                    ui.label("문서의 소유자(권한) 암호를 입력하세요.");
                    let field = ui.add(
                        TextEdit::singleline(&mut self.input)
                            .password(true)
                            .hint_text("소유자 암호")
                            .return_key(None)
                            .desired_width(f32::INFINITY),
                    );
                    if self.focus_prompt {
                        field.request_focus();
                        self.focus_prompt = false;
                    }
                    ui.weak("열기 암호와 다를 수 있습니다.");
                    ui.add_space(6.);
                    ui.horizontal(|ui| {
                        accept = ui.button("다음").clicked()
                            || (field.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                        cancel = ui.button("취소").clicked();
                    });
                } else {
                    ui.label(if encrypted {
                        "보안 방법: 암호 보안"
                    } else {
                        "보안 방법: 보안 없음"
                    });
                    if signed {
                        ui.weak("전자서명된 PDF는 보안 설정을 변경할 수 없습니다.");
                    } else if encrypted {
                        ui.weak(
                            "암호 없이 열 수 있는 PDF 사본을 저장합니다. 원본은 변경하지 않습니다.",
                        );
                    }
                    ui.add_space(6.);
                    ui.horizontal(|ui| {
                        if encrypted && !signed {
                            accept = ui.button("보안 없음으로 사본 저장…").clicked();
                        }
                        cancel = ui.button("닫기").clicked();
                    });
                }
            });
            if accept {
                if let Err(e) = self.finish_prompt() {
                    self.error = e.to_string();
                }
            } else if cancel {
                self.cancel_prompt();
            }
            return;
        }
        if let Some(p) = &self.prompt {
            let title = match p {
                Prompt::Password(_) => "PDF 암호",
                Prompt::Security | Prompt::OwnerPassword => unreachable!(),
                Prompt::Pages(_) => "페이지 범위",
                Prompt::Bookmark(_) => "책갈피 추가",
                Prompt::Rename(_) => "책갈피 이름 변경",
            };
            let password = matches!(p, Prompt::Password(_));
            let is_range = matches!(p, Prompt::Pages(_));
            let mut accept = false;
            let mut cancel = false;
            Window::new(title)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    let r = ui.add(
                        TextEdit::singleline(&mut self.input)
                            .password(password)
                            .hint_text(if is_range { "전체 또는 1,3-5" } else { "" }),
                    );
                    if self.focus_prompt {
                        r.request_focus();
                        self.focus_prompt = false
                    }
                    ui.horizontal(|ui| {
                        accept =
                            ui.button("확인").clicked() || ui.input(|i| i.key_pressed(Key::Enter));
                        cancel = ui.button("취소").clicked();
                    });
                });
            if accept {
                if let Err(e) = self.finish_prompt() {
                    self.error = e.to_string()
                }
            } else if cancel {
                self.cancel_prompt();
            }
        }
    }
}
impl DocumentTab {
    fn poll_job(&mut self, ctx: &egui::Context) {
        if let Some(job) = &mut self.job {
            match job.child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        self.error = std::fs::read_to_string(&job.err)
                            .unwrap_or_else(|_| format!("변환 실패 ({status})"));
                    }
                    self.job = None;
                }
                Err(e) => {
                    self.error = e.to_string();
                    self.job = None;
                }
                _ => ctx.request_repaint_after(Duration::from_millis(180)),
            }
        }
    }
    fn hwpx_canvas(&mut self, ui: &mut Ui) -> Result<()> {
        let editor = self.hwpx.as_mut().unwrap();
        editor.find_bar(ui, &mut self.page)?;
        editor.edit_bar(ui, self.id)?;
        if editor.continuous {
            return editor.continuous_canvas(ui, self.id, &mut self.page, self.zoom);
        }
        let viewport = ui.available_rect_before_wrap();
        self.view = viewport;
        if !viewport.is_positive() || self.count() == 0 {
            return Ok(());
        }
        self.page = self.page.min(self.count() - 1);
        let blocked = !self.error.is_empty();
        if !blocked {
            self.wheel(ui.ctx(), viewport)?;
        }
        let row = self.page;
        let layout = self.row_layout(row, viewport)?;
        self.scale = layout.scale;
        self.zoom = layout.zoom;
        self.content = layout.content;
        let limit = layout.limit(viewport);
        let editor = self.hwpx.as_mut().unwrap();
        if let Some(point) = editor.take_search_position(row) {
            self.pan = self.content * 0.5 - point.to_vec2() * layout.scale;
        }
        self.pan = self.pan.clamp(-limit, limit);
        if let Some(paper) = layout
            .visible_pages(viewport, self.pan, ui.ctx().pixels_per_point())
            .first()
        {
            ui.scope(|ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(viewport));
                editor.paged_canvas(ui, self.id, row, paper.rect, layout.scale)
            })
            .inner?;
        }
        self.page_scrollbar(ui, viewport, row, limit, blocked)
    }

    fn draw(&mut self, ctx: &egui::Context, titles: &[TabLabel], active: usize, full: &mut bool) {
        if self.hwpx.is_some() {
            if self.error.is_empty() {
                if let Err(e) = self.hwpx.as_mut().unwrap().shortcuts(ctx) {
                    self.error = e.to_string();
                }
                if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
                    self.cmd = Some(Cmd::Open);
                }
                let fit = ctx.input_mut(|i| {
                    if i.consume_key(Modifiers::COMMAND, Key::Num9)
                        || i.consume_key(Modifiers::COMMAND, Key::Num1)
                    {
                        Some(Cmd::Fit)
                    } else if i.consume_key(Modifiers::COMMAND, Key::Num0) {
                        Some(Cmd::Width)
                    } else {
                        None
                    }
                });
                if let Some(command) = fit {
                    self.cmd = Some(command);
                }
                for (key, step) in [(Key::PageUp, -1), (Key::PageDown, 1)] {
                    if !ctx.wants_keyboard_input()
                        && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key))
                    {
                        if let Err(e) = self.step(step) {
                            self.error = e.to_string();
                        }
                    }
                }
            }
            self.page = self.page.min(self.count().saturating_sub(1));
            self.toolbar(ctx, titles, active);
            CentralPanel::default()
                .frame(Frame::NONE.fill(Color32::from_gray(231)).inner_margin(6))
                .show(ctx, |ui| {
                    let before = self.page;
                    if let Err(e) = self.hwpx_canvas(ui) {
                        self.error = e.to_string();
                    }
                    if self.page != before {
                        self.page_text = (self.page + 1).to_string();
                        ctx.request_repaint();
                    }
                });
            self.dialogs(ctx);
            return;
        }
        if let Err(e) = self.shortcuts(ctx, full) {
            self.error = e.to_string()
        }
        if !*full {
            self.toolbar(ctx, titles, active);
        }
        if self.book {
            self.bookmarks(ctx)
        }
        if self.props {
            self.properties(ctx)
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::from_gray(231)))
            .show(ctx, |ui| {
                if let Err(e) = self.canvas(ui) {
                    self.error = e.to_string()
                }
            });
        if self.find.open {
            if let Err(e) = self.search_ui(ctx) {
                self.error = e.to_string()
            }
        }
        if self.job.is_some() {
            Area::new(Id::new(("busy", self.id)))
                .anchor(Align2::CENTER_TOP, vec2(0., 43.))
                .show(ctx, |ui| {
                    Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("변환 중");
                        });
                    });
                });
        }
        self.dialogs(ctx);
    }
}
