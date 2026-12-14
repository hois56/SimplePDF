use crate::pdf::{Destination, Document, ScreenRaster};
use eframe::egui::{self, ColorImage, Rect};
use std::{
    collections::HashSet,
    sync::{mpsc, Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct RenderJob {
    pub request: ScreenRaster,
    pub urgent: bool,
}

pub(crate) struct RenderedPage {
    pub request: ScreenRaster,
    pub image: ColorImage,
    pub page_size: Option<egui::Vec2>,
    pub links: Option<Vec<(Rect, Destination)>>,
}

pub(crate) fn color_image(bitmap: image::RgbaImage) -> ColorImage {
    let size = [bitmap.width() as usize, bitmap.height() as usize];
    // Opaque white background, reversed byte order in PDFium. Transfer the
    // allocation directly when its size and alignment match egui's Color32.
    let pixels = bytemuck::allocation::try_cast_vec(bitmap.into_raw())
        .unwrap_or_else(|(_, raw)| ColorImage::from_rgba_premultiplied(size, &raw).pixels);
    ColorImage { size, pixels }
}

struct WorkerState {
    queue: Vec<RenderJob>,
    sent: HashSet<ScreenRaster>,
    pending_bytes: usize,
    shutdown: bool,
}

pub(crate) struct RenderWorker {
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    rx: mpsc::Receiver<RenderedPage>,
    sizes: mpsc::Receiver<Vec<(usize, egui::Vec2)>>,
}

impl RenderWorker {
    pub(crate) fn spawn(
        bytes: Arc<Vec<u8>>,
        password: String,
        ctx: egui::Context,
        cover: Option<Arc<Vec<u8>>>,
    ) -> Self {
        let shared = Arc::new((
            Mutex::new(WorkerState {
                queue: Vec::new(),
                sent: HashSet::new(),
                pending_bytes: 0,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (tx, rx) = mpsc::channel();
        let (geometry, sizes) = mpsc::channel();
        let worker_shared = shared.clone();
        // Only this thread owns its PDFium documents. On cancellation it frees
        // them itself, independently of the next tab or the window teardown.
        let _ = std::thread::Builder::new()
            .name("simplepdf-render".into())
            .spawn(move || worker_loop(bytes, password, ctx, worker_shared, tx, cover, geometry))
            .ok();
        Self { shared, rx, sizes }
    }

    pub(crate) fn take_sizes(&self) -> Vec<(usize, egui::Vec2)> {
        self.sizes.try_recv().unwrap_or_default()
    }

    pub(crate) fn set_plan(&self, jobs: Vec<RenderJob>) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if st.queue != jobs {
            st.queue = jobs;
            if !st.queue.is_empty() {
                cv.notify_one();
            }
        }
    }

    pub(crate) fn clear_plan(&self) {
        let (lock, _) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.queue.clear();
        st.sent.clear();
    }

    pub(crate) fn drain_results(&self) -> Vec<RenderedPage> {
        let mut out = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            out.push(item);
        }
        if !out.is_empty() {
            let (lock, _) = &*self.shared;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            for item in &out {
                st.pending_bytes -= item.image.pixels.len() * 4;
                st.queue.retain(|j| j.request != item.request);
                st.sent.remove(&item.request);
            }
            self.shared.1.notify_one();
        }
        out
    }

    pub(crate) fn wait_for_result(&self, timeout: Duration) -> Option<RenderedPage> {
        let item = self.rx.recv_timeout(timeout).ok()?;
        let (lock, _) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.pending_bytes -= item.image.pixels.len() * 4;
        st.queue.retain(|j| j.request != item.request);
        st.sent.remove(&item.request);
        self.shared.1.notify_one();
        Some(item)
    }
}

impl Drop for RenderWorker {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.shared;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.shutdown = true;
            st.queue.clear();
            cv.notify_all();
        }
    }
}

fn worker_loop(
    bytes: Arc<Vec<u8>>,
    password: String,
    ctx: egui::Context,
    shared: Arc<(Mutex<WorkerState>, Condvar)>,
    tx: mpsc::Sender<RenderedPage>,
    cover: Option<Arc<Vec<u8>>>,
    geometry: mpsc::Sender<Vec<(usize, egui::Vec2)>>,
) {
    let Ok(doc) = Document::open(bytes, &password) else {
        return;
    };
    // Fetch inexpensive geometry before image decoding can hold PDFium's lock.
    // Bound this for exceptionally long or remote documents.
    let mut sizes = Vec::new();
    let start = Instant::now();
    for i in 0..doc.count().min(512) {
        if let Ok(size) = doc.page_size(i) {
            sizes.push((i, size));
        }
        if start.elapsed() > Duration::from_millis(12) {
            break;
        }
    }
    let _ = geometry.send(sizes);
    let cover = cover.and_then(|b| Document::open(b, "").ok());
    let (lock, cv) = &*shared;
    loop {
        let job = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if st.shutdown {
                    return;
                }
                if let Some(next) = st.queue.iter().copied().find(|job| {
                    !st.sent.contains(&job.request)
                        && (job.urgent
                            || st.pending_bytes == 0
                            || (job.request.is_preview() && st.pending_bytes < 160 << 20))
                }) {
                    break next;
                }
                st = cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        };

        let slice_ms = if job.urgent { 12 } else { 6 };
        let deadline = Instant::now() + Duration::from_millis(slice_ms);
        let mut raster = job.request;
        let mut page_size = None;
        if raster.is_preview() {
            let Ok(size) = doc.page_size(raster.page) else {
                lock.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .sent
                    .insert(job.request);
                continue;
            };
            page_size = Some(size);
            raster.pixels = raster.preview_pixels(size);
            raster.full = raster.pixels;
        }
        let display = cover
            .as_ref()
            .filter(|_| {
                raster.page == 0
                    && raster.full[0].max(raster.full[1]) <= crate::screen_cover::LONG_EDGE
            })
            .unwrap_or(&doc);
        match display.screen_step(raster, deadline) {
            Ok(Some((bitmap, _cpu_time))) => {
                let links = if raster.is_tile() || raster.is_preview() {
                    None
                } else {
                    display.cached_page_links(job.request.page)
                };
                let image = color_image(bitmap);
                {
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if st.shutdown {
                        return;
                    }
                    if !st.queue.iter().any(|j| j.request == job.request) {
                        continue;
                    }
                    st.pending_bytes += image.pixels.len() * 4;
                    st.sent.insert(job.request);
                }
                if tx
                    .send(RenderedPage {
                        request: job.request,
                        image,
                        page_size,
                        links,
                    })
                    .is_err()
                {
                    return;
                }
                ctx.request_repaint();
            }
            Ok(None) => {
                // Progressive render suspended in multi-slot pool; yield so higher-priority
                // pages or UI thread operations can run without lag.
                std::thread::yield_now();
            }
            Err(_) => {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.sent.insert(job.request);
            }
        }
    }
}
