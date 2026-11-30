use crate::pdf::Document;
use anyhow::{ensure, Context, Result};
use eframe::egui::{pos2, Rect};
use image::{imageops, DynamicImage};
use lopdf::{
    content::{Content, Operation},
    dictionary, Object, Stream,
};

pub fn apply(bytes: &[u8], doc: &Document, index: usize, selection: Rect) -> Result<Vec<u8>> {
    let page = doc.page(index)?;
    let area = selection.intersect(Rect::from_min_size(pos2(0., 0.), page.size));
    ensure!(
        area.is_finite() && area.width() >= 2. && area.height() >= 2.,
        "블러 영역이 너무 작습니다."
    );
    // Approximately 216dpi for normal paper, with bounded memory on oversized pages.
    let factor = 3_f32.min(3072. / page.size.max_elem());
    let mut raster = page.render(factor)?;
    let (w, h) = raster.dimensions();
    let pixel = |p: f32, extent: f32, size: u32| p / extent * size as f32;
    let x0 = pixel(area.min.x, page.size.x, w)
        .floor()
        .clamp(0., w as f32) as u32;
    let y0 = pixel(area.min.y, page.size.y, h)
        .floor()
        .clamp(0., h as f32) as u32;
    let x1 = pixel(area.max.x, page.size.x, w).ceil().clamp(0., w as f32) as u32;
    let y1 = pixel(area.max.y, page.size.y, h).ceil().clamp(0., h as f32) as u32;
    let cut = imageops::crop_imm(&raster, x0, y0, x1 - x0, y1 - y0).to_image();
    let blur = imageops::fast_blur(&cut, (factor * 9.).max(2.));
    imageops::replace(&mut raster, &blur, x0 as i64, y0 as i64);
    let rgb = DynamicImage::ImageRgba8(raster).into_rgb8();

    // Use the displayed page's corners in native PDF space. This preserves the same page
    // reference (including bookmarks), crop boxes and rotations without a second rotation.
    let ll = page.native(pos2(0., page.size.y));
    let lr = page.native(pos2(page.size.x, page.size.y));
    let ul = page.native(pos2(0., 0.));
    let mut pdf = lopdf::Document::load_mem(bytes)?;
    let page_id = *pdf
        .get_pages()
        .get(&(u32::try_from(index)? + 1))
        .context("페이지 번호")?;
    let mut image = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => i64::from(w),
            "Height" => i64::from(h), "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        },
        rgb.into_raw(),
    );
    image.compress()?;
    let image_id = pdf.add_object(image);
    let contents = Content {
        operations: vec![
            Operation::new("q", vec![]),
            Operation::new(
                "cm",
                [
                    lr.x - ll.x,
                    lr.y - ll.y,
                    ul.x - ll.x,
                    ul.y - ll.y,
                    ll.x,
                    ll.y,
                ]
                .into_iter()
                .map(Object::Real)
                .collect(),
            ),
            Operation::new("Do", vec![Object::Name(b"BlurPage".to_vec())]),
            Operation::new("Q", vec![]),
        ],
    }
    .encode()?;
    let contents_id = pdf.add_object(Stream::new(dictionary! {}, contents));
    let dict = pdf.get_dictionary_mut(page_id)?;
    for key in [
        b"Annots".as_slice(),
        b"Thumb",
        b"Metadata",
        b"StructParents",
        b"PieceInfo",
        b"Group",
        b"AA",
    ] {
        dict.remove(key);
    }
    dict.set("Contents", contents_id);
    dict.set(
        "Resources",
        dictionary! { "XObject" => dictionary! { "BlurPage" => image_id } },
    );
    pdf.prune_objects();
    let mut result = Vec::new();
    pdf.save_to(&mut result)?;
    Ok(result)
}

