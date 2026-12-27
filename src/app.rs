use crate::pdf::{Layout, Style};
use crate::{
    fonts,
    pdf::*,
    session::{self, BookmarkOp, Session},
    toolbar::icon,
};
use anyhow::{ensure, Context as _, Result};
use eframe::egui::{self, emath::GuiRounding as _, *};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
pub(crate) const TOOLBAR_HEIGHT: f32 = 40.;
pub(crate) const OUTLINE_WIDTH: f32 = 176.;
const VERSION_LABEL: &str = concat!("SimplePDF ", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    View,
    Edit,
    Text,
    AddImage,
    EditImage,
    Blur,
}
impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::View => "보기",
            Self::Edit => "문구 수정",
            Self::Text => "텍스트 추가",
            Self::AddImage => "이미지 추가",
            Self::EditImage => "이미지 편집",
            Self::Blur => "영역 블러",
        }
    }
}
#[derive(Clone)]
enum Cmd {
    Open,
    HwpxToPdf,
    Unlock(PathBuf, String),
    SelectTab(usize),
    DetachTab(usize),
    DragTab(usize, TabGrab),
    ReturnTab(usize),
    SplitTabs(usize, usize),
    EndSplit,
    CloseTab(usize),
    CloseCurrent,
    New,
    Save,
    Print,
    Security,
    Undo,
    Redo,
    Merge,
    AddPages,
    ExtractPages,
    Rotate,
    Move(isize),
    Delete,
    Export(&'static str),
    Images,
    InsertImage(usize, Rect),
    Blur(usize, Rect),
    ReplaceImage(usize, crate::pictures::Picture),
    ExportPicture(usize, usize, crate::pictures::Picture),
    Office,
    Bookmark(Option<usize>),
    Rename(usize),
    Remove(usize),
    Search,
    Spread,
    Fit,
    Width,
}
enum Prompt {
    Password(PathBuf),
    Security,
    OwnerPassword,
    Pages(&'static str),
    Bookmark(Option<usize>),
    Rename(usize),
}
struct Job {
    child: Child,
    _temp: tempfile::TempDir,
    err: PathBuf,
}
struct Find {
    open: bool,
    query: String,
    options: session::SearchOptions,
    scan: usize,
    found: Vec<(usize, Vec<Rect>)>,
    active: usize,
    focus: bool,
    deadline: Instant,
}
impl Default for Find {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            options: session::SearchOptions::default(),
            scan: 0,
            found: vec![],
            active: 0,
            focus: false,
            deadline: Instant::now(),
        }
    }
}
pub(crate) struct DetailTile {
    pub texture: TextureHandle,
    pub full: [usize; 2],
    pub uv: Rect,
}

struct DocumentTab {
    id: u64,
    chosen_bookmark: Option<usize>,
    doc: Option<Session>,
    hwpx: Option<crate::hwpx_editor::Editor>,
    page: usize,
    page_text: String,
    spread: bool,
    book: bool,
    props: bool,
    mode: Mode,
    zoom: f32,
    width_fit: bool,
    pan: Vec2,
    view: Rect,
    last_window_pos: Option<Pos2>,
    content: Vec2,
    scale: f32,
    quality: Instant,
    wheel_fraction: f64,
    page_count: usize,
    page_sizes: HashMap<usize, Vec2>,
    previews: HashMap<usize, TextureHandle>,
    fit_upload: Option<TextureHandle>,
    ahead: HashMap<usize, std::sync::Arc<ColorImage>>,
    ahead_bounds: [usize; 2],
    last_row: usize,
    row_stride: isize,
    display_cover: Option<std::sync::Arc<Vec<u8>>>,
    surfaces: HashMap<usize, TextureHandle>,
    surface_order: Vec<usize>,
    previous_surfaces: HashMap<usize, TextureHandle>,
    detail_tiles: HashMap<usize, DetailTile>,
    last_detail: Option<(usize, DetailTile)>,
    render_worker: Option<crate::render_worker::RenderWorker>,
    opening_preview: bool,
    hover_link: Option<(usize, Pos2, Option<Destination>)>,
    page_links: HashMap<usize, Vec<(Rect, Destination)>>,
    layouts: HashMap<usize, Layout>,
    toc: HashMap<usize, Vec<(Rect, Destination)>>,
    edit: Option<Edit>,
    inline_lines: Vec<InlineLine>,
    edit_preview: Option<EditPreview>,
    edit_focus: bool,
    paragraph: Option<InlineParagraph>,
    composing: bool,
    drag: Option<(usize, Pos2)>,
    selection: Option<TextSelection>,
    ocr: Option<OcrDrag>,
    ocr_empty: HashSet<usize>,
    blur_notice: bool,
    blur_applied: bool,
    chosen_face: String,
    font_query: String,
    font_picker: bool,
    font_cursor: usize,
    pictures: HashMap<usize, Result<Vec<crate::pictures::Picture>, String>>,
    picture_source: Option<lopdf::Document>,
    picture_menu: Option<(usize, usize, crate::pictures::Picture)>,
    edit_base: Option<std::sync::Arc<Vec<u8>>>,
    base_fonts: FontDefinitions,
    editor_font: Option<std::sync::Arc<FontData>>,
    refresh_editor_font: bool,
    cursor_at: Option<usize>,
    find: Find,
    collapsed: HashSet<usize>,
    prompt: Option<Prompt>,
    page_panel: Option<crate::page_panel::PagePanel>,
    print_preview: Option<crate::print_ui::PrintPreview>,
    input: String,
    focus_prompt: bool,
    error: String,
    cmd: Option<Cmd>,
    job: Option<Job>,
    pending_dest: Option<Destination>,
}
// Use destination pages, since an outline can contain containers and out-of-order links.
fn current_bookmark(
    list: &[Bookmark],
    page: usize,
    chosen: Option<usize>,
    collapsed: &HashSet<usize>,
) -> Option<usize> {
    let (index, entry) = list
        .iter()
        .enumerate()
        .filter_map(|(i, b)| Some((i, b, b.dest.as_ref()?.page)))
        .filter(|(_, _, start)| *start <= page)
        .max_by_key(|(i, b, start)| (*start, Some(*i) == chosen, b.depth, *i))
        .map(|(i, b, _)| (i, b))?;
    let mut visible = index;
    let mut depth = entry.depth;
    for (i, parent) in list[..index].iter().enumerate().rev() {
        if depth == 0 {
            break;
        }
        if parent.depth < depth {
            if collapsed.contains(&i) {
                visible = i;
            }
            depth = parent.depth;
        }
    }
    Some(visible)
}

