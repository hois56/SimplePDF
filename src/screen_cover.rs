//! Display-only shortcut for print covers assembled from many oversampled CMYK tiles.
//! No rewritten streams are ever used by Session, saving, printing or export.
use crate::{pdf::Document, pictures};
use anyhow::{ensure, Context, Result};
use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use flate2::{Decompress, FlushDecompress, Status};
use image::RgbaImage;
use lopdf::{Object, ObjectId, Stream};
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc};

pub(crate) const LONG_EDGE: usize = 5600;

pub(crate) struct Cover {
    pub source: Arc<Vec<u8>>,
    pub ready: Option<crate::render_worker::RenderedPage>,
}

pub(crate) fn candidate(data: &[u8]) -> bool {
    (4_000_000..=256_000_000).contains(&data.len())
        && memchr::memmem::find_iter(&data[..data.len().min(8 << 20)], b"/DeviceCMYK")
            .take(8)
            .count()
            == 8
}

struct Tile {
    id: ObjectId,
    src: [u32; 2],
    dst: [u32; 2],
}

// Keep the CMYK samples as four independent channels. PDFium still handles all
// color conversion, vector artwork, clipping, text and composition.
fn reduce(tile: &Tile, stream: &Stream) -> Result<Vec<u8>> {
    let [w, h] = tile.src;
    let size = w as usize * h as usize * 4;
    let mut raw = Vec::with_capacity(size + 1);
    let status =
        Decompress::new(true).decompress_vec(&stream.content, &mut raw, FlushDecompress::Finish)?;
    ensure!(
        status == Status::StreamEnd && raw.len() == size,
        "CMYK stream length"
    );
    let source = RgbaImage::from_raw(w, h, raw).context("CMYK tile")?;
    let mut out = RgbaImage::new(tile.dst[0], tile.dst[1]);
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Box))
        .use_alpha(false);
    Resizer::new().resize(&source, &mut out, &options)?;
    Ok(out.into_raw())
}

