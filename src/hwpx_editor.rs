use anyhow::{bail, ensure, Context, Result};
use eframe::egui::{self, *};
use resvg::{tiny_skia, usvg};
use rhwp::DocumentCore;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug, PartialEq)]
struct Paragraph {
    section: usize,
    parent: usize,
    cell: Vec<(usize, usize, usize)>,
}

fn index(value: &Value, key: &str) -> Result<usize> {
    value[key]
        .as_u64()
        .map(|n| n as usize)
        .context("이 위치의 문단을 찾을 수 없습니다.")
}

fn cell_path(value: &Value) -> Result<Vec<(usize, usize, usize)>> {
    value["cellPath"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            Ok((
                index(entry, "controlIndex")?,
                index(entry, "cellIndex")?,
                index(entry, "cellParaIndex")?,
            ))
        })
        .collect()
}

impl Paragraph {
    fn hit(core: &DocumentCore, page: usize, point: Vec2) -> Result<(Self, usize)> {
        let hit: Value = serde_json::from_str(&core.hit_test_native(
            page as u32,
            point.x.into(),
            point.y.into(),
        )?)?;
        let cell = cell_path(&hit)?;
        let parent = index(
            &hit,
            if cell.is_empty() {
                "paragraphIndex"
            } else {
                "parentParaIndex"
            },
        )?;
        Ok((
            Self {
                section: index(&hit, "sectionIndex")?,
                parent,
                cell,
            },
            index(&hit, "charOffset")?,
        ))
    }

    fn bounds(&self, core: &DocumentCore, page: usize) -> Result<Option<(Rect, f32)>> {
        let layout: Value = serde_json::from_str(&core.get_page_text_layout_native(page as u32)?)?;
        let mut bounds = Rect::NOTHING;
        let mut font = 12.;
        for run in layout["runs"].as_array().into_iter().flatten() {
            let key = if self.cell.is_empty() {
                "paraIdx"
            } else {
                "parentParaIdx"
            };
            if run["secIdx"].as_u64() != Some(self.section as u64)
                || run[key].as_u64() != Some(self.parent as u64)
                || cell_path(run)? != self.cell
            {
                continue;
            }
            let number = |key: &str| run[key].as_f64().unwrap_or_default() as f32;
            bounds = bounds.union(Rect::from_min_size(
                pos2(number("x"), number("y")),
                vec2(number("w"), number("h")),
            ));
            font = number("fontSize");
        }
        Ok(bounds.is_finite().then_some((bounds, font)))
    }

    fn text(&self, core: &DocumentCore) -> Result<String> {
        Ok(if self.cell.is_empty() {
            core.get_text_range_native(self.section, self.parent, 0, usize::MAX)?
        } else {
            core.get_text_in_cell_by_path(self.section, self.parent, &self.cell, 0, usize::MAX)?
        })
    }

    // Only replace the changed character range so unchanged runs retain their styles and controls.
    fn replace(&self, core: &mut DocumentCore, before: &str, after: &str) -> Result<()> {
        let a: Vec<char> = before.chars().collect();
        let b: Vec<char> = after.chars().collect();
        let start = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
        let tail = a[start..]
            .iter()
            .rev()
            .zip(b[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let removed = a.len() - start - tail;
        if removed > 0 {
            if self.cell.is_empty() {
                core.delete_text_native(self.section, self.parent, start, removed)?;
            } else {
                core.delete_text_in_cell_by_path(
                    self.section,
                    self.parent,
                    &self.cell,
                    start,
                    removed,
                )?;
            }
        }
        let inserted: String = b[start..b.len() - tail].iter().collect();
        let mut target = self.clone();
        let mut offset = start;
        for (line, text) in inserted.split('\n').enumerate() {
            if line > 0 {
                if target.cell.is_empty() {
                    core.split_paragraph_native(target.section, target.parent, offset, None)?;
                    target.parent += 1;
                } else {
                    core.split_paragraph_in_cell_by_path(
                        target.section,
                        target.parent,
                        &target.cell,
                        offset,
                        None,
                    )?;
                    target.cell.last_mut().unwrap().2 += 1;
                }
                offset = 0;
            }
            if !text.is_empty() {
                if target.cell.is_empty() {
                    core.insert_text_native(target.section, target.parent, offset, text)?;
                } else {
                    core.insert_text_in_cell_by_path(
                        target.section,
                        target.parent,
                        &target.cell,
                        offset,
                        text,
                    )?;
                }
                offset += text.chars().count();
            }
        }
        Ok(())
    }

    fn format(&self, core: &mut DocumentCore, start: usize, end: usize, props: &str) -> Result<()> {
        if self.cell.is_empty() {
            core.apply_char_format_native(self.section, self.parent, start, end, props)?;
        } else {
            core.apply_char_format_in_cell_by_path(
                self.section,
                self.parent,
                &self.cell,
                start,
                end,
                props,
            )?;
        }
        Ok(())
    }
}

struct Draft {
    page: usize,
    target: Paragraph,
    original: String,
    text: String,
    caret: Option<usize>,
    selection: std::ops::Range<usize>,
    placement: Option<(Rect, f32)>,
}

#[derive(Clone, Copy)]
struct Paper {
    index: usize,
    size: Vec2,
    // Sum of the unscaled paper heights above this page. Gaps stay constant at any zoom.
    preceding_height: f32,
}

const PAGE_GAP: f32 = 12.;

impl Paper {
    fn top(self, scale: f32) -> f32 {
        4. + self.preceding_height * scale + PAGE_GAP * self.index as f32
    }
}

#[derive(Default)]
struct Search {
    open: bool,
    focus: bool,
    query: String,
    index: usize,
    results: Vec<Value>,
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            db.set_sans_serif_family("Malgun Gothic");
            db.set_serif_family("Batang");
            Arc::new(db)
        })
        .clone()
}