impl DocumentTab {
    fn new(id: u64, defs: FontDefinitions) -> Self {
        Self {
            id,
            chosen_bookmark: None,
            doc: None,
            hwpx: None,
            page: 0,
            page_text: "1".into(),
            spread: false,
            book: true,
            props: false,
            mode: Mode::View,
            zoom: 1.,
            width_fit: false,
            pan: Vec2::ZERO,
            view: Rect::NOTHING,
            last_window_pos: None,
            content: Vec2::ZERO,
            scale: 1.,
            quality: Instant::now(),
            wheel_fraction: 0.,
            page_count: 0,
            page_sizes: HashMap::new(),
            previews: Default::default(),
            fit_upload: None,
            ahead: Default::default(),
            ahead_bounds: [0; 2],
            last_row: 0,
            row_stride: 1,
            display_cover: None,
            surfaces: Default::default(),
            surface_order: Vec::new(),
            previous_surfaces: Default::default(),
            detail_tiles: Default::default(),
            last_detail: None,
            render_worker: None,
            opening_preview: false,
            hover_link: None,
            page_links: HashMap::new(),
            layouts: Default::default(),
            toc: Default::default(),
            edit: None,
            inline_lines: Vec::new(),
            edit_preview: None,
            edit_focus: false,
            paragraph: None,
            composing: false,
            drag: None,
            selection: None,
            ocr: None,
            ocr_empty: HashSet::new(),
            blur_notice: false,
            blur_applied: false,
            chosen_face: String::new(),
            font_query: String::new(),
            font_picker: false,
            font_cursor: 0,
            pictures: HashMap::new(),
            picture_source: None,
            picture_menu: None,
            edit_base: None,
            base_fonts: defs,
            editor_font: None,
            refresh_editor_font: false,
            cursor_at: None,
            find: Default::default(),
            collapsed: Default::default(),
            prompt: None,
            page_panel: None,
            print_preview: None,
            input: String::new(),
            focus_prompt: false,
            error: String::new(),
            cmd: None,
            job: None,
            pending_dest: None,
        }
    }
    fn title(&self) -> String {
        if let Some(h) = &self.hwpx {
            let name = h.path.file_name().unwrap_or_default().to_string_lossy();
            return if h.dirty() {
                format!("{name} *")
            } else {
                name.into_owned()
            };
        }
        self.doc
            .as_ref()
            .map(|s| {
                let name = s
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "새 문서.pdf".into());
                if s.dirty() || self.has_pending_edit() {
                    format!("{name} *")
                } else {
                    name
                }
            })
            .unwrap_or_else(|| "SimplePDF".into())
    }
    fn session(&self) -> Result<&Session> {
        self.doc.as_ref().context("PDF를 먼저 열어 주세요.")
    }
    fn path(&self) -> Option<&PathBuf> {
        self.hwpx
            .as_ref()
            .map(|h| &h.path)
            .or_else(|| self.doc.as_ref()?.path.as_ref())
    }
    fn occupied(&self) -> bool {
        self.doc.is_some() || self.hwpx.is_some()
    }
    fn dirty(&self) -> bool {
        self.hwpx.as_ref().is_some_and(|h| h.dirty())
            || self.doc.as_ref().is_some_and(Session::dirty)
    }
    fn count(&self) -> usize {
        if let Some(h) = &self.hwpx {
            return h.core.page_count() as usize;
        }
        self.page_count
    }
    fn discard_ahead(&mut self) {
        self.fit_upload = None;
        let old = std::mem::take(&mut self.ahead);
        // Returning hundreds of MB of page buffers to Windows can stall tab
        // switches and resize. No egui handles or PDF objects cross threads here.
        if old.values().map(|i| i.pixels.len() * 4).sum::<usize>() >= 32 << 20 {
            let _ = std::thread::Builder::new()
                .name("simplepdf-release".into())
                .spawn(move || drop(old));
        }
    }

    fn suspend_view(&mut self) {
        self.render_worker = None;
        self.discard_ahead();
        self.surface_order.retain(|p| *p == self.page);
        self.surfaces.retain(|&p, _| p == self.page);
        self.previews.retain(|&p, _| p == self.page);
        self.detail_tiles.retain(|&p, _| p == self.page);
        self.previous_surfaces.clear();
        self.last_detail = None;
    }

    fn release_page_textures(&mut self) {
        self.previews.clear();
        self.discard_ahead();
        self.surfaces.clear();
        self.surface_order.clear();
        self.previous_surfaces.clear();
        self.detail_tiles.clear();
        self.last_detail = None;
        if let Some(worker) = &self.render_worker {
            worker.clear_plan();
        }
        if let Some(s) = &self.doc {
            s.doc.clear_screen_page_cache();
        }
        self.edit_preview = None;
    }
    fn invalidate(&mut self) {
        self.wheel_fraction = 0.;
        self.pending_dest = None;
        self.render_worker = None;
        self.display_cover = None;
        self.row_stride = 1;
        self.last_row = 0;
        self.release_page_textures();
        self.page_sizes.clear();
        self.page_count = self.doc.as_ref().map_or(0, |s| s.doc.count());
        self.hover_link = None;
        self.page_links.clear();
        self.layouts.clear();
        self.selection = None;
        self.toc.clear();
        self.drag = None;
        self.ocr = None;
        self.ocr_empty.clear();
        self.pictures.clear();
        self.picture_source = None;
        self.picture_menu = None;
        self.font_picker = false;
        self.paragraph = None;
        self.inline_lines.clear();
        self.edit_preview = None;
        self.composing = false;
        self.edit_base = None;
        self.edit = None;
        self.collapsed.clear();
        self.chosen_bookmark = None;
        self.find.scan = 0;
        self.find.found.clear();
        self.find.active = 0;
        self.page = self.page.min(self.count().saturating_sub(1));
        self.page_text = (self.page + 1).to_string();
    }
    fn install_doc(&mut self, s: Session) {
        self.doc = Some(s);
        self.page = 0;
        self.zoom = 1.;
        self.width_fit = false;
        self.pan = Vec2::ZERO;
        self.find = Default::default();
        self.mode = Mode::View;
        self.blur_notice = false;
        self.blur_applied = false;
        self.props = false;
        self.invalidate();
    }
    fn save(&mut self) -> Result<bool> {
        if let Some(h) = &mut self.hwpx {
            return h.save(false);
        }
        self.commit()?;
        let s = self.session()?;
        let name = s
            .path
            .as_ref()
            .map(|p| p.with_extension("pdf"))
            .as_deref()
            .and_then(Path::file_name)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "문서.pdf".into());
        let name = if self.blur_applied && !name.to_lowercase().ends_with(" - 블러.pdf") {
            format!(
                "{} - 블러.pdf",
                Path::new(&name)
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
            )
        } else {
            name
        };
        let Some(file) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(name)
            .save_file()
        else {
            return Ok(false);
        };
        self.doc.as_mut().unwrap().save(&file)?;
        Ok(true)
    }
    fn leave(&mut self) -> Result<bool> {
        self.commit()?;
        if !self.dirty() {
            return Ok(true);
        }
        // Headless verification must never wait for a native Save prompt.
        ensure!(
            std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--self-test")),
            "검증 중 예기치 않은 저장 확인: {}",
            self.title()
        );
        use rfd::{MessageButtons, MessageDialog, MessageDialogResult};
        match MessageDialog::new()
            .set_title("SimplePDF")
            .set_description(format!(
                "{}의 변경 내용을 저장할까요?",
                self.title().trim_end_matches(" *")
            ))
            .set_buttons(MessageButtons::YesNoCancel)
            .show()
        {
            MessageDialogResult::Yes => self.save(),
            MessageDialogResult::No => Ok(true),
            _ => Ok(false),
        }
    }
    fn cancel_prompt(&mut self) {
        self.prompt = None;
        self.input = String::new();
    }
    fn ask(&mut self, p: Prompt, s: &str) {
        self.prompt = Some(p);
        self.input = s.into();
        self.focus_prompt = true;
    }
    fn apply(&mut self, f: impl FnOnce(&Document) -> Result<()>) -> Result<()> {
        self.commit()?;
        self.doc
            .as_mut()
            .context("PDF를 먼저 열어 주세요.")?
            .apply(f)?;
        self.invalidate();
        Ok(())
    }
    fn has_pending_edit(&self) -> bool {
        self.edit
            .as_ref()
            .is_some_and(|edit| match edit.runs.first() {
                None => !edit.text.is_empty(),
                Some(first) => {
                    edit.style.font.is_some()
                        || edit.style.size != first.size
                        || edit.style.rgb != first.rgb
                        || self.paragraph.as_ref().map_or_else(
                            || edit.text != original_text(&edit.runs),
                            |paragraph| edit.text != paragraph.original,
                        )
                }
            })
    }
    fn commit(&mut self) -> Result<()> {
        if let Some(h) = &mut self.hwpx {
            return h.finish();
        }
        if let Some(edit) = &self.edit {
            if !self.has_pending_edit() {
                self.cancel_edit();
                return Ok(());
            }
            let physical = self.physical_edit(edit);
            self.doc
                .as_mut()
                .context("문서")?
                .edit(&physical, self.edit_base.as_ref())?;
            let page = physical.page;
            self.cancel_edit();
            self.previews.remove(&page);
            self.ahead.remove(&page);
            self.surfaces.remove(&page);
            self.surface_order.retain(|p| *p != page);
            self.previous_surfaces.remove(&page);
            self.detail_tiles.remove(&page);
            self.last_detail = None;
            if page == 0 { self.display_cover = None; }
            self.render_worker = None;
            if let Some(s) = &self.doc {
                s.doc.clear_screen_page_cache();
            }
            self.hover_link = None;
            self.page_links.remove(&page);
            self.layouts.remove(&page);
            self.toc.remove(&page);
            self.ocr_empty.remove(&page);
            self.pictures.remove(&page);
            self.picture_source = None;
            self.picture_menu = None;
            self.selection = None;
            self.drag = None;
            self.ocr = None;
            self.find.scan = 0;
            self.find.found.clear();
            self.find.active = 0;
        }
        Ok(())
    }
    fn physical_edit(&self, edit: &Edit) -> Edit {
        let mut physical = edit.clone();
        if let Some(paragraph) = &self.paragraph {
            physical.text = paragraph.pdf_text(&edit.text, edit.style.size / edit.runs[0].size);
        }
        physical
    }
    fn cancel_edit(&mut self) {
        self.font_picker = false;
        self.edit = None;
        self.edit_preview = None;
        self.inline_lines.clear();
        self.paragraph = None;
        self.composing = false;
        self.edit_base = None;
    }
    fn go(&mut self, page: usize) -> Result<()> {
        self.ocr = None;
        self.drag = None;
        self.commit()?;
        self.selection = None;
        self.page = page.min(self.count().saturating_sub(1));
        if let Some(editor) = &mut self.hwpx {
            editor.scroll_to_page(self.page);
        }
        self.page_text = (self.page + 1).to_string();
        self.pan = Vec2::ZERO;
        self.wheel_fraction = 0.;
        self.pending_dest = None;
        Ok(())
    }
    fn step(&mut self, d: isize) -> Result<()> {
        let k = if self.spread { 2 } else { 1 };
        self.go(((self.page / k) * k).saturating_add_signed(d * k as isize))
    }
    fn dest(&mut self, d: Destination) -> Result<()> {
        self.go(d.page)?;
        self.pending_dest = Some(d);
        Ok(())
    }
    fn change_zoom(&mut self, next: f32) {
        self.wheel_fraction = 0.;
        let old = self.zoom;
        self.width_fit = false;
        self.zoom = next.clamp(0.15, 12.);
        self.pan *= self.zoom / old;
        self.quality = Instant::now() + Duration::from_millis(12);
    }
    fn choose_mode(&mut self, m: Mode) -> Result<()> {
        self.commit()?;
        if m == Mode::Blur {
            ensure!(
                !self.session()?.doc.encrypted(),
                "암호화된 PDF는 원본 보호를 위해 블러를 적용할 수 없습니다."
            );
        }
        if m != Mode::View {
            ensure!(
                self.session()?.doc.editable(),
                "편집 권한이 제한되어 있습니다."
            )
        }
        if m != Mode::EditImage {
            self.picture_source = None;
            self.pictures.clear();
        }
        self.drag = None;
        self.ocr = None;
        self.selection = None;
        self.picture_menu = None;
        self.mode = m;
        self.props = matches!(m, Mode::Edit | Mode::Text);
        Ok(())
    }
    fn execute(&mut self, cmd: Cmd) -> Result<()> {
        if self.job.is_some() {
            return Ok(());
        }
        let page = self.page;
        match cmd {
            Cmd::Open
            | Cmd::HwpxToPdf
            | Cmd::New
            | Cmd::Unlock(..)
            | Cmd::SelectTab(_)
            | Cmd::DetachTab(_)
            | Cmd::DragTab(..)
            | Cmd::ReturnTab(_)
            | Cmd::SplitTabs(..)
            | Cmd::EndSplit
            | Cmd::CloseTab(_)
            | Cmd::CloseCurrent => self.cmd = Some(cmd),
            Cmd::Save => {
                self.save()?;
            }
            Cmd::Print => {
                self.commit()?;
                self.print_preview = Some(crate::print_ui::PrintPreview::new(
                    &self.session()?.doc,
                    self.page,
                )?);
            }
            Cmd::Security => {
                self.session()?;
                self.ask(Prompt::Security, "");
            }
            Cmd::Undo | Cmd::Redo => {
                self.cancel_edit();
                if let Some(s) = self.doc.as_mut() {
                    s.undo(matches!(cmd, Cmd::Redo))?;
                    self.invalidate();
                }
            }
            Cmd::Rotate => self.apply(|d| d.rotate(page))?,
            Cmd::Move(delta) => {
                let to = page.saturating_add_signed(delta);
                if to != page && to < self.count() {
                    self.apply(|d| d.move_page(page, to))?;
                    self.go(to)?;
                }
            }
            Cmd::Delete => {
                if rfd::MessageDialog::new()
                    .set_title("페이지 삭제")
                    .set_description(format!("{}페이지를 삭제할까요?", page + 1))
                    .set_buttons(rfd::MessageButtons::YesNo)
                    .show()
                    == rfd::MessageDialogResult::Yes
                {
                    self.apply(|d| d.delete(page))?;
                }
            }
            Cmd::Merge | Cmd::AddPages | Cmd::ExtractPages => {
                self.commit()?;
                let s = self.session()?;
                let op = match cmd {
                    Cmd::AddPages => {
                        ensure!(s.doc.editable(), "이 문서는 편집 권한이 제한되어 있습니다.");
                        ensure!(s.doc.unsigned(), "전자서명된 문서는 원본을 수정할 수 없습니다. 병합 PDF로 따로 저장하세요.");
                        crate::page_panel::Operation::Add
                    }
                    Cmd::ExtractPages => crate::page_panel::Operation::Extract,
                    _ => crate::page_panel::Operation::Merge,
                };
                if !matches!(op, crate::page_panel::Operation::Add) {
                    ensure!(
                        s.doc.extractable(),
                        "이 문서는 페이지 추출 권한이 제한되어 있습니다."
                    );
                }
                let title = s
                    .path
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|v| v.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "새 문서".into());
                self.page_panel = Some(crate::page_panel::PagePanel::new(op, self.page, title));
            }
            Cmd::Export(kind) => {
                self.commit()?;
                self.session()?;
                self.ask(Prompt::Pages(kind), "");
            }
            Cmd::InsertImage(page, rect) => {
                if let Some(img) = Self::pick_image("선택 영역에 이미지 추가")? {
                    let fit = crate::pictures::fill_frame(&img, rect.size());
                    self.apply(|d| d.page(page)?.add_image(rect, &fit))?;
                }
            }
            Cmd::Blur(page, rect) => {
                self.commit()?;
                if !self.blur_notice {
                    if rfd::MessageDialog::new()
                        .set_title("영역 블러")
                        .set_description("선택한 사각형 안에 블러를 적용합니다. 적용한 페이지만 이미지로 변환되어 그 페이지의 텍스트·링크·양식을 편집하거나 사용할 수 없게 됩니다. 블러는 민감정보의 영구 삭제 기능이 아닙니다. 적용할까요?")
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show() != rfd::MessageDialogResult::Yes
                    {
                        return Ok(());
                    }
                    self.blur_notice = true;
                }
                self.apply_blur(page, rect)?;
            }
            Cmd::ExportPicture(page, index, picture) => {
                let s = self.session()?;
                ensure!(
                    s.doc.extractable(),
                    "이 PDF는 이미지 추출 권한이 제한되어 있습니다."
                );
                let stem = s
                    .path
                    .as_ref()
                    .and_then(|p| p.file_stem())
                    .and_then(|s| s.to_str())
                    .unwrap_or("문서");
                let name = format!("{stem}-{}쪽-이미지{}.png", page + 1, index + 1);
                if let Some(mut path) = rfd::FileDialog::new()
                    .set_title("이미지 내보내기")
                    .add_filter("PNG 이미지", &["png"])
                    .set_file_name(name)
                    .save_file()
                {
                    if path.extension().is_none() {
                        path.set_extension("png");
                    }
                    ensure!(
                        path.extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("png")),
                        "파일 확장자를 .png로 지정해 주세요."
                    );
                    s.export_picture(page, &picture, &path)?;
                }
            }
            Cmd::ReplaceImage(page, picture) => {
                if let Some(image) = Self::pick_image("선택한 이미지 교체")? {
                    self.doc
                        .as_mut()
                        .context("문서")?
                        .replace_picture(page, &picture, &image)?;
                    self.invalidate();
                }
            }
            Cmd::Images => {
                if let Some(paths) = rfd::FileDialog::new()
                    .add_filter("이미지", &["png", "jpg", "jpeg", "bmp", "tif", "tiff"])
                    .pick_files()
                {
                    if let Some(out) = rfd::FileDialog::new()
                        .add_filter("PDF", &["pdf"])
                        .set_file_name("이미지.pdf")
                        .save_file()
                    {
                        save_atomic(&out, &Document::images(&paths)?)?;
                    }
                }
            }
            Cmd::Office => {
                if let Some(src) = rfd::FileDialog::new()
                    .set_title("PDF로 변환할 문서 선택")
                    .add_filter(
                        "한글(HWPX) · Word · PowerPoint · Excel",
                        crate::export::OFFICE_EXTENSIONS,
                    )
                    .pick_file()
                {
                    if let Some(out) = rfd::FileDialog::new()
                        .set_directory(src.parent().context("문서 폴더")?)
                        .add_filter("PDF", &["pdf"])
                        .set_file_name(
                            src.with_extension("pdf")
                                .file_name()
                                .unwrap()
                                .to_string_lossy(),
                        )
                        .save_file()
                    {
                        self.start_job("office", &src, &out, "", "")?;
                    }
                }
            }
            Cmd::Bookmark(parent) => {
                self.session()?;
                self.ask(Prompt::Bookmark(parent), &format!("{}페이지", page + 1));
            }
            Cmd::Rename(i) => {
                let title = self.session()?.bookmarks[i].title.clone();
                self.ask(Prompt::Rename(i), &title);
            }
            Cmd::Remove(i) => {
                self.commit()?;
                self.doc
                    .as_mut()
                    .context("문서")?
                    .bookmark(BookmarkOp::Remove(i))?;
                self.invalidate();
            }
            Cmd::Search => {
                self.find.open = true;
                self.find.focus = true;
            }
            Cmd::Spread => {
                self.commit()?;
                self.wheel_fraction = 0.;
                self.spread = !self.spread;
                self.pan = Vec2::ZERO;
                self.release_page_textures();
            }
            Cmd::Fit => {
                if let Some(editor) = &mut self.hwpx {
                    editor.continuous = false;
                }
                self.wheel_fraction = 0.;
                self.zoom = 1.;
                self.width_fit = false;
                self.pan = Vec2::ZERO;
            }
            Cmd::Width => {
                if let Some(editor) = &mut self.hwpx {
                    editor.continuous = false;
                }
                self.wheel_fraction = 0.;
                self.width_fit = true;
                self.pan = Vec2::ZERO;
            }
        }
        Ok(())
    }
    fn start_job(
        &mut self,
        kind: &str,
        src: &Path,
        target: &Path,
        pages: &str,
        password: &str,
    ) -> Result<()> {
        use std::os::windows::process::CommandExt;
        let temp = tempfile::tempdir()?;
        let mut input = src.to_path_buf();
        if kind != "office" {
            input = temp.path().join("document.pdf");
            std::fs::write(&input, self.session()?.bytes())?;
        }
        let err = temp.path().join("error.txt");
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--convert")
            .arg(kind)
            .arg(&input)
            .arg(target)
            .arg(pages)
            .arg(&err)
            .stdin(Stdio::piped())
            .creation_flags(0x08000000)
            .spawn()?;
        if let Some(mut pipe) = child.stdin.take() {
            pipe.write_all(password.as_bytes())?;
        }
        self.job = Some(Job {
            child,
            _temp: temp,
            err,
        });
        Ok(())
    }
    fn export(&mut self, kind: &str, range: &str) -> Result<()> {
        let s = self.session()?;
        ensure!(
            s.doc.extractable(),
            "이 PDF는 추출 권한이 제한되어 있습니다."
        );
        session::pages(range, self.count())?;
        let name = s
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .unwrap_or(std::ffi::OsStr::new("문서"))
            .to_string_lossy();
        let password = s.password.clone();
        let out = if matches!(kind, "png" | "jpg") {
            rfd::FileDialog::new()
                .pick_folder()
                .map(|f| f.join(format!("{name}_{kind}")))
        } else {
            rfd::FileDialog::new()
                .add_filter(kind, &[kind])
                .set_file_name(format!("{name}.{kind}"))
                .save_file()
        };
        if let Some(out) = out {
            self.start_job(kind, Path::new(""), &out, range, &password)?;
        }
        Ok(())
    }
    fn finish_prompt(&mut self) -> Result<()> {
        let Some(p) = self.prompt.take() else {
            return Ok(());
        };
        let input = std::mem::take(&mut self.input);
        match p {
            Prompt::Password(path) => self.cmd = Some(Cmd::Unlock(path, input)),
            Prompt::Security => self.ask(Prompt::OwnerPassword, ""),
            Prompt::OwnerPassword => {
                if let Err(err) = self.save_without_security(&input) {
                    self.ask(Prompt::OwnerPassword, "");
                    return Err(err);
                }
            }
            Prompt::Pages(kind) => self.export(kind, &input)?,
            Prompt::Bookmark(parent) => {
                self.commit()?;
                ensure!(!input.trim().is_empty(), "책갈피 이름을 입력하세요.");
                self.doc
                    .as_mut()
                    .unwrap()
                    .bookmark(BookmarkOp::Add(input, self.page, parent))?;
                self.invalidate();
            }
            Prompt::Rename(i) => {
                self.commit()?;
                ensure!(!input.trim().is_empty(), "책갈피 이름을 입력하세요.");
                self.doc
                    .as_mut()
                    .unwrap()
                    .bookmark(BookmarkOp::Rename(i, input))?;
                self.invalidate();
            }
        }
        Ok(())
    }
    fn save_without_security(&mut self, password: &str) -> Result<()> {
        self.commit()?;
        let session = self.session()?;
        let source = session.path.as_deref();
        let bytes = crate::security::unprotected_copy(session.bytes(), &session.doc, password)?;
        let stem = source
            .and_then(Path::file_stem)
            .map(|s| s.to_string_lossy())
            .unwrap_or_else(|| "문서".into());
        let mut dialog = rfd::FileDialog::new()
            .set_title("보안 없는 PDF 사본 저장")
            .add_filter("PDF", &["pdf"])
            .set_file_name(format!("{stem} - 보안 없음.pdf"));
        if let Some(parent) = source.and_then(Path::parent) {
            dialog = dialog.set_directory(parent);
        }
        if let Some(path) = dialog.save_file() {
            crate::security::save_new_copy(&path, &bytes)?;
            self.error = "보안 없는 PDF 사본을 저장했습니다. 원본은 변경하지 않았습니다.".into();
        }
        Ok(())
    }
    fn menu(&mut self, ui: &mut Ui) {
        for (name, cmd) in [
            ("열기   Ctrl+O", Cmd::Open),
            ("새 PDF   Ctrl+N", Cmd::New),
            ("탭 닫기   Ctrl+W", Cmd::CloseCurrent),
            ("다른 이름으로 저장   Ctrl+S", Cmd::Save),
            ("실행 취소   Ctrl+Z", Cmd::Undo),
            ("다시 실행   Ctrl+Y", Cmd::Redo),
        ] {
            self.menu_item(ui, name, cmd)
        }
        ui.add_enabled_ui(self.doc.is_some(), |ui| {
            self.menu_item(ui, "인쇄   Ctrl+P", Cmd::Print);
            self.menu_item(ui, "문서 보안   Ctrl+Shift+D", Cmd::Security);
        });
        ui.menu_button("페이지", |ui| {
            for (n, c) in [
                ("PDF 페이지 추가…", Cmd::AddPages),
                ("PDF 파일 병합…", Cmd::Merge),
                ("페이지 추출…", Cmd::ExtractPages),
                ("시계 방향 회전", Cmd::Rotate),
                ("앞으로 이동", Cmd::Move(-1)),
                ("뒤로 이동", Cmd::Move(1)),
                ("삭제", Cmd::Delete),
            ] {
                self.menu_item(ui, n, c)
            }
        });
        ui.menu_button("변환", |ui| {
            for (n, c) in [
                ("PDF → Word", Cmd::Export("docx")),
                ("PDF 표 → Excel", Cmd::Export("xlsx")),
                ("PDF → PNG", Cmd::Export("png")),
                ("PDF → JPG", Cmd::Export("jpg")),
                ("이미지 → PDF", Cmd::Images),
                ("한글(HWPX) · Word · PowerPoint · Excel → PDF", Cmd::Office),
            ] {
                self.menu_item(ui, n, c)
            }
        });
        self.menu_item(ui, "너비 맞춤", Cmd::Width);
        self.menu_item(ui, "현재 페이지 책갈피 추가", Cmd::Bookmark(None));
        if ui.checkbox(&mut self.props, "텍스트 속성").clicked() {
            ui.close_menu();
        }
    }
    fn menu_item(&mut self, ui: &mut Ui, n: &str, c: Cmd) {
        if ui.button(n).clicked() {
            self.cmd = Some(c);
            ui.close_menu()
        }
    }
    fn toolbar(&mut self, ctx: &egui::Context, titles: &[TabLabel], active: usize) {
        TopBottomPanel::top("bar")
            .exact_height(TOOLBAR_HEIGHT)
            .frame(
                Frame::NONE
                    .fill(Color32::from_rgb(252, 252, 253))
                    .inner_margin(Margin::symmetric(6, 4)),
            )
            .show(ctx, |ui| {
                let r = ui.max_rect();
                let left = ui
                    .horizontal_centered(|ui| {
                        if let Some(h) = &mut self.hwpx {
                            ui.menu_button("☰", |ui| {
                                if ui.button("열기   Ctrl+O").clicked() {
                                    self.cmd = Some(Cmd::Open);
                                    ui.close_menu();
                                }
                                if ui.button("다른 이름으로 저장   Ctrl+Shift+S").clicked()
                                {
                                    ui.close_menu();
                                    if let Err(e) = h.save(true) {
                                        self.error = e.to_string();
                                    }
                                }
                                if ui.button("PDF로 저장").clicked() {
                                    ui.close_menu();
                                    if let Err(e) = h.export_pdf() {
                                        self.error = e.to_string();
                                    }
                                }
                                if ui.button("PDF 도구로 열기").clicked() {
                                    ui.close_menu();
                                    self.cmd = Some(Cmd::HwpxToPdf);
                                }
                                ui.separator();
                                ui.label(VERSION_LABEL);
                            });
                            if icon(ui, "open", "열기 · Ctrl+O", false).clicked() {
                                self.cmd = Some(Cmd::Open);
                            }
                            if icon(ui, "save", "한글 문서 저장 · Ctrl+S", false).clicked() {
                                self.cmd = Some(Cmd::Save);
                            }
                            if let Err(e) = h.tools(ui) {
                                self.error = e.to_string();
                            }
                            return ui.min_rect().right();
                        }
                        ui.menu_button("☰", |ui| {
                            self.menu(ui);
                            ui.separator();
                            ui.label(VERSION_LABEL);
                        });
                        if icon(
                            ui,
                            "book",
                            if self.book {
                                "책갈피 접기 · Ctrl+B"
                            } else {
                                "책갈피 펼치기 · Ctrl+B"
                            },
                            self.book,
                        )
                        .clicked()
                        {
                            self.book = !self.book
                        }
                        if icon(ui, "open", "열기 · Ctrl+O", false).clicked() {
                            self.cmd = Some(Cmd::Open)
                        }
                        if icon(ui, "save", "저장 · Ctrl+S", false).clicked() {
                            self.cmd = Some(Cmd::Save)
                        }
                        if icon(ui, "find", "검색 · Ctrl+F", self.find.open).clicked() {
                            self.cmd = Some(Cmd::Search)
                        }
                        ComboBox::from_id_salt("mode")
                            .selected_text(self.mode.label())
                            .width(82.)
                            .show_ui(ui, |ui| {
                                for m in [
                                    Mode::View,
                                    Mode::Edit,
                                    Mode::Text,
                                    Mode::AddImage,
                                    Mode::EditImage,
                                    Mode::Blur,
                                ] {
                                    if ui.selectable_label(m == self.mode, m.label()).clicked() {
                                        if let Err(e) = self.choose_mode(m) {
                                            self.error = e.to_string()
                                        }
                                    }
                                }
                            });
                        ui.min_rect().right()
                    })
                    .inner;
                let mut right = r.right();
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(r)
                        .layout(egui::Layout::right_to_left(Align::Center)),
                    |ui| {
                        if icon(ui, "close", "닫기", false).clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Close)
                        }
                        if icon(ui, "max", "최대화 / 복원", false).clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(
                                !ctx.input(|i| i.viewport().maximized.unwrap_or(false)),
                            ))
                        }
                        if icon(ui, "min", "최소화", false).clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true))
                        }
                        ui.add_space(5.);
                        if self.hwpx.is_none()
                            && icon(ui, "spread", "두 페이지 · Ctrl+2", self.spread).clicked()
                        {
                            self.cmd = Some(Cmd::Spread)
                        }
                        if icon(
                            ui,
                            "fit",
                            "페이지 맞춤 · Ctrl+9",
                            !self.width_fit
                                && self.zoom == 1.
                                && !self.hwpx.as_ref().is_some_and(|h| h.continuous),
                        )
                        .clicked()
                        {
                            self.cmd = Some(Cmd::Fit)
                        }
                        ui.menu_button(format!("{}%", (self.zoom * 100.).round() as i32), |ui| {
                            for n in [50, 75, 100, 125, 150, 200, 300] {
                                if ui.button(format!("{n}%")).clicked() {
                                    self.change_zoom(n as f32 / 100.);
                                    ui.close_menu()
                                }
                            }
                            self.menu_item(ui, "너비 맞춤", Cmd::Width);
                            if let Some(editor) = &mut self.hwpx {
                                ui.separator();
                                if ui.checkbox(&mut editor.continuous, "연속 스크롤").changed()
                                {
                                    editor.scroll_to_page(self.page);
                                    self.width_fit = false;
                                    self.pan = Vec2::ZERO;
                                    self.wheel_fraction = 0.;
                                    ui.close_menu();
                                }
                            }
                        });
                        if icon(ui, "next", "다음 페이지 · Page Down", false).clicked() {
                            if let Err(e) = self.step(1) {
                                self.error = e.to_string()
                            }
                        }
                        ui.label(format!("/ {}", self.count()));
                        let entry = ui.add(
                            TextEdit::singleline(&mut self.page_text)
                                .id(Id::new(("page_entry", self.id)))
                                .desired_width(30.),
                        );
                        if entry.gained_focus() {
                            let mut state = TextEdit::load_state(ctx, entry.id).unwrap_or_default();
                            state
                                .cursor
                                .set_char_range(Some(egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(self.page_text.chars().count()),
                                )));
                            state.store(ctx, entry.id);
                        }
                        if entry.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            if let Ok(n) = self.page_text.parse::<usize>() {
                                if let Err(e) = self.go(n.saturating_sub(1)) {
                                    self.error = e.to_string()
                                }
                            }
                        }
                        if icon(ui, "prev", "이전 페이지 · Page Up", false).clicked() {
                            if let Err(e) = self.step(-1) {
                                self.error = e.to_string()
                            }
                        }
                        right = ui.cursor().right();
                    },
                );
                if right > left + 8. {
                    let free =
                        Rect::from_min_max(pos2(left + 3., r.top()), pos2(right - 3., r.bottom()));
                    if !titles.is_empty() {
                        if let Some(command) = tab_strip(ui, free, titles, active) {
                            self.cmd = Some(command);
                        }
                        return;
                    }
                    let center = r.center().x.clamp(free.left(), free.right());
                    let width = 2. * (center - free.left()).min(free.right() - center);
                    let name = self.title();
                    if width > 18. {
                        let galley = ui.painter().layout_no_wrap(
                            name.clone(),
                            FontId::proportional(13.),
                            Color32::BLACK,
                        );
                        let clip = ui.painter().with_clip_rect(Rect::from_center_size(
                            pos2(center, r.center().y),
                            vec2(width, r.height()),
                        ));
                        clip.galley(
                            pos2(
                                center - galley.size().x / 2.,
                                r.center().y - galley.size().y / 2.,
                            ),
                            galley,
                            Color32::BLACK,
                        );
                    }
                    let response = ui
                        .interact(free, Id::new("title_drag"), Sense::click_and_drag())
                        .on_hover_text(name);
                    drag_window(ctx, &response);
                }
            });
    }
    fn bookmarks(&mut self, ctx: &egui::Context) {
        SidePanel::left("bookmarks")
            .default_width(OUTLINE_WIDTH)
            .width_range(
                105. ..=((ctx.available_rect().width() - if self.props { 240. } else { 0. })
                    * 0.72)
                    .clamp(176., 960.),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("책갈피");
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if icon(ui, "plus", "현재 페이지 추가", false).clicked() {
                            self.cmd = Some(Cmd::Bookmark(None))
                        }
                    });
                });
                let mut navigate = None;
                let mut menu_command = None;
                let mut hidden = None;
                let list = self
                    .doc
                    .as_ref()
                    .map(|s| s.bookmarks.as_slice())
                    .unwrap_or_default();
                let selected =
                    current_bookmark(list, self.page, self.chosen_bookmark, &self.collapsed);
                ScrollArea::vertical()
                    .id_salt(("outline", self.id))
                    .show(ui, |ui| {
                        for (i, b) in list.iter().enumerate() {
                            if hidden.is_some_and(|d| b.depth > d) {
                                continue;
                            }
                            hidden = None;
                            let has_child = list.get(i + 1).is_some_and(|n| n.depth > b.depth);
                            ui.horizontal(|ui| {
                                // Leave room for the disclosure button and title even at the minimum panel width.
                                let indent = (b.depth.min(10) as f32 * 10.)
                                    .min((ui.available_width() - 64.).max(0.));
                                ui.add_space(indent);
                                if has_child {
                                    let closed = self.collapsed.contains(&i);
                                    if crate::toolbar::disclosure(ui, closed).clicked() {
                                        if closed {
                                            self.collapsed.remove(&i);
                                        } else {
                                            self.collapsed.insert(i);
                                        }
                                    }
                                } else {
                                    ui.allocate_exact_size(vec2(18., 18.), Sense::hover());
                                }
                                ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
                                let res = ui
                                    .selectable_label(selected == Some(i), &b.title)
                                    .on_hover_text(&b.title);
                                if res.clicked() {
                                    navigate = b.dest.clone().map(|d| (i, d))
                                }
                                res.context_menu(|ui| {
                                    for (label, cmd) in [
                                        ("하위 책갈피 추가", Cmd::Bookmark(Some(i))),
                                        ("이름 변경", Cmd::Rename(i)),
                                        ("삭제", Cmd::Remove(i)),
                                    ] {
                                        if ui.button(label).clicked() {
                                            menu_command = Some(cmd);
                                            ui.close_menu();
                                        }
                                    }
                                });
                            });
                            if self.collapsed.contains(&i) {
                                hidden = Some(b.depth)
                            }
                        }
                    });
                if let Some(cmd) = menu_command {
                    self.cmd = Some(cmd);
                }
                if let Some((i, d)) = navigate {
                    match self.dest(d) {
                        Ok(()) => self.chosen_bookmark = Some(i),
                        Err(e) => self.error = e.to_string(),
                    }
                }
            });
    }
}
include!("properties.rs");
include!("inline_layout.rs");
include!("view.rs");
include!("tabs.rs");
include!("floating.rs");
include!("snap.rs");
include!("split.rs");
include!("window_verify.rs");
include!("keyboard_verify.rs");
include!("blur_verify.rs");
include!("row_verify.rs");
include!("reading_verify.rs");
include!("paragraph_verify.rs");
#[cfg(test)]
#[test]
#[ignore = "requires SIMPLEPDF_R7H_SAMPLE"]
fn select_and_replace_manual_illustrations() -> Result<()> {
    let Some(path) = std::env::var_os("SIMPLEPDF_R7H_SAMPLE").map(PathBuf::from) else {
        return Ok(());
    };
    let ctx = egui::Context::default();
    let mut tab = DocumentTab::new(0, FontDefinitions::default());
    tab.install_doc(Session::open(
        std::fs::read(&path)?,
        Some(path),
        String::new(),
    )?);
    for (page, points) in [
        (17, [pos2(119., 107.), pos2(119., 187.)]),
        (78, [pos2(265., 170.), pos2(220., 380.)]),
    ] {
        check_manual_illustrations(&mut tab, &ctx, page, points)?;
    }
    Ok(())
}