pub fn verify(dir: &std::path::Path) -> Result<()> {
    use crate::{
        pdf::{Edit, Style},
        session::{BookmarkOp, Session},
    };
    use eframe::egui::vec2;
    let d = Document::blank()?;
    let edit = |s: &str, y| Edit {
        page: 0,
        runs: vec![],
        rect: Rect::from_min_size(pos2(37., y), vec2(380., 65.)),
        text: s.into(),
        style: Style {
            size: 34.,
            rgb: [12, 33, 75],
            font: None,
        },
    };
    d.page(0)?.edit(&edit("SAMPLE BLUR TEXT", 75.))?;
    d.page(0)?.edit(&edit("OUTSIDE AND VISIBLE", 470.))?;
    let other = Document::blank()?;
    other.page(0)?.edit(&edit("OTHER PAGE", 75.))?;
    d.import(&other, &[0])?;
    for turns in 0..4 {
        let mut source = d.bytes()?;
        if turns % 2 == 1 {
            let mut cropped = lopdf::Document::load_mem(&source)?;
            let id = cropped.get_pages()[&1];
            cropped.get_dictionary_mut(id)?.set(
                "CropBox",
                vec![20, 25, 560, 817]
                    .into_iter()
                    .map(Object::Integer)
                    .collect::<Vec<_>>(),
            );
            source.clear();
            cropped.save_to(&mut source)?;
        }
        let mut s = Session::open(source, None, String::new())?;
        if turns != 0 {
            s.apply(|d| {
                for _ in 0..turns {
                    d.rotate(0)?;
                }
                Ok(())
            })?;
        }
        s.bookmark(BookmarkOp::Add("Keep bookmark".into(), 0, None))?;
        let before = s.doc.page(0)?.render(1.)?;
        let page = s.doc.page(0)?;
        let layout = page.layout()?;
        let bounds = layout
            .runs
            .iter()
            .find(|r| r.text.contains("SAMPLE"))
            .context("테스트 문구")?
            .rect;
        let area = bounds.expand(4.);
        let page_size = page.size;
        let untouched = s.doc.page(1)?.render(1.)?;
        drop(page);
        let original = s.bytes().to_vec();
        s.blur(0, area)?;
        let out = dir.join(format!("blur-test-{turns}.pdf"));
        s.save(&out)?;
        let reopened = Document::open(std::fs::read(&out)?, "")?;
        ensure!(reopened.count() == 2 && reopened.bookmarks()[0].dest.as_ref().unwrap().page == 0);
        let p = reopened.page(0)?;
        ensure!(
            p.size == page_size && p.layout()?.glyphs.is_empty(),
            "블러 저장의 페이지 크기 및 텍스트 레이어"
        );
        ensure!(
            reopened.page(1)?.render(1.)? == untouched
                && !reopened.page(1)?.layout()?.glyphs.is_empty()
        );
        let after = p.render(1.)?;
        let mut inside = 0u64;
        let mut outside = 0u64;
        let mut distant = 0usize;
        for (x, y, a) in before.enumerate_pixels() {
            let b = after.get_pixel(x, y);
            let diff: u64 = a.0[..3]
                .iter()
                .zip(b.0)
                .map(|(&a, b)| u64::from(a.abs_diff(b)))
                .sum();
            let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
            if area.contains(p) {
                inside += diff;
            } else {
                outside += diff;
                if p.distance(area.center()) > 400. {
                    distant += usize::from(diff > 96);
                }
            }
        }
        ensure!(
            inside > 80_000 && outside < inside * 3 && distant < 5000,
            "블러 픽셀 및 나머지 화면: 회전 {turns}, {inside}/{outside}/{distant}"
        );
        if turns == 0 {
            after.save(
                dir.parent()
                    .context("블러 테스트 폴더")?
                    .join("synthetic-blur-preview.png"),
            )?;
        }
        s.undo(false)?;
        ensure!(s.bytes() == original && !s.doc.page(0)?.layout()?.glyphs.is_empty());
        s.undo(true)?;
        ensure!(s.doc.page(0)?.layout()?.glyphs.is_empty() && !s.dirty());
    }
    Ok(())
}
