use crate::pdf::{Document, Page};
use anyhow::{ensure, Result};
use std::{mem::size_of, ops::RangeInclusive, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::GlobalFree,
    Graphics::Gdi::*,
    Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW},
    UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::GetActiveWindow},
};

struct Dialog(PRINTDLGW);
impl Drop for Dialog {
    fn drop(&mut self) {
        unsafe {
            if !self.0.hDC.is_null() {
                DeleteDC(self.0.hDC);
            }
            if !self.0.hDevMode.is_null() {
                GlobalFree(self.0.hDevMode);
            }
            if !self.0.hDevNames.is_null() {
                GlobalFree(self.0.hDevNames);
            }
        }
    }
}

fn pages(count: usize, from: u16, to: u16, range: bool) -> RangeInclusive<usize> {
    if !range {
        return 0..=count - 1;
    }
    let from = usize::from(from).clamp(1, count) - 1;
    let to = usize::from(to).clamp(from + 1, count) - 1;
    from..=to
}

fn geometry(
    page: [f32; 2],
    area: [i32; 2],
    dpi: [i32; 2],
    limit: u32,
) -> Result<([i32; 4], [u32; 2])> {
    let [w, h] = area;
    let [dx, dy] = dpi.map(f64::from);
    let [pw, ph] = page.map(f64::from);
    ensure!(
        w > 0
            && h > 0
            && dx > 0.
            && dy > 0.
            && pw.is_finite()
            && ph.is_finite()
            && pw > 0.
            && ph > 0.,
        "프린터 용지 크기 또는 PDF 페이지 크기를 확인하세요."
    );
    // Fit to the printable area without stretching the physical aspect ratio.
    let factor = (f64::from(w) / dx / pw).min(f64::from(h) / dy / ph);
    let width = ((pw * factor * dx).round() as i32).clamp(1, w);
    let height = ((ph * factor * dy).round() as i32).clamp(1, h);
    let rate = dx.min(dy).min(f64::from(limit));
    let rw = pw * factor * rate;
    let rh = ph * factor * rate;
    // Limit one page to 96 MB of bitmap pixels, even on large-format drivers.
    let cap = (24_000_000. / (rw * rh))
        .sqrt()
        .min(8192. / rw.max(rh))
        .min(1.);
    Ok((
        [(w - width) / 2, (h - height) / 2, width, height],
        [
            (rw * cap).round().max(1.) as u32,
            (rh * cap).round().max(1.) as u32,
        ],
    ))
}