pub struct Editor {
    pub path: PathBuf,
    pub core: DocumentCore,
    source: Vec<u8>,
    draft: Option<Draft>,
    papers: Vec<Paper>,
    textures: BTreeMap<usize, TextureHandle>,
    pub continuous: bool,
    requested_page: Option<usize>,
    last_offset: f32,
    last_scale: f32,
    undo: Vec<(u32, u64)>,
    redo: Vec<(u32, u64)>,
    revision: u64,
    saved: u64,
    next_revision: u64,
    point_size: u16,
    rows: u16,
    cols: u16,
    edit_id: u64,
    search: Search,
}

impl Editor {
    pub fn open(path: PathBuf, source: Vec<u8>) -> Result<Self> {
        ensure!(
            rhwp::parser::detect_format(&source) == rhwp::parser::FileFormat::Hwpx,
            "한글 HWPX 문서가 아닙니다."
        );
        let core = DocumentCore::from_bytes(&source)?;
        Ok(Self {
            path,
            source,
            core,
            draft: None,
            papers: Vec::new(),
            textures: BTreeMap::new(),
            continuous: false,
            requested_page: None,
            last_offset: 0.,
            last_scale: 0.,
            undo: vec![],
            redo: vec![],
            revision: 0,
            saved: 0,
            next_revision: 1,
            point_size: 12,
            rows: 2,
            cols: 2,
            edit_id: 0,
            search: Search::default(),
        })
    }

    pub fn dirty(&self) -> bool {
        self.revision != self.saved || self.draft.as_ref().is_some_and(|d| d.original != d.text)
    }