#[cfg(test)]
fn check_manual_illustrations(
    tab: &mut DocumentTab,
    ctx: &egui::Context,
    page: usize,
    points: [Pos2; 2],
) -> Result<()> {
    tab.go(page)?;
    tab.choose_mode(Mode::EditImage)?;
    let tick =
        |tab: &mut DocumentTab, events| verify_canvas_tick(ctx, tab, events, Modifiers::NONE);
    tick(tab, vec![]);
    ensure!(tab.error.is_empty(), "{}", tab.error);
    let row = tab.row_layout(page, tab.view)?;
    let screen = row.visible_pages(tab.view, tab.pan, ctx.pixels_per_point())[0].rect;
    let original = tab.session()?.doc.page(page)?.render(1.)?;
    let tmp = tempfile::tempdir()?;
    for point in points {
        let screen_point = screen.min + point.to_vec2() * row.scale;
        tick(
            tab,
            vec![
                Event::PointerMoved(screen_point),
                pointer_event(screen_point, true),
            ],
        );
        tick(tab, vec![pointer_event(screen_point, false)]);
        let Some(Cmd::ReplaceImage(selected_page, pic)) = tab.cmd.take() else {
            anyhow::bail!("{}쪽 그림 클릭 실패 {point:?}: {}", page + 1, tab.error);
        };
        ensure!(
            selected_page == page && pic.contains(point) && pic.label().starts_with("벡터 그림")
        );
        let png = tmp.path().join("vector.png");
        tab.session()?.export_picture(page, &pic, &png)?;
        ensure!(
            image::open(png)?.to_rgba8().pixels().any(|p| p[3] > 200
                && if page == 17 {
                    p[0] > 160 && p[1] > 100 && p[2] < 100
                } else {
                    p[0] < 100 && p[1] < 100 && p[2] < 100
                }),
            "원본 그림 색상"
        );
        let replacement = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            30,
            30,
            image::Rgb([205, 31, 51]),
        ));
        tab.doc
            .as_mut()
            .unwrap()
            .replace_picture(page, &pic, &replacement)?;
        let saved = tmp.path().join("test.pdf");
        std::fs::write(&saved, tab.session()?.bytes())?;
        let reopened = Document::open(std::fs::read(saved)?, "")?;
        let after = reopened.page(page)?.render(1.)?;
        ensure!(after.get_pixel(point.x as u32, point.y as u32).0[..3] == [205, 31, 51]);
        let area = pic.bounds().expand(2.);
        for (x, y, pixel) in after.enumerate_pixels() {
            if !area.contains(pos2(x as f32, y as f32)) {
                ensure!(
                    original.get_pixel(x, y) == pixel,
                    "그림 바깥의 픽셀 변경 {x},{y}"
                );
            }
        }
        tab.execute(Cmd::Undo)?;
        ensure!(tab.session()?.doc.page(page)?.render(1.)? == original);
        tick(tab, vec![]);
    }
    Ok(())
}

