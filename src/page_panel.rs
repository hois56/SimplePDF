use crate::{pdf::Document, session};
use anyhow::{ensure, Context as _, Result};
use eframe::egui::*;
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Add,
    Merge,
    Extract,
}
impl Operation {
    fn label(self) -> &'static str {
        match self {
            Self::Add => "PDF 페이지 추가",
            Self::Merge => "PDF 파일 병합",
            Self::Extract => "페이지 추출",
        }
    }
    fn action(self) -> &'static str {
        match self {
            Self::Add => "선택한 위치에 추가",
            Self::Merge => "병합 PDF 저장…",
            Self::Extract => "추출 PDF 저장…",
        }
    }
}

struct Source {
    id: u64,
    name: String,
    doc: Option<Document>,
    range: String,
}
impl Source {
    fn selection(&self, current: &Document) -> Result<Vec<usize>> {
        session::pages(&self.range, self.doc.as_ref().unwrap_or(current).count())
    }
}
pub struct PagePanel {
    op: Operation,
    current_name: String,
    card: usize,
    source: Vec<Source>,
    next: u64,
    insert_after: bool,
    last_pick: Option<usize>,
    picked: BTreeSet<usize>,
    range: String,
    range_error: bool,
    zoom_page: bool,
    thumbnails: HashMap<(u64, usize), Option<TextureHandle>>,
    notice: String,
}
pub enum Outcome {
    Close,
    Save(Vec<u8>, String),
    Insert(usize),
}

