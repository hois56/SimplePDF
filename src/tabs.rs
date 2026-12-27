struct TabLabel {
    id: u64,
    title: String,
    detail: String,
    movable: bool,
    detached: bool,
    split: bool,
}

fn drag_window(ctx: &egui::Context, response: &Response) {
    if response.double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(
            !ctx.input(|i| i.viewport().maximized.unwrap_or(false)),
        ));
    } else if response.drag_started_by(PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

struct TabLayout {
    first: usize,
    count: usize,
    width: f32,
    start: f32,
    list_width: f32,
}

impl TabLayout {
    fn new(area: Rect, len: usize, active: usize) -> Self {
        let overflow = area.width() < len as f32 * 96.;
        let list_width = if overflow { 28. } else { 0. };
        let available = (area.width() - list_width - 6.).max(1.);
        let count = ((available / 96.).floor() as usize).clamp(1, len);
        let count = if overflow { count } else { len };
        let width = (available / count as f32).min(184.);
        let first = active.saturating_sub(count / 2).min(len - count);
        let used = width * count as f32 + list_width;
        let start = (area.center().x - used * 0.5).max(area.left());

        Self {
            first,
            count,
            width,
            start,
            list_width,
        }
    }

    fn rect(&self, n: usize, y: f32) -> Rect {
        let x = self.start + (n as f32 - self.first as f32) * self.width;
        Rect::from_min_size(pos2(x + 1., y - 14.), vec2((self.width - 2.).max(1.), 28.))
    }

    fn insertion(&self, x: f32) -> usize {
        self.first
            + ((x - self.start) / self.width)
                .round()
                .clamp(0., self.count as f32) as usize
    }
}

fn tab_parts(rect: Rect) -> (Rect, Rect) {
    let close = Rect::from_min_max(
        pos2((rect.right() - 21.).max(rect.left()), rect.top()),
        rect.max,
    );
    (
        Rect::from_min_max(rect.min, pos2(close.left(), rect.bottom())),
        close,
    )
}

fn paint_tab(
    ui: &Ui,
    painter: &Painter,
    area: Rect,
    rect: Rect,
    title: &str,
    selected: bool,
    hovered: bool,
    close_hovered: bool,
) {
    let (body, close) = tab_parts(rect);
    let y = rect.center().y;
    let paint = painter.with_clip_rect(rect.intersect(area));
    if selected || hovered {
        paint.rect_filled(
            rect,
            5.,
            if selected {
                Color32::from_rgb(228, 236, 247)
            } else {
                Color32::from_gray(242)
            },
        );
    }
    if selected {
        paint.line_segment(
            [
                pos2(rect.left() + 5., rect.bottom() - 1.),
                pos2(rect.right() - 5., rect.bottom() - 1.),
            ],
            Stroke::new(2_f32, Color32::from_rgb(55, 98, 153)),
        );
    }
    let galley = WidgetText::from(title).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        (body.width() - 8.).max(1.),
        TextStyle::Button,
    );
    paint.with_clip_rect(body.intersect(area)).galley(
        pos2(
            body.center().x - galley.size().x * 0.5,
            y - galley.size().y * 0.5,
        ),
        galley,
        Color32::BLACK,
    );
    if close_hovered {
        paint.rect_filled(
            Rect::from_center_size(close.center(), vec2(18., 18.)),
            4.,
            Color32::from_rgb(211, 220, 232),
        );
    }

    let c = close.center();
    let stroke = Stroke::new(1.4_f32, Color32::from_rgb(63, 73, 88));
    paint.line_segment([c - vec2(3., 3.), c + vec2(3., 3.)], stroke);
    paint.line_segment([c + vec2(3., -3.), c + vec2(-3., 3.)], stroke);
}

