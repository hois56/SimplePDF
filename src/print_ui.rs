use crate::{pdf::Document, printing, session};
use anyhow::{ensure, Result};
use eframe::egui::*;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Pages {
    All,
    Odd,
    Even,
    Custom,
}

pub(crate) struct PrintPreview {
    printers: Vec<String>,
    printer: usize,
    copies: u32,
    landscape: bool,
    monochrome: bool,
    scope: Pages,
    range: String,
    selection: Vec<usize>,
    cursor: usize,
    metrics: Option<printing::Sheet>,
    device_error: String,
    range_error: String,
    action_error: String,
    texture: Option<(usize, bool, TextureHandle)>,
}

impl PrintPreview {
    pub(crate) fn new(doc: &Document, page: usize) -> Result<Self> {
        doc.print_dpi()?;
        ensure!(doc.count() > 0, "인쇄할 페이지가 없습니다.");
        let printers = printing::printers();
        let mut this = Self {
            printers,
            printer: 0,
            copies: 1,
            landscape: false,
            monochrome: false,
            scope: Pages::All,
            range: String::new(),
            selection: (0..doc.count()).collect(),
            cursor: page.min(doc.count() - 1),
            metrics: None,
            device_error: String::new(),
            range_error: String::new(),
            action_error: String::new(),
            texture: None,
        };
        this.refresh_device();
        Ok(this)
    }

    fn refresh_device(&mut self) {
        self.device_error.clear();
        self.metrics = self.printers.get(self.printer).and_then(|name| {
            match printing::sheet(name, self.landscape, self.monochrome) {
                Ok(value) => Some(value),
                Err(err) => {
                    self.device_error = err.to_string();
                    None
                }
            }
        });
        if self.printers.is_empty() {
            self.device_error = "설치된 프린터가 없습니다.".into();
        }
    }

    fn refresh_pages(&mut self, count: usize) {
        self.range_error.clear();
        let prev = self.selection.get(self.cursor).copied();
        self.selection = match plan(self.scope, &self.range, count) {
            Ok(pages) => pages,
            Err(err) => {
                self.range_error = err.to_string();
                vec![]
            }
        };
        self.cursor = prev
            .and_then(|p| self.selection.iter().position(|&i| i == p))
            .unwrap_or(0);
    }