fn info(w: u32, h: u32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn draw(
    dc: HDC,
    page: &Page<'_>,
    rect: [i32; 4],
    raster: [u32; 2],
    monochrome: bool,
) -> Result<()> {
    let [x, y, w, h] = rect;
    let [rw, rh] = raster;
    let mut bgra = page.print_bitmap(raster)?.into_raw();
    if monochrome {
        grayscale(&mut bgra);
    }
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let header = info(rw, rh);
    let result = unsafe {
        StretchDIBits(
            dc,
            x,
            y,
            w,
            h,
            0,
            0,
            rw as i32,
            rh as i32,
            bgra.as_ptr().cast(),
            &header,
            DIB_RGB_COLORS,
            SRCCOPY,
        )
    };
    ensure!(result > 0, "페이지를 프린터에 전달하지 못했습니다.");
    Ok(())
}

struct Job {
    dc: HDC,
    pending: bool,
}
impl Drop for Job {
    fn drop(&mut self) {
        if self.pending {
            unsafe {
                AbortDoc(self.dc);
            }
        }
    }
}

pub fn print(doc: &Document, title: &str) -> Result<()> {
    let dpi_limit = doc.print_dpi()?;
    let count = doc.count();
    let mut dlg = Dialog(PRINTDLGW {
        lStructSize: size_of::<PRINTDLGW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        Flags: PD_RETURNDC
            | PD_NOSELECTION
            | PD_HIDEPRINTTOFILE
            | PD_USEDEVMODECOPIESANDCOLLATE
            | if count > usize::from(u16::MAX) {
                PD_NOPAGENUMS
            } else {
                0
            },
        nMinPage: 1,
        nMaxPage: count.min(usize::from(u16::MAX)) as u16,
        nFromPage: 1,
        nToPage: count.min(usize::from(u16::MAX)) as u16,
        nCopies: 1,
        ..Default::default()
    });
    if unsafe { PrintDlgW(&mut dlg.0) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        ensure!(
            code == 0,
            "Windows 인쇄 창을 열 수 없습니다. 설치된 프린터를 확인하세요. (0x{code:X})"
        );
        return Ok(());
    }
    let dc = dlg.0.hDC;
    ensure!(!dc.is_null(), "인쇄할 프린터가 선택되지 않았습니다.");
    let area = [HORZRES, VERTRES].map(|cap| unsafe { GetDeviceCaps(dc, cap as i32) });
    let dpi = [LOGPIXELSX, LOGPIXELSY].map(|cap| unsafe { GetDeviceCaps(dc, cap as i32) });
    let plan = pages(
        count,
        dlg.0.nFromPage,
        dlg.0.nToPage,
        dlg.0.Flags & PD_PAGENUMS != 0,
    );
    spool(doc, title, dc, area, dpi, dpi_limit, false, plan)
}

#[allow(clippy::too_many_arguments)]
fn spool(
    doc: &Document,
    title: &str,
    dc: HDC,
    area: [i32; 2],
    dpi: [i32; 2],
    dpi_limit: u32,
    monochrome: bool,
    mut plan: impl Iterator<Item = usize>,
) -> Result<()> {
    let first = plan
        .next()
        .ok_or_else(|| anyhow::anyhow!("인쇄할 페이지가 없습니다."))?;
    let geometry_for = |index| -> Result<_> {
        let page = doc.page(index)?;
        let (rect, raster) = geometry([page.size.x, page.size.y], area, dpi, dpi_limit)?;
        Ok((page, rect, raster))
    };
    let _ = geometry_for(first)?;
    let title: Vec<u16> = title
        .encode_utf16()
        .filter(|&c| c != 0)
        .chain([0])
        .collect();
    let desc = DOCINFOW {
        cbSize: size_of::<DOCINFOW>() as i32,
        lpszDocName: title.as_ptr(),
        ..Default::default()
    };
    ensure!(
        unsafe { StartDocW(dc, &desc) } > 0,
        "인쇄 작업을 시작하지 못했습니다."
    );
    let mut job = Job { dc, pending: true };
    for index in std::iter::once(first).chain(plan) {
        let page_number = index + 1;
        let (page, rect, raster) = geometry_for(index)?;
        ensure!(
            unsafe { StartPage(dc) } > 0,
            "{page_number}페이지 인쇄를 시작하지 못했습니다."
        );
        draw(dc, &page, rect, raster, monochrome)?;
        ensure!(
            unsafe { EndPage(dc) } > 0,
            "{page_number}페이지 인쇄를 완료하지 못했습니다."
        );
    }
    ensure!(
        unsafe { EndDoc(dc) } > 0,
        "인쇄 작업을 완료하지 못했습니다."
    );
    job.pending = false;
    Ok(())
}

pub(crate) fn grayscale(rgb: &mut [u8]) {
    for p in rgb.chunks_exact_mut(4) {
        let value = ((u32::from(p[0]) * 54 + u32::from(p[1]) * 183 + u32::from(p[2]) * 19 + 128)
            >> 8) as u8;
        p[..3].fill(value);
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().filter(|&c| c != 0).chain([0]).collect()
}

pub(crate) fn printers() -> Vec<String> {
    use windows_sys::Win32::Graphics::Printing::*;
    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let (mut size, mut count) = (0, 0);
    unsafe {
        EnumPrintersW(
            flags,
            std::ptr::null(),
            4,
            null_mut(),
            0,
            &mut size,
            &mut count,
        );
    }
    let mut names = Vec::new();
    if size > 0 && size <= 2_000_000 {
        let mut storage = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        let content = storage.as_mut_ptr().cast::<u8>();
        let allocated = storage.len() * size_of::<usize>();
        if unsafe {
            EnumPrintersW(
                flags,
                std::ptr::null(),
                4,
                content,
                size,
                &mut size,
                &mut count,
            )
        } != 0
            && (count as usize) <= allocated / size_of::<PRINTER_INFO_4W>()
        {
            let entries = unsafe {
                std::slice::from_raw_parts(content.cast::<PRINTER_INFO_4W>(), count as usize)
            };
            for entry in entries {
                let ptr = entry.pPrinterName;
                if ptr.is_null() {
                    continue;
                }
                let addr = ptr as usize;
                let start = content as usize;
                if addr < start || addr - start >= allocated || addr % 2 != 0 {
                    continue;
                }
                let slice =
                    unsafe { std::slice::from_raw_parts(ptr, (allocated - (addr - start)) / 2) };
                let name = String::from_utf16_lossy(
                    &slice[..slice.iter().position(|&c| c == 0).unwrap_or(slice.len())],
                );
                if !name.is_empty() && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    names.sort_by_cached_key(|name| name.to_lowercase());
    let mut chars = 0;
    unsafe {
        GetDefaultPrinterW(null_mut(), &mut chars);
    }
    if chars > 0 && chars < 32768 {
        let mut buf = vec![0u16; chars as usize];
        if unsafe { GetDefaultPrinterW(buf.as_mut_ptr(), &mut chars) } != 0 {
            let name = String::from_utf16_lossy(
                &buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())],
            );
            if !name.is_empty() {
                names.retain(|n| n != &name);
                names.insert(0, name);
            }
        }
    }
    names
}

#[derive(Clone, Copy)]
pub(crate) struct Sheet {
    pub size: [f32; 2],
    pub area: [i32; 2],
    pub dpi: [i32; 2],
    pub origin: [f32; 2],
    pub color: bool,
}
impl Sheet {
    pub(crate) fn example(landscape: bool) -> Self {
        let area = if landscape { [825, 577] } else { [577, 825] };
        let size = if landscape {
            [842., 595.]
        } else {
            [595., 842.]
        };
        Self {
            size,
            area,
            dpi: [72, 72],
            origin: [9., 9.],
            color: true,
        }
    }
    pub(crate) fn fit_points(self, size: [f32; 2]) -> Result<[f32; 4]> {
        let ([x, y, w, h], _) = geometry(size, self.area, self.dpi, 300)?;
        let to_pt = |value: i32, axis| (value as f32) * 72. / (self.dpi[axis] as f32);
        Ok([
            self.origin[0] + to_pt(x, 0),
            self.origin[1] + to_pt(y, 1),
            to_pt(w, 0),
            to_pt(h, 1),
        ])
    }
}
struct Printer(HDC);
impl Drop for Printer {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.0);
        }
    }
}
impl Printer {
    fn open(name: &str, landscape: bool, monochrome: bool) -> Result<Self> {
        use windows_sys::Win32::Graphics::Printing::*;
        let name = wide(name);
        let mut handle = PRINTER_HANDLE::default();
        ensure!(
            unsafe { OpenPrinterW(name.as_ptr(), &mut handle, std::ptr::null()) } != 0,
            "선택한 프린터에 연결할 수 없습니다."
        );
        struct Handle(PRINTER_HANDLE);
        impl Drop for Handle {
            fn drop(&mut self) {
                unsafe {
                    ClosePrinter(self.0);
                }
            }
        }
        let printer = Handle(handle);
        let size = unsafe {
            DocumentPropertiesW(
                null_mut(),
                printer.0,
                name.as_ptr(),
                null_mut(),
                std::ptr::null(),
                0,
            )
        };
        ensure!(
            size as i64 >= size_of::<DEVMODEW>() as i64 && size <= 1_048_576,
            "프린터 설정을 읽을 수 없습니다."
        );
        let mut input = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        let mut output = input.clone();
        let source = input.as_mut_ptr().cast::<DEVMODEW>();
        let result = output.as_mut_ptr().cast::<DEVMODEW>();
        ensure!(
            unsafe {
                DocumentPropertiesW(
                    null_mut(),
                    printer.0,
                    name.as_ptr(),
                    source,
                    std::ptr::null(),
                    DM_OUT_BUFFER,
                )
            } == 1,
            "프린터의 기본 설정을 읽을 수 없습니다."
        );
        unsafe {
            (*source).dmFields |= DM_ORIENTATION;
            (*source).Anonymous1.Anonymous1.dmOrientation = if landscape {
                DMORIENT_LANDSCAPE
            } else {
                DMORIENT_PORTRAIT
            } as i16;
            if (*source).dmFields & DM_COPIES != 0 {
                // Copy interleaving is done in our spool loop, not by both app and driver.
                (*source).Anonymous1.Anonymous1.dmCopies = 1;
            }
            if (*source).dmFields & DM_COLOR != 0 {
                (*source).dmColor = if monochrome {
                    DMCOLOR_MONOCHROME
                } else {
                    DMCOLOR_COLOR
                };
            }
        }
        ensure!(
            unsafe {
                DocumentPropertiesW(
                    null_mut(),
                    printer.0,
                    name.as_ptr(),
                    result,
                    source,
                    DM_IN_BUFFER | DM_OUT_BUFFER,
                )
            } == 1,
            "이 프린터에서 선택한 인쇄 설정을 적용할 수 없습니다."
        );
        let dc = unsafe { CreateDCW(std::ptr::null(), name.as_ptr(), std::ptr::null(), result) };
        ensure!(!dc.is_null(), "프린터를 준비하지 못했습니다.");
        Ok(Self(dc))
    }
    fn sheet(&self) -> Result<Sheet> {
        let c = |cap| unsafe { GetDeviceCaps(self.0, cap as i32) };
        let area = [c(HORZRES), c(VERTRES)];
        let dpi = [c(LOGPIXELSX), c(LOGPIXELSY)];
        ensure!(
            area.iter().all(|&v| v > 0) && dpi.iter().all(|&v| v > 0),
            "프린터 용지 영역을 읽을 수 없습니다."
        );
        let physical = [c(PHYSICALWIDTH), c(PHYSICALHEIGHT)];
        let margins = [c(PHYSICALOFFSETX).max(0), c(PHYSICALOFFSETY).max(0)];
        let origin = std::array::from_fn(|i| margins[i] as f32 * 72. / dpi[i] as f32);
        let size = std::array::from_fn(|i| {
            physical[i].max(area[i].saturating_add(margins[i])) as f32 * 72. / dpi[i] as f32
        });
        let color = c(NUMCOLORS) != 2;
        Ok(Sheet {
            size,
            area,
            dpi,
            origin,
            color,
        })
    }
}