    fn change(&mut self, op: impl FnOnce(&mut DocumentCore) -> Result<()>) -> Result<()> {
        let id = self.core.save_snapshot_native();
        if let Err(err) = op(&mut self.core) {
            self.core.restore_snapshot_native(id)?;
            self.core.discard_snapshot_native(id);
            return Err(err);
        }
        for (id, _) in self.redo.drain(..) {
            self.core.discard_snapshot_native(id);
        }
        self.undo.push((id, self.revision));
        if self.undo.len() > 32 {
            self.core.discard_snapshot_native(self.undo.remove(0).0);
        }
        self.revision = self.next_revision;
        self.next_revision += 1;
        self.papers.clear();
        self.textures.clear();
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        if let Some(draft) = self.draft.take() {
            if draft.original != draft.text {
                if let Err(e) =
                    self.change(|core| draft.target.replace(core, &draft.original, &draft.text))
                {
                    self.draft = Some(draft);
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    fn history(&mut self, redo: bool) -> Result<()> {
        self.finish()?;
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(&(id, rev)) = from.last() {
            let now = self.core.save_snapshot_native();
            self.core.restore_snapshot_native(id)?;
            from.pop();
            self.core.discard_snapshot_native(id);
            to.push((now, self.revision));
            self.revision = rev;
            self.papers.clear();
            self.textures.clear();
        }
        Ok(())
    }

    fn begin(&mut self, target: Paragraph, caret: usize, page: usize) -> Result<()> {
        let text = target.text(&self.core)?;
        self.edit_id += 1;
        self.draft = Some(Draft {
            page,
            target,
            original: text.clone(),
            text,
            caret: Some(caret),
            selection: caret..caret,
            placement: None,
        });
        Ok(())
    }

    fn style(&mut self, props: &str) -> Result<()> {
        let Some(draft) = &self.draft else {
            return Ok(());
        };
        ensure!(
            !draft.text.contains('\n'),
            "새 문단을 먼저 적용하고 서식을 지정할 문단을 눌러 주세요."
        );
        let target = draft.target.clone();
        let range = if draft.selection.is_empty() {
            0..draft.text.chars().count()
        } else {
            draft.selection.clone()
        };
        if range.is_empty() {
            return Ok(());
        }
        let placement = draft.placement;
        let page = draft.page;
        self.finish()?;
        self.change(|core| target.format(core, range.start, range.end, props))?;
        self.begin(target, range.end, page)?;
        self.draft.as_mut().unwrap().placement = placement;
        Ok(())
    }

    fn join_previous(&mut self, page: usize) -> Result<()> {
        let current = self.draft.as_ref().unwrap().target.clone();
        let mut previous = current.clone();
        let para = if let Some(cell) = previous.cell.last_mut() {
            &mut cell.2
        } else {
            &mut previous.parent
        };
        if *para == 0 {
            return Ok(());
        }
        *para -= 1;
        let caret = previous.text(&self.core)?.chars().count();
        self.finish()?;
        self.change(|core| {
            if current.cell.is_empty() {
                core.merge_paragraph_native(current.section, current.parent)?;
            } else {
                core.merge_paragraph_in_cell_by_path(
                    current.section,
                    current.parent,
                    &current.cell,
                )?;
            }
            Ok(())
        })?;
        let bounds = previous.bounds(&self.core, page)?;
        self.begin(previous, caret, page)?;
        self.draft.as_mut().unwrap().placement = bounds;
        Ok(())
    }

    pub fn write(&mut self, path: &Path) -> Result<()> {
        self.finish()?;
        ensure!(
            crate::hwpx::is_hwpx(path),
            "한글 문서는 .hwpx 확장자로 저장해 주세요."
        );
        let original = path == self.path
            || (path.exists()
                && self.path.exists()
                && path.canonicalize()? == self.path.canonicalize()?);
        if original {
            ensure!(
                std::fs::read(path)? == self.source,
                "원본이 다른 프로그램에서 변경되었습니다. 다른 이름으로 저장해 주세요."
            );
        }
        if self.revision == self.saved {
            if !original {
                crate::pdf::save_atomic(path, &self.source)?;
            }
        } else {
            let output = self.core.export_hwpx_native_with_report()?;
            if original && !output.content_loss().is_empty() {
                bail!("이 문서의 일부 개체를 그대로 저장할 수 없습니다. 원본을 보존하려면 다른 이름으로 저장해 주세요.");
            }
            if !output.content_loss().is_empty() {
                use rfd::{MessageButtons, MessageDialog, MessageDialogResult};
                let ok = MessageDialog::new()
                    .set_title("HWPX 사본 저장")
                    .set_description(format!(
                        "편집 엔진이 {}개 항목의 원형을 보존할 수 없습니다. 사본을 저장할까요?",
                        output.content_loss().len()
                    ))
                    .set_buttons(MessageButtons::YesNo)
                    .show();
                if ok != MessageDialogResult::Yes {
                    bail!("사본 저장을 취소했습니다.");
                }
            }
            crate::pdf::save_atomic(path, output.bytes())?;
            self.source = output.into_parts().0;
        }
        self.saved = self.revision;
        self.path = path.to_owned();
        Ok(())
    }

    pub fn save(&mut self, copy: bool) -> Result<bool> {
        let mut path = self.path.clone();
        if copy {
            let name = format!(
                "{} - 편집.hwpx",
                path.file_stem().unwrap_or_default().to_string_lossy()
            );
            let Some(p) = rfd::FileDialog::new()
                .set_directory(path.parent().unwrap_or(Path::new(".")))
                .add_filter("한글 문서", &["hwpx"])
                .set_file_name(name)
                .save_file()
            else {
                return Ok(false);
            };
            path = p;
        }
        self.write(&path)?;
        Ok(true)
    }

    pub fn export_pdf(&mut self) -> Result<()> {
        self.finish()?;
        let name = self.path.with_extension("pdf");
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(name.file_name().unwrap_or_default().to_string_lossy())
            .save_file()
        {
            ensure!(
                path.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("pdf")),
                "PDF는 .pdf 확장자로 저장해 주세요."
            );
            crate::pdf::save_atomic(&path, &self.core.render_document_pdf_native()?)?;
        }
        Ok(())
    }

    pub fn scroll_to_page(&mut self, page: usize) {
        self.requested_page = Some(page);
    }

    pub fn paper_size(&mut self, page: usize) -> Result<Vec2> {
        self.measure_papers()?;
        Ok(self.papers.get(page).context("쪽 범위")?.size)
    }

    pub fn take_search_position(&mut self, page: usize) -> Option<Pos2> {
        self.requested_page.take().filter(|&p| p == page)?;
        self.draft
            .as_ref()?
            .placement
            .map(|(bounds, _)| bounds.center())
    }

    fn measure_papers(&mut self) -> Result<()> {
        if self.papers.len() == self.core.page_count() as usize {
            return Ok(());
        }
        let mut preceding_height = 0.;
        let mut papers = Vec::with_capacity(self.core.page_count() as usize);
        for page in 0..self.core.page_count() {
            let info: Value = serde_json::from_str(&self.core.get_page_info_native(page)?)?;
            let size = &info["printSize"];
            let width = size["width"].as_f64().context("용지 너비")? as f32;
            let height = size["height"].as_f64().context("용지 높이")? as f32;
            ensure!(width > 0. && height > 0., "용지 크기를 읽을 수 없습니다.");
            papers.push(Paper {
                index: page as usize,
                size: vec2(width, height),
                preceding_height,
            });
            preceding_height += height;
        }
        self.papers = papers;
        Ok(())
    }

    fn image(&mut self, ctx: &ContextEgui, page: usize) -> Result<TextureId> {
        if let std::collections::btree_map::Entry::Vacant(entry) = self.textures.entry(page) {
            let svg = self.core.render_page_svg_native(page as u32)?;
            let mut opt = usvg::Options {
                font_family: "Malgun Gothic".into(),
                fontdb: fonts(),
                ..Default::default()
            };
            opt.image_href_resolver.resolve_string = Box::new(|_, _| None);
            let tree = usvg::Tree::from_str(&svg, &opt)?;
            let size = vec2(tree.size().width(), tree.size().height());
            let scale = (1800. / size.x.max(size.y)).min(2.);
            let mut pixels = tiny_skia::Pixmap::new(
                (size.x * scale).ceil().max(1.) as u32,
                (size.y * scale).ceil().max(1.) as u32,
            )
            .context("쪽 이미지를 만들 수 없습니다.")?;
            pixels.fill(tiny_skia::Color::WHITE);
            resvg::render(
                &tree,
                tiny_skia::Transform::from_scale(scale, scale),
                &mut pixels.as_mut(),
            );
            let image = ColorImage::from_rgba_premultiplied(
                [pixels.width() as usize, pixels.height() as usize],
                pixels.data(),
            );
            entry.insert(ctx.load_texture("HWPX", image, TextureOptions::LINEAR));
        }
        Ok(self.textures[&page].id())
    }

    pub fn edit_bar(&mut self, ui: &mut Ui, tab: u64) -> Result<()> {
        let mut action = None;
        let mut apply = false;
        let mut cancel = false;
        let mut table = false;
        let mut alignment = None;
        ui.horizontal_wrapped(|ui| {
            if let Some(draft) = &self.draft {
                ui.strong(if draft.target.cell.is_empty() {
                    "본문 편집"
                } else {
                    "표 셀 편집"
                });
                for (label, props) in [("굵게", r#"{"bold":true}"#), ("보통", r#"{"bold":false}"#)]
                {
                    if ui.button(label).clicked() {
                        action = Some(props.to_owned());
                    }
                }
                ui.add(
                    DragValue::new(&mut self.point_size)
                        .range(1..=200)
                        .suffix(" pt"),
                );
                if ui.button("크기 적용").clicked() {
                    action = Some(format!(
                        r#"{{"fontSize":{}}}"#,
                        self.point_size as u32 * 100
                    ));
                }
                if draft.target.cell.len() <= 1 {
                    ui.menu_button("문단 정렬", |ui| {
                        for (label, value) in [
                            ("왼쪽", "left"),
                            ("가운데", "center"),
                            ("오른쪽", "right"),
                            ("양쪽", "justify"),
                        ] {
                            if ui.button(label).clicked() {
                                alignment = Some(value);
                                ui.close_menu();
                            }
                        }
                    });
                }
                if draft.target.cell.is_empty() {
                    ui.menu_button("표 삽입", |ui| {
                        ui.horizontal(|ui| {
                            ui.add(DragValue::new(&mut self.rows).range(1..=64).suffix("행"));
                            ui.add(DragValue::new(&mut self.cols).range(1..=32).suffix("열"));
                        });
                        if ui.button("삽입").clicked() {
                            table = true;
                            ui.close_menu();
                        }
                    });
                }
                apply = ui.button("적용").on_hover_text("Ctrl+Enter").clicked();
                cancel = ui.button("취소").on_hover_text("Esc").clicked();
            } else {
                ui.label("본문이나 표 셀을 눌러 편집");
            }
        });
        if self.draft.is_some() {
            if cancel || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.draft = None;
            } else if apply || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                self.finish()?;
            } else if let Some(props) = action {
                self.style(&props)?;
            } else if let Some(align) = alignment {
                let d = self.draft.as_ref().unwrap();
                ensure!(
                    !d.text.contains('\n'),
                    "문단 나눔을 적용한 뒤 정렬할 문단을 눌러 주세요."
                );
                let target = d.target.clone();
                self.finish()?;
                self.change(|core| {
                    let props = format!(r#"{{"alignment":"{align}"}}"#);
                    if let Some(&(c, i, p)) = target.cell.first() {
                        core.apply_para_format_in_cell_native(
                            target.section,
                            target.parent,
                            c,
                            i,
                            p,
                            &props,
                        )?;
                    } else {
                        core.apply_para_format_native(target.section, target.parent, &props)?;
                    }
                    Ok(())
                })?;
            } else if table {
                let d = self.draft.as_ref().unwrap();
                ensure!(
                    !d.text.contains('\n'),
                    "새 문단을 먼저 적용하고 표를 넣을 위치를 눌러 주세요."
                );
                let at = d.selection.start.min(d.text.chars().count());
                let target = d.target.clone();
                let (rows, cols) = (self.rows, self.cols);
                self.finish()?;
                self.change(|core| {
                    core.create_table_native(target.section, target.parent, at, rows, cols)?;
                    Ok(())
                })?;
            } else if ui.memory(|m| m.has_focus(Id::new(("hwpx_paragraph", tab, self.edit_id))))
                && self
                    .draft
                    .as_ref()
                    .is_some_and(|d| d.selection == (0..0) && !d.text.contains('\n'))
                && ui.input_mut(|i| {
                    !i.events.iter().any(|e| matches!(e, Event::Ime(_)))
                        && i.consume_key(Modifiers::NONE, Key::Backspace)
                })
            {
                self.join_previous(self.draft.as_ref().unwrap().page)?;
            }
        }
        Ok(())
    }

    pub fn continuous_canvas(
        &mut self,
        ui: &mut Ui,
        tab: u64,
        page: &mut usize,
        zoom: f32,
    ) -> Result<()> {
        self.measure_papers()?;
        let Some(&first) = self.papers.first() else {
            return Ok(());
        };
        let last = *self.papers.last().unwrap();
        *page = (*page).min(last.index);
        let canvas = ui.available_size();
        let scale = ((canvas.x - 24.) / first.size.x)
            .min((canvas.y - 14.) / first.size.y)
            .max(0.1)
            * zoom;
        let width = self
            .papers
            .iter()
            .map(|p| p.size.x * scale)
            .fold((canvas.x - 14.).max(1.), f32::max);
        let height = last.top(scale) + last.size.y * scale + 4.;
        let page_at = |papers: &[Paper], y: f32, scale: f32| {
            papers
                .partition_point(|p| p.top(scale) <= y)
                .saturating_sub(1)
        };
        let mut scroll = ScrollArea::both()
            .id_salt(("hwpx_document", tab))
            .auto_shrink([false, false]);
        let jump = self.requested_page.take();
        let offset = if let Some(target) = jump {
            let target = target.min(last.index);
            *page = target;
            let top = self.papers[target].top(scale) - 4.;
            // At high zoom a search result can be below the top of its page.
            let within = self
                .draft
                .as_ref()
                .filter(|d| d.page == target)
                .and_then(|d| d.placement)
                .map_or(0., |(r, _)| (r.center().y * scale - canvas.y * 0.5).max(0.));
            Some(top + within)
        } else if self.last_scale > 0. && (self.last_scale - scale).abs() > 0.0001 {
            let anchor = self.papers[page_at(&self.papers, self.last_offset, self.last_scale)];
            let within = (self.last_offset - anchor.top(self.last_scale)) / self.last_scale;
            Some(anchor.top(scale) + within * scale)
        } else {
            None
        };
        if let Some(y) = offset {
            scroll = scroll.vertical_scroll_offset(y.clamp(0., (height - canvas.y).max(0.)));
        }
        let mut hit = None;
        let result = scroll.show_viewport(ui, |ui, viewport| -> Result<()> {
            let (document, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let first_visible = self
                .papers
                .partition_point(|p| p.top(scale) + p.size.y * scale < viewport.top());
            let after_visible = self
                .papers
                .partition_point(|p| p.top(scale) <= viewport.bottom());
            // Keep at most one recently visited neighbour on each side; only render on intersection.
            self.textures
                .retain(|&idx, _| idx.saturating_add(1) >= first_visible && idx <= after_visible);
            if jump.is_none() && (viewport.top() - self.last_offset).abs() > 0.01 {
                *page = if viewport.bottom() >= height - 1. && viewport.top() > 1. {
                    last.index
                } else {
                    page_at(&self.papers, viewport.center().y, scale)
                };
            }
            self.last_scale = scale;
            self.last_offset = viewport.top();
            for i in first_visible..after_visible {
                let paper = self.papers[i];
                let size = paper.size * scale;
                let rect = Rect::from_min_size(
                    pos2(
                        document.center().x - size.x / 2.,
                        document.top() + paper.top(scale),
                    ),
                    size,
                );
                if let Some(point) = self.draw_paper(ui, tab, i, rect, scale)? {
                    hit = Some((i, point));
                }
            }
            Ok(())
        });
        result.inner?;
        if let Some((hit_page, point)) = hit {
            *page = hit_page;
            self.edit_at(ui, hit_page, point)?;
        }
        Ok(())
    }

    pub fn paged_canvas(
        &mut self,
        ui: &mut Ui,
        tab: u64,
        page: usize,
        rect: Rect,
        scale: f32,
    ) -> Result<()> {
        self.textures.retain(|&other, _| other.abs_diff(page) <= 1);
        if let Some(point) = self.draw_paper(ui, tab, page, rect, scale)? {
            self.edit_at(ui, page, point)?;
        }
        Ok(())
    }

    fn draw_paper(
        &mut self,
        ui: &mut Ui,
        tab: u64,
        page: usize,
        rect: Rect,
        scale: f32,
    ) -> Result<Option<Vec2>> {
        let texture = self.image(ui.ctx(), page)?;
        ui.painter().image(
            texture,
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        let response = ui
            .interact(rect, Id::new(("hwpx_hit", tab, page)), Sense::click())
            .on_hover_cursor(CursorIcon::Text);
        if let Some(draft) = self.draft.as_mut().filter(|d| d.page == page) {
            Self::draw_draft(ui, tab, self.edit_id, draft, rect, scale);
        }
        Ok(if response.clicked() {
            response
                .interact_pointer_pos()
                .map(|p| (p - rect.min) / scale)
        } else {
            None
        })
    }

    fn edit_at(&mut self, ui: &Ui, page: usize, point: Vec2) -> Result<()> {
        let (mut target, offset) = Paragraph::hit(&self.core, page, point)?;
        if let Some(d) = &self.draft {
            // A split inserts sibling paragraphs and shifts subsequent hit addresses.
            let extra = d
                .text
                .matches('\n')
                .count()
                .saturating_sub(d.original.matches('\n').count());
            if extra > 0 && d.target.section == target.section {
                if d.target.cell.is_empty() && target.parent > d.target.parent {
                    target.parent += extra;
                } else if d.target.parent == target.parent
                    && !d.target.cell.is_empty()
                    && target.cell.len() >= d.target.cell.len()
                {
                    let depth = d.target.cell.len() - 1;
                    let (control, cell, para) = d.target.cell[depth];
                    let next = &target.cell[depth];
                    if target.cell[..depth] == d.target.cell[..depth]
                        && (next.0, next.1) == (control, cell)
                        && next.2 > para
                    {
                        target.cell[depth].2 += extra;
                    }
                }
            }
        }
        self.finish()?;
        let placement = target.bounds(&self.core, page)?.unwrap_or((
            Rect::from_min_size(pos2(point.x, point.y), vec2(100., 20.)),
            16.,
        ));
        self.begin(target, offset, page)?;
        self.draft.as_mut().unwrap().placement = Some(placement);
        ui.ctx().request_repaint();
        Ok(())
    }

    fn draw_draft(ui: &mut Ui, tab: u64, edit_id: u64, draft: &mut Draft, rect: Rect, factor: f32) {
        let (bounds, font) = draft
            .placement
            .unwrap_or((Rect::from_min_size(pos2(30., 30.), vec2(240., 32.)), 16.));
        let margin = 4.;
        let left = (rect.left() + bounds.left() * factor - margin)
            .clamp(rect.left(), (rect.right() - 95.).max(rect.left()));
        let top = (rect.top() + bounds.top() * factor - margin)
            .clamp(rect.top(), (rect.bottom() - 32.).max(rect.top()));
        let width = (bounds.width() * factor + 18.)
            .max(if draft.target.cell.is_empty() {
                190.
            } else {
                92.
            })
            .min(rect.right() - left);
        let region = Rect::from_min_size(
            pos2(left, top),
            vec2(width, (bounds.height() * factor + 10.).max(27.)),
        );
        let id = Id::new(("hwpx_paragraph", tab, edit_id));
        let output = ui
            .scope_builder(UiBuilder::new().max_rect(region), |ui| {
                TextEdit::multiline(&mut draft.text)
                    .id(id)
                    .desired_width(width - 7.)
                    .desired_rows(1)
                    .background_color(Color32::WHITE)
                    .text_color(Color32::BLACK)
                    .font(FontId::proportional((font * factor).clamp(12., 54.)))
                    .show(ui)
            })
            .inner;
        ui.painter().rect_stroke(
            output.response.rect,
            2.,
            Stroke::new(1_f32, Color32::from_rgb(58, 106, 166)),
            StrokeKind::Outside,
        );
        if let Some(caret) = draft.caret.take() {
            output.response.request_focus();
            let mut state = output.state;
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(draft.selection.start.min(draft.text.chars().count())),
                    egui::text::CCursor::new(caret.min(draft.text.chars().count())),
                )));
            state.store(ui.ctx(), id);
        } else if let Some(range) = output.cursor_range {
            draft.selection = range.as_sorted_char_range();
        }
    }

    pub fn find_bar(&mut self, ui: &mut Ui, page: &mut usize) -> Result<()> {
        if !self.search.open {
            return Ok(());
        }
        let mut step = None;
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label("찾기");
            let response = ui.text_edit_singleline(&mut self.search.query);
            if std::mem::take(&mut self.search.focus) {
                response.request_focus();
            }
            changed = response.changed();
            if ui.button("이전").clicked() {
                step = Some(-1);
            }
            if ui.button("다음").clicked()
                || (response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
            {
                step = Some(1);
            }
            ui.label(format!(
                "{} / {}",
                if self.search.results.is_empty() {
                    0
                } else {
                    self.search.index + 1
                },
                self.search.results.len()
            ));
            if ui.button("닫기").clicked() {
                self.search.open = false;
            }
        });
        if changed || step.is_some() {
            self.finish()?;
            self.search.results = serde_json::from_str::<Vec<Value>>(
                &self
                    .core
                    .search_all_text_native(&self.search.query, false, true)?,
            )?
            .into_iter()
            .filter(|hit| hit["equationControl"].is_null())
            .collect();
            let len = self.search.results.len();
            self.search.index = if changed || len == 0 {
                0
            } else {
                (self.search.index as isize + step.unwrap_or(0)).rem_euclid(len as isize) as usize
            };
            if let Some(hit) = self.search.results.get(self.search.index) {
                let cell = &hit["cellContext"];
                let target = if cell.is_null() {
                    Paragraph {
                        section: index(hit, "sec")?,
                        parent: index(hit, "para")?,
                        cell: cell_path(hit)?,
                    }
                } else {
                    Paragraph {
                        section: index(hit, "sec")?,
                        parent: index(cell, "parentPara")?,
                        cell: vec![(
                            index(cell, "ctrlIdx")?,
                            index(cell, "cellIdx")?,
                            index(cell, "cellPara")?,
                        )],
                    }
                };
                let offset = index(hit, "charOffset")?;
                let end = offset + index(hit, "length")?;
                let caret = match target.cell.as_slice() {
                    [] => self
                        .core
                        .get_cursor_rect_native(target.section, target.parent, offset)
                        .ok(),
                    &[(c, i, p)] => self
                        .core
                        .get_cursor_rect_in_cell_native(
                            target.section,
                            target.parent,
                            c,
                            i,
                            p,
                            offset,
                        )
                        .ok(),
                    _ => None,
                }
                .and_then(|json| serde_json::from_str::<Value>(&json).ok())
                .and_then(|v| v["pageIndex"].as_u64());
                let first = caret.unwrap_or(*page as u64) as usize;
                let count = self.core.page_count() as usize;
                for i in 0..count {
                    let candidate = (first + i) % count;
                    if let Some(bounds) = target.bounds(&self.core, candidate)? {
                        *page = candidate;
                        self.scroll_to_page(candidate);
                        self.begin(target, end, candidate)?;
                        let draft = self.draft.as_mut().unwrap();
                        draft.placement = Some(bounds);
                        draft.selection = offset..end;
                        // Keep focus in the query while it is being typed.
                        if changed {
                            draft.caret = None;
                        }
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn tools(&mut self, ui: &mut Ui) -> Result<()> {
        if crate::toolbar::icon(ui, "find", "찾기 · Ctrl+F", self.search.open).clicked() {
            self.search.open = !self.search.open;
            self.search.focus = self.search.open;
        }
        if ui
            .add_enabled(
                !self.undo.is_empty() || self.dirty(),
                Button::new("실행 취소"),
            )
            .clicked()
        {
            self.history(false)?;
        }
        if ui
            .add_enabled(!self.redo.is_empty(), Button::new("다시 실행"))
            .clicked()
        {
            self.history(true)?;
        }
        Ok(())
    }

    pub fn shortcuts(&mut self, ctx: &ContextEgui) -> Result<()> {
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.search.open = true;
            self.search.focus = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::S)) {
            self.save(true)?;
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save(false)?;
        }
        if self.draft.is_none() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
                self.history(false)?;
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Y)) {
                self.history(true)?;
            }
        }
        Ok(())
    }
}

type ContextEgui = egui::Context;

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> Result<DocumentCore> {
        let mut core = DocumentCore::new_empty();
        core.create_blank_document_native()?;
        Ok(core)
    }

    #[test]
    fn body_cell_style_history_and_source_conflicts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("한글 편집.hwpx");
        let mut core = blank()?;
        core.insert_text_native(0, 0, 0, "기존 본문")?;
        core.split_paragraph_native(0, 0, 5, None)?;
        core.create_table_native(0, 1, 0, 2, 2)?;
        let cell = Paragraph {
            section: 0,
            parent: 1,
            cell: vec![(0, 0, 0)],
        };
        core.insert_text_in_cell_by_path(0, 1, &cell.cell, 0, "셀 1")?;
        let bytes = core.export_hwpx_native()?;
        std::fs::write(&path, &bytes)?;
        let mut editor = Editor::open(path.clone(), bytes.clone())?;
        editor.begin(cell.clone(), 0, 0)?;
        editor.draft.as_mut().unwrap().text = "셀 변경".into();
        assert!(editor.dirty());
        editor.style(r#"{"bold":true,"fontSize":1600}"#)?;
        editor.finish()?;
        editor.history(false)?;
        editor.history(false)?;
        assert_eq!(cell.text(&editor.core)?, "셀 1");
        editor.history(true)?;
        editor.history(true)?;
        editor.begin(cell.clone(), 4, 0)?;
        editor.draft.as_mut().unwrap().text.push_str("\n다음 줄");
        editor.finish()?;
        let body = Paragraph {
            section: 0,
            parent: 0,
            cell: vec![],
        };
        editor.begin(body.clone(), 0, 0)?;
        editor.draft.as_mut().unwrap().text = "기존 문단\n추가 문단".into();
        editor.write(&path)?;
        assert!(!editor.dirty());
        let reopened = Editor::open(path.clone(), std::fs::read(&path)?)?;
        assert_eq!(body.text(&reopened.core)?, "기존 문단");
        assert_eq!(
            reopened.core.get_text_range_native(0, 1, 0, 30)?,
            "추가 문단"
        );
        assert_eq!(
            reopened
                .core
                .get_text_in_cell_by_path(0, 2, &[(0, 0, 0)], 0, 30)?,
            "셀 변경"
        );
        assert_eq!(
            reopened
                .core
                .get_text_in_cell_by_path(0, 2, &[(0, 0, 1)], 0, 30)?,
            "다음 줄"
        );
        let layout: Value = serde_json::from_str(&reopened.core.get_page_text_layout_native(0)?)?;
        assert!(layout["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|run| run["text"].as_str().is_some_and(|s| s.contains("셀"))
                && run["bold"] == true
                && run["fontSize"].as_f64().unwrap_or(0.) > 20.));
        std::fs::write(&path, &bytes)?;
        assert!(editor.write(&path).is_err());
        assert_eq!(std::fs::read(&path)?, bytes);
        let copy = dir.path().join("사본.hwpx");
        editor.write(&copy)?;
        assert_eq!(std::fs::read(copy)?, reopened.source);
        Ok(())
    }

    #[test]
    fn click_paragraph_edit_with_ime_and_save_shortcut() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("화면.hwpx");
        let mut core = blank()?;
        core.insert_text_native(0, 0, 0, "본문")?;
        let bytes = core.export_hwpx_native()?;
        std::fs::write(&path, &bytes)?;
        let mut e = Editor::open(path.clone(), bytes)?;
        let ctx = egui::Context::default();
        let tab = 7u64;
        let frame = |e: &mut Editor, events: Vec<Event>| -> Result<()> {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 740.))),
                events,
                ..Default::default()
            };
            let mut result = Ok(());
            let _ = ctx.run(input, |ctx| {
                result = e.shortcuts(ctx).and_then(|_| {
                    CentralPanel::default()
                        .show(ctx, |ui| {
                            e.edit_bar(ui, tab)?;
                            e.continuous_canvas(ui, tab, &mut 0, 1.)
                        })
                        .inner
                })
            });
            result
        };
        frame(&mut e, vec![])?;
        let rect = ctx
            .read_response(Id::new(("hwpx_hit", tab, 0usize)))
            .unwrap()
            .rect;
        let size = e.papers[0].size;
        let body = Paragraph {
            section: 0,
            parent: 0,
            cell: vec![],
        };
        let bounds = body.bounds(&e.core, 0)?.context("문단 좌표")?.0;
        let pos = rect.min + bounds.center().to_vec2() * (rect.width() / size.x);
        for pressed in [true, false] {
            frame(
                &mut e,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            )?;
        }
        frame(&mut e, vec![])?;
        assert_eq!(e.draft.as_ref().context("문단 클릭")?.target, body);
        let key = |key, modifiers| Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        };
        let cmd = Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        frame(&mut e, vec![key(Key::A, cmd)])?;
        frame(
            &mut e,
            vec![
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("ㅎ".into())),
                Event::Ime(ImeEvent::Commit("한글 입력".into())),
                Event::Ime(ImeEvent::Disabled),
            ],
        )?;
        assert_eq!(e.draft.as_ref().unwrap().text, "한글 입력");
        frame(&mut e, vec![key(Key::S, cmd)])?;
        assert!(!e.dirty());
        assert_eq!(
            body.text(&DocumentCore::from_bytes(&std::fs::read(path)?)?)?,
            "한글 입력"
        );
        Ok(())
    }

    #[test]
    #[ignore = "SIMPLEPDF_HWPX_SAMPLE points to a multipage HWPX with pictures and tables"]
    fn round_trip_real_document() -> Result<()> {
        let src = PathBuf::from(std::env::var_os("SIMPLEPDF_HWPX_SAMPLE").context("시험 문서")?);
        let dir = tempfile::tempdir()?;
        let copy = dir.path().join("편집본.hwpx");
        let bytes = std::fs::read(&src)?;
        std::fs::write(&copy, &bytes)?;
        let mut editor = Editor::open(copy.clone(), bytes)?;
        let pages = editor.core.page_count();
        let runs: Value = serde_json::from_str(&editor.core.get_page_text_layout_native(0)?)?;
        let mut targets = vec![];
        for cell in [false, true] {
            let run = runs["runs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| {
                    r["cellPath"].is_array() == cell
                        && r["text"].as_str().is_some_and(|s| s.chars().count() > 2)
                        && r["secIdx"].is_number()
                })
                .context("본문·표 시험 위치")?;
            let point = vec2(
                (run["x"].as_f64().unwrap() + 1.) as f32,
                (run["y"].as_f64().unwrap() + run["h"].as_f64().unwrap() / 2.) as f32,
            );
            let (target, offset) = Paragraph::hit(&editor.core, 0, point)?;
            assert_eq!(!target.cell.is_empty(), cell);
            editor.begin(target.clone(), offset, 0)?;
            editor.draft.as_mut().unwrap().text.push('값');
            editor.finish()?;
            targets.push(target);
        }
        editor.write(&copy)?;
        let loaded = DocumentCore::from_bytes(&std::fs::read(copy)?)?;
        assert_eq!(loaded.page_count(), pages);
        for target in targets {
            assert!(target.text(&loaded)?.ends_with('값'));
        }
        assert!(loaded.render_page_svg_native(0)?.contains("image"));
        Ok(())
    }
}