    pub(crate) fn show(&mut self, ctx: &Context, doc: &Document, title: &str) -> bool {
        let (mut close, mut start, mut system) = (false, false, false);
        let width = (ctx.screen_rect().width() - 65.).clamp(610., 850.);
        let height = (ctx.screen_rect().height() - 140.).clamp(215., 550.);
        let modal = Modal::new(Id::new("print_preview")).show(ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.heading("인쇄");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("×").on_hover_text("인쇄 닫기").clicked() {close = true;}
                });
            });
            ui.add(Label::new(RichText::new(title).weak()).truncate());
            ui.separator();
            ui.allocate_ui_with_layout(
                vec2(width, height),
                Layout::left_to_right(Align::Min),
                |ui| {
                    ui.set_height(height);
                    ui.allocate_ui_with_layout(
                        vec2(232., height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(232.);
                            ScrollArea::vertical()
                                .id_salt("print_controls")
                                .max_height(height)
                                .show(ui, |ui| {
                                    ui.set_width(216.);
                                    self.controls(ui, doc.count());
                                });
                        },
                    );
                    let (sep, _) = ui.allocate_exact_size(vec2(8., height), Sense::hover());
                    ui.painter().vline(
                        sep.center().x,
                        sep.y_range(),
                        ui.visuals().widgets.noninteractive.bg_stroke,
                    );
                    let (canvas, _) =
                        ui.allocate_exact_size(vec2((width - 248.).max(320.), height), Sense::hover());
                    self.preview(ui, doc, canvas);
                },
            );
            if !self.action_error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color,&self.action_error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Windows 시스템 인쇄 창…")
                    .on_hover_text("프린터 고급 설정을 엽니다. 그 창에서 범위와 옵션을 다시 지정할 수 있습니다.").clicked() {system = true;}
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let enabled = self.metrics.is_some() && !self.selection.is_empty();
                    if ui.add_enabled(enabled,Button::new("인쇄").min_size(vec2(82.,29.))).clicked() {start = true;}
                    if ui.button("취소").clicked() {close = true;}
                });
            });
        });
        if start {
            self.action_error.clear();
            if let Some(printer) = self.printers.get(self.printer) {
                match printing::configured(
                    doc,
                    title,
                    printer,
                    self.landscape,
                    self.monochrome,
                    self.copies,
                    &self.selection,
                ) {
                    Ok(()) => return true,
                    Err(err) => self.action_error = err.to_string(),
                }
            }
        }
        if system {
            self.action_error.clear();
            if let Err(err) = printing::print(doc, title) {
                self.action_error = err.to_string();
            }
        }
        close || modal.should_close()
    }

    fn controls(&mut self, ui: &mut Ui, count: usize) {
        let old_device = (self.printer, self.landscape, self.monochrome);
        let old_scope = self.scope;
        ui.strong("프린터");
        ComboBox::from_id_salt("print_device")
            .width(210.)
            .truncate()
            .selected_text(
                self.printers
                    .get(self.printer)
                    .map(String::as_str)
                    .unwrap_or("프린터 없음"),
            )
            .show_ui(ui, |ui| {
                for (index, printer) in self.printers.iter().enumerate() {
                    ui.selectable_value(&mut self.printer, index, printer);
                }
            });
        ui.horizontal(|ui| {
            ui.label("매수");
            ui.add(DragValue::new(&mut self.copies).range(1..=999));
        });
        ui.add_space(7.);
        ui.strong("용지 방향");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.landscape, false, "세로");
            ui.selectable_value(&mut self.landscape, true, "가로");
        });
        ui.add_space(7.);
        ui.strong("인쇄할 페이지");
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.scope, Pages::All, "전체");
            ui.selectable_value(&mut self.scope, Pages::Odd, "홀수");
            ui.selectable_value(&mut self.scope, Pages::Even, "짝수");
            ui.selectable_value(&mut self.scope, Pages::Custom, "지정");
        });
        let mut range_changed = false;
        if self.scope == Pages::Custom {
            range_changed = ui
                .add(
                    TextEdit::singleline(&mut self.range)
                        .desired_width(200.)
                        .hint_text("예: 1-5, 8, 11-13"),
                )
                .changed();
        }
        if range_changed || self.scope != old_scope {
            self.refresh_pages(count);
        }
        if !self.range_error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.range_error);
        }
        ui.add_space(7.);
        ui.strong("색상");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.monochrome, false, "컬러");
            ui.selectable_value(&mut self.monochrome, true, "흑백");
        });
        if old_device != (self.printer, self.landscape, self.monochrome) {
            self.refresh_device();
        }
        if !self.device_error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.device_error);
        }
        if self.metrics.is_some_and(|m| !m.color) && !self.monochrome {
            ui.weak("선택한 프린터는 흑백으로 출력합니다.");
        }
        ui.add_space(7.);
        ui.label(format!(
            "선택 {}쪽 × {}부 = 인쇄 {}쪽",
            self.selection.len(),
            self.copies,
            self.selection.len().saturating_mul(self.copies as usize)
        ));
    }

    fn preview(&mut self, ui: &mut Ui, doc: &Document, bounds: Rect) {
        let ink = ui.visuals().text_color();
        let box_color = if ui.visuals().dark_mode {
            Color32::from_gray(42)
        } else {
            Color32::from_rgb(232, 237, 245)
        };
        ui.painter().rect_filled(bounds, 6., box_color);
        let Some(mut index) = self.selection.get(self.cursor).copied() else {
            ui.painter().text(
                bounds.center(),
                Align2::CENTER_CENTER,
                "미리 볼 페이지가 없습니다",
                FontId::proportional(14.),
                ink,
            );
            return;
        };
        let total = self.selection.len();
        let nav_area = Rect::from_min_max(
            pos2(bounds.left() + 8., bounds.bottom() - 38.),
            pos2(bounds.right() - 8., bounds.bottom() - 5.),
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(nav_area)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                if ui
                    .add_enabled(self.cursor > 0, Button::new("‹"))
                    .on_hover_text("이전 인쇄 페이지")
                    .clicked()
                {
                    self.cursor -= 1;
                }
                let mut new_position = self.cursor + 1;
                if ui
                    .add(DragValue::new(&mut new_position).range(1..=total).speed(1.))
                    .on_hover_text("미리보기 순서 (번호 직접 입력 가능)")
                    .changed()
                {
                    self.cursor = new_position - 1;
                }
                ui.label(format!("/ {total}"));
                if ui
                    .add_enabled(self.cursor + 1 < total, Button::new("›"))
                    .on_hover_text("다음 인쇄 페이지")
                    .clicked()
                {
                    self.cursor += 1;
                }
                index = self.selection[self.cursor];
                ui.label(format!("원본 {}쪽", index + 1));
            },
        );
        let available = Rect::from_min_max(
            bounds.min + vec2(18., 14.),
            pos2(bounds.right() - 18., bounds.bottom() - 48.),
        );
        let sheet = self
            .metrics
            .unwrap_or_else(|| printing::Sheet::example(self.landscape));
        let scale = (available.width() / sheet.size[0]).min(available.height() / sheet.size[1]);
        let paper = Rect::from_center_size(
            available.center(),
            vec2(sheet.size[0], sheet.size[1]) * scale,
        );
        ui.painter().rect_filled(
            paper.translate(vec2(1., 3.)),
            2.,
            Color32::from_black_alpha(38),
        );
        ui.painter().rect_filled(paper, 1., Color32::WHITE);
        let image = (|| -> Result<()> {
            let page = doc.page(index)?;
            let [x, y, w, h] = sheet.fit_points([page.size.x, page.size.y])?;
            let color = self.monochrome || !sheet.color;
            if self
                .texture
                .as_ref()
                .is_none_or(|(p, m, _)| *p != index || *m != color)
            {
                // The print geometry is cheap to recompute; render only the active preview.
                let factor = 960. / page.size.x.max(page.size.y);
                let dims = [
                    (page.size.x * factor).round().max(1.) as u32,
                    (page.size.y * factor).round().max(1.) as u32,
                ];
                let mut rgba = page.print_bitmap(dims)?.into_raw();
                if color {
                    printing::grayscale(&mut rgba);
                }
                let pixels =
                    ColorImage::from_rgba_unmultiplied([dims[0] as usize, dims[1] as usize], &rgba);
                self.texture = Some((
                    index,
                    color,
                    ui.ctx()
                        .load_texture("print_preview_page", pixels, TextureOptions::LINEAR),
                ));
            }
            if let Some((_, _, texture)) = &self.texture {
                let target =
                    Rect::from_min_size(paper.min + vec2(x, y) * scale, vec2(w, h) * scale);
                ui.painter_at(paper).image(
                    texture.id(),
                    target,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
            }
            Ok(())
        })();
        if image.is_err() {
            ui.painter().text(
                paper.center(),
                Align2::CENTER_CENTER,
                "미리보기를 표시하지 못했습니다",
                FontId::proportional(12.),
                Color32::DARK_RED,
            );
        }
    }
}