pub(crate) fn sheet(name: &str, landscape: bool, monochrome: bool) -> Result<Sheet> {
    Printer::open(name, landscape, monochrome)?.sheet()
}

pub(crate) fn configured(
    doc: &Document,
    title: &str,
    device: &str,
    landscape: bool,
    monochrome: bool,
    copies: u32,
    pages: &[usize],
) -> Result<()> {
    ensure!(
        copies >= 1 && copies <= 999 && !pages.is_empty() && pages.iter().all(|&i| i < doc.count()),
        "인쇄 페이지 또는 매수를 확인하세요."
    );
    let dpi_limit = doc.print_dpi()?;
    let printer = Printer::open(device, landscape, monochrome)?;
    let sheet = printer.sheet()?;
    spool(
        doc,
        title,
        printer.0,
        sheet.area,
        sheet.dpi,
        dpi_limit,
        monochrome || !sheet.color,
        (0..copies).flat_map(|_| pages.iter().copied()),
    )
}
pub(crate) fn verify(doc: &Document) -> Result<()> {
    ensure!(pages(6, 2, 4, true).collect::<Vec<_>>() == [1, 2, 3]);
    ensure!(pages(6, 2, 4, false).collect::<Vec<_>>() == [0, 1, 2, 3, 4, 5]);
    let (rect, raster) = geometry([600., 800.], [600, 800], [96, 96], 300)?;
    ensure!((rect, raster) == ([0, 0, 600, 800], [600, 800]));
    let (rect, raster) = geometry([800., 600.], [600, 800], [96, 96], 300)?;
    ensure!((rect, raster) == ([0, 175, 600, 450], [600, 450]));
    let (rect, raster) = geometry([500., 500.], [600, 600], [300, 600], 150)?;
    ensure!(rect == [150, 0, 300, 600] && raster == [150, 150]);
    let page = doc.page(0)?;
    let dc = unsafe { CreateCompatibleDC(null_mut()) };
    ensure!(!dc.is_null());
    struct TestDc(HDC);
    impl Drop for TestDc {
        fn drop(&mut self) {
            unsafe {
                DeleteDC(self.0);
            }
        }
    }
    let _dc = TestDc(dc);
    let mut pixels = null_mut();
    let bitmap = unsafe {
        CreateDIBSection(
            dc,
            &info(900, 1200),
            DIB_RGB_COLORS,
            &mut pixels,
            null_mut(),
            0,
        )
    };
    ensure!(!bitmap.is_null() && !pixels.is_null());
    let prior = unsafe { SelectObject(dc, bitmap) };
    let draw_result = (|| -> Result<()> {
        let (rect, raster) = geometry([page.size.x, page.size.y], [900, 1200], [96, 96], 300)?;
        draw(dc, &page, rect, raster, false)?;
        unsafe {
            GdiFlush();
        }
        let [x, y, w, h] = rect.map(|v| v as usize);
        let data = unsafe { std::slice::from_raw_parts(pixels.cast::<u8>(), 900 * 1200 * 4) };
        let light = |px: &[u8]| px[..3].iter().all(|&v| v > 235);
        let dark = |px: &[u8]| px[..3].iter().all(|&v| v < 230);
        let area = (y..y + h)
            .flat_map(|row| data[(row * 900 + x) * 4..(row * 900 + x + w) * 4].chunks_exact(4));
        ensure!(
            area.clone().any(light) && area.clone().any(dark),
            "인쇄용 GDI 비트맵: 배경 {}, 본문 {}, 범위 {:?}",
            area.clone().filter(|p| light(p)).count(),
            area.clone().filter(|p| dark(p)).count(),
            rect
        );
        Ok(())
    })();
    unsafe {
        SelectObject(dc, prior);
        DeleteObject(bitmap);
    }
    draw_result?;
    Ok(())
}
