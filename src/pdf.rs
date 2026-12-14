use crate::ffi::*;
use anyhow::{anyhow, bail, ensure, Context, Result};
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use image::{DynamicImage, RgbaImage};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::CString,
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::{Arc, Condvar, Mutex, Once},
    thread::ThreadId,
    time::{Duration, Instant},
};

static INIT: Once = Once::new();
fn initialize() {
    let _guard = pdfium_lock();
    INIT.call_once(|| unsafe { FPDF_InitLibrary() });
}

struct PdfiumLockState {
    owner: Option<ThreadId>,
    depth: usize,
    next_ticket: u64,
    serving: u64,
}

struct PdfiumLock {
    state: Mutex<PdfiumLockState>,
    cv: Condvar,
}

impl PdfiumLock {
    const fn new() -> Self {
        Self {
            state: Mutex::new(PdfiumLockState {
                owner: None,
                depth: 0,
                next_ticket: 0,
                serving: 0,
            }),
            cv: Condvar::new(),
        }
    }

    fn lock(&self) -> PdfiumGuard<'_> {
        let me = std::thread::current().id();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // Re-entrant for PDFium wrappers, fair between the UI and page decoders.
        // A decoder must not re-acquire the lock for the whole lookahead queue
        // while a click or document close is already waiting.
        if st.owner != Some(me) {
            let ticket = st.next_ticket;
            st.next_ticket = st.next_ticket.wrapping_add(1);
            while st.serving != ticket {
                st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            st.owner = Some(me);
        }
        st.depth += 1;
        PdfiumGuard { lock: self }
    }

    fn is_busy_other(&self) -> bool {
        let me = std::thread::current().id();
        match self.state.try_lock() {
            Ok(st) => st.owner.is_some() && st.owner != Some(me),
            Err(_) => true,
        }
    }
}

struct PdfiumGuard<'a> {
    lock: &'a PdfiumLock,
}

impl Drop for PdfiumGuard<'_> {
    fn drop(&mut self) {
        let mut st = self.lock.state.lock().unwrap_or_else(|e| e.into_inner());
        st.depth = st.depth.saturating_sub(1);
        if st.depth == 0 {
            st.owner = None;
            st.serving = st.serving.wrapping_add(1);
            if st.serving != st.next_ticket {
                self.lock.cv.notify_all();
            }
        }
    }
}

static PDFIUM_LOCK: PdfiumLock = PdfiumLock::new();

fn pdfium_lock() -> PdfiumGuard<'static> {
    PDFIUM_LOCK.lock()
}