fn plan(scope: Pages, range: &str, count: usize) -> Result<Vec<usize>> {
    let result: Vec<usize> = match scope {
        Pages::All => (0..count).collect(),
        Pages::Odd => (0..count).step_by(2).collect(),
        Pages::Even => (1..count).step_by(2).collect(),
        Pages::Custom => {
            ensure!(
                !range.trim().is_empty() && range.trim() != "전체",
                "인쇄할 페이지를 입력하세요."
            );
            // Range overlap should not create unintentional extra sheets.
            let mut p = session::pages(range, count)?;
            p.sort_unstable();
            p.dedup();
            p
        }
    };
    ensure!(!result.is_empty(), "이 범위에는 인쇄할 페이지가 없습니다.");
    Ok(result)
}

pub(crate) fn verify() -> Result<()> {
    ensure!(plan(Pages::All, "", 4)? == [0, 1, 2, 3]);
    ensure!(plan(Pages::Odd, "", 6)? == [0, 2, 4]);
    ensure!(plan(Pages::Even, "", 6)? == [1, 3, 5]);
    ensure!(plan(Pages::Custom, "4,1-3,3-4", 8)? == [0, 1, 2, 3]);
    ensure!(plan(Pages::Custom, "", 8).is_err());
    ensure!(plan(Pages::Custom, "1,9", 8).is_err());
    ensure!(plan(Pages::Even, "", 1).is_err());

    // A preview can be composed and measured against the virtual Windows driver without spooling.
    if printing::printers()
        .iter()
        .any(|n| n == "Microsoft Print to PDF")
    {
        let portrait = printing::sheet("Microsoft Print to PDF", false, false)?;
        let landscape = printing::sheet("Microsoft Print to PDF", true, false)?;
        ensure!(
            portrait.size[0] < portrait.size[1] && landscape.size[0] > landscape.size[1],
            "인쇄 옵션에서 가로·세로 용지가 바뀌지 않습니다."
        );
    }
    let doc = Document::blank()?;
    let mut preview = PrintPreview {
        printers: vec![],
        printer: 0,
        copies: 1,
        landscape: false,
        monochrome: false,
        scope: Pages::All,
        range: String::new(),
        selection: vec![0],
        cursor: 0,
        metrics: None,
        device_error: String::new(),
        range_error: String::new(),
        action_error: String::new(),
        texture: None,
    };
    let ctx = Context::default();
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(900., 640.));
    let mut modal_rect = Rect::NOTHING;
    for _ in 0..2 {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ctx| {
                assert!(!preview.show(ctx, &doc, "인쇄 검증 PDF"));
                if let Some(resp) = ctx.read_response(Id::new("print_preview")) {
                    modal_rect = resp.rect;
                }
            },
        );
    }
    ensure!(
        modal_rect.height() > 100. && modal_rect.height() <= bounds.height(),
        "인쇄 미리보기 창 높이가 화면 범위를 벗어났습니다: {:?}",
        modal_rect
    );
    ensure!(
        preview
            .texture
            .as_ref()
            .is_some_and(|(i, c, _)| *i == 0 && !*c),
        "인쇄 미리보기 텍스처가 생성되지 않았습니다."
    );
    Ok(())
}