pub fn verify_image_modes() -> Result<()> {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(&cc, vec![]);
    let tab = &mut app.tabs[0];
    let doc = Document::blank()?;
    let rect = Rect::from_min_size(pos2(80., 100.), vec2(150., 110.));
    let bitmap = image::DynamicImage::new_rgb8(8, 5);
    doc.page(0)?.add_image(rect, &bitmap)?;
    let other = Rect::from_min_size(pos2(320., 465.), vec2(18., 90.));
    doc.page(0)?
        .add_image(other, &image::DynamicImage::new_rgb8(1158, 793))?;
    tab.install_doc(Session::open(doc.bytes()?, None, String::new())?);
    let draw = |tab: &mut DocumentTab, events: Vec<Event>| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080., 720.))),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| tab.draw(ctx, &[], 0, &mut false))
    };
    let tick = |tab: &mut DocumentTab, events: Vec<Event>| {
        let _ = draw(tab, events);
        tab.cmd.take()
    };
    let check_pixel_label = |output: &FullOutput, label: &str| -> Result<()> {
        let (text, clip) = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.job.text == label => Some((t, s.clip_rect)),
                _ => None,
            })
            .context("이미지 픽셀 표시 누락")?;
        let bounds = Rect::from_min_size(text.pos, text.galley.size());
        ensure!(
            text.galley.rows.len() == 1,
            "{label} 줄 수: {}",
            text.galley.rows.len()
        );
        ensure!(
            clip.intersect(ctx.screen_rect()).contains_rect(bounds),
            "{label} 표시가 창 밖으로 잘림: {bounds:?}"
        );
        Ok(())
    };
    let gesture = |tab: &mut DocumentTab, from: Pos2, to: Pos2| {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        tick(tab, vec![Event::PointerMoved(from)]);
        tick(tab, vec![button(from, true)]);
        if from != to {
            tick(tab, vec![Event::PointerMoved(to)]);
        }
        tick(tab, vec![button(to, false)])
    };
    tab.choose_mode(Mode::EditImage)?;
    tick(tab, vec![]);
    tick(tab, vec![]);
    let layout = tab.row_layout(0, tab.view)?;
    let r = layout.visible_pages(tab.view, tab.pan, ctx.pixels_per_point())[0].rect;
    let screen = |p: Pos2| r.min + p.to_vec2() * layout.scale;
    let center = screen(rect.center());
    let blank = screen(pos2(330., 340.));
    let end = screen(pos2(420., 430.));
    tick(tab, vec![Event::PointerMoved(center)]);
    let hovered = draw(tab, vec![]);
    check_pixel_label(&hovered, "8 × 5 px")?;
    let next = draw(tab, vec![Event::PointerMoved(screen(other.center()))]);
    let long_label = "1158 × 793 px";
    check_pixel_label(&next, long_label)?;
    ensure!(
        label_position(&next, "8 × 5 px").is_none(),
        "가리키는 이미지에 따라 크기 변경"
    );
    tab.change_zoom(1.5);
    tick(tab, vec![]);
    let zoomed = tab.row_layout(0, tab.view)?;
    let origin = zoomed.visible_pages(tab.view, tab.pan, ctx.pixels_per_point())[0]
        .rect
        .min;
    let frame = draw(
        tab,
        vec![Event::PointerMoved(
            origin + other.center().to_vec2() * zoomed.scale,
        )],
    );
    check_pixel_label(&frame, long_label)?;
    let short = origin + rect.center().to_vec2() * zoomed.scale;
    let previous = draw(tab, vec![Event::PointerMoved(short)]);
    check_pixel_label(&previous, "8 × 5 px")?;
    tab.change_zoom(4.);
    let enlarged = tab.row_layout(0, tab.view)?;
    let page = enlarged.visible_pages(tab.view, Vec2::ZERO, ctx.pixels_per_point())[0].rect;
    let corner = tab.view.right_bottom() - vec2(16., 6.);
    tab.pan = corner - (page.min + other.center().to_vec2() * enlarged.scale);
    let edge = draw(tab, vec![Event::PointerMoved(corner)]);
    check_pixel_label(&edge, long_label)?;
    tab.execute(Cmd::Fit)?;
    tick(tab, vec![]);
    let away = draw(tab, vec![Event::PointerMoved(blank)]);
    ensure!(
        label_position(&away, long_label).is_none(),
        "이미지 밖에서 크기 표시 닫기"
    );
    ensure!(
        matches!(gesture(tab,center,center),Some(Cmd::ReplaceImage(0,p)) if p.contains(rect.center())),
        "기존 사진 클릭으로 교체"
    );
    ensure!(
        gesture(tab, blank, blank).is_none()
            && gesture(tab, blank, end).is_none()
            && gesture(tab, center, end).is_none(),
        "이미지 편집의 빈 곳 클릭과 드래그"
    );
    tab.choose_mode(Mode::AddImage)?;
    tick(tab, vec![]);
    ensure!(
        gesture(tab, center, center).is_none(),
        "이미지 추가의 기존 사진 클릭"
    );
    ensure!(
        matches!(gesture(tab,blank,end),Some(Cmd::InsertImage(0,area)) if area.min.distance(pos2(330.,340.))<0.1 && area.max.distance(pos2(420.,430.))<0.1),
        "드래그 영역에만 이미지 추가"
    );
    for (mode, center, number, pixels) in [
        (Mode::View, center, 0, [8, 5]),
        (Mode::EditImage, screen(other.center()), 1, [1158, 793]),
    ] {
        tab.choose_mode(mode)?;
        tick(tab, vec![Event::PointerMoved(center)]);
        for pressed in [true, false] {
            tick(
                tab,
                vec![Event::PointerButton {
                    pos: center,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        let menu = draw(tab, vec![]);
        let item =
            label_position(&menu, "이미지 내보내기…").context("사진 우클릭 내보내기 메뉴")?;
        ensure!(
            matches!(gesture(tab,item,item),Some(Cmd::ExportPicture(0,idx,p)) if idx==number && p.pixels==pixels),
            "우클릭한 사진 내보내기"
        );
        tick(tab, vec![]);
    }
    ensure!(tab.error.is_empty(), "이미지 도구 오류: {}", tab.error);
    app.add(Session::open(doc.bytes()?, None, String::new())?, &ctx);
    app.start_split(0, 1, &ctx)?;
    app.tabs[0].book = false;
    app.tabs[1].book = true;
    let split_frame = |app: &mut App, events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080., 720.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            let (peer, left) = app.split_panes().unwrap();
            if let Some(index) = draw_split(
                ctx,
                &mut app.tabs,
                app.active,
                peer,
                left,
                &[],
                &mut app.full,
                &mut app.split_ratio,
                &mut app.split_sync_scroll,
            ) {
                app.select(index, ctx);
            }
        });
    };
    for index in [1, 0] {
        split_frame(&mut app, vec![]);
        let tab = &mut app.tabs[index];
        let layout = tab.row_layout(0, tab.view)?;
        let page = layout.visible_pages(tab.view, tab.pan, ctx.pixels_per_point())[0].rect;
        let point = page.min + rect.center().to_vec2() * layout.scale;
        split_frame(
            &mut app,
            vec![Event::PointerMoved(point), pointer_event(point, true)],
        );
        split_frame(&mut app, vec![pointer_event(point, false)]);
        ensure!(
            app.active == index
                && matches!(app.tabs[index].cmd.take(),
            Some(Cmd::ReplaceImage(0,p)) if p.contains(rect.center()))
                && app.tabs[1 - index].cmd.is_none(),
            "분할 화면에서 처음 클릭한 그림만 교체"
        );
    }
    Ok(())
}
fn label_position(output: &FullOutput, label: &str) -> Option<Pos2> {
    output.shapes.iter().find_map(|s| match &s.shape {
        Shape::Text(t) if t.galley.job.text == label => Some(t.pos + t.galley.size() * 0.5),
        _ => None,
    })
}