fn tab_strip(ui: &mut Ui, area: Rect, labels: &[TabLabel], active: usize) -> Option<Cmd> {
    register_tab_strip(ui.ctx(), area);
    let mut action = None;
    let layout = TabLayout::new(area, labels.len(), active);
    let TabLayout {
        first,
        count,
        width,
        start,
        list_width,
    } = layout;
    let overflow = list_width > 0.;
    if let Some(preview) = dock_preview(ui.ctx()).filter(|p| p.view == ui.ctx().viewport_id()) {
        preview.paint(ui, area, labels, &layout);
        return None;
    }
    let y = area.center().y;
    let background = ui.interact(area, Id::new("tab_drag_strip"), Sense::click_and_drag());
    drag_window(ui.ctx(), &background);
    for (n, label) in labels.iter().enumerate().skip(first).take(count) {
        let rect = layout.rect(n, y);
        let (body, close) = tab_parts(rect);
        let tab = ui
            .interact(body, Id::new(("document_tab", n)), Sense::click_and_drag())
            .on_hover_text(&label.detail);
        let cross = ui
            .interact(close, Id::new(("close_document", n)), Sense::click())
            .on_hover_text("탭 닫기");
        if tab.clicked() {
            action = Some(Cmd::SelectTab(n));
        }
        if tab.middle_clicked() || cross.clicked() {
            action = Some(Cmd::CloseTab(n));
        }
        if label.detached && n == active {
            let key = child_tab_id(ui.ctx().viewport_id());
            ui.ctx().data_mut(|d| d.insert_temp(key, body));
        }
        if label.movable && tab.drag_started_by(PointerButton::Primary) {
            let at = ui
                .input(|i| i.pointer.press_origin())
                .or(tab.interact_pointer_pos())
                .unwrap_or(body.center());
            let grab = TabGrab::new(body, at, area, ui.ctx().screen_rect().width());
            action = Some(Cmd::DragTab(n, grab));
        }
        if tab.dragged_by(PointerButton::Primary) {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        tab.context_menu(|ui| {
            if label.movable {
                if label.detached {
                    if ui.button("기본 창의 탭으로 합치기").clicked() {
                        action = Some(Cmd::ReturnTab(n));
                        ui.close_menu();
                    }
                } else {
                    if ui.button("새 창으로 분리").clicked() {
                        action = Some(Cmd::DetachTab(n));
                        ui.close_menu();
                    }
                    if labels.len() > 1 {
                        ui.menu_button("다른 탭과 나란히 보기", |ui| {
                            for (i, other) in labels
                                .iter()
                                .enumerate()
                                .filter(|(i, other)| *i != n && other.movable)
                            {
                                if ui.button(&other.title).clicked() {
                                    action = Some(Cmd::SplitTabs(n, i));
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                    if label.split && ui.button("분할 보기 해제").clicked() {
                        action = Some(Cmd::EndSplit);
                        ui.close_menu();
                    }
                }
            }
        });
        paint_tab(
            ui,
            ui.painter(),
            area,
            rect,
            &label.title,
            n == active,
            tab.hovered() || cross.hovered(),
            cross.hovered(),
        );
        if !label.detached {
            paint_dock_motion(ui, label.id, rect);
        }
    }
    if overflow {
        let rect = Rect::from_min_size(
            pos2(start + width * count as f32, y - 14.),
            vec2(list_width, 28.),
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(Align::Center)),
            |ui| {
                ui.menu_button("···", |ui| {
                    ScrollArea::vertical().max_height(360.).show(ui, |ui| {
                        for (i, label) in labels.iter().enumerate() {
                            if ui
                                .selectable_label(i == active, &label.title)
                                .on_hover_text(&label.detail)
                                .clicked()
                            {
                                action = Some(Cmd::SelectTab(i));
                                ui.close_menu();
                            }
                        }
                    });
                })
                .response
                .on_hover_text("열린 문서 목록");
            },
        );
    }
    action
}

fn can_open_document(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        || crate::hwpx::is_hwpx(path)
}

pub(crate) struct FileImport {
    path: PathBuf,
    password: String,
    read: std::sync::mpsc::Receiver<Result<ReadDocument>>,
    viewport: Option<std::sync::mpsc::Sender<(Vec2, usize)>>,
}

impl FileImport {
    fn start(
        path: PathBuf,
        password: &str,
        open_paths: Vec<PathBuf>,
        window: Option<(egui::Context, Vec2)>,
    ) -> Result<Self> {
        let source = path.clone();
        // Keep the old tab visible while the new document's first image is
        // prepared on the reader thread at the current window's physical size.
        let (viewport, target) = std::sync::mpsc::channel();
        let (viewport, repaint) = if let Some((ctx, size)) = window {
            let pixels = (size - vec2(12., 8.)).max(Vec2::splat(1.)) * ctx.pixels_per_point();
            let _ = viewport.send((pixels, ctx.input(|i| i.max_texture_side)));
            (None, Some(ctx))
        } else {
            (Some(viewport), None)
        };
        let (send, read) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("document-read".into())
            .spawn(move || {
                let aliases = if open_paths.is_empty() {
                    Vec::new()
                } else {
                    let canonical = source.canonicalize().ok();
                    open_paths
                        .into_iter()
                        .filter(|p| canonical.is_some() && p.canonicalize().ok() == canonical)
                        .collect()
                };
                let result = std::fs::read(&source)
                    .with_context(|| format!("{} 읽기 실패", source.display()))
                    .map(|bytes| {
                        let mut cover = None;
                        let bytes = if aliases.is_empty()
                            && !crate::hwpx::is_hwpx(&source)
                            && crate::screen_cover::candidate(&bytes)
                        {
                            let data = std::sync::Arc::new(bytes);
                            cover = std::panic::catch_unwind(|| {
                                crate::screen_cover::prepare(data.clone(), target)
                            })
                            .ok()
                            .and_then(Result::ok);
                            std::sync::Arc::unwrap_or_clone(data)
                        } else {
                            bytes
                        };
                        ReadDocument {
                            bytes,
                            aliases,
                            cover,
                        }
                    });
                let _ = send.send(result);
                if let Some(ctx) = repaint {
                    ctx.request_repaint();
                }
            })?;
        Ok(FileImport {
            path,
            password: password.into(),
            read,
            viewport,
        })
    }
}

struct ReadDocument {
    bytes: Vec<u8>,
    cover: Option<crate::screen_cover::Cover>,
    aliases: Vec<PathBuf>,
}

pub struct App {
    tabs: Vec<DocumentTab>,
    active: usize,
    next_id: u64,
    pending: VecDeque<PathBuf>,
    file_import: Option<FileImport>,
    full: bool,
    closing: bool,
    floating: Vec<FloatingWindow>,
    tab_drag: Option<DragSource>,
    tab_grab: TabGrab,
    split: Option<[u64; 2]>,
    split_ratio: f32,
    split_sync_scroll: bool,
    last_title: String,
    pub(crate) inbox: Option<crate::instance::Inbox>,
    pub(crate) updater: Option<crate::updater::Updater>,
}

impl App {
    pub(crate) fn verify_zoom_step(&mut self, zoom: f32) -> Result<()> {
        let tab = &mut self.tabs[self.active];
        ensure!(
            tab.error.is_empty() && tab.doc.is_some() && tab.surfaces.contains_key(&tab.page),
            "zoom probe requires a visible PDF page"
        );
        tab.change_zoom(zoom);
        Ok(())
    }

    pub(crate) fn opening_document(&self) -> bool {
        let tab = &self.tabs[self.active];
        tab.error.is_empty()
            && tab.prompt.is_none()
            && (self.file_import.is_some() || !self.pending.is_empty() || tab.opening_preview)
    }

    pub(crate) fn preload_first(paths: &[PathBuf]) -> Option<FileImport> {
        FileImport::start(std::path::absolute(paths.first()?).ok()?, "", vec![], None).ok()
    }

    pub(crate) fn with_preload(mut self, preload: Option<FileImport>) -> Self {
        if preload.is_some() {
            self.pending.pop_front();
            self.file_import = preload;
        }
        self
    }

    pub fn new(cc: &eframe::CreationContext<'_>, paths: Vec<PathBuf>) -> Self {
        let ctx = &cc.egui_ctx;
        ctx.set_visuals(Visuals::light());
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut defs = FontDefinitions::default();
        if let Ok(data) = std::fs::read(default_font()) {
            defs.font_data.insert(
                "Malgun".into(),
                std::sync::Arc::new(FontData::from_owned(data)),
            );
            defs.families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "Malgun".into());
        }
        ctx.set_fonts(defs.clone());
        let mut style = (*ctx.style()).clone();
        style.visuals.panel_fill = Color32::from_rgb(249, 249, 250);
        style.spacing.item_spacing = vec2(3., 3.);
        style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(238, 240, 243);
        ctx.set_style(style);
        Self {
            tabs: vec![DocumentTab::new(0, defs)],
            active: 0,
            next_id: 1,
            pending: paths.into(),
            file_import: None,
            full: false,
            closing: false,
            floating: vec![],
            tab_drag: None,
            tab_grab: TabGrab::default(),
            split: None,
            split_ratio: 0.5,
            split_sync_scroll: false,
            last_title: String::new(),
            inbox: None,
            updater: None,
        }
    }

    fn select(&mut self, index: usize, ctx: &egui::Context) {
        if index >= self.tabs.len() || index == self.active {
            return;
        }
        // Retain the current view of only the most recently hidden tab.
        let previous = self.tabs[self.active].id;
        let next = self.tabs[index].id;
        if self.tabs[index].hwpx.is_some() {
            self.split = None;
        }
        if let Some(pair) = &mut self.split {
            if !pair.contains(&next) {
                if let Some(slot) = pair.iter_mut().find(|item| **item == previous) {
                    *slot = next;
                }
            }
        }
        let still_visible = self.split.is_some_and(|pair| pair.contains(&previous));
        if !still_visible {
            for (i, tab) in self.tabs.iter_mut().enumerate() {
                if i == self.active {
                    tab.suspend_view();
                } else if i != index && !self.split.is_some_and(|pair| pair.contains(&tab.id)) {
                    tab.release_page_textures();
                }
            }
        }
        self.tabs[self.active].drag = None;
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        self.active = index;
        let tab = &mut self.tabs[index];
        tab.refresh_editor_font = tab.edit.is_some();
        tab.edit_focus = tab.edit.is_some();
        ctx.request_repaint();
    }

    fn add(&mut self, doc: Session, ctx: &egui::Context) {
        self.prepare_tab(ctx);
        self.tabs[self.active].install_doc(doc);
    }

    fn prepare_tab(&mut self, ctx: &egui::Context) {
        if self.tabs[self.active].occupied() {
            let current = &self.tabs[self.active];
            let mut tab = DocumentTab::new(self.next_id, current.base_fonts.clone());
            self.next_id += 1;
            tab.book = current.book;
            self.tabs.push(tab);
            self.select(self.tabs.len() - 1, ctx);
        }
    }

    fn focus_open_document(
        &mut self,
        matches: impl Fn(&PathBuf) -> bool,
        ctx: &egui::Context,
    ) -> bool {
        for floating in &mut self.floating {
            if let Some(i) = floating.tabs.iter().position(|t| t.path().is_some_and(&matches)) {
                floating.select(i, ctx);
                ctx.send_viewport_cmd_to(floating.viewport(), ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd_to(floating.viewport(), ViewportCommand::Focus);
                return true;
            }
        }
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.path().is_some_and(&matches))
        {
            self.select(i, ctx);
            return true;
        }
        false
    }

    fn open_path(&mut self, path: PathBuf, password: &str, ctx: &egui::Context) -> Result<()> {
        let path = std::path::absolute(path)?;
        if self.focus_open_document(|p| p == &path, ctx) {
            return Ok(());
        }
        let open_paths: Vec<_> = self
            .tabs
            .iter()
            .chain(self.floating.iter().flat_map(|f| &f.tabs))
            .filter_map(|tab| tab.path().cloned())
            .collect();
        let tab = &self.tabs[self.active];
        let size = if tab.view.is_positive() {
            tab.view.size()
        } else {
            ctx.screen_rect().size()
                - vec2(if tab.book { OUTLINE_WIDTH } else { 0. }, TOOLBAR_HEIGHT)
        };
        self.file_import = Some(FileImport::start(
            path,
            password,
            open_paths,
            Some((ctx.clone(), size)),
        )?);
        Ok(())
    }

    fn finish_open(
        &mut self,
        import: FileImport,
        read: ReadDocument,
        ctx: &egui::Context,
    ) -> Result<()> {
        let FileImport { path, password, .. } = import;
        if self.focus_open_document(|p| p == &path || read.aliases.contains(p), ctx) {
            return Ok(());
        }
        let bytes = read.bytes;
        if crate::hwpx::is_hwpx(&path) {
            let editor = crate::hwpx_editor::Editor::open(path, bytes)?;
            self.prepare_tab(ctx);
            self.split = None;
            self.tabs[self.active].hwpx = Some(editor);
            return Ok(());
        }
        let retry = !password.is_empty();
        match Session::open(bytes, Some(path.clone()), password) {
            Ok(doc) => {
                self.add(doc, ctx);
                let tab = &mut self.tabs[self.active];
                tab.opening_preview = true;
                if let Some(cover) = read.cover {
                    if let Some(ready) = cover.ready {
                        let max_side = ctx.input(|i| i.max_texture_side);
                        if ready.request.pixels.iter().all(|n| *n <= max_side) {
                            tab.page_sizes.insert(0, ready.page_size.unwrap());
                            tab.apply_rendered_page(ctx, ready, &[]);
                        }
                    }
                    tab.display_cover = Some(cover.source);
                }
            }
            Err(e) if e.to_string().contains("암호") => {
                let tab = &mut self.tabs[self.active];
                tab.ask(Prompt::Password(path), "");
                if retry {
                    tab.error = e.to_string();
                }
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }

    fn begin_shutdown(&mut self, ctx: &egui::Context, hide: bool) {
        if let Some(updater) = &mut self.updater {
            updater.install_after_exit();
        }
        self.closing = true;
        for tab in &mut self.tabs {
            tab.render_worker = None;
            tab.discard_ahead();
        }
        if hide {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn close_tab(&mut self, index: usize, ctx: &egui::Context) -> Result<()> {
        if index >= self.tabs.len() {
            return Ok(());
        }
        ensure!(
            self.tabs[index].job.is_none(),
            "변환을 마친 뒤 닫아 주세요."
        );
        if !self.tabs[index].leave()? {
            return Ok(());
        }
        self.tabs[index].render_worker = None;
        self.tabs[index].discard_ahead();
        let closed = self.tabs[index].id;
        let sibling = self.remove_from_split(closed);
        if self.tabs.len() == 1 {
            if !self.floating.is_empty() {
                self.promote_floating(ctx);
            } else {
                self.begin_shutdown(ctx, false);
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return Ok(());
            }
        } else {
            if self.active == index {
                self.select(
                    if let Some(sibling) = sibling {
                        sibling
                    } else if index + 1 < self.tabs.len() {
                        index + 1
                    } else {
                        index - 1
                    },
                    ctx,
                );
            }
            self.tabs.remove(index);
            if self.active > index {
                self.active -= 1;
            }
        }
        ctx.request_repaint();
        Ok(())
    }

    fn exit_window(&mut self, ctx: &egui::Context) -> Result<bool> {
        ensure!(
            self.tabs.iter().all(|t| t.job.is_none()),
            "변환을 마친 뒤 닫아 주세요."
        );
        let start = self.active;
        for offset in 0..self.tabs.len() {
            let i = (start + offset) % self.tabs.len();
            if self.tabs[i].edit.is_some() || self.tabs[i].dirty() {
                self.select(i, ctx);
                if !self.tabs[i].leave()? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn dispatch(&mut self, cmd: Cmd, ctx: &egui::Context) -> Result<()> {
        match cmd {
            Cmd::Open => {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("PDF · 한글(HWPX)", &["pdf", "hwpx"])
                    .pick_files()
                {
                    self.pending.extend(files);
                }
            }
            Cmd::New => self.add(
                Session::open(Document::blank()?.bytes()?, None, String::new())?,
                ctx,
            ),
            Cmd::HwpxToPdf => {
                let h = self.tabs[self.active]
                    .hwpx
                    .as_mut()
                    .context("한글 문서를 먼저 열어 주세요.")?;
                h.finish()?;
                let pdf = Session::open(h.core.render_document_pdf_native()?, None, String::new())?;
                self.add(pdf, ctx);
            }
            Cmd::Unlock(path, pass) => self.open_path(path, &pass, ctx)?,
            Cmd::SelectTab(i) => self.select(i, ctx),
            Cmd::DetachTab(i) => self.detach(i, None, ctx)?,
            Cmd::DragTab(i, grab) => {
                if let Some(tab) = self.tabs.get(i).filter(|tab| tab.doc.is_some()) {
                    if self.tab_drag.is_none() && native_strip(ctx).is_some() {
                        self.tab_grab = grab;
                        self.tab_drag = Some(DragSource::Main(tab.id));
                    }
                }
            }
            Cmd::ReturnTab(_) => {}
            Cmd::SplitTabs(left, right) => self.start_split(left, right, ctx)?,
            Cmd::EndSplit => self.split = None,
            Cmd::CloseTab(i) => self.close_tab(i, ctx)?,
            Cmd::CloseCurrent => self.close_tab(self.active, ctx)?,
            other => self.tabs[self.active].execute(other)?,
        }
        Ok(())
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // The first native frame knows the actual monitor DPI. Extraction
        // already runs in parallel and only the final raster needs this size.
        if let Some(tx) = self.file_import.as_mut().and_then(|i| i.viewport.take()) {
            let bounds = ctx.screen_rect().size() - vec2(OUTLINE_WIDTH + 12., TOOLBAR_HEIGHT + 8.);
            let _ = tx.send((bounds * ctx.pixels_per_point(), ctx.input(|i| i.max_texture_side)));
        }
        if self.closing { return; }
        self.pending.extend(ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.as_ref())
                .filter(|p| can_open_document(p))
                .cloned()
                .collect::<Vec<_>>()
        }));
        for tab in &mut self.tabs {
            tab.poll_job(ctx);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            match self.exit_window(ctx) {
                Ok(true) => {
                    if !self.floating.is_empty() {
                        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                        self.promote_floating(ctx);
                    } else {
                        // All save prompts succeeded. Stop speculative decoding
                        // before the UI releases document handles and the GL context.
                        self.begin_shutdown(ctx, true);
                        return;
                    }
                }
                Ok(false) => ctx.send_viewport_cmd(ViewportCommand::CancelClose),
                Err(e) => {
                    self.tabs[self.active].error = e.to_string();
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                }
            }
        }
        if let Some(inbox) = &self.inbox {
            match inbox.receive(&mut self.pending) {
                Ok(true) => {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                Err(e) => self.tabs[self.active].error = e.to_string(),
                Ok(false) => {}
            }
        }
        if !self.tabs[self.active].workspace_open()
            && self.tabs[self.active].prompt.is_none()
            && self.tabs[self.active].error.is_empty()
        {
            if let Some(import) = &self.file_import {
                use std::sync::mpsc::TryRecvError;
                let result = match import.read.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(8));
                        None
                    }
                    Err(TryRecvError::Disconnected) => {
                        Some(Err(anyhow::anyhow!("문서 읽기가 중단되었습니다.")))
                    }
                };
                if let Some(result) = result {
                    let import = self.file_import.take().unwrap();
                    if let Err(e) = result.and_then(|bytes| self.finish_open(import, bytes, ctx)) {
                        self.tabs[self.active].error = format!("{e:#}");
                    }
                    ctx.request_repaint();
                }
            } else if !self.tabs[self.active].opening_preview {
                if let Some(path) = self.pending.pop_front() {
                    if let Err(e) = self.open_path(path, "", ctx) {
                        self.tabs[self.active].error = format!("{e:#}");
                    }
                    ctx.request_repaint();
                }
            }
            if !self.tabs[self.active].workspace_open()
                && self.tabs[self.active].prompt.is_none()
                && self.tabs[self.active].error.is_empty()
            {
                let cmd = ctx.input_mut(|i| {
                    if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab) {
                        Some(Cmd::SelectTab(
                            (self.active + self.tabs.len() - 1) % self.tabs.len(),
                        ))
                    } else if i.consume_key(Modifiers::COMMAND, Key::Tab) {
                        Some(Cmd::SelectTab((self.active + 1) % self.tabs.len()))
                    } else if i.consume_key(Modifiers::COMMAND, Key::W) {
                        Some(Cmd::CloseCurrent)
                    } else {
                        None
                    }
                });
                if let Some(cmd) = cmd {
                    if let Err(e) = self.dispatch(cmd, ctx) {
                        self.tabs[self.active].error = e.to_string();
                    }
                }
            }
        }
        let root_strip_id = strip_id(ctx.viewport_id());
        ctx.data_mut(|d| d.remove::<(Rect, f32)>(root_strip_id));
        let titles: Vec<_> = self
            .tabs
            .iter()
            .map(|tab| TabLabel::from_tab(tab, false, self.split.is_some()))
            .collect();
        let drawn = self.active;
        let pane_clicked = if let Some((other, left)) = self.split_panes() {
            draw_split(
                ctx,
                &mut self.tabs,
                drawn,
                other,
                left,
                &titles,
                &mut self.full,
                &mut self.split_ratio,
                &mut self.split_sync_scroll,
            )
        } else {
            self.tabs[drawn].draw(ctx, &titles, drawn, &mut self.full);
            None
        };
        let tab = &mut self.tabs[drawn];
        let command = tab.cmd.take();
        if !tab.workspace_open() && tab.prompt.is_none() && tab.error.is_empty() {
            if let Some(cmd) = command {
                if let Err(e) = self.dispatch(cmd, ctx) {
                    self.tabs[self.active].error = e.to_string();
                }
                ctx.request_repaint();
            }
        }
        if let Some(index) = pane_clicked {
            if self.split_panes().is_some() && index < self.tabs.len() && index != self.active {
                self.select(index, ctx);
                let tab = &self.tabs[index];
                let focus = if tab.edit.is_some() {
                    Id::new(("inline_text", tab.id))
                } else {
                    tab.canvas_id()
                };
                ctx.memory_mut(|m| m.request_focus(focus));
            }
        }
        self.finish_tab_drag(ctx);
        self.draw_floating(ctx);
        if let Some(updater) = &mut self.updater {
            updater.update(ctx, self.floating.is_empty());
        }
        if let Some(import) = &self.file_import {
            let name = import
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            Area::new(Id::new("document_open_progress"))
                .anchor(Align2::CENTER_TOP, vec2(0., 43.))
                .show(ctx, |ui| {
                    Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(format!("{name} 여는 중"));
                        });
                    });
                });
            ctx.request_repaint_after(Duration::from_millis(180));
        }
        let title = self.tabs[self.active].title();
        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(ViewportCommand::Title(title));
        }
    }
}