pub(crate) fn pdfium_busy() -> bool {
    PDFIUM_LOCK.is_busy_other()
}
fn checked(handle: H, name: &str) -> Result<H> {
    ensure!(!handle.is_null(), "{name} 실패 (PDFium {})", unsafe {
        FPDF_GetLastError()
    });
    Ok(handle)
}
fn ok(result: i32, msg: &str) -> Result<()> {
    ensure!(result != 0, "{msg}");
    Ok(())
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
fn utf16_value(mut read: impl FnMut(*mut u16, u32) -> u32) -> String {
    let bytes = read(null_mut(), 0);
    if bytes < 2 || bytes > 16_777_216 {
        return String::new();
    }
    let mut buf = vec![0; (bytes as usize + 1) / 2];
    let n = read(buf.as_mut_ptr(), bytes) as usize / 2;
    let end = n.saturating_sub(1).min(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

const MAX_INFLIGHT_SCREEN_RENDERS: usize = 6;
const MAX_CACHED_SCREEN_PAGES: usize = 12;

pub struct Document {
    handle: H,
    _source: Arc<Vec<u8>>,
    edit_fonts: RefCell<HashMap<PathBuf, Font>>,
    screen_renders: RefCell<Vec<ScreenRender>>,
    cached_screen_pages: RefCell<Vec<(usize, H)>>,
}
impl Drop for Document {
    fn drop(&mut self) {
        let _guard = pdfium_lock();
        self.screen_renders.get_mut().clear();
        for (_, page) in self.cached_screen_pages.get_mut().drain(..) {
            unsafe { FPDF_ClosePage(page) };
        }
        self.edit_fonts.get_mut().clear();
        unsafe { FPDF_CloseDocument(self.handle) }
    }
}
pub struct Page<'a> {
    h: H,
    doc: &'a Document,
    pub size: Vec2,
}
impl Drop for Page<'_> {
    fn drop(&mut self) {
        let _guard = pdfium_lock();
        unsafe { FPDF_ClosePage(self.h) }
    }
}
struct Text(H);
impl Drop for Text {
    fn drop(&mut self) {
        let _guard = pdfium_lock();
        unsafe { FPDFText_ClosePage(self.0) }
    }
}
struct Bitmap(H);
impl Drop for Bitmap {
    fn drop(&mut self) {
        let _guard = pdfium_lock();
        unsafe { FPDFBitmap_Destroy(self.0) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum RasterKind {
    Base,
    Detail,
    Preview { max_side: usize },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct ScreenRaster {
    pub page: usize,
    pub pixels: [usize; 2],
    pub full: [usize; 2],
    pub offset: [usize; 2],
    kind: RasterKind,
}

impl ScreenRaster {
    pub(crate) fn full_page(page: usize, pixels: [usize; 2]) -> Self {
        Self {
            page,
            pixels,
            full: pixels,
            offset: [0, 0],
            kind: RasterKind::Base,
        }
    }

    pub(crate) fn tile(
        page: usize,
        full: [usize; 2],
        offset: [usize; 2],
        pixels: [usize; 2],
    ) -> Self {
        Self {
            page,
            pixels,
            full,
            offset,
            kind: RasterKind::Detail,
        }
    }

    pub(crate) fn preview(page: usize, bounds: [usize; 2], max_side: usize) -> Self {
        Self {
            kind: RasterKind::Preview { max_side },
            ..Self::full_page(page, bounds)
        }
    }

    pub(crate) fn is_preview(&self) -> bool {
        matches!(self.kind, RasterKind::Preview { .. })
    }

    pub(crate) fn preview_pixels(&self, size: Vec2) -> [usize; 2] {
        let RasterKind::Preview { max_side } = self.kind else {
            return self.pixels;
        };
        let fit = (self.pixels[0] as f32 / size.x).min(self.pixels[1] as f32 / size.y);
        let display = (size * fit).round().max(Vec2::splat(1.));
        // At ordinary window sizes the very first image already covers 150% zoom.
        // On large displays keep the physical resolution with less extra zoom margin.
        let reserve = (1280. / display.max_elem()).clamp(1., 1.5);
        raster_dimensions(display * reserve, max_side.min(2560))
    }

    pub(crate) fn is_tile(&self) -> bool {
        self.kind == RasterKind::Detail
    }
}

struct ScreenRender {
    request: ScreenRaster,
    page: H,
    bitmap: Bitmap,
    pixels: RgbaImage,
    started: bool,
    cpu_time: Duration,
}

impl Drop for ScreenRender {
    fn drop(&mut self) {
        if !self.page.is_null() {
            let _guard = pdfium_lock();
            unsafe {
                FPDF_RenderPage_Close(self.page);
                FPDF_ClosePage(self.page);
            }
        }
    }
}
struct Font(H);
impl Drop for Font {
    fn drop(&mut self) {
        let _guard = pdfium_lock();
        unsafe { FPDFFont_Close(self.0) }
    }
}
struct NewObject(H);
impl Drop for NewObject {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _guard = pdfium_lock();
            unsafe { FPDFPageObj_Destroy(self.0) }
        }
    }
}

// Keep the graphics and fonts of the visible page parsed during typing. Only the
// selected text objects are reset from the private template before each change.
pub struct PreviewPage {
    // Drop the open page before its backing document.
    prepared: Option<PreparedParagraph>,
    document: Document,
}
impl PreviewPage {
    pub fn new(document: Document, edit: &Edit) -> Self {
        // Complex clipping and text render modes retain the original page streams.
        let prepared = if edit.runs.iter().all(|run| run.safe_overlay) {
            PreparedParagraph::new(&document, edit).ok()
        } else {
            None
        };
        Self { prepared, document }
    }
    pub fn render(
        &mut self,
        edit: &Edit,
        pixels: [usize; 2],
    ) -> Result<Option<([usize; 2], RgbaImage)>> {
        if let Some(prepared) = &self.prepared {
            if let Ok(tile) = prepared.render(&self.document, edit, pixels) {
                return Ok(tile);
            }
            self.prepared = None;
        }
        let sheet = self.document.page(edit.page)?;
        let bounds = sheet.apply_text(edit, false)?;
        sheet.render_edit_region(pixels, bounds)
    }
}
struct PreparedParagraph {
    h: H,
    size: Vec2,
    fixed: HashSet<H>,
    slots: Vec<i32>,
    template: usize,
}
impl Drop for PreparedParagraph {
    fn drop(&mut self) {
        let _guard = pdfium_lock();
        unsafe { FPDF_ClosePage(self.h) }
    }
}
impl PreparedParagraph {
    fn new(document: &Document, edit: &Edit) -> Result<Self> {
        let _guard = pdfium_lock();
        let sheet = document.page(edit.page)?;
        let template = document.count();
        let source = document.new_page(sheet.size.x, sheet.size.y)?;
        let mut slots: Vec<_> = edit.runs.iter().map(|r| r.index).collect();
        slots.sort_unstable();
        let objects: Vec<_> = slots
            .iter()
            .map(|i| checked(unsafe { FPDFPage_GetObject(sheet.h, *i) }, "원본 글자"))
            .collect::<Result<_>>()?;
        for obj in objects {
            unsafe {
                ok(FPDFPage_RemoveObject(sheet.h, obj), "편집 글자 분리")?;
                FPDFPage_InsertObject(source.h, obj);
            }
        }
        source.generate()?;
        drop(source);
        let fixed = (0..unsafe { FPDFPage_CountObjects(sheet.h) })
            .map(|i| unsafe { FPDFPage_GetObject(sheet.h, i) })
            .collect();
        let size = sheet.size;
        let h = sheet.h;
        // Transfer the open page to this owner. Its Drop closes it before the document.
        std::mem::forget(sheet);
        Ok(Self {
            h,
            size,
            fixed,
            slots,
            template,
        })
    }
    fn render(
        &self,
        document: &Document,
        edit: &Edit,
        pixels: [usize; 2],
    ) -> Result<Option<([usize; 2], RgbaImage)>> {
        let _guard = pdfium_lock();
        let sheet = std::mem::ManuallyDrop::new(Page {
            h: self.h,
            size: self.size,
            doc: document,
        });
        let source = document.page(self.template)?;
        unsafe {
            ensure!(
                FPDFPage_CountObjects(source.h) as usize == self.slots.len(),
                "편집 문단 개체 수"
            );
            for i in (0..FPDFPage_CountObjects(self.h)).rev() {
                let obj = FPDFPage_GetObject(self.h, i);
                if !self.fixed.contains(&obj) {
                    ok(FPDFPage_RemoveObject(self.h, obj), "미리보기 초기화")?;
                    FPDFPageObj_Destroy(obj);
                }
            }
            for &i in &self.slots {
                let obj = checked(FPDFPage_GetObject(source.h, 0), "원본 글자")?;
                ok(FPDFPage_RemoveObject(source.h, obj), "원본 글자 분리")?;
                let mut owned = NewObject(obj);
                ok(
                    FPDFPage_InsertObjectAtIndex(self.h, owned.0, i as usize),
                    "원본 글자 배치",
                )?;
                owned.0 = null_mut();
            }
        }
        let bounds = sheet.apply_text(edit, false)?;
        sheet.render_edit_region(pixels, bounds)
    }
}

#[derive(Clone, Debug)]
pub struct Destination {
    pub page: usize,
    pub point: Option<DestinationPoint>,
}
#[derive(Clone, Copy, Debug)]
pub enum DestinationPoint {
    Display(Pos2),
    Pdf(f32, f32),
}
#[derive(Clone, Debug)]
pub struct Bookmark {
    pub title: String,
    pub dest: Option<Destination>,
    pub depth: usize,
}
#[derive(Clone, Debug)]
pub struct Run {
    pub index: i32,
    pub text: String,
    pub rect: Rect,
    pub origin: Pos2,
    pub matrix: Matrix,
    pub size: f32,
    pub family: String,
    pub rgb: [u8; 3],
    pub bold: bool,
    pub italic: bool,
    pub safe_overlay: bool,
    pub char_starts: Vec<f32>,
}
impl Run {
    pub fn em(&self) -> f32 {
        (self.size * self.matrix.c.hypot(self.matrix.d)).max(0.1)
    }
    pub fn same_line(&self, other: &Run) -> bool {
        (self.origin.y - other.origin.y).abs() <= self.em().min(other.em()) * 0.23
    }
    fn align_char_starts(&mut self, extracted: &str) {
        if !self.char_starts.is_sorted() {
            self.char_starts.clear();
            return;
        }
        if self.text == extracted {
            return;
        }
        // PDFium may synthesize a space without assigning it to a text object.
        // Retain the measured positions on both sides of such spaces.
        let positions = std::mem::take(&mut self.char_starts);
        let mut source = extracted.chars().zip(positions).peekable();
        let mut aligned = Vec::with_capacity(self.text.chars().count());
        for ch in self.text.chars() {
            while !ch.is_whitespace() && source.peek().is_some_and(|(c, _)| c.is_whitespace()) {
                source.next();
            }
            if source
                .peek()
                .is_some_and(|(c, _)| *c == ch || (c.is_whitespace() && ch.is_whitespace()))
            {
                let x = source.next().unwrap().1;
                aligned.push(Some(x));
            } else if ch.is_whitespace() {
                aligned.push(None);
            } else {
                return;
            }
        }
        let mut i = 0;
        while i < aligned.len() {
            if aligned[i].is_some() {
                i += 1;
                continue;
            }
            let start = i;
            while i < aligned.len() && aligned[i].is_none() {
                i += 1;
            }
            let left = start
                .checked_sub(1)
                .and_then(|j| aligned[j])
                .unwrap_or(self.origin.x);
            let right = aligned
                .get(i)
                .copied()
                .flatten()
                .unwrap_or(self.rect.right());
            for j in start..i {
                aligned[j] =
                    Some(left + (right - left) * (j - start + 1) as f32 / (i - start + 1) as f32);
            }
        }
        self.char_starts = aligned.into_iter().flatten().collect();
    }
}
pub fn run_lines(runs: &[Run]) -> impl DoubleEndedIterator<Item = &[Run]> {
    runs.chunk_by(|a, b| a.same_line(b))
}
pub fn original_text(runs: &[Run]) -> String {
    run_lines(runs)
        .map(|row| row.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}
pub fn line_step(runs: &[Run]) -> f32 {
    let mut lines = run_lines(runs).rev();
    let last = lines.next().unwrap()[0].origin.y;
    lines
        .next()
        .map(|r| last - r[0].origin.y)
        .unwrap_or_else(|| runs[0].em() * 1.22)
}
#[derive(Clone, Debug)]
pub struct Glyph {
    pub ch: char,
    pub rect: Rect,
}
#[derive(Clone, Debug)]
pub struct Layout {
    pub runs: Vec<Run>,
    pub graphics: Vec<(i32, Rect, i32)>,
    pub rules: Vec<(Pos2, Pos2)>,
    pub glyphs: Vec<Glyph>,
}
#[derive(Clone, PartialEq)]
pub struct Style {
    pub size: f32,
    pub rgb: [u8; 3],
    pub font: Option<std::path::PathBuf>,
}
#[derive(Clone)]
pub struct Edit {
    pub page: usize,
    pub runs: Vec<Run>,
    pub rect: Rect,
    pub text: String,
    pub style: Style,
}

impl Document {
    pub(crate) fn empty() -> Result<Self> {
        let _guard = pdfium_lock();
        initialize();
        Ok(Self {
            handle: checked(unsafe { FPDF_CreateNewDocument() }, "새 문서")?,
            _source: Arc::default(),
            edit_fonts: RefCell::default(),
            screen_renders: RefCell::default(),
            cached_screen_pages: RefCell::default(),
        })
    }
    pub fn blank() -> Result<Self> {
        let _guard = pdfium_lock();
        let doc = Self::empty()?;
        drop(doc.new_page(595., 842.)?);
        Ok(doc)
    }
    pub fn open(bytes: impl Into<Arc<Vec<u8>>>, password: &str) -> Result<Self> {
        let _guard = pdfium_lock();
        initialize();
        let bytes = bytes.into();
        let pw = CString::new(password)?;
        let h = unsafe { FPDF_LoadMemDocument64(bytes.as_ptr(), bytes.len(), pw.as_ptr()) };
        if h.is_null() && unsafe { FPDF_GetLastError() } == 4 {
            bail!("PDF 암호를 확인하세요.")
        }
        let doc = Self {
            handle: checked(h, "PDF 열기")?,
            _source: bytes,
            edit_fonts: RefCell::default(),
            screen_renders: RefCell::default(),
            cached_screen_pages: RefCell::default(),
        };
        ensure!(doc.count() > 0, "빈 PDF입니다.");
        Ok(doc)
    }
    pub fn count(&self) -> usize {
        let _guard = pdfium_lock();
        unsafe { FPDF_GetPageCount(self.handle).max(0) as usize }
    }
    pub(crate) fn print_dpi(&self) -> Result<u32> {
        let _guard = pdfium_lock();
        let permissions = unsafe { FPDF_GetDocPermissions(self.handle) };
        ensure!(
            permissions & 4 != 0,
            "이 PDF는 인쇄 권한이 제한되어 있습니다."
        );
        let revision = unsafe { FPDF_GetSecurityHandlerRevision(self.handle) };
        Ok(if revision <= 2 || permissions & 0x800 != 0 {
            600
        } else {
            150
        })
    }
    pub fn editable(&self) -> bool {
        let _guard = pdfium_lock();
        unsafe { FPDF_GetDocPermissions(self.handle) & 8 != 0 }
    }
    pub fn extractable(&self) -> bool {
        let _guard = pdfium_lock();
        unsafe { FPDF_GetDocPermissions(self.handle) & 16 != 0 }
    }
    pub fn encrypted(&self) -> bool {
        let _guard = pdfium_lock();
        unsafe { FPDF_GetSecurityHandlerRevision(self.handle) >= 0 }
    }
    fn wrap_page(&self, h: H) -> Result<Page<'_>> {
        let _guard = pdfium_lock();
        let h = checked(h, "페이지 열기")?;
        let size = unsafe { vec2(FPDF_GetPageWidthF(h), FPDF_GetPageHeightF(h)) };
        let page = Page { doc: self, h, size };
        ensure!(
            size.x.is_finite() && size.y.is_finite() && size.x > 0. && size.y > 0.,
            "페이지 크기가 잘못되었습니다."
        );
        Ok(page)
    }
    pub fn page(&self, i: usize) -> Result<Page<'_>> {
        let _guard = pdfium_lock();
        ensure!(i < self.count(), "페이지 번호를 확인하세요.");
        self.wrap_page(unsafe { FPDF_LoadPage(self.handle, i as i32) })
    }
    pub(crate) fn page_size(&self, i: usize) -> Result<Vec2> {
        let _guard = pdfium_lock();
        let mut size = SizeF::default();
        if unsafe { FPDF_GetPageSizeByIndexF(self.handle, i.try_into()?, &mut size) } != 0
            && size.width.is_finite()
            && size.height.is_finite()
            && size.width > 0.
            && size.height > 0.
        {
            return Ok(vec2(size.width, size.height));
        }
        Ok(self.page(i)?.size)
    }
    pub(crate) fn clear_screen_page_cache(&self) {
        if self.screen_renders.borrow().is_empty() && self.cached_screen_pages.borrow().is_empty() {
            return;
        }
        let _guard = pdfium_lock();
        self.screen_renders.borrow_mut().clear();
        for (_, page) in self.cached_screen_pages.borrow_mut().drain(..) {
            unsafe { FPDF_ClosePage(page) };
        }
    }
    pub(crate) fn cached_page_links(&self, page_index: usize) -> Option<Vec<(Rect, Destination)>> {
        let _guard = pdfium_lock();
        let pages = self.cached_screen_pages.borrow();
        let &(_, h) = pages.iter().rev().find(|(idx, _)| *idx == page_index)?;
        let size = unsafe { vec2(FPDF_GetPageWidthF(h), FPDF_GetPageHeightF(h)) };
        if !size.x.is_finite() || !size.y.is_finite() || size.x <= 0. || size.y <= 0. {
            return None;
        }
        let page = std::mem::ManuallyDrop::new(Page { h, doc: self, size });
        Some(page.links())
    }
    pub(crate) fn screen_step(
        &self,
        request: ScreenRaster,
        deadline: Instant,
    ) -> Result<Option<(RgbaImage, Duration)>> {
        const CONTINUE: i32 = 1;
        const DONE: i32 = 2;
        unsafe extern "C" fn should_pause(pause: *mut RenderPause) -> i32 {
            let deadline = &*(*pause).user.cast::<Instant>();
            i32::from(Instant::now() >= *deadline)
        }

        let completed = {
            let _guard = pdfium_lock();
            let mut slots = self.screen_renders.borrow_mut();
            let existing = slots.iter().position(|render| render.request == request);
            let mut render = if let Some(pos) = existing {
                slots.remove(pos)
            } else {
                // Drop stale render of the same (page, is_tile) kind with different dimensions/offset,
                // while keeping other in-flight pages suspended so switching back resumes them.
                if let Some(stale) = slots
                    .iter()
                    .position(|r| r.request.page == request.page && r.request.kind == request.kind)
                {
                    slots.remove(stale);
                }
                while slots.len() >= MAX_INFLIGHT_SCREEN_RENDERS {
                    slots.remove(0);
                }
                let load_start = Instant::now();
                let size = request.pixels.map(|n| n as u32);
                let (bitmap, pixels) = new_bitmap(size, 255)?;
                let reused = {
                    let mut cached = self.cached_screen_pages.borrow_mut();
                    cached
                        .iter()
                        .rposition(|(idx, _)| *idx == request.page)
                        .map(|pos| cached.remove(pos).1)
                };
                let page = match reused {
                    Some(h) => h,
                    None => checked(
                        unsafe { FPDF_LoadPage(self.handle, request.page.try_into()?) },
                        "페이지 열기",
                    )?,
                };
                ScreenRender {
                    request,
                    page,
                    bitmap,
                    pixels,
                    started: false,
                    cpu_time: load_start.elapsed(),
                }
            };
            let mut pause = RenderPause {
                version: 1,
                should_pause,
                user: std::ptr::from_ref(&deadline).cast_mut().cast(),
            };
            let step_start = Instant::now();
            // Use grayscale antialiasing for textures displayed at fractional scales.
            let flags = 1 | 0x10;
            let status = unsafe {
                if render.started {
                    FPDF_RenderPage_Continue(render.page, &mut pause)
                } else {
                    render.started = true;
                    FPDF_RenderPageBitmap_Start(
                        render.bitmap.0,
                        render.page,
                        -(request.offset[0] as i32),
                        -(request.offset[1] as i32),
                        request.full[0] as i32,
                        request.full[1] as i32,
                        0,
                        flags,
                        &mut pause,
                    )
                }
            };
            render.cpu_time += step_start.elapsed();
            if status == CONTINUE {
                slots.push(render);
                return Ok(None);
            }
            ensure!(status == DONE, "페이지를 표시할 수 없습니다.");
            let cpu_time = render.cpu_time;
            let pixels = std::mem::take(&mut render.pixels);
            // Close progressive render state and keep the loaded FPDF_PAGE handle warm
            // in the multi-page LRU cache for instant page-switch/zoom/resize re-renders.
            let page_handle = render.page;
            render.page = null_mut();
            unsafe { FPDF_RenderPage_Close(page_handle) };
            drop(render);
            let mut cached = self.cached_screen_pages.borrow_mut();
            cached.retain(|(idx, old)| {
                if *idx == request.page {
                    unsafe { FPDF_ClosePage(*old) };
                    false
                } else {
                    true
                }
            });
            while cached.len() >= MAX_CACHED_SCREEN_PAGES {
                let (_, old) = cached.remove(0);
                unsafe { FPDF_ClosePage(old) };
            }
            cached.push((request.page, page_handle));
            (pixels, cpu_time)
        };
        Ok(Some(completed))
    }
    fn new_page(&self, w: f32, h: f32) -> Result<Page<'_>> {
        let _guard = pdfium_lock();
        self.wrap_page(unsafe {
            FPDFPage_New(self.handle, self.count() as i32, w as f64, h as f64)
        })
    }
    pub fn bytes(&self) -> Result<Vec<u8>> {
        self.save_copy(2) // FPDF_NO_INCREMENTAL
    }
    pub(crate) fn unsigned(&self) -> bool {
        let _guard = pdfium_lock();
        unsafe { FPDF_GetSignatureCount(self.handle) == 0 }
    }
    pub(crate) fn write_without_security(&self) -> Result<Vec<u8>> {
        ensure!(
            self.unsigned(),
            "전자서명된 PDF의 보안 설정은 변경할 수 없습니다."
        );
        // FPDF_NO_INCREMENTAL | FPDF_REMOVE_SECURITY (fpdf_save.h).
        self.save_copy(2 | 4)
    }
    fn save_copy(&self, flags: u32) -> Result<Vec<u8>> {
        let _guard = pdfium_lock();
        unsafe extern "C" fn write(w: *mut Writer, p: *const u8, n: u32) -> i32 {
            if n == 0 {
                return 1;
            }
            if p.is_null() {
                return 0;
            }
            let v = &mut *((*w).sink as *mut Vec<u8>);
            if v.try_reserve(n as usize).is_err() {
                return 0;
            }
            v.extend_from_slice(std::slice::from_raw_parts(p, n as usize));
            1
        }
        let mut bytes: Vec<u8> = vec![];
        let mut writer = Writer {
            version: 1,
            write,
            sink: (&mut bytes as *mut Vec<u8>).cast(),
        };
        ok(
            unsafe { FPDF_SaveAsCopy(self.handle, &mut writer, flags) },
            "PDF 저장에 실패했습니다.",
        )?;
        Ok(bytes)
    }
    pub fn import(&self, other: &Self, indices: &[usize]) -> Result<()> {
        self.import_at(other, indices, self.count())
    }
    pub(crate) fn import_at(&self, other: &Self, indices: &[usize], at: usize) -> Result<()> {
        let _guard = pdfium_lock();
        ensure!(at <= self.count(), "추가할 페이지 위치를 확인하세요.");
        ensure!(
            !indices.is_empty() && indices.iter().all(|i| *i < other.count()),
            "페이지 범위를 확인하세요."
        );
        let pages: Vec<i32> = indices.iter().map(|&i| i as i32).collect();
        ok(
            unsafe {
                FPDF_ImportPagesByIndex(
                    self.handle,
                    other.handle,
                    pages.as_ptr(),
                    pages.len().try_into()?,
                    at.try_into()?,
                )
            },
            "페이지를 가져올 수 없습니다.",
        )
    }
    pub fn extract(&self, indices: &[usize]) -> Result<Vec<u8>> {
        ensure!(
            self.extractable(),
            "이 PDF는 추출 권한이 제한되어 있습니다."
        );
        let dst = Self::empty()?;
        dst.import(self, indices)?;
        dst.bytes()
    }
    pub fn rotate(&self, i: usize) -> Result<()> {
        let _guard = pdfium_lock();
        let p = self.page(i)?;
        unsafe { FPDFPage_SetRotation(p.h, (FPDFPage_GetRotation(p.h) + 1) % 4) };
        Ok(())
    }
    pub fn delete(&self, i: usize) -> Result<()> {
        let _guard = pdfium_lock();
        ensure!(
            self.count() > 1 && i < self.count(),
            "최소 한 페이지가 필요합니다."
        );
        unsafe { FPDFPage_Delete(self.handle, i as i32) };
        Ok(())
    }
    pub fn move_page(&self, from: usize, to: usize) -> Result<()> {
        let _guard = pdfium_lock();
        ensure!(
            from < self.count() && to < self.count(),
            "페이지 범위를 확인하세요."
        );
        ok(
            unsafe { FPDF_MovePages(self.handle, &(from as i32), 1, to as i32) },
            "페이지를 이동할 수 없습니다.",
        )
    }
    pub fn images(paths: &[std::path::PathBuf]) -> Result<Vec<u8>> {
        ensure!(!paths.is_empty(), "이미지를 선택하세요.");
        let doc = Self::empty()?;
        for path in paths {
            let img = image::open(path)?;
            let sz = vec2(img.width() as f32, img.height() as f32) * 0.75;
            let page = doc.new_page(sz.x, sz.y)?;
            page.add_image(Rect::from_min_size(Pos2::ZERO, sz), &img)?;
        }
        doc.bytes()
    }
    fn destination(&self, dest: H, action: H) -> Option<Destination> {
        let _guard = pdfium_lock();
        unsafe {
            let dst = if !dest.is_null() {
                dest
            } else if !action.is_null() && FPDFAction_GetType(action) == 1 {
                FPDFAction_GetDest(self.handle, action)
            } else {
                return None;
            };
            if dst.is_null() {
                return None;
            }
            let idx = usize::try_from(FPDFDest_GetDestPageIndex(self.handle, dst)).ok()?;
            if idx >= self.count() {
                return None;
            }
            let (mut hx, mut hy, mut hz, mut x, mut y, mut z) = (0, 0, 0, 0., 0., 0.);
            let point = if FPDFDest_GetLocationInPage(
                dst, &mut hx, &mut hy, &mut hz, &mut x, &mut y, &mut z,
            ) != 0
                && (hx != 0 || hy != 0)
            {
                Some(DestinationPoint::Pdf(x, y))
            } else {
                None
            };
            Some(Destination { page: idx, point })
        }
    }
    pub fn bookmarks(&self) -> Vec<Bookmark> {
        let _guard = pdfium_lock();
        unsafe {
            let mut stack = vec![(FPDFBookmark_GetFirstChild(self.handle, null_mut()), 0)];
            let mut seen = HashSet::new();
            let mut rows = vec![];
            while let Some((b, depth)) = stack.pop() {
                if b.is_null() || !seen.insert(b as usize) || seen.len() > 100_000 {
                    continue;
                }
                let title = utf16_value(|p, n| FPDFBookmark_GetTitle(b, p, n));
                let dest = self.destination(
                    FPDFBookmark_GetDest(self.handle, b),
                    FPDFBookmark_GetAction(b),
                );
                rows.push(Bookmark { title, dest, depth });
                stack.push((FPDFBookmark_GetNextSibling(self.handle, b), depth));
                if depth < 128 {
                    stack.push((FPDFBookmark_GetFirstChild(self.handle, b), depth + 1))
                }
            }
            rows
        }
    }
    pub fn label(&self, i: usize) -> String {
        let _guard = pdfium_lock();
        unsafe { utf16_value(|p, n| FPDF_GetPageLabel(self.handle, i as i32, p, n)) }
    }
}

pub(crate) fn base_raster_dimensions(size: Vec2, max_side: usize) -> [usize; 2] {
    // Leave room for common zoom steps without replacing the image under the pointer.
    // A logical size rounded to the physical pixel grid can differ by a
    // float ULP at 125% or 175%. Make a preloaded page match the later layout.
    raster_dimensions(size.round() * 1.5, max_side.min(4096))
}

// A clipped detail tile only allocates the visible part of the page. Applying
// the full-bitmap area limit to its coordinate space blurs large zooms.
pub(crate) fn detail_dimensions(size: Vec2) -> [usize; 2] {
    let scale = (24_000. / size.max_elem()).min(1.);
    let pixels = (size * scale).round().max(Vec2::splat(1.));
    [pixels.x as usize, pixels.y as usize]
}

// Clamp before allocating: a PDF page can be much larger than the visible viewport.
pub fn raster_dimensions(size: Vec2, max_side: usize) -> [usize; 2] {
    let factor = (24_000_000. / (size.x * size.y))
        .sqrt()
        .min(max_side.min(16384) as f32 / size.max_elem())
        .min(1.);
    let pixels = (size * factor).round().max(Vec2::splat(1.));
    [pixels.x as usize, pixels.y as usize]
}

#[cfg(test)]
mod screen_tests {
    use super::*;

    #[test]
    fn zoom_coordinates_do_not_allocate_a_full_page() {
        let page = vec2(6926., 9828.);
        assert_eq!(detail_dimensions(page), [6926, 9828]);
        assert_eq!(detail_dimensions(vec2(30_000., 60_000.)), [12_000, 24_000]);
        let [w, h] = raster_dimensions(page, 4096);
        assert!(w.max(h) <= 4096 && w * h <= 24_000_000);
    }

    #[test]
    fn preview_is_ready_for_fit_and_respects_the_texture_limit() {
        let portrait = vec2(595., 842.);
        let fit = ScreenRaster::preview(0, [2000, 1638], 8192);
        assert_eq!(fit.preview_pixels(portrait)[1], 1638);
        assert_eq!(
            base_raster_dimensions(vec2(914.99994, 1299.), 4096),
            base_raster_dimensions(vec2(915., 1299.), 4096)
        );
        assert_eq!(
            ScreenRaster::preview(0, [900, 720], 4096).preview_pixels(portrait)[1],
            1080
        );
        assert_eq!(
            ScreenRaster::preview(0, [900, 720], 512).preview_pixels(portrait)[1],
            512
        );
    }
}

pub(crate) fn screen_supersamples([w, h]: [usize; 2]) -> bool {
    w * h <= 1_800_000 && w.max(h) <= 4096
}

fn reduce_screen(sampled: &RgbaImage, size: [usize; 2]) -> Result<RgbaImage> {
    let mut reduced = RgbaImage::new(size[0] as u32, size[1] as u32);
    // PDFium draws over opaque white, so there is no alpha to filter.
    let filter = fast_image_resize::ResizeOptions::new().use_alpha(false);
    fast_image_resize::Resizer::new().resize(sampled, &mut reduced, &filter)?;
    Ok(reduced)
}

fn new_bitmap([width, height]: [u32; 2], background: u8) -> Result<(Bitmap, RgbaImage)> {
    let _guard = pdfium_lock();
    let (w, h) = (i32::try_from(width)?, i32::try_from(height)?);
    let stride = w.checked_mul(4).context("이미지 너비가 너무 큽니다.")?;
    ensure!(w > 0 && h > 0, "빈 이미지입니다.");
    let len = (stride as usize)
        .checked_mul(h as usize)
        .context("이미지 크기")?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(len)
        .context("이미지 메모리를 할당할 수 없습니다.")?;
    buf.resize(len, background);
    let bmp = Bitmap(checked(
        unsafe { FPDFBitmap_CreateEx(w, h, 4, buf.as_mut_ptr(), stride) },
        "페이지 비트맵",
    )?);
    Ok((bmp, RgbaImage::from_raw(width, height, buf).unwrap()))
}

impl Page<'_> {
    fn device(&self) -> (i32, i32) {
        (
            (self.size.x * 64.).round().max(1.) as i32,
            (self.size.y * 64.).round().max(1.) as i32,
        )
    }
    pub fn display(&self, x: f32, y: f32) -> Pos2 {
        let _guard = pdfium_lock();
        let (w, h) = self.device();
        let (mut dx, mut dy) = (0, 0);
        unsafe { FPDF_PageToDevice(self.h, 0, 0, w, h, 0, x as f64, y as f64, &mut dx, &mut dy) };
        pos2(dx as f32 / 64., dy as f32 / 64.)
    }
    pub fn native(&self, p: Pos2) -> Pos2 {
        let _guard = pdfium_lock();
        let (w, h) = self.device();
        let (mut x, mut y) = (0., 0.);
        unsafe {
            FPDF_DeviceToPage(
                self.h,
                0,
                0,
                w,
                h,
                0,
                (p.x * 64.).round() as i32,
                (p.y * 64.).round() as i32,
                &mut x,
                &mut y,
            )
        };
        pos2(x as f32, y as f32)
    }
    pub fn render(&self, scale: f32) -> Result<RgbaImage> {
        self.render_bitmap(raster_dimensions(self.size * scale, 16384))
    }
    #[cfg(test)]
    pub fn render_for_screen(&self, size: [usize; 2]) -> Result<RgbaImage> {
        self.screen_tile(size, [0, 0], size)
    }
    pub fn render_edit_region(
        &self,
        size: [usize; 2],
        bounds: Rect,
    ) -> Result<Option<([usize; 2], RgbaImage)>> {
        if !bounds.is_positive() {
            return Ok(None);
        }
        let scale = vec2(size[0] as f32, size[1] as f32) / self.size;
        let page = Rect::from_min_size(Pos2::ZERO, vec2(size[0] as f32, size[1] as f32));
        // Include the antialiasing and downsampling fringe around the changed objects.
        let area = Rect::from_min_max(
            (bounds.min.to_vec2() * scale).to_pos2(),
            (bounds.max.to_vec2() * scale).to_pos2(),
        )
        .expand(4.)
        .intersect(page);
        if !area.is_positive() {
            return Ok(None);
        }
        let origin = [area.left().floor() as usize, area.top().floor() as usize];
        let extent = [
            area.right().ceil() as usize - origin[0],
            area.bottom().ceil() as usize - origin[1],
        ];
        // The reduction filter samples outside the final tile. Keep those source
        // pixels so a neighbouring line at the tile boundary stays pixel-identical.
        let padded = origin.map(|n| n.saturating_sub(4));
        let padded_size =
            std::array::from_fn(|i| (origin[i] + extent[i] + 4).min(size[i]) - padded[i]);
        let rendered = self.screen_tile(size, padded, padded_size)?;
        let tile = image::imageops::crop_imm(
            &rendered,
            (origin[0] - padded[0]) as u32,
            (origin[1] - padded[1]) as u32,
            extent[0] as u32,
            extent[1] as u32,
        )
        .to_image();
        Ok(Some((origin, tile)))
    }
    fn screen_tile(
        &self,
        size: [usize; 2],
        origin: [usize; 2],
        extent: [usize; 2],
    ) -> Result<RgbaImage> {
        // At reading sizes sample fine glyphs, rules and embedded images before reducing
        // to the exact display grid. Large zoomed pages already have substantial detail.
        if screen_supersamples(size) {
            let sampled = self.bitmap_region(
                size.map(|n| n as u32 * 2),
                origin.map(|n| n as i32 * 2),
                extent.map(|n| n as u32 * 2),
                255,
                1 | 0x10,
            )?;
            reduce_screen(&sampled, extent)
        } else {
            self.bitmap_region(
                size.map(|n| n as u32),
                origin.map(|n| n as i32),
                extent.map(|n| n as u32),
                255,
                1 | 0x10,
            )
        }
    }
    fn render_bitmap(&self, size: [usize; 2]) -> Result<RgbaImage> {
        self.bitmap_on(size.map(|n| n as u32), 255)
    }
    pub fn transparent_bitmap(&self, size: [u32; 2]) -> Result<RgbaImage> {
        self.bitmap_on(size, 0)
    }
    pub(crate) fn print_bitmap(&self, size: [u32; 2]) -> Result<RgbaImage> {
        self.bitmap_with_flags(size, 255, 1 | 0x10 | 0x800)
    }
    fn bitmap_on(&self, size: [u32; 2], background: u8) -> Result<RgbaImage> {
        self.bitmap_with_flags(size, background, 1 | 0x10)
    }
    fn bitmap_with_flags(&self, size: [u32; 2], background: u8, flags: i32) -> Result<RgbaImage> {
        self.bitmap_region(size, [0, 0], size, background, flags)
    }
    fn bitmap_region(
        &self,
        full_size: [u32; 2],
        origin: [i32; 2],
        size: [u32; 2],
        background: u8,
        flags: i32,
    ) -> Result<RgbaImage> {
        let _guard = pdfium_lock();
        let (bmp, pixels) = new_bitmap(size, background)?;
        unsafe {
            FPDF_RenderPageBitmap(
                bmp.0,
                self.h,
                -origin[0],
                -origin[1],
                full_size[0].try_into()?,
                full_size[1].try_into()?,
                0,
                flags,
            )
        };
        drop(bmp);
        Ok(pixels)
    }
    pub fn layout(&self) -> Result<Layout> {
        let _guard = pdfium_lock();
        unsafe {
            let text = Text(checked(FPDFText_LoadPage(self.h), "텍스트 읽기")?);
            let mut runs = vec![];
            let mut graphics = vec![];
            let mut rules = vec![];
            let mut glyphs = vec![];
            for i in 0..FPDFPage_CountObjects(self.h) {
                let obj = FPDFPage_GetObject(self.h, i);
                if obj.is_null() {
                    continue;
                }
                let (mut l, mut b, mut r, mut t) = (0., 0., 0., 0.);
                if FPDFPageObj_GetBounds(obj, &mut l, &mut b, &mut r, &mut t) == 0 {
                    continue;
                }
                let rect = Rect::from_two_pos(self.display(l, b), self.display(r, t));
                let kind = FPDFPageObj_GetType(obj);
                if kind != 1 {
                    graphics.push((i, rect, kind));
                    if kind == 2 {
                        let mut m = Matrix::default();
                        FPDFPageObj_GetMatrix(obj, &mut m);
                        let mut previous = None;
                        let mut first = None;
                        for j in 0..FPDFPath_CountSegments(obj) {
                            let seg = FPDFPath_GetPathSegment(obj, j);
                            let (mut x, mut y) = (0., 0.);
                            if seg.is_null() || FPDFPathSegment_GetPoint(seg, &mut x, &mut y) == 0 {
                                continue;
                            }
                            let pt = self.display(m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f);
                            match FPDFPathSegment_GetType(seg) {
                                2 => first = Some(pt),
                                0 => {
                                    if let Some(pr) = previous {
                                        rules.push((pr, pt));
                                    }
                                }
                                _ => {}
                            }
                            if FPDFPathSegment_GetClose(seg) != 0 {
                                if let Some(pr) = first {
                                    rules.push((pt, pr));
                                }
                            }
                            previous = Some(pt);
                        }
                    }
                    continue;
                }
                let value = utf16_value(|p, n| FPDFTextObj_GetText(obj, text.0, p, n));
                if value.is_empty() {
                    continue;
                }
                let font = FPDFTextObj_GetFont(obj);
                let mut buf = vec![0; FPDFFont_GetFamilyName(font, null_mut(), 0).min(4096)];
                if !buf.is_empty() {
                    FPDFFont_GetFamilyName(font, buf.as_mut_ptr(), buf.len());
                }
                let family = String::from_utf8_lossy(&buf)
                    .trim_end_matches('\0')
                    .to_owned();
                let mut m = Matrix::default();
                FPDFPageObj_GetMatrix(obj, &mut m);
                let mut sz = 12.;
                FPDFTextObj_GetFontSize(obj, &mut sz);
                let (mut red, mut green, mut blue, mut a) = (0, 0, 0, 255);
                FPDFPageObj_GetFillColor(obj, &mut red, &mut green, &mut blue, &mut a);
                let mut angle = 0;
                FPDFFont_GetItalicAngle(font, &mut angle);
                let clip = FPDFPageObj_GetClipPath(obj);
                let safe_overlay = FPDFPage_GetRotation(self.h) == 0
                    && m.a > 0.
                    && m.d > 0.
                    && m.b.abs() < 0.001
                    && m.c.abs() < 0.001
                    && a == 255
                    && FPDFTextObj_GetTextRenderMode(obj) == 0
                    && (clip.is_null() || FPDFClipPath_CountPaths(clip) <= 0);
                runs.push(Run {
                    index: i,
                    text: value,
                    rect,
                    origin: self.display(m.e, m.f),
                    matrix: m,
                    size: sz,
                    family,
                    rgb: [red as u8, green as u8, blue as u8],
                    bold: FPDFFont_GetWeight(font) >= 600,
                    italic: angle != 0,
                    safe_overlay,
                    char_starts: vec![],
                });
            }
            for i in 0..FPDFText_CountChars(text.0) {
                if let Some(ch) = char::from_u32(FPDFText_GetUnicode(text.0, i)) {
                    let (mut l, mut r, mut b, mut t) = (0., 0., 0., 0.);
                    let rect =
                        if FPDFText_GetCharBox(text.0, i, &mut l, &mut r, &mut b, &mut t) != 0 {
                            Rect::from_two_pos(
                                self.display(l as f32, b as f32),
                                self.display(r as f32, t as f32),
                            )
                        } else {
                            Rect::NOTHING
                        };
                    glyphs.push(Glyph { ch, rect });
                }
            }
            Ok(Layout {
                runs,
                graphics,
                rules,
                glyphs,
            })
        }
    }
    pub fn measure_edit_runs(&self, runs: &mut [Run]) -> Result<()> {
        let _guard = pdfium_lock();
        unsafe {
            let text = Text(checked(FPDFText_LoadPage(self.h), "편집 글자 위치")?);
            let mut indices = std::collections::HashMap::with_capacity(runs.len());
            let mut labels = vec![String::new(); runs.len()];
            for (i, run) in runs.iter_mut().enumerate() {
                run.char_starts.clear();
                indices.insert(FPDFPage_GetObject(self.h, run.index), i);
            }
            for i in 0..FPDFText_CountChars(text.0) {
                let Some(&j) = indices.get(&FPDFText_GetTextObject(text.0, i)) else {
                    continue;
                };
                let Some(ch) = char::from_u32(FPDFText_GetUnicode(text.0, i)) else {
                    continue;
                };
                let (mut x, mut y) = (0., 0.);
                if FPDFText_GetCharOrigin(text.0, i, &mut x, &mut y) != 0 {
                    labels[j].push(ch);
                    runs[j].char_starts.push(self.display(x as f32, y as f32).x);
                }
            }
            for (run, label) in runs.iter_mut().zip(labels) {
                run.align_char_starts(&label);
            }
        }
        Ok(())
    }
    pub fn link(&self, pos: Pos2) -> Option<Destination> {
        let _guard = pdfium_lock();
        let p = self.native(pos);
        unsafe {
            let l = FPDFLink_GetLinkAtPoint(self.h, p.x as f64, p.y as f64);
            if l.is_null() {
                None
            } else {
                self.doc
                    .destination(FPDFLink_GetDest(self.doc.handle, l), FPDFLink_GetAction(l))
            }
        }
    }
    pub fn links(&self) -> Vec<(Rect, Destination)> {
        let _guard = pdfium_lock();
        let mut out = Vec::new();
        let mut start = 0;
        let mut link = null_mut();
        unsafe {
            while FPDFLink_Enumerate(self.h, &mut start, &mut link) != 0 {
                if link.is_null() {
                    continue;
                }
                let mut r = RectF::default();
                if FPDFLink_GetAnnotRect(link, &mut r) == 0 {
                    continue;
                }
                if let Some(dest) = self.doc.destination(
                    FPDFLink_GetDest(self.doc.handle, link),
                    FPDFLink_GetAction(link),
                ) {
                    let rect = Rect::from_two_pos(
                        self.display(r.left, r.bottom),
                        self.display(r.right, r.top),
                    );
                    out.push((rect, dest));
                }
            }
        }
        out
    }
    pub fn set_active(&self, index: i32, active: bool) -> Result<()> {
        let _guard = pdfium_lock();
        let obj = checked(unsafe { FPDFPage_GetObject(self.h, index) }, "페이지 개체")?;
        ok(
            unsafe { FPDFPageObj_SetIsActive(obj, active as i32) },
            "표시 상태를 변경할 수 없습니다.",
        )
    }
    fn generate(&self) -> Result<()> {
        let _guard = pdfium_lock();
        ok(
            unsafe { FPDFPage_GenerateContent(self.h) },
            "PDF 페이지 생성을 실패했습니다.",
        )
    }
    pub fn font_bytes(&self, index: i32) -> Option<Vec<u8>> {
        let _guard = pdfium_lock();
        unsafe {
            let obj = FPDFPage_GetObject(self.h, index);
            if obj.is_null() {
                return None;
            }
            let font = FPDFTextObj_GetFont(obj);
            let mut n = 0;
            if FPDFFont_GetFontData(font, null_mut(), 0, &mut n) == 0
                || n == 0
                || n > 64 * 1024 * 1024
            {
                return None;
            }
            let mut out = vec![0; n];
            if FPDFFont_GetFontData(font, out.as_mut_ptr(), out.len(), &mut n) == 0 {
                return None;
            }
            Some(out)
        }
    }
    fn load_font(&self, path: &Path) -> Result<H> {
        let _guard = pdfium_lock();
        let mut fonts = self.doc.edit_fonts.borrow_mut();
        if let Some(font) = fonts.get(path) {
            return Ok(font.0);
        }
        let data = std::fs::read(path).with_context(|| format!("글꼴 {}", path.display()))?;
        let handle = checked(
            unsafe {
                FPDFText_LoadFont(self.doc.handle, data.as_ptr(), data.len().try_into()?, 2, 1)
            },
            "글꼴 불러오기",
        )?;
        fonts.insert(path.to_owned(), Font(handle));
        Ok(handle)
    }
    fn insert_text(
        &self,
        text: &str,
        style: &Style,
        font: H,
        m: Matrix,
        at: Option<usize>,
    ) -> Result<()> {
        let _guard = pdfium_lock();
        let mut obj = NewObject(checked(
            unsafe { FPDFPageObj_CreateTextObj(self.doc.handle, font, style.size) },
            "텍스트 만들기",
        )?);
        unsafe {
            ok(
                FPDFText_SetText(obj.0, wide(text).as_ptr()),
                "글자 인코딩 실패",
            )?;
            let [r, g, b] = style.rgb;
            ok(
                FPDFPageObj_SetFillColor(obj.0, r.into(), g.into(), b.into(), 255),
                "텍스트 색상 변경 실패",
            )?;
            ok(FPDFPageObj_SetMatrix(obj.0, &m), "텍스트 위치 변경 실패")?;
            if let Some(i) = at {
                ok(
                    FPDFPage_InsertObjectAtIndex(self.h, obj.0, i),
                    "텍스트 삽입 실패",
                )?
            } else {
                FPDFPage_InsertObject(self.h, obj.0)
            };
            obj.0 = null_mut();
        }
        Ok(())
    }
    fn extend_paragraph<'a>(
        &self,
        edit: &Edit,
        lines: impl Iterator<Item = &'a str>,
        validate: bool,
    ) -> Result<Rect> {
        let _guard = pdfium_lock();
        let mut bounds = Rect::NOTHING;
        let mut extra = lines.enumerate().filter(|(_, s)| !s.is_empty()).peekable();
        if extra.peek().is_none() {
            return Ok(bounds);
        }
        let template = &run_lines(&edit.runs).next_back().unwrap()[0];
        let step = line_step(&edit.runs);
        let mut at = edit.runs.iter().map(|r| r.index as usize).max().unwrap() + 1;
        let layout = validate.then(|| self.layout()).transpose()?;
        let face = edit
            .style
            .font
            .as_ref()
            .map(|p| self.load_font(p))
            .transpose()?;
        let original = unsafe { FPDFTextObj_GetFont(FPDFPage_GetObject(self.h, template.index)) };
        let font = face.unwrap_or(original);
        let style = Style {
            size: template.size * edit.style.size / edit.runs[0].size.max(0.01),
            rgb: if edit.style.rgb == edit.runs[0].rgb {
                template.rgb
            } else {
                edit.style.rgb
            },
            font: None,
        };
        for (n, line) in extra {
            let y = template.origin.y + (n + 1) as f32 * step;
            let point = self.native(pos2(template.origin.x, y));
            let matrix = Matrix {
                e: point.x,
                f: point.y,
                ..template.matrix
            };
            self.insert_text(line, &style, font, matrix, Some(at))?;
            let mut obj = checked(unsafe { FPDFPage_GetObject(self.h, at as i32) }, "새 줄")?;
            let text = Text(checked(unsafe { FPDFText_LoadPage(self.h) }, "새 줄 검사")?);
            let encoded = utf16_value(|p, n| unsafe { FPDFTextObj_GetText(obj, text.0, p, n) });
            drop(text);
            if encoded.trim_end() != line.trim_end() && face.is_none() {
                unsafe {
                    ok(FPDFPage_RemoveObject(self.h, obj), "새 줄 글꼴 교체 실패")?;
                    FPDFPageObj_Destroy(obj);
                }
                let fallback = self.load_font(&default_font())?;
                self.insert_text(line, &style, fallback, matrix, Some(at))?;
                obj = checked(unsafe { FPDFPage_GetObject(self.h, at as i32) }, "새 줄")?;
            }
            let (mut l, mut b, mut r, mut t) = (0., 0., 0., 0.);
            ok(
                unsafe { FPDFPageObj_GetBounds(obj, &mut l, &mut b, &mut r, &mut t) },
                "새 줄 범위",
            )?;
            let rect = Rect::from_two_pos(self.display(l, b), self.display(r, t));
            bounds = bounds.union(rect);
            if let Some(layout) = &layout {
                ensure!(
                    Rect::from_min_size(Pos2::ZERO, self.size)
                        .expand(0.5)
                        .contains_rect(rect),
                    "새 줄이 페이지를 넘습니다."
                );
                ensure!(
                    !layout
                        .runs
                        .iter()
                        .any(|r| rect.shrink(0.3).intersects(r.rect)
                            && !edit.runs.iter().any(|source| source.index == r.index)),
                    "새 줄이 다음 문구와 겹칩니다."
                );
            }
            at += 1;
        }
        Ok(bounds)
    }
    pub fn edit(&self, edit: &Edit) -> Result<()> {
        self.apply_text(edit, true)?;
        self.generate()
    }
    fn apply_text(&self, edit: &Edit, validate: bool) -> Result<Rect> {
        let _guard = pdfium_lock();
        let mut bounds = Rect::NOTHING;
        ensure!(
            edit.style.size.is_finite() && edit.style.size > 0.,
            "글자 크기를 확인하세요."
        );
        if edit.runs.is_empty() {
            let font = self.load_font(&edit.style.font.clone().unwrap_or_else(default_font))?;
            let line_h = edit.style.size * 1.22;
            for (i, line) in edit.text.lines().enumerate() {
                let baseline = edit.rect.top() + edit.style.size + i as f32 * line_h;
                ensure!(baseline <= self.size.y + 0.5, "텍스트가 페이지를 넘습니다.");
                let p = self.native(pos2(edit.rect.left(), baseline));
                let right = self.native(pos2(edit.rect.left() + 1., baseline));
                let up = self.native(pos2(edit.rect.left(), baseline - 1.));
                self.insert_text(
                    line,
                    &edit.style,
                    font,
                    Matrix {
                        a: right.x - p.x,
                        b: right.y - p.y,
                        c: up.x - p.x,
                        d: up.y - p.y,
                        e: p.x,
                        f: p.y,
                    },
                    None,
                )?;
            }
        } else {
            let mut lines = edit.text.split('\n');
            let values: Vec<String> = run_lines(&edit.runs)
                .flat_map(|runs| split_edit(runs, lines.next().unwrap_or("")))
                .collect();
            bounds = self.extend_paragraph(edit, lines, validate)?;
            let mut pairs: Vec<_> = edit
                .runs
                .iter()
                .zip(values)
                .map(|(run, v)| {
                    Ok((
                        run,
                        v,
                        checked(
                            unsafe { FPDFPage_GetObject(self.h, run.index) },
                            "편집 개체",
                        )?,
                    ))
                })
                .collect::<Result<_>>()?;
            let mut shift = 0_f32;
            let mut previous: Option<&Run> = None;
            let mut shift_indices: Vec<i32> = vec![];
            for (run, value, obj) in pairs.drain(..) {
                if previous.is_some_and(|r| !r.same_line(run)) {
                    shift = 0.;
                }
                previous = Some(run);
                let index =
                    run.index - shift_indices.iter().filter(|idx| **idx < run.index).count() as i32;
                let size = run.size * (edit.style.size / edit.runs[0].size.max(0.01));
                let rgb = if edit.style.rgb == edit.runs[0].rgb {
                    run.rgb
                } else {
                    edit.style.rgb
                };
                let advance = run.rect.right() - run.origin.x;
                if value == run.text
                    && edit.style.font.is_none()
                    && size == run.size
                    && rgb == run.rgb
                    && shift.abs() <= 0.001
                {
                    continue;
                }
                bounds = bounds.union(run.rect);
                if value.is_empty() {
                    unsafe {
                        ok(FPDFPage_RemoveObject(self.h, obj), "문구 삭제 실패")?;
                        FPDFPageObj_Destroy(obj)
                    };
                    shift_indices.push(run.index);
                    shift -= advance;
                    continue;
                }
                let mut matrix = run.matrix;
                let origin = self.native(run.origin + vec2(shift, 0.));
                matrix.e = origin.x;
                matrix.f = origin.y;
                let mut replacement = edit.style.font.clone();
                if replacement.is_none() && value != run.text {
                    unsafe {
                        let changed = FPDFText_SetText(obj, wide(&value).as_ptr()) != 0;
                        let t = Text(checked(FPDFText_LoadPage(self.h), "문자 검사")?);
                        let actual = utf16_value(|p, n| FPDFTextObj_GetText(obj, t.0, p, n));
                        if !changed || actual.replace('\u{a0}', " ") != value.replace('\u{a0}', " ")
                        {
                            replacement = Some(default_font());
                        }
                    }
                }
                let new_obj = if let Some(path) = replacement {
                    let font = self.load_font(&path)?;
                    let style = Style {
                        size,
                        rgb,
                        font: None,
                    };
                    unsafe {
                        ok(FPDFPage_RemoveObject(self.h, obj), "문구 교체 실패")?;
                        FPDFPageObj_Destroy(obj)
                    };
                    self.insert_text(&value, &style, font, matrix, Some(index as usize))?;
                    checked(unsafe { FPDFPage_GetObject(self.h, index) }, "새 문구")?
                } else {
                    unsafe {
                        if size != run.size {
                            ok(FPDFTextObj_SetFontSize(obj, size), "글자 크기 변경 실패")?;
                        }
                        if rgb != run.rgb {
                            ok(
                                FPDFPageObj_SetFillColor(
                                    obj,
                                    rgb[0].into(),
                                    rgb[1].into(),
                                    rgb[2].into(),
                                    255,
                                ),
                                "색상 변경 실패",
                            )?;
                        }
                        if shift.abs() > 0.001 {
                            ok(FPDFPageObj_SetMatrix(obj, &matrix), "문구 위치 변경 실패")?;
                        }
                        obj
                    }
                };
                let (mut l, mut b, mut r, mut t) = (0., 0., 0., 0.);
                ok(
                    unsafe { FPDFPageObj_GetBounds(new_obj, &mut l, &mut b, &mut r, &mut t) },
                    "편집 문구 범위",
                )?;
                let rect = Rect::from_two_pos(self.display(l, b), self.display(r, t));
                bounds = bounds.union(rect);
                if run.matrix.b.abs() < 0.001 && run.matrix.c.abs() < 0.001 {
                    shift += rect.right() - (run.origin.x + shift) - advance;
                    ensure!(
                        !validate || rect.right() <= self.size.x.max(run.rect.right()) + 1.,
                        "텍스트가 페이지 폭을 넘습니다."
                    );
                }
            }
        }
        Ok(bounds)
    }
    pub fn add_image(&self, rect: Rect, image: &DynamicImage) -> Result<()> {
        let _guard = pdfium_lock();
        let mut img = image.to_rgba8();
        let (w, h) = img.dimensions();
        ensure!(
            w > 0 && h > 0 && w <= i32::MAX as u32 / 4,
            "이미지 크기를 확인하세요."
        );
        for p in img.pixels_mut() {
            p.0.swap(0, 2)
        }
        let o = self.native(rect.left_bottom());
        let r = self.native(rect.right_bottom());
        let t = self.native(rect.left_top());
        let m = Matrix {
            a: r.x - o.x,
            b: r.y - o.y,
            c: t.x - o.x,
            d: t.y - o.y,
            e: o.x,
            f: o.y,
        };
        unsafe {
            let bmp = Bitmap(checked(
                FPDFBitmap_CreateEx(w as i32, h as i32, 4, img.as_mut_ptr(), w as i32 * 4),
                "이미지 비트맵",
            )?);
            let mut obj = NewObject(checked(
                FPDFPageObj_NewImageObj(self.doc.handle),
                "이미지 개체",
            )?);
            let mut page = self.h;
            ok(
                FPDFImageObj_SetBitmap(&mut page, 1, obj.0, bmp.0),
                "이미지를 불러올 수 없습니다.",
            )?;
            ok(FPDFPageObj_SetMatrix(obj.0, &m), "이미지 위치 설정 실패")?;
            FPDFPage_InsertObject(self.h, obj.0);
            obj.0 = null_mut();
        }
        self.generate()
    }
}
pub fn default_font() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()))
        .join("Fonts/malgun.ttf")
}
fn split_edit(runs: &[Run], new: &str) -> Vec<String> {
    let old: Vec<char> = runs.iter().flat_map(|r| r.text.chars()).collect();
    let new: Vec<char> = new.chars().collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut pos = 0;
    let mut out = vec![];
    let mut inserted = false;
    for (i, r) in runs.iter().enumerate() {
        let end = pos + r.text.chars().count();
        let mut s = String::new();
        if pos < head {
            s.extend(&old[pos..end.min(head)])
        }
        if !inserted && (head < end || i + 1 == runs.len()) {
            s.extend(&new[head..new.len() - tail]);
            inserted = true
        }
        if end > old.len() - tail {
            s.extend(&old[pos.max(old.len() - tail)..end])
        }
        out.push(s);
        pos = end;
    }
    out
}
pub fn save_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut f = tempfile::NamedTempFile::new_in(parent)?;
    f.write_all(bytes)?;
    f.as_file().sync_all()?;
    f.persist(path).map_err(|e| anyhow!(e.error))?;
    Ok(())
}