pub fn verify_controls(path: &Path) -> Result<()> {
    use eframe::App as _;
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(&cc, vec![]);
    app.open_path(path.to_path_buf(), "", &ctx)?;
    let mut frame = eframe::Frame::_new_kittest();
    let tick = |a: &mut App, events: Vec<Event>, mods: Modifiers, frame: &mut eframe::Frame| {
        let raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080., 720.))),
            modifiers: mods,
            events,
            ..Default::default()
        };
        ctx.run(raw, |ctx| a.update(ctx, frame))
    };
    tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    let start = Instant::now();
    while app.opening_document() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
        tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    }
    app.tabs[0].session()?;
    let center = app.tabs[0].view.center();
    ensure!(
        app.tabs[0].book
            && app.tabs[0].zoom == 1.
            && app.tabs[0].content.y <= app.tabs[0].view.height() + 1.,
        "기본 화면 맞춤"
    );
    for (zoom, reverse) in [(1., false), (2., true)] {
        let tab = &mut app.tabs[0];
        tab.ensure_layout(0)?;
        let glyphs = &tab.layouts[&0].glyphs;
        let start = glyphs
            .iter()
            .position(|g| g.ch == 'S')
            .context("선택 시작 글자")?;
        let first = glyphs[start].rect.center();
        let last = glyphs[start + 8].rect.center();
        tab.change_zoom(zoom);
        tab.dest(Destination {
            page: 0,
            point: Some(DestinationPoint::Display(first)),
        })?;
        tick(&mut app, vec![], Modifiers::NONE, &mut frame);
        let tab = &mut app.tabs[0];
        let pan = tab.pan;
        let row = tab.row_layout(0, tab.view)?;
        let page = row.visible_pages(tab.view, pan, ctx.pixels_per_point())[0].rect;
        let screen = |p: Pos2| page.min + p.to_vec2() * row.scale;
        let (from, to) = if reverse {
            (screen(last), screen(first))
        } else {
            (screen(first), screen(last))
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for events in [
            vec![Event::PointerMoved(from)],
            vec![button(from, true)],
            vec![Event::PointerMoved(to)],
            vec![button(to, false)],
        ] {
            tick(&mut app, events, Modifiers::NONE, &mut frame);
        }
        let output = tick(&mut app, vec![Event::Copy], Modifiers::CTRL, &mut frame);
        ensure!(
            output
                .shapes
                .iter()
                .filter(|s| matches!(&s.shape, Shape::Rect(r) if r.fill == SELECTION_COLOR))
                .count()
                == 1,
            "{zoom}배에서 한 줄 선택은 하나의 형광펜 띠"
        );
        ensure!(
            app.tabs[0].pan == pan && app.tabs[0].page == 0,
            "본문 드래그 중 화면 이동"
        );
        ensure!(
            output.platform_output.commands.iter().any(
                |cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == "SimplePDF")
            ),
            "{zoom}배 보기 모드 드래그로 선택한 본문 복사"
        );
    }
    app.tabs[0].execute(Cmd::Fit)?;
    app.tabs[0].go(0)?;
    tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    let wheel = |y, mods| {
        vec![
            Event::PointerMoved(center),
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0., y),
                modifiers: mods,
            },
        ]
    };
    tick(
        &mut app,
        wheel(2., Modifiers::CTRL),
        Modifiers::CTRL,
        &mut frame,
    );
    ensure!(app.tabs[0].zoom > 1.6, "휠 확대");
    tick(
        &mut app,
        wheel(-1., Modifiers::NONE),
        Modifiers::NONE,
        &mut frame,
    );
    ensure!(app.tabs[0].pan.y < 0., "확대 후 스크롤");
    let press = |app: &mut App, key, modifiers, frame: &mut eframe::Frame| {
        let events = [true, false]
            .into_iter()
            .map(|pressed| Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            })
            .collect();
        tick(app, events, modifiers, frame);
    };
    press(&mut app, Key::A, Modifiers::COMMAND, &mut frame);
    ensure!(
        app.tabs[0].selection.is_some(),
        "보기에서 Ctrl+A 문서 텍스트 선택"
    );
    let all = tick(&mut app, vec![Event::Copy], Modifiers::CTRL, &mut frame);
    ensure!(
        all.platform_output.commands.iter().any(|cmd| matches!(cmd,
        egui::OutputCommand::CopyText(text) if text.contains("SimplePDF"))),
        "선택한 PDF 본문 복사"
    );
    press(&mut app, Key::Escape, Modifiers::NONE, &mut frame);
    press(&mut app, Key::Num2, Modifiers::COMMAND, &mut frame);
    ensure!(app.tabs[0].spread, "두 페이지 전환");
    press(&mut app, Key::F, Modifiers::COMMAND, &mut frame);
    ensure!(app.tabs[0].find.open, "검색창");
    tick(
        &mut app,
        vec![Event::Text("p".into())],
        Modifiers::NONE,
        &mut frame,
    );
    app.tabs[0].find.deadline = Instant::now();
    let mut output = tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    ensure!(
        !app.tabs[0].find.options.match_case && app.tabs[0].find.found.len() == 2,
        "기본 검색은 p와 P를 모두 찾아야 함"
    );
    for (label, count) in [("대소문자 구분", 1), ("대소문자 구분", 2)] {
        let pos = label_position(&output, label).context("검색 옵션 위치")?;
        tick(
            &mut app,
            vec![Event::PointerMoved(pos)],
            Modifiers::NONE,
            &mut frame,
        );
        for pressed in [true, false] {
            let event = Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            tick(&mut app, vec![event], Modifiers::NONE, &mut frame);
        }
        app.tabs[0].find.deadline = Instant::now();
        output = tick(&mut app, vec![], Modifiers::NONE, &mut frame);
        ensure!(
            app.tabs[0].find.found.len() == count && app.tabs[0].find.active == 0,
            "{label} 변경 후 검색 결과: {} / {count}",
            app.tabs[0].find.found.len()
        );
    }
    for (modifiers, expected) in [
        (Modifiers::NONE, 1),
        (Modifiers::NONE, 0),
        (Modifiers::NONE, 1),
        (Modifiers::SHIFT, 0),
        (Modifiers::SHIFT, 1),
    ] {
        press(&mut app, Key::Enter, modifiers, &mut frame);
        ensure!(app.tabs[0].find.active == expected, "연속 Enter 검색 순서");
        ensure!(
            ctx.memory(|m| m.has_focus(Id::new(("search_entry", app.tabs[0].id)))),
            "Enter로 검색 결과 이동 후 입력 포커스 유지"
        );
    }
    app.tabs[0].find.open = false;
    app.tabs[0].execute(Cmd::Fit)?;
    app.tabs[0].spread = false;
    app.tabs[0].choose_mode(Mode::Edit)?;
    tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    let page = app.tabs[0].session()?.doc.page(0)?;
    let size = page.size;
    let run = page.layout()?.runs[0].clone();
    drop(page);
    let top_left = app.tabs[0].view.center() - size * app.tabs[0].scale * 0.5;
    let pt = top_left + run.rect.center().to_vec2() * app.tabs[0].scale;
    let click = |app: &mut App, pt: Pos2, frame: &mut eframe::Frame| {
        for down in [true, false] {
            tick(
                app,
                vec![
                    Event::PointerMoved(pt),
                    Event::PointerButton {
                        pos: pt,
                        button: PointerButton::Primary,
                        pressed: down,
                        modifiers: Modifiers::NONE,
                    },
                ],
                Modifiers::NONE,
                frame,
            );
        }
    };
    click(&mut app, pt, &mut frame);
    let editing_page = app.tabs[0].page;
    press(&mut app, Key::PageDown, Modifiers::NONE, &mut frame);
    press(&mut app, Key::End, Modifiers::NONE, &mut frame);
    ensure!(
        app.tabs[0].page == editing_page,
        "문구 수정 중 페이지 이동 방지"
    );
    ensure!(
        app.tabs[0]
            .edit
            .as_ref()
            .is_some_and(|e| e.text == run.text),
        "행 클릭과 인라인 커서"
    );
    tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    let family = Id::new(("font_family", app.tabs[0].id));
    let chooser = ctx
        .read_response(family)
        .context("글꼴 선택 버튼")?
        .rect
        .center();
    click(&mut app, chooser, &mut frame);
    tick(
        &mut app,
        vec![Event::Text("MALgun".into())],
        Modifiers::NONE,
        &mut frame,
    );
    let matches = fonts::matches(&app.tabs[0].font_query);
    ensure!(
        app.tabs[0].font_picker && app.tabs[0].font_query == "MALgun" && matches.len() > 1,
        "영문 글꼴 검색"
    );
    ensure!(
        fonts::matches("맑은 고딕")
            .iter()
            .any(|f| f.path == matches[0].path),
        "한글 글꼴 이름 검색"
    );
    press(&mut app, Key::ArrowDown, Modifiers::NONE, &mut frame);
    press(&mut app, Key::Enter, Modifiers::NONE, &mut frame);
    ensure!(
        !app.tabs[0].font_picker
            && app.tabs[0]
                .edit
                .as_ref()
                .is_some_and(
                    |e| e.style.font.as_ref() == Some(&matches[1].path) && e.text == run.text
                ),
        "검색한 글꼴 선택과 본문 포커스"
    );
    click(&mut app, chooser, &mut frame);
    press(&mut app, Key::Enter, Modifiers::NONE, &mut frame);
    ensure!(
        app.tabs[0]
            .edit
            .as_ref()
            .is_some_and(|e| e.style.font.is_none()),
        "원본 글꼴 복원"
    );
    let typing = tick(
        &mut app,
        vec![Event::Text("A".into())],
        Modifiers::NONE,
        &mut frame,
    );
    let edited = app.tabs[0].edit.as_ref().unwrap().text.clone();
    let preview_id = app.tabs[0]
        .edit_preview
        .as_ref()
        .and_then(|p| p.tile.as_ref())
        .context("PDF 글꼴 미리보기")?
        .1
        .id();
    ensure!(
        edited.contains('A')
            && app.tabs[0].has_pending_edit()
            && typing
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Mesh(m) if m.texture_id == preview_id)),
        "첫 입력 프레임에 편집 글자 표시"
    );
    let base_texture = app.tabs[0].surfaces[&0].id();
    let typed = ["한", "글", "1", "2"];
    for text in typed {
        tick(
            &mut app,
            vec![Event::Text(text.into())],
            Modifiers::NONE,
            &mut frame,
        );
        ensure!(
            app.tabs[0].surfaces[&0].id() == base_texture,
            "연속 입력 중 PDF 미리보기와 페이지 텍스처 재생성"
        );
    }
    let edited = app.tabs[0].edit.as_ref().unwrap().text.clone();
    ensure!(edited.contains("한글12"));
    for _ in 0..25 {
        tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    }
    ensure!(
        app.tabs[0].has_pending_edit() && app.tabs[0].surfaces[&0].id() == base_texture,
        "입력이 멈춘 뒤에도 원본 페이지와 편집 상태 유지"
    );
    tick(
        &mut app,
        vec![Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        Modifiers::NONE,
        &mut frame,
    );
    ensure!(
        app.tabs[0].edit.is_none()
            && app.tabs[0].session()?.doc.page(0)?.layout()?.runs[0].text == edited,
        "직접 편집 적용"
    );
    let second = Edit {
        page: 0,
        runs: vec![],
        rect: Rect::from_min_size(pos2(50., 180.), vec2(240., 40.)),
        text: "두 번째 문구".into(),
        style: Style {
            size: 16.,
            rgb: [0; 3],
            font: None,
        },
    };
    app.tabs[0].apply(|d| d.page(0)?.edit(&second))?;
    tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    let other = app.tabs[0]
        .session()?
        .doc
        .page(0)?
        .layout()?
        .runs
        .into_iter()
        .find(|r| r.text == second.text)
        .context("다른 행")?;
    let other_pt = top_left + other.rect.center().to_vec2() * app.tabs[0].scale;
    click(&mut app, other_pt, &mut frame);
    let active_text = |app: &App| app.tabs[0].edit.as_ref().map(|e| e.text.clone());
    ensure!(
        active_text(&app).as_deref() == Some(second.text.as_str()),
        "두 번째 행 선택"
    );
    press(&mut app, Key::Z, Modifiers::COMMAND, &mut frame);
    ensure!(
        active_text(&app).as_deref() == Some(second.text.as_str()),
        "편집을 시작한 행에 이전 행의 실행 취소 기록이 들어왔습니다."
    );
    tick(
        &mut app,
        vec![Event::Text("B".into())],
        Modifiers::NONE,
        &mut frame,
    );
    let changed = active_text(&app).context("두 번째 문구 입력")?;
    ensure!(changed.contains('B'));
    for _ in 0..3 {
        press(&mut app, Key::Z, Modifiers::COMMAND, &mut frame);
        ensure!(
            active_text(&app).as_deref() == Some(second.text.as_str()),
            "연속 실행 취소 시 현재 행 유지"
        );
    }
    press(&mut app, Key::Y, Modifiers::COMMAND, &mut frame);
    ensure!(
        active_text(&app).as_deref() == Some(changed.as_str()),
        "현재 행 다시 실행"
    );
    press(&mut app, Key::Enter, Modifiers::NONE, &mut frame);
    tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    press(&mut app, Key::Z, Modifiers::COMMAND, &mut frame);
    let lines = app.tabs[0].session()?.doc.page(0)?.layout()?.runs;
    ensure!(
        lines.iter().any(|r| r.text == edited) && lines.iter().any(|r| r.text == second.text),
        "확정 후 문서 실행 취소 범위"
    );
    let bookmarks = &mut app.tabs[0].doc.as_mut().unwrap().bookmarks;
    for i in 0..80 {
        bookmarks.push(Bookmark {
            title: "Safety System Parameters 긴 책갈피 제목 ".repeat(6),
            depth: i % 12,
            dest: None,
        });
    }
    app.tabs[0].book = false;
    tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    ensure!(app.tabs[0].view.left().abs() < 1., "책갈피 닫기");
    app.tabs[0].book = true;
    for width in [176., 105., 340., 550.] {
        let state = egui::containers::panel::PanelState {
            rect: Rect::from_min_size(Pos2::ZERO, vec2(width, 640.)),
        };
        ctx.data_mut(|d| d.insert_persisted(Id::new("bookmarks"), state));
        for _ in 0..2 {
            tick(&mut app, vec![], Modifiers::NONE, &mut frame);
            ensure!(
                (app.tabs[0].view.left() - width).abs() <= 1.,
                "책갈피 너비 {width}에서 문서 영역 시작점 {}",
                app.tabs[0].view.left()
            );
        }
    }
    ensure!(
        app.tabs[0].error.is_empty(),
        "화면 오류: {}",
        app.tabs[0].error
    );
    // Start with two viewing tabs, choose the shared tool once, then edit right and left.
    app.tabs[0].book = false;
    app.tabs[0].choose_mode(Mode::View)?;
    app.add(
        Session::open(std::fs::read(path)?, None, String::new())?,
        &ctx,
    );
    app.tabs[1].book = true;
    app.start_split(0, 1, &ctx)?;
    tick(&mut app, vec![], Modifiers::NONE, &mut frame);
    press(&mut app, Key::E, Modifiers::NONE, &mut frame);
    for (index, initial, suffix) in [(1, "ㅇ", "우"), (0, "ㅈ", "좌")] {
        let tab = &mut app.tabs[index];
        let page = tab.session()?.doc.page(0)?;
        let run = page.layout()?.runs[0].clone();
        let origin = tab.view.center() - page.size * tab.scale * 0.5;
        let point = origin + run.rect.center().to_vec2() * tab.scale;
        drop(page);
        let untouched = app.tabs[1 - index].session()?.bytes().to_vec();
        click(&mut app, point, &mut frame);
        for event in [
            ImeEvent::Enabled,
            ImeEvent::Preedit(initial.into()),
            ImeEvent::Commit(suffix.into()),
            ImeEvent::Disabled,
        ] {
            tick(
                &mut app,
                vec![Event::Ime(event)],
                Modifiers::NONE,
                &mut frame,
            );
        }
        ensure!(
            app.active == index
                && app.tabs[index]
                    .edit
                    .as_ref()
                    .is_some_and(|e| e.text.contains(suffix)),
            "분할 화면에서 클릭한 문구에 즉시 입력"
        );
        press(&mut app, Key::Enter, Modifiers::NONE, &mut frame);
        ensure!(
            app.tabs[index].session()?.doc.page(0)?.layout()?.runs[0]
                .text
                .contains(suffix)
                && app.tabs[1 - index].session()?.bytes() == untouched,
            "선택한 PDF에만 편집 적용"
        );
    }
    Ok(())
}