pub(crate) fn prepare(
    data: Arc<Vec<u8>>,
    target: std::sync::mpsc::Receiver<(eframe::egui::Vec2, usize)>,
) -> Result<Cover> {
    let doc = Document::open(data, "")?;
    ensure!(!doc.encrypted() && doc.extractable(), "protected PDF");
    let page = doc.page(0)?;
    let size = page.size;
    let bytes = doc.extract(&[0])?;
    ensure!(bytes.len() <= 96 << 20, "cover too large");
    let mut cover = lopdf::Document::load_mem(&bytes)?;
    let page_id = *cover.get_pages().get(&1).context("cover page")?;
    ensure!(
        !cover.get_dictionary(page_id)?.has(b"Annots"),
        "interactive page"
    );
    let scale = LONG_EDGE as f32 / size.max_elem();
    let mut placements: HashMap<ObjectId, [u32; 2]> = HashMap::new();
    for pic in pictures::placements(&cover, 0, &page)? {
        if let Some(id) = pic.image_id {
            let extent = pic.size() * scale;
            let dims = placements.entry(id).or_default();
            for (d, n) in dims.iter_mut().zip([extent.x, extent.y]) {
                ensure!(n.is_finite() && n > 0., "invalid placement");
                *d = (*d).max(n.ceil() as u32).max(2);
            }
        }
    }
    drop(page);
    drop(doc);
    let mut tiles = vec![];
    let mut input_pixels = 0;
    for (id, mut dst) in placements {
        let s = cover.get_object(id)?.as_stream()?;
        let dict = &s.dict;
        if dict.get(b"ColorSpace").and_then(Object::as_name).ok() != Some(b"DeviceCMYK")
            || dict.get(b"BitsPerComponent").and_then(Object::as_i64).ok() != Some(8)
            || dict.get(b"Filter").and_then(Object::as_name).ok() != Some(b"FlateDecode")
            || dict.iter().any(|(key, _)| {
                !matches!(
                    key.as_slice(),
                    b"Type"
                        | b"Subtype"
                        | b"Width"
                        | b"Height"
                        | b"ColorSpace"
                        | b"BitsPerComponent"
                        | b"Length"
                        | b"Filter"
                )
            })
        {
            continue;
        }
        let w = u32::try_from(dict.get(b"Width")?.as_i64()?)?;
        let h = u32::try_from(dict.get(b"Height")?.as_i64()?)?;
        let area = u64::from(w) * u64::from(h);
        if !(65536..=4_000_000).contains(&area) || w.max(h) > 8192 {
            continue;
        }
        dst = [dst[0].min(w), dst[1].min(h)];
        if u64::from(dst[0]) * u64::from(dst[1]) * 2 >= area {
            continue;
        }
        input_pixels += area;
        tiles.push(Tile {
            id,
            src: [w, h],
            dst,
        });
    }
    ensure!(
        (12_000_000..=320_000_000).contains(&input_pixels) && tiles.len() <= 512,
        "tile budget"
    );
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(2, |n| n.get().min(8)))
        .build()?;
    let samples = pool.install(|| {
        tiles
            .par_iter()
            .map(|t| reduce(t, cover.get_object(t.id)?.as_stream()?))
            .collect::<Result<Vec<_>>>()
    })?;
    for (tile, raw) in tiles.iter().zip(samples) {
        let s = cover.get_object_mut(tile.id)?.as_stream_mut()?;
        s.dict.set("Width", i64::from(tile.dst[0]));
        s.dict.set("Height", i64::from(tile.dst[1]));
        s.set_plain_content(raw);
    }
    let mut out = vec![];
    cover.save_to(&mut out)?;
    let source = Arc::new(out);
    let display = Document::open(source.clone(), "")?;
    ensure!(display.page_size(0)? == size, "cover mismatch");
    // Render during window initialization or while the preceding tab is still visible.
    let mut ready = None;
    if let Ok((bounds, max_side)) = target.recv_timeout(std::time::Duration::from_millis(750)) {
        ensure!(
            bounds.is_finite() && bounds.min_elem() > 0.,
            "invalid display bounds"
        );
        use crate::pdf::{base_raster_dimensions, ScreenRaster};
        let fit = (bounds / size).min_elem();
        let pixels = base_raster_dimensions((size * fit).round(), max_side);
        let request = ScreenRaster::full_page(0, pixels);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        if let Some((image, _)) = display.screen_step(request, deadline)? {
            ready = Some(crate::render_worker::RenderedPage {
                request,
                image: crate::render_worker::color_image(image),
                links: display.cached_page_links(0),
                page_size: Some(size),
            });
        }
    }
    Ok(Cover { source, ready })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::ZlibEncoder, Compression};
    use std::io::Write;

    fn stream(samples: &[u8]) -> Stream {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(samples).unwrap();
        Stream::new(lopdf::Dictionary::new(), z.finish().unwrap())
    }

    #[test]
    fn black_channel_is_ink_not_opacity() {
        let tile = Tile {
            id: (1, 0),
            src: [2, 2],
            dst: [1, 1],
        };
        let samples = [0, 20, 40, 200, 200, 80, 160, 0].repeat(2);
        assert_eq!(
            reduce(&tile, &stream(&samples)).unwrap(),
            [100, 50, 100, 100]
        );
    }

    #[test]
    fn bad_tile_size_falls_back_to_original_pdf() {
        let tile = Tile {
            id: (1, 0),
            src: [2, 2],
            dst: [1, 1],
        };
        for bad_len in [0, 15, 17, 4096] {
            assert!(reduce(&tile, &stream(&vec![42; bad_len])).is_err());
        }
        let mut damaged = stream(&[0; 16]);
        damaged.content.pop();
        assert!(reduce(&tile, &damaged).is_err());
    }
}