pub fn verify_tabs_and_outline(first: &Path, other: &Path) -> Result<()> {
    use eframe::App as _;
    let list: Vec<_> = [
        (None, 0),
        (Some(2), 1),
        (Some(2), 2),
        (Some(7), 1),
        (Some(15), 0),
        (Some(12), 0),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (page, depth))| Bookmark {
        title: i.to_string(),
        depth,
        dest: page.map(|page| Destination { page, point: None }),
    })
    .collect();
    let open = HashSet::new();
    for (page, expected) in [
        (0, None),
        (2, Some(2)),
        (4, Some(2)),
        (7, Some(3)),
        (11, Some(3)),
        (14, Some(5)),
        (20, Some(4)),
    ] {
        ensure!(
            current_bookmark(&list, page, None, &open) == expected,
            "절 사이의 강조 {page}"
        );
    }
    ensure!(
        current_bookmark(&list, 4, Some(1), &open) == Some(1),
        "같은 페이지에서 선택한 책갈피"
    );
    ensure!(
        current_bookmark(&list, 5, None, &HashSet::from([0, 1])) == Some(0),
        "접힌 상위 항목 강조"
    );

    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(&cc, vec![]);
    let mut frame = eframe::Frame::_new_kittest();
    let mut tick = |app: &mut App, events: Vec<Event>, dropped: Vec<PathBuf>, mods: Modifiers| {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(920., 660.))),
            modifiers: mods,
            events,
            dropped_files: dropped
                .into_iter()
                .map(|path| DroppedFile {
                    path: Some(path),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| app.update(ctx, &mut frame));
    };
    tick(
        &mut app,
        vec![],
        vec![first.into(), other.into()],
        Modifiers::NONE,
    );
    ensure!(
        app.file_import.is_some() && app.tabs[0].doc.is_none(),
        "파일을 읽는 동안 먼저 창을 표시"
    );
    let start = Instant::now();
    let mut first_visible = false;
    while app.opening_document() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
        tick(&mut app, vec![], vec![], Modifiers::NONE);
        first_visible |= app.tabs.len() == 1 && app.tabs[0].surfaces.contains_key(&0);
    }
    ensure!(
        first_visible && app.tabs.len() == 2 && app.active == 1 && app.tabs[1].view.top() == 40.,
        "복수 드롭 및 한 줄 헤더"
    );
    let click = |pt: Pos2, down: bool| {
        vec![
            Event::PointerMoved(pt),
            Event::PointerButton {
                pos: pt,
                button: PointerButton::Primary,
                pressed: down,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    let saved_texture = app.tabs[0].surfaces.get(&0).context("숨겨진 탭 본문")?.id();
    let tab = ctx
        .read_response(Id::new(("document_tab", 0usize)))
        .context("첫 번째 탭")?
        .rect
        .center();
    for down in [true, false] {
        tick(&mut app, click(tab, down), vec![], Modifiers::NONE);
    }
    ensure!(app.active == 0, "탭 클릭");
    ensure!(app.tabs[0].surfaces.get(&0).is_some_and(|t| t.id() == saved_texture),
        "이전 탭 복귀 시 원래 해상도 유지");
    let a = &mut app.tabs[0];
    a.change_zoom(1.5);
    a.find.query = "문서별 검색".into();
    a.collapsed.insert(2);
    a.begin_edit(
        0,
        pos2(50., 50.),
        Some(Rect::from_min_size(pos2(50., 50.), vec2(150., 40.))),
    )?;
    a.edit.as_mut().unwrap().text = "미완료 편집".into();
    let key = |k, mods| {
        vec![Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        }]
    };
    tick(
        &mut app,
        key(Key::Tab, Modifiers::COMMAND),
        vec![],
        Modifiers::COMMAND,
    );
    ensure!(
        app.active == 1
            && app.tabs[1].zoom == 1.
            && app.tabs[1].edit.is_none()
            && app.tabs[1].find.query.is_empty(),
        "탭 격리"
    );
    app.tabs[1].go(1)?;
    app.open_path(first.into(), "", &ctx)?;
    ensure!(
        app.tabs.len() == 2
            && app.active == 0
            && app.tabs[0].zoom == 1.5
            && app.tabs[0].collapsed.contains(&2)
            && app.tabs[0].find.query == "문서별 검색"
            && app.tabs[0]
                .edit
                .as_ref()
                .is_some_and(|e| e.text == "미완료 편집")
            && app.tabs[0].has_pending_edit(),
        "다시 연 탭의 편집과 보기 복원"
    );
    app.tabs[0].commit()?;
    ensure!(
        app.tabs[0].session()?.dirty() && !app.tabs[1].session()?.dirty(),
        "저장 상태 격리"
    );
    app.select(1, &ctx);
    ensure!(app.tabs[1].page == 1, "탭별 현재 페이지");
    tick(&mut app, vec![], vec![], Modifiers::NONE);
    let close = ctx
        .read_response(Id::new(("close_document", 1usize)))
        .context("탭 닫기")?
        .rect
        .center();
    for down in [true, false] {
        tick(&mut app, click(close, down), vec![], Modifiers::NONE);
    }
    ensure!(
        app.tabs.len() == 1 && app.active == 0 && app.tabs[0].session()?.dirty(),
        "다른 탭을 닫은 뒤 편집 보존"
    );
    app.tabs[0].execute(Cmd::Undo)?;
    ensure!(!app.tabs[0].session()?.dirty(), "탭 복귀 후 실행 취소");
    tick(
        &mut app,
        key(Key::W, Modifiers::COMMAND),
        vec![],
        Modifiers::COMMAND,
    );
    ensure!(app.closing, "마지막 탭 닫기 시 앱 종료");
    Ok(())
}

#[test]
fn hwpx_scrolls_across_pages_and_jumps_to_last() -> Result<()> {
    let mut core = rhwp::DocumentCore::new_empty();
    core.create_blank_document_native()?;
    for page in 0..3 {
        core.insert_text_native(0, page, 0, "한글 문서")?;
        if page < 2 {
            core.insert_page_break_native(0, page, 5)?;
        }
    }
    let (path, bytes) = if let Some(path) = std::env::var_os("SIMPLEPDF_HWPX_PAGING_SAMPLE") {
        let path = PathBuf::from(path);
        let bytes = std::fs::read(&path)?;
        (path, bytes)
    } else {
        (PathBuf::from("세 쪽.hwpx"), core.export_hwpx_native()?)
    };
    let ctx = egui::Context::default();
    let mut tab = DocumentTab::new(7, FontDefinitions::default());
    tab.hwpx = Some(crate::hwpx_editor::Editor::open(path, bytes)?);
    let count = tab.count();
    eprintln!("HWPX physical pages = {count}");
    assert!(count >= 3, "쪽 나눔 인식");
    let frame = |tab: &mut DocumentTab, events: Vec<Event>| {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000., 740.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| tab.draw(ctx, &[], 0, &mut false));
        assert!(tab.error.is_empty(), "{}", tab.error);
    };
    frame(&mut tab, vec![]);
    let notch = |y: f32, modifiers: Modifiers| {
        vec![
            Event::PointerMoved(pos2(500., 400.)),
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0., y),
                modifiers,
            },
        ]
    };
    let visible = |tab: &DocumentTab| {
        let rect = ctx
            .read_response(Id::new(("hwpx_hit", tab.id, tab.page)))
            .unwrap()
            .rect;
        assert!(tab.view.contains_rect(rect));
        assert!((rect.center() - tab.view.center()).length() < 1.);
    };
    visible(&tab);
    frame(&mut tab, notch(-1., Modifiers::NONE));
    assert_eq!(tab.page, 1, "창 맞춤에서 휠 한 칸당 한 쪽");
    visible(&tab);
    frame(&mut tab, notch(1., Modifiers::NONE));
    assert_eq!(tab.page, 0);
    tab.change_zoom(0.75);
    frame(&mut tab, notch(-0.25, Modifiers::NONE));
    assert_eq!(tab.page, 0);
    for _ in 0..3 {
        frame(&mut tab, notch(-0.25, Modifiers::NONE));
    }
    assert_eq!(tab.page, 1);
    visible(&tab);
    tab.execute(Cmd::Fit)?;
    tab.go(0)?;
    frame(&mut tab, notch(1., Modifiers::CTRL));
    assert!(tab.zoom > 1. && tab.page == 0, "Ctrl+휠 확대");
    let center = tab.pan.y;
    frame(&mut tab, notch(-1., Modifiers::NONE));
    assert!(
        tab.pan.y < center && tab.page == 0,
        "확대 시 쪽 안에서 스크롤"
    );
    for _ in 0..40 {
        if tab.page > 0 {
            break;
        }
        frame(&mut tab, notch(-1., Modifiers::NONE));
    }
    assert_eq!(tab.page, 1, "확대한 쪽의 끝에서 다음 쪽 진입");
    assert!(tab.pan.y > 0., "다음 쪽의 위쪽부터 표시");
    tab.execute(Cmd::Width)?;
    frame(&mut tab, vec![]);
    assert!((tab.content.x - tab.view.width() + 12.).abs() < 1.);
    tab.execute(Cmd::Fit)?;
    tab.go(0)?;
    let wheel = || Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0., -115.),
        modifiers: Modifiers::NONE,
    };
    for _ in 0..9 {
        frame(
            &mut tab,
            vec![Event::PointerMoved(pos2(500., 400.)), wheel()],
        );
    }
    for _ in 0..20 {
        frame(&mut tab, vec![]);
    }
    assert!(
        tab.page > 0 && tab.page < count,
        "휠로 2쪽 이후로 이동, 현재 {} / {count}",
        tab.page + 1
    );
    let screen = Rect::from_min_max(pos2(0., 80.), pos2(1000., 740.));
    for i in 0..count {
        tab.go(i)?;
        frame(&mut tab, vec![]);
        let paper = ctx
            .read_response(Id::new(("hwpx_hit", tab.id, i)))
            .context("쪽 그리기")?;
        assert!(
            screen.contains(paper.rect.center()),
            "{}쪽이 화면에 표시되지 않았습니다",
            i + 1
        );
        assert_eq!(tab.page_text, (i + 1).to_string());
    }
    tab.go(count - 1)?;
    frame(&mut tab, vec![]);
    frame(&mut tab, vec![]);
    assert_eq!(tab.page_text, count.to_string());
    tab.step(-1)?;
    frame(&mut tab, vec![]);
    assert_eq!(tab.page_text, (count - 1).to_string());
    frame(
        &mut tab,
        vec![Event::Key {
            key: Key::PageUp,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(tab.page_text, (count - 2).to_string());
    tab.go(0)?;
    tab.hwpx.as_mut().unwrap().continuous = true;
    frame(&mut tab, vec![]);
    // A continuous viewport must paint both pages during a partial scroll.
    let mut both = false;
    for _ in 0..5 {
        frame(
            &mut tab,
            vec![Event::PointerMoved(pos2(500., 400.)), wheel()],
        );
        both |= [0usize, 1].iter().all(|&i| {
            ctx.read_response(Id::new(("hwpx_hit", tab.id, i)))
                .is_some_and(|p| p.rect.intersect(screen).height() > 30.)
        });
    }
    assert!(both, "쪽 경계에서 두 쪽이 함께 보여야 합니다");
    Ok(())
}

#[test]
fn dropped_hwpx_opens_editable_and_coexists_with_pdf_tabs() -> Result<()> {
    use eframe::App as _;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("시험 문서.HWPX");
    let mut original = rhwp::DocumentCore::new_empty();
    original.create_blank_document_native()?;
    original.insert_text_native(0, 0, 0, "한글 문서")?;
    let hwpx = original.export_hwpx_native()?;
    std::fs::write(&path, &hwpx)?;

    let ctx = egui::Context::default();
    let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), vec![]);
    let mut frame = eframe::Frame::_new_kittest();
    let mut input = RawInput::default();
    input.dropped_files.push(DroppedFile {
        path: Some(path.clone()),
        ..Default::default()
    });
    let _ = ctx.run(input, |ctx| app.update(ctx, &mut frame));
    let start = Instant::now();
    while app.file_import.is_some() {
        ensure!(
            start.elapsed() < Duration::from_secs(60),
            "HWPX 열기 시간 초과"
        );
        std::thread::sleep(Duration::from_millis(25));
        let _ = ctx.run(RawInput::default(), |ctx| app.update(ctx, &mut frame));
    }

    assert_eq!(app.tabs[0].title(), "시험 문서.HWPX");
    app.open_path(path.clone(), "", &ctx)?;
    assert!(app.file_import.is_none());
    let editor = app.tabs[0].hwpx.as_mut().context("HWPX 탭")?;
    assert!(!editor.dirty());
    let pdf = Document::open(editor.core.render_document_pdf_native()?, "")?;
    let text: String = pdf.page(0)?.layout()?.glyphs.iter().map(|g| g.ch).collect();
    assert!(text.contains("한글"), "{text}");
    app.dispatch(Cmd::New, &ctx)?;
    assert_eq!(app.tabs.len(), 2);
    app.open_path(path.clone(), "", &ctx)?;
    assert_eq!(app.active, 0);
    assert_eq!(std::fs::read(path)?, hwpx);
    Ok(())
}