pub(crate) fn wheel_samples() -> impl Iterator<Item = f32> {
    [(32, -1.), (16, 1.), (12, -3.), (12, 3.)]
        .into_iter()
        .flat_map(|(n, d)| std::iter::repeat_n(d, n))
}

impl App {
    pub(crate) fn probe_texture(&self) -> Option<[usize; 2]> {
        let tab = &self.tabs[self.active];
        tab.surfaces
            .get(&tab.page)
            .or_else(|| tab.previews.get(&tab.page))
            .map(|t| t.size())
    }
    pub(crate) fn probe_page(&self) -> (usize, usize, bool) {
        let tab = &self.tabs[self.active];
        (
            tab.page,
            tab.count(),
            tab.surfaces.contains_key(&tab.page) || tab.previews.contains_key(&tab.page),
        )
    }
}

pub fn verify_document_wheel(
    path: &Path,
    report: &Path,
    reading: bool,
    second: Option<&Path>,
) -> Result<()> {
    use eframe::App as _;
    let ctx = egui::Context::default();
    let mut app = App::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        vec![path.into()],
    );
    let mut frame = eframe::Frame::_new_kittest();
    let start = Instant::now();
    let mut tick = |app: &mut App, delta: f32| {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1920., 1140.))),
            time: Some(start.elapsed().as_secs_f64()),
            ..Default::default()
        };
        if reading {
            input.max_texture_side = Some(8192);
        }
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(1.5);
        input.events.push(Event::PointerMoved(pos2(900., 500.)));
        if delta != 0. {
            input.events.push(Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0., delta),
                modifiers: Modifiers::NONE,
            });
        }
        ctx.run(input, |ctx| app.update(ctx, &mut frame))
    };
    while app.opening_document() {
        tick(&mut app, 0.);
        ensure!(start.elapsed() < Duration::from_secs(20), "opening timeout");
        std::thread::sleep(Duration::from_millis(8));
    }
    ensure!(
        app.tabs[0].doc.is_some() && app.tabs[0].error.is_empty(),
        "문서 열기 실패"
    );
    if reading {
        return verify_reading(&mut app, &ctx, report, second, tick);
    }
    let open_time = start.elapsed();
    let settle = Instant::now();
    while settle.elapsed() < Duration::from_millis(500) {
        tick(&mut app, 0.);
        std::thread::sleep(Duration::from_millis(8));
    }
    let mut missing = 0;
    let mut samples = 0;
    let mut longest = Duration::ZERO;
    let mut frames = Vec::new();
    let mut full = 0;
    let mut native = 0;
    let mut min_side = usize::MAX;
    let mut missed = Vec::new();
    for delta in wheel_samples() {
        let before = app.tabs[0].page;
        let frame_start = Instant::now();
        let painted = tick(&mut app, delta);
        let elapsed = frame_start.elapsed();
        longest = longest.max(elapsed);
        frames.push(elapsed);
        let tab = &app.tabs[0];
        let expected = before
            .saturating_add_signed(-delta as isize)
            .min(tab.count() - 1);
        ensure!(
            tab.page == expected && tab.error.is_empty(),
            "wheel target mismatch"
        );
        let texture = tab
            .surfaces
            .get(&expected)
            .or_else(|| tab.previews.get(&expected));
        let drawn = painted.shapes.iter().find_map(|s| match &s.shape {
            Shape::Mesh(m) if texture.is_some_and(|t| t.id() == m.texture_id) => {
                Some(m.calc_bounds().size() * ctx.pixels_per_point())
            }
            _ => None,
        });
        if let (Some(tex), Some(display)) = (texture, drawn) {
            let [w, h] = tex.size();
            min_side = min_side.min(w.max(h));
            native += usize::from(
                w + 1 >= display.x.round() as usize && h + 1 >= display.y.round() as usize,
            );
            full += usize::from(tab.surfaces.contains_key(&expected));
        } else {
            missed.push(expected + 1);
            missing += 1;
        }
        samples += 1;
        std::thread::sleep(Duration::from_millis(16));
    }
    let stop = Instant::now();
    let restored = loop {
        tick(&mut app, 0.);
        let tab = &app.tabs[0];
        if tab.surfaces.contains_key(&tab.page) {
            break stop.elapsed();
        }
        ensure!(
            stop.elapsed() < Duration::from_secs(10),
            "final page resolution timeout"
        );
        std::thread::sleep(Duration::from_millis(8));
    };
    let pages = app.tabs[0].count();
    frames.sort_unstable();
    let p95 = frames[(samples * 95_usize).div_ceil(100) - 1];
    let close = Instant::now();
    app.close_tab(0, &ctx)?;
    let tab_close = close.elapsed();
    std::fs::write(report, format!("pages={pages} switches={samples} missing_first_frames={missing} max_ui={longest:?} final_full={restored:?}\nbase_first_frames={full} native_first_frames={native} min_long_side_px={min_side} p95_ui={p95:?} open_to_base={open_time:?} close_tab={tab_close:?} missing_pages={missed:?}\n"))?;
    Ok(())
}