const BLUE: Color32 = Color32::from_rgb(35, 95, 168);
const PALE: Color32 = Color32::from_rgb(232, 243, 255);
const MUTED: Color32 = Color32::from_rgb(83, 101, 123);
const EDGE: Color32 = Color32::from_rgb(215, 225, 236);
const BG: Color32 = Color32::from_rgb(243, 247, 252);
impl PagePanel {
    pub fn new(op: Operation, current: usize, name: String) -> Self {
        let source = if op == Operation::Merge {
            vec![Source {
                id: 1,
                name: name.clone(),
                doc: None,
                range: "전체".into(),
            }]
        } else {
            vec![]
        };
        Self {
            op,
            current_name: name,
            card: current,
            source,
            next: 2,
            insert_after: true,
            last_pick: Some(current),
            picked: [current].into(),
            range: (current + 1).to_string(),
            range_error: false,
            zoom_page: true,
            thumbnails: HashMap::new(),
            notice: String::new(),
        }
    }
    pub fn insert_into(&self, dest: &Document, at: usize) -> Result<()> {
        ensure!(!self.source.is_empty(), "추가할 PDF를 선택하세요.");
        let mut at = at;
        for item in &self.source {
            let doc = item.doc.as_ref().context("추가할 PDF가 없습니다.")?;
            ensure!(
                doc.extractable(),
                "이 PDF는 페이지 추출 권한이 제한되어 있습니다."
            );
            let pages = item.selection(dest)?;
            dest.import_at(doc, &pages, at)?;
            at += pages.len();
        }
        Ok(())
    }
    fn merge(&self, current: &Document) -> Result<Vec<u8>> {
        ensure!(
            self.source.len() >= 2,
            "병합할 PDF를 한 개 이상 더 추가하세요."
        );
        let doc = Document::empty()?;
        for source in &self.source {
            let from = source.doc.as_ref().unwrap_or(current);
            ensure!(
                from.extractable(),
                "{}에는 페이지 추출 권한이 없습니다.",
                source.name
            );
            doc.import(from, &source.selection(current)?)?;
        }
        let data = doc.bytes()?;
        ensure!(
            Document::open(data.clone(), "")?.count() == doc.count(),
            "병합 PDF 페이지 수를 확인할 수 없습니다."
        );
        Ok(data)
    }
    fn add_sources(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .set_title("작업에 추가할 PDF")
            .add_filter("PDF", &["pdf"])
            .pick_files()
        else {
            return;
        };
        self.open_sources(paths);
    }
    fn open_sources(&mut self, paths: Vec<PathBuf>) {
        let mut failed = vec![];
        for path in paths {
            let name = path
                .file_name()
                .map_or_else(|| "PDF".into(), |s| s.to_string_lossy().into_owned());
            match (|| -> Result<Document> {
                let doc = Document::open(std::fs::read(&path)?, "")?;
                ensure!(doc.extractable(), "페이지 추출 권한이 없습니다.");
                Ok(doc)
            })() {
                Ok(doc) => {
                    let id = self.next;
                    self.next += 1;
                    self.source.push(Source {
                        id,
                        name,
                        doc: Some(doc),
                        range: "전체".into(),
                    });
                }
                Err(e) => failed.push(format!("{name}: {e}")),
            }
        }
        self.notice = failed.join("\n");
    }
    fn thumb(
        &mut self,
        ctx: &Context,
        doc: &Document,
        id: u64,
        page: usize,
    ) -> Option<TextureHandle> {
        let key = (id, page);
        if !self.thumbnails.contains_key(&key) {
            if self.thumbnails.len() >= 160 {
                self.thumbnails
                    .retain(|&(i, p), _| i == id && p.abs_diff(page) < 45);
            }
            let tex = doc
                .page(page)
                .and_then(|p| p.render(260. / p.size.x.max(p.size.y)))
                .ok()
                .map(|img| {
                    ctx.load_texture(
                        format!("page-panel-{id}-{page}"),
                        ColorImage::from_rgba_unmultiplied(
                            [img.width() as usize, img.height() as usize],
                            img.as_raw(),
                        ),
                        TextureOptions::LINEAR,
                    )
                });
            self.thumbnails.insert(key, tex);
        }
        self.thumbnails.get(&key).cloned().flatten()
    }
    fn canonical_selection(&self) -> String {
        if self.picked.is_empty() {
            return String::new();
        }
        let mut result = Vec::new();
        let mut running = None;
        for &page in &self.picked {
            match running {
                Some((a, b)) if b + 1 == page => running = Some((a, page)),
                Some((a, b)) => {
                    result.push(range_label(a, b));
                    running = Some((page, page));
                }
                None => running = Some((page, page)),
            }
        }
        if let Some((a, b)) = running {
            result.push(range_label(a, b));
        }
        result.join(", ")
    }
    fn pick(&mut self, page: usize, shift: bool) {
        if shift {
            let a = self.last_pick.unwrap_or(page);
            let add = !self.picked.contains(&page);
            for p in a.min(page)..=a.max(page) {
                if add {
                    self.picked.insert(p);
                } else {
                    self.picked.remove(&p);
                }
            }
        } else {
            if !self.picked.remove(&page) {
                self.picked.insert(page);
            }
            self.last_pick = Some(page);
        }
        self.range = self.canonical_selection();
        self.range_error = false;
    }
    fn page_grid(&mut self, ui: &mut Ui, doc: &Document, height: f32) {
        let cols = ((ui.available_width() + 6.) / 103.).floor().max(1.) as usize;
        let rows = doc.count().div_ceil(cols);
        ui.spacing_mut().item_spacing = vec2(7., 7.);
        ScrollArea::vertical()
            .id_salt("preview-grid")
            .max_height(height)
            .auto_shrink([false, false])
            .show_rows(ui, 126., rows, |ui, row_range| {
                for row in row_range {
                    ui.horizontal(|ui| {
                        for p in row * cols..((row + 1) * cols).min(doc.count()) {
                            let selected = if self.op == Operation::Extract {
                                self.picked.contains(&p)
                            } else {
                                self.card == p
                            };
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(96., 124.), Sense::click());
                            let painter = ui.painter_at(rect);
                            painter.rect(
                                rect,
                                7.,
                                if selected { PALE } else { Color32::WHITE },
                                Stroke::new(
                                    if selected { 1.7 } else { 1. },
                                    if selected { BLUE } else { EDGE },
                                ),
                                StrokeKind::Inside,
                            );
                            let image_rect = Rect::from_center_size(
                                rect.center_top() + vec2(0., 50.),
                                vec2(80., 86.),
                            );
                            if let Some(texture) = self.thumb(ui.ctx(), doc, 0, p) {
                                paint_image(&painter, &texture, image_rect);
                            }
                            painter.text(
                                rect.center_bottom() - vec2(0., 12.),
                                Align2::CENTER_CENTER,
                                if self.op == Operation::Extract && selected {
                                    format!("✓  {}쪽", p + 1)
                                } else {
                                    format!("{}쪽", p + 1)
                                },
                                FontId::proportional(12.),
                                if selected { BLUE } else { MUTED },
                            );
                            response.widget_info(|| {
                                WidgetInfo::selected(
                                    WidgetType::SelectableLabel,
                                    true,
                                    selected,
                                    format!("{}쪽", p + 1),
                                )
                            });
                            if response.clicked() {
                                self.card = p;
                                if self.op == Operation::Extract {
                                    self.pick(p, ui.input(|i| i.modifiers.shift));
                                }
                            }
                        }
                    });
                }
            });
    }
    fn source_list(&mut self, ui: &mut Ui, current: &Document, max_h: f32) {
        let mut remove = None;
        let mut swap = None;
        let mut sources = std::mem::take(&mut self.source);
        let source_count = sources.len();
        if sources.is_empty() {
            ui.add_space(12.);
            ui.label(RichText::new("아직 파일이 없어. 위에서 PDF를 추가해.").color(MUTED));
        }
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("source-list")
            .max_height(max_h)
            .show(ui, |ui| {
                for (index, source) in sources.iter_mut().enumerate() {
                    let doc = source.doc.as_ref().unwrap_or(current);
                    let all = doc.count();
                    let selected = session::pages(&source.range, all);
                    let first = selected
                        .as_ref()
                        .ok()
                        .and_then(|p| p.first().copied())
                        .unwrap_or(0);
                    let tex = self.thumb(ui.ctx(), doc, source.id, first);
                    let is_current = source.doc.is_none();
                    Frame::new()
                        .fill(Color32::WHITE)
                        .stroke(Stroke::new(1., EDGE))
                        .corner_radius(7.)
                        .inner_margin(8.)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(52., 63.), Sense::hover());
                                if let Some(t) = &tex {
                                    paint_image(ui.painter(), t, r);
                                }
                                ui.vertical(|ui| {
                                    ui.add(
                                        Label::new(
                                            RichText::new(format!(
                                                "{}  {}",
                                                index + 1,
                                                source.name
                                            ))
                                            .strong(),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&source.name);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(if is_current {
                                            format!("현재 문서 · {all}쪽")
                                        } else {
                                            format!("{all}쪽")
                                        });
                                        ui.add(
                                            TextEdit::singleline(&mut source.range)
                                                .desired_width(76.)
                                                .hint_text("전체 또는 1-3"),
                                        )
                                        .on_hover_text("가져올 페이지 범위");
                                    });
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add_enabled(index > 0, Button::new("↑"))
                                            .on_hover_text("순서 위로")
                                            .clicked()
                                        {
                                            swap = Some((index, index - 1));
                                        }
                                        if ui
                                            .add_enabled(index + 1 < source_count, Button::new("↓"))
                                            .on_hover_text("순서 아래로")
                                            .clicked()
                                        {
                                            swap = Some((index, index + 1));
                                        }
                                        if !is_current && ui.small_button("제거").clicked() {
                                            remove = Some(index);
                                        }
                                    });
                                });
                            });
                            if let Err(e) = &selected {
                                ui.colored_label(Color32::DARK_RED, e.to_string());
                            }
                        });
                    ui.add_space(6.);
                }
            });
        if let Some(index) = remove {
            sources.remove(index);
        } else if let Some((a, b)) = swap {
            if b < sources.len() {
                sources.swap(a, b);
            }
        }
        self.source = sources;
    }
    pub fn show(&mut self, ctx: &Context, doc: &Document, tab: u64) -> Option<Outcome> {
        let w = (ctx.screen_rect().width() - 34.).clamp(365., 960.);
        let h = (ctx.screen_rect().height() - 35.).clamp(320., 675.);
        let mut outcome = None;
        let result = Modal::new(Id::new(("page-workspace", tab))).show(ctx, |ui| {
            ui.set_width(w);
            ui.visuals_mut().override_text_color = Some(Color32::from_rgb(28, 45, 65));
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(self.op.label()).size(23.).strong());
                    ui.add(
                        Label::new(
                            RichText::new(format!("{}  ·  {}쪽", self.current_name, doc.count()))
                                .color(MUTED),
                        )
                        .truncate(),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("닫기").clicked() {
                        outcome = Some(Outcome::Close);
                    }
                });
            });
            ui.add_space(9.);
            ui.separator();
            ui.add_space(7.);
            let body_h = (h - 143.).max(170.);
            if self.op == Operation::Merge {
                ui.horizontal(|ui| {
                    ui.heading("병합할 파일 순서");
                    if ui.button("+ PDF 추가").clicked() {
                        self.add_sources();
                    }
                    ui.weak("↑ ↓ 버튼으로 최종 순서를 바꿔.");
                });
                self.source_list(ui, doc, body_h - 30.);
            } else {
                ui.horizontal_top(|ui| {
                    let sidebar = (w * 0.33).clamp(165., 290.);
                    ui.vertical(|ui| {
                        ui.set_width((w - sidebar - 13.).max(180.));
                        ui.heading(if self.op == Operation::Extract {
                            "추출할 페이지"
                        } else {
                            "삽입 위치"
                        });
                        if self.op == Operation::Extract {
                            ui.weak("썸네일 클릭: 선택 / 해제 · Shift+클릭: 범위");
                        } else {
                            ui.weak("기준 페이지를 먼저 클릭해.");
                        }
                        Frame::new()
                            .fill(BG)
                            .corner_radius(8.)
                            .inner_margin(8.)
                            .show(ui, |ui| self.page_grid(ui, doc, body_h - 55.));
                    });
                    ui.add_space(4.);
                    ui.vertical(|ui| {
                        ui.set_width(sidebar);
                        if self.op == Operation::Add {
                            ui.horizontal_wrapped(|ui| {
                                ui.selectable_value(
                                    &mut self.insert_after,
                                    false,
                                    format!("{}쪽 앞", self.card + 1),
                                );
                                ui.selectable_value(
                                    &mut self.insert_after,
                                    true,
                                    format!("{}쪽 뒤", self.card + 1),
                                );
                            });
                            let at = self.card + usize::from(self.insert_after);
                            let before = if at == 0 {
                                "문서 시작".into()
                            } else {
                                format!("{}쪽", at)
                            };
                            let after = if at == doc.count() {
                                "문서 끝".into()
                            } else {
                                format!("{}쪽", at + 1)
                            };
                            Frame::new()
                                .fill(PALE)
                                .corner_radius(6.)
                                .inner_margin(8.)
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{before}  →  추가할 PDF  →  {after}"
                                        ))
                                        .color(BLUE)
                                        .strong(),
                                    );
                                });
                            ui.add_space(4.);
                            if ui.button("+ PDF 추가").clicked() {
                                self.add_sources();
                            }
                            self.source_list(ui, doc, (body_h - 118.).max(64.));
                        } else {
                            ui.heading("선택 범위");
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("전체 선택").clicked() {
                                    self.picked = (0..doc.count()).collect();
                                    self.range = "전체".into();
                                    self.range_error = false;
                                }
                                if ui.button("선택 해제").clicked() {
                                    self.picked.clear();
                                    self.range.clear();
                                    self.range_error = false;
                                }
                            });
                            if ui
                                .add(
                                    TextEdit::singleline(&mut self.range)
                                        .desired_width(sidebar - 6.)
                                        .hint_text("예: 1-5, 8, 11-13"),
                                )
                                .changed()
                            {
                                let result = if self.range.trim().is_empty() {
                                    Ok(vec![])
                                } else {
                                    session::pages(&self.range, doc.count())
                                };
                                self.range_error = result.is_err();
                                if let Ok(list) = result {
                                    self.picked = list.iter().copied().collect();
                                    if let Some(&p) = list.first() {
                                        self.card = p;
                                    }
                                }
                            }
                            if self.range_error {
                                ui.colored_label(Color32::DARK_RED, "페이지 번호와 범위를 확인해.");
                            }
                            ui.checkbox(&mut self.zoom_page, "선택 페이지 크게 보기");
                            if self.zoom_page {
                                let (r, _) = ui.allocate_exact_size(
                                    vec2(sidebar - 6., (body_h - 122.).max(70.)),
                                    Sense::hover(),
                                );
                                ui.painter().rect_filled(r, 6., BG);
                                if let Some(texture) = self.thumb(ctx, doc, 0, self.card) {
                                    paint_image(ui.painter(), &texture, r.shrink(6.));
                                }
                                ui.weak(format!("미리보기 · {}쪽", self.card + 1));
                            }
                        }
                    });
                });
            }
            if !self.notice.is_empty() {
                ui.colored_label(Color32::DARK_RED, &self.notice);
            }
            let selections: Result<Vec<_>> = self.source.iter().map(|s| s.selection(doc)).collect();
            let extract = if self.range.trim().is_empty() {
                Ok(vec![])
            } else {
                session::pages(&self.range, doc.count())
            };
            let length = if self.op == Operation::Extract {
                extract.as_ref().map_or(0, Vec::len)
            } else {
                selections
                    .as_ref()
                    .map_or(0, |p| p.iter().map(Vec::len).sum())
            };
            let ready = match self.op {
                Operation::Add => length > 0,
                Operation::Merge => length > 0 && self.source.len() >= 2,
                Operation::Extract => length > 0 && !self.range_error,
            };
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(match self.op {
                        Operation::Add => {
                            format!("추가 {length}쪽  ·  결과 {}쪽", doc.count() + length)
                        }
                        Operation::Merge => {
                            format!("{}개 파일  ·  결과 {length}쪽", self.source.len())
                        }
                        Operation::Extract => format!("선택 {length}쪽 / 전체 {}쪽", doc.count()),
                    })
                    .color(MUTED),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            ready,
                            Button::new(
                                RichText::new(self.op.action())
                                    .color(Color32::WHITE)
                                    .strong(),
                            )
                            .fill(BLUE)
                            .min_size(vec2(145., 32.)),
                        )
                        .clicked()
                    {
                        let res = match self.op {
                            Operation::Add => {
                                Ok(Outcome::Insert(self.card + usize::from(self.insert_after)))
                            }
                            Operation::Merge => {
                                self.merge(doc).map(|b| Outcome::Save(b, "병합".into()))
                            }
                            Operation::Extract => extract
                                .and_then(|p| doc.extract(&p))
                                .map(|b| Outcome::Save(b, "추출".into())),
                        };
                        match res {
                            Ok(v) => outcome = Some(v),
                            Err(e) => self.notice = e.to_string(),
                        }
                    }
                });
            });
        });
        if result.should_close() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            Some(Outcome::Close)
        } else {
            outcome
        }
    }
}
fn range_label(from: usize, to: usize) -> String {
    if from == to {
        (from + 1).to_string()
    } else {
        format!("{}-{}", from + 1, to + 1)
    }
}
fn paint_image(p: &Painter, t: &TextureHandle, space: Rect) {
    let image = t.size_vec2();
    let s = (space.width() / image.x).min(space.height() / image.y);
    let rect = Rect::from_center_size(space.center(), image * s);
    p.rect_filled(rect.translate(vec2(1., 2.)), 1., EDGE);
    p.image(
        t.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
    p.rect_stroke(rect, 1., Stroke::new(0.8, EDGE), StrokeKind::Outside);
}
pub(crate) fn verify() -> Result<()> {
    let dst = Document::open(Document::blank()?.bytes()?, "")?;
    let extra = Document::blank()?;
    extra.rotate(0)?;
    dst.import(
        &dst.extract(&[0]).and_then(|b| Document::open(b, ""))?,
        &[0],
    )?;
    let bytes = extra.bytes()?;
    let mut add = PagePanel::new(Operation::Add, 0, "원본".into());
    add.source.push(Source {
        id: 2,
        name: "다른 문서".into(),
        doc: Some(Document::open(bytes.clone(), "")?),
        range: "1".into(),
    });
    add.insert_into(&dst, 1)?;
    ensure!(
        dst.count() == 3
            && dst.page(0)?.size.x < dst.page(0)?.size.y
            && dst.page(1)?.size.x > dst.page(1)?.size.y
            && dst.page(2)?.size.x < dst.page(2)?.size.y
    );
    let mut merge = PagePanel::new(Operation::Merge, 0, "원본".into());
    merge.source.push(Source {
        id: 2,
        name: "가로".into(),
        doc: Some(Document::open(bytes, "")?),
        range: "전체".into(),
    });
    merge.source[0].range = "1,3".into();
    merge.source.swap(0, 1);
    let out = Document::open(merge.merge(&dst)?, "")?;
    ensure!(
        out.count() == 3
            && out.page(0)?.size.x > out.page(0)?.size.y
            && out.page(1)?.size.x < out.page(1)?.size.y
    );
    let mut extract = PagePanel::new(Operation::Extract, 0, "추출".into());
    extract.pick(2, true);
    ensure!(extract.range == "1-3");
    extract.pick(1, false);
    ensure!(extract.range == "1, 3");
    let subset = Document::open(dst.extract(&session::pages("2,1", dst.count())?)?, "")?;
    ensure!(subset.count() == 2 && subset.page(0)?.size.x > subset.page(0)?.size.y);
    let ctx = Context::default();
    let _ = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080., 720.))),
            ..Default::default()
        },
        |ctx| {
            assert!(extract.show(ctx, &dst, 1).is_none());
        },
    );
    Ok(())
}
