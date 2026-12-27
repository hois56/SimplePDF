#![windows_subsystem = "windows"]
mod app;
mod blur;
mod export;
mod ffi;
mod fonts;
mod forms;
mod hwpx;
mod hwpx_editor;
mod instance;
mod ocr;
mod page_panel;
mod pdf;
mod pictures;
mod print_ui;
mod printing;
mod render_worker;
mod screen_cover;
mod security;
mod session;
mod tables;
mod toolbar;
mod updater;
mod verify;
use anyhow::{Context, Result};
use std::{io::Read, path::PathBuf};
const INITIAL_SIZE: [f32; 2] = [1150., 790.];

fn run() -> Result<()> {
    let started = std::time::Instant::now();
    let mut updated = false;
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .filter(|a| {
            if a == "--updated" {
                updated = true;
                false
            } else {
                true
            }
        })
        .collect();
    let reading = args.first().is_some_and(|s| s == "--reading-check");
    if reading || args.first().is_some_and(|s| s == "--wheel-check") {
        return app::verify_document_wheel(
            std::path::Path::new(args.get(1).context("PDF")?),
            std::path::Path::new(args.get(2).context("report")?),
            reading,
            args.get(3).map(std::path::Path::new),
        );
    }
    if args.first().is_some_and(|s| s == "--to-pdf") {
        anyhow::ensure!(args.len() == 2, "PDF로 변환할 문서 하나를 선택하세요.");
        return export::office_beside_source(std::path::Path::new(&args[1]));
    }
    if args.first().is_some_and(|s| s == "--self-test") {
        return verify::run(&PathBuf::from(args.get(1).context("검증 폴더")?));
    }
    if args.first().is_some_and(|s| s == "--convert") {
        anyhow::ensure!(args.len() >= 5, "변환 인수 누락");
        let kind = args[1].to_string_lossy();
        let input = PathBuf::from(&args[2]);
        let output = PathBuf::from(&args[3]);
        let result = (|| -> Result<()> {
            if kind == "office" {
                return export::office(&input, &output);
            }
            let mut pw = String::new();
            std::io::stdin().take(65536).read_to_string(&mut pw)?;
            let d = pdf::Document::open(std::fs::read(input)?, &pw)?;
            let pages = session::pages(&args[4].to_string_lossy(), d.count())?;
            match kind.as_ref() {
                "docx" => export::word(&d, &pages, &output),
                "xlsx" => export::excel(&d, &pages, &output),
                "pdf" => pdf::save_atomic(&output, &d.extract(&pages)?),
                "jpg" | "png" => export::image_pages(&d, &pages, &output, kind == "jpg"),
                _ => anyhow::bail!("지원하지 않는 형식"),
            }
        })();
        if let (Err(e), Some(path)) = (&result, args.get(5)) {
            let _ = std::fs::write(path, format!("{e:#}"));
        }
        return result;
    }
    let workspace_smoke = args.first().is_some_and(|s| s == "--ui-workspace-check");
    let wheel_smoke = args.first().is_some_and(|s| s == "--ui-wheel-check");
    let zoom_smoke = wheel_smoke || args.first().is_some_and(|s| s == "--ui-zoom-check");
    let smoke = zoom_smoke || workspace_smoke || args.first().is_some_and(|s| s == "--ui-check");
    let (inbox, paths) = if smoke {
        let paths = args
            .get(1)
            .into_iter()
            .chain(args.iter().skip(3))
            .map(PathBuf::from)
            .collect();
        (None, paths)
    } else {
        let paths = args.iter().map(PathBuf::from).collect();
        let Some((inbox, paths)) = instance::Inbox::launch(paths)? else {
            return Ok(());
        };
        (Some(inbox), paths)
    };
    let shot = if smoke {
        Some(PathBuf::from(args.get(2).context("화면 검증 이미지")?))
    } else {
        None
    };
    let preload = app::App::preload_first(&paths);
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../icon_pdf_preview.png"))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("SimplePDF")
            .with_inner_size(INITIAL_SIZE)
            .with_min_inner_size([700., 360.])
            .with_decorations(false)
            .with_icon(icon),
        ..Default::default()
    };
    let probe =
        zoom_smoke.then(|| std::rc::Rc::new(verify::NativeTimings::new(started, wheel_smoke)));
    let timings = probe.clone();
    eframe::run_native(
        "SimplePDF",
        options,
        Box::new(move |cc| {
            let mut app = app::App::new(cc, paths).with_preload(preload);
            if let Some(inbox) = inbox {
                inbox.watch(cc.egui_ctx.clone());
                app.inbox = Some(inbox);
                app.updater = Some(updater::Updater::new(updated));
            }
            Ok(match shot {
                Some(output) => Box::new(verify::WindowCheck::new(
                    app,
                    output,
                    workspace_smoke,
                    probe,
                )) as Box<dyn eframe::App>,
                None => Box::new(app),
            })
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    if let Some(timings) = timings {
        timings.finish(std::path::Path::new(&args[2]))?;
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        if std::env::args_os().nth(1).is_some_and(|a| {
            a == "--reading-check"
                || a == "--wheel-check"
                || a == "--ui-zoom-check"
                || a == "--ui-wheel-check"
                || a == "--convert"
                || a == "--self-test"
                || a == "--ui-workspace-check"
        }) {
            eprintln!("{e:#}");
        } else {
            rfd::MessageDialog::new()
                .set_title("SimplePDF")
                .set_description(format!("{e:#}"))
                .show();
        }
        std::process::exit(1)
    }
}