pub fn verify_page_scroll() -> Result<()> {
    use eframe::App as _;
    let source = Document::blank()?;
    let doc = Document::blank()?;
    doc.import(&source, &[0; 8])?;
    doc.rotate(1)?;
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(&cc, vec![]);
    app.tabs[0].install_doc(Session::open(doc.bytes()?, None, String::new())?);
    ensure!(app.tabs[0].page_sizes.is_empty(), "opening must defer page size lookup");
    ensure!(ScreenRaster::tile(0, [100, 100], [0, 0], [100, 100]).is_tile());
    let mut frame = eframe::Frame::_new_kittest();
    let mut now = 0.0;
    let dpi = std::cell::Cell::new(1.0);
    let window_size = std::cell::Cell::new(vec2(1080., 720.));
    let fullscreen_key = std::cell::Cell::new(false);
    let mut tick = |app: &mut App, unit: MouseWheelUnit, deltas: &[f32], dt: f32| {
        now += f64::from(dt);
        let mut events = vec![Event::PointerMoved(pos2(650., 335.))];
        if fullscreen_key.replace(false) {
            events.push(Event::Key {
                key: Key::F11,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        events.extend(deltas.iter().copied().map(|y| Event::MouseWheel {
            unit,
            delta: vec2(0., y),
            modifiers: Modifiers::NONE,
        }));
        let mut raw = RawInput {
            time: Some(now),
            predicted_dt: dt,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window_size.get())),
            events,
            ..Default::default()
        };
        raw.viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(dpi.get());
        ctx.run(raw, |ctx| app.update(ctx, &mut frame))
    };
    let line = MouseWheelUnit::Line;
    tick(&mut app, line, &[], 0.016);
    let original = app.tabs[0].surfaces[&0].id();
    let painted = tick(&mut app, line, &[-1.], 0.004);
    // Inspect the actual draw list on the input frame, before any follow-up repaint.
    let check_painted = |app: &App, output: &FullOutput, expected: &[usize]| -> Result<()> {
        let mut pages = Vec::new();
        for shape in &output.shapes {
            if let Shape::Mesh(mesh) = &shape.shape {
                if let Some((&page, texture)) = app.tabs[0]
                    .surfaces
                    .iter()
                    .chain(app.tabs[0].previews.iter())
                    .find(|(_, s)| s.id() == mesh.texture_id)
                {
                    let rect = mesh.calc_bounds();
                    ensure!(
                        (rect.center().y - app.tabs[0].view.center().y).abs() < 1.,
                        "페이지 세로 중심"
                    );
                    ensure!(shape.clip_rect.contains_rect(rect), "맞춤 페이지 전체 표시");
                    let ppp = ctx.pixels_per_point();
                    let origin = rect.min.to_vec2() * ppp;
                    let [w, h] = texture.size();
                    ensure!(
                        (origin - origin.round()).length() < 0.001
                            && if app.tabs[0].previews.get(&page).is_some_and(|p| p.id() == texture.id()) {
                                w + 2 >= (rect.width() * ppp / app.tabs[0].zoom).round() as usize
                                    && h + 2 >= (rect.height() * ppp / app.tabs[0].zoom).round() as usize
                            } else {
                                let expected = base_raster_dimensions(rect.size() * ppp / app.tabs[0].zoom, ctx.input(|i| i.max_texture_side));
                                w.abs_diff(expected[0]) <= 2 && h.abs_diff(expected[1]) <= 2
                            },
                        "실제 픽셀과 페이지 텍스처 일치"
                    );
                    pages.push(page);
                }
            }
        }
        ensure!(
            pages == expected,
            "첫 프레임 표시 페이지 {pages:?}, 예상 {expected:?}"
        );
        Ok(())
    };
    ensure!(app.tabs[0].page == 1, "첫 휠 입력 즉시 이동");
    check_painted(&app, &painted, &[1])?;
    tick(&mut app, line, &[-1., -1.], 0.004);
    ensure!(app.tabs[0].page == 3, "빠르게 이어진 휠 입력 모두 반영");
    tick(&mut app, line, &[-3.], 0.004);
    ensure!(app.tabs[0].page == 6, "여러 칸이 합쳐진 휠 입력");
    let painted = tick(&mut app, line, &[2.], 0.004);
    ensure!(app.tabs[0].page == 4, "빠른 방향 반전");
    check_painted(&app, &painted, &[4])?;
    tick(&mut app, line, &[-30., 1.], 0.004);
    ensure!(app.tabs[0].page == 7, "끝에서 바로 반대 방향으로 이동");
    let at_rest = tick(&mut app, line, &[], 0.016);
    check_painted(&app, &at_rest, &[7])?;
    app.tabs[0].go(0)?;
    tick(&mut app, line, &[], 0.016);
    let revisit = app.tabs[0].surfaces[&0].id();
    tick(&mut app, line, &[-1., 1.], 0.004);
    ensure!(
        app.tabs[0].page == 0 && app.tabs[0].surfaces[&0].id() == revisit && revisit == original,
        "되돌림 시 화면 재사용"
    );

    app.tabs[0].change_zoom(0.75);
    tick(&mut app, line, &[-1.], 0.004);
    ensure!(app.tabs[0].page == 1, "전체 내용이 보이는 숫자 배율");
    app.tabs[0].execute(Cmd::Fit)?;
    app.tabs[0].go(0)?;
    tick(&mut app, line, &[-0.25, -0.25, -0.25, -0.25], 0.004);
    ensure!(
        app.tabs[0].page == 1 && app.tabs[0].wheel_fraction == 0.,
        "고해상도 휠 누적"
    );
    app.tabs[0].execute(Cmd::Spread)?;
    app.tabs[0].go(0)?;
    let mut painted = tick(&mut app, line, &[-2., -1.], 0.004);
    ensure!(app.tabs[0].page == 6, "두 페이지 연속 전환");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.tabs[0].surfaces.contains_key(&7) && Instant::now() < deadline {
        painted = tick(&mut app, line, &[], 0.016);
    }
    check_painted(&app, &painted, &[6, 7])?;
    let painted = tick(&mut app, line, &[-5.], 0.004);
    check_painted(&app, &painted, &[8])?;
    ensure!(app.tabs[0].page == 8, "홀수 마지막 페이지");
    tick(&mut app, line, &[1.], 0.004);
    ensure!(app.tabs[0].page == 6, "두 페이지 역방향");
    app.tabs[0].execute(Cmd::Spread)?;
    app.tabs[0].go(0)?;
    let quarter = app.tabs[0].view.height() / 4.;
    let painted = tick(&mut app, MouseWheelUnit::Point, &[-quarter], 0.004);
    check_painted(&app, &painted, &[0])?;
    ensure!(
        (app.tabs[0].wheel_fraction - 0.25).abs() < 0.001,
        "터치패드 픽셀 이동량"
    );
    app.tabs[0].go(1)?;
    app.tabs[0].execute(Cmd::Width)?;
    tick(&mut app, line, &[-1.], 0.004);
    ensure!(app.tabs[0].page == 2, "가로 페이지 너비 맞춤에서 이동");
    tick(&mut app, line, &[-1.], 0.004);
    let viewport = app.tabs[0].view;
    ensure!(
        app.tabs[0].page == 2
            && app.tabs[0].pan.y
                < app.tabs[0]
                    .row_layout(2, viewport)?
                    .limit(app.tabs[0].view)
                    .y,
        "세로 페이지 진입 후 내부 스크롤"
    );
    app.tabs[0].execute(Cmd::Fit)?;
    app.tabs[0].go(0)?;
    for density in [1., 1.25, 1.5, 2.] {
        dpi.set(density);
        // Include a 1% resize to catch reusing an almost-matching bitmap after zoom settles.
        for zoom in [1., 0.75, 0.76] {
            app.tabs[0].change_zoom(zoom);
            app.tabs[0].quality = Instant::now();
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut painted = tick(&mut app, line, &[], 0.016);
            while check_painted(&app, &painted, &[0]).is_err() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
                painted = tick(&mut app, line, &[], 0.016);
            }
            ensure!(
                (ctx.pixels_per_point() - density).abs() < 0.001,
                "화면 배율 적용"
            );
            check_painted(&app, &painted, &[0])?;
        }
    }
    dpi.set(1.);
    app.tabs[0].change_zoom(1.);
    app.tabs[0].quality = Instant::now();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let painted = tick(&mut app, line, &[], 0.016);
        if check_painted(&app, &painted, &[0]).is_ok() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let window_texture = app.tabs[0].surfaces[&0].id();
    fullscreen_key.set(true);
    window_size.set(vec2(1440., 960.));
    tick(&mut app, line, &[], 0.016);
    ensure!(
        app.full && app.tabs[0].surfaces[&0].id() == window_texture,
        "전체 화면으로 전환하는 동안 페이지 유지"
    );
    app.tabs[0].quality = Instant::now();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut painted = tick(&mut app, line, &[], 0.016);
    while (app.tabs[0].surfaces[&0].id() == window_texture
        || check_painted(&app, &painted, &[0]).is_err())
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(5));
        painted = tick(&mut app, line, &[], 0.016);
    }
    check_painted(&app, &painted, &[0])?;
    ensure!(
        app.tabs[0].surfaces[&0].id() != window_texture,
        "전체 화면 해상도 갱신"
    );
    // Verify background worker restores offscreen pages automatically without switching pages.
    let fs_view = app.tabs[0].view;
    let ppp = ctx.pixels_per_point();
    let max_side = ctx.input(|i| i.max_texture_side);
    let expected_p1 = base_raster_dimensions(
        app.tabs[0]
            .row_layout(1, fs_view)?
            .visible_pages(fs_view, Vec2::ZERO, ppp)[0]
            .rect
            .size()
            * ppp,
        max_side,
    );
    let expected_p2 = base_raster_dimensions(
        app.tabs[0]
            .row_layout(2, fs_view)?
            .visible_pages(fs_view, Vec2::ZERO, ppp)[0]
            .rect
            .size()
            * ppp,
        max_side,
    );
    let bg_deadline = Instant::now() + Duration::from_secs(4);
    while (!app.tabs[0]
        .surfaces
        .get(&1)
        .is_some_and(|t| t.size() == expected_p1)
        || !app.tabs[0]
            .surfaces
            .get(&2)
            .is_some_and(|t| t.size() == expected_p2))
        && Instant::now() < bg_deadline
    {
        std::thread::sleep(Duration::from_millis(10));
        let _ = tick(&mut app, line, &[], 0.016);
    }
    ensure!(
        app.tabs[0]
            .surfaces
            .get(&1)
            .is_some_and(|t| t.size() == expected_p1)
            && app.tabs[0]
                .surfaces
                .get(&2)
                .is_some_and(|t| t.size() == expected_p2),
        "페이지 전환 없이 백그라운드 전체 페이지 해상도 자동 복원"
    );
    fullscreen_key.set(true);
    window_size.set(vec2(1080., 720.));
    tick(&mut app, line, &[], 0.016);
    ensure!(
        !app.full && app.tabs[0].surfaces[&0].id() == window_texture,
        "창 모드 복귀 시 기존 해상도 재사용"
    );
    // Common wheel steps must use the same high-resolution page, even after settling.
    let mut longest_zoom_frame = Duration::ZERO;
    for zoom in [0.65, 1.25, 0.8, 1.5, 1.0].into_iter().cycle().take(50) {
        let start = Instant::now();
        app.tabs[0].change_zoom(zoom);
        app.tabs[0].quality = Instant::now();
        tick(&mut app, line, &[], 0.016);
        longest_zoom_frame = longest_zoom_frame.max(start.elapsed());
        ensure!(app.tabs[0].surfaces[&0].id() == window_texture && app.tabs[0].detail_tiles.is_empty(),
            "common zoom levels should share one texture");
    }
    eprintln!("50 zoom frames, longest UI update: {longest_zoom_frame:?}");
    // Verify 2-tier zoom: zooming in keeps base texture untouched and creates a
    // viewport-clipped detail tile; zooming back down reuses the detail tile, and
    // returning to 100% reuses the original base texture with zero regeneration.
    app.tabs[0].change_zoom(3.0);
    app.tabs[0].quality = Instant::now();
    let zoom_deadline = Instant::now() + Duration::from_secs(3);
    while !app.tabs[0].detail_tiles.contains_key(&0) && Instant::now() < zoom_deadline {
        std::thread::sleep(Duration::from_millis(5));
        let _ = tick(&mut app, line, &[], 0.016);
    }
    ensure!(
        app.tabs[0].surfaces[&0].id() == window_texture,
        "확대 시 기본 베이스 텍스처 유지"
    );
    let detail_tile = app.tabs[0]
        .detail_tiles
        .get(&0)
        .context("확대 시 뷰포트 클립 디테일 타일 생성")?;
    let detail_id = detail_tile.texture.id();
    let detail_pixels = detail_tile.texture.size();
    let detail_full = detail_tile.full;
    ensure!(
        detail_pixels[0] < detail_full[0] || detail_pixels[1] < detail_full[1],
        "디테일 타일은 전체 페이지 대신 뷰포트 영역만 렌더링 ({detail_pixels:?} vs {detail_full:?})"
    );
    app.tabs[0].change_zoom(2.6);
    app.tabs[0].quality = Instant::now();
    tick(&mut app, line, &[], 0.016);
    ensure!(
        app.tabs[0]
            .detail_tiles
            .get(&0)
            .is_some_and(|t| t.texture.id() == detail_id),
        "축소 시 기존 고해상도 디테일 타일 재사용"
    );
    app.tabs[0].change_zoom(1.0);
    app.tabs[0].quality = Instant::now();
    tick(&mut app, line, &[], 0.016);
    ensure!(
        app.tabs[0].surfaces[&0].id() == window_texture && !app.tabs[0].detail_tiles.contains_key(&0),
        "100% 복귀 시 원본 베이스 텍스처 즉시 재사용"
    );
    ensure!(
        app.tabs[0].error.is_empty(),
        "휠 검증 중 화면 오류: {}",
        app.tabs[0].error
    );
    Ok(())
}
