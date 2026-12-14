// The short wheel test uses an intentionally fixed 500 ms warm-up. This
// companion starts immediately and exercises cold jumps, zoom and panning.
fn verify_reading(
    app: &mut App,
    ctx: &egui::Context,
    report: &Path,
    second: Option<&Path>,
    mut tick: impl FnMut(&mut App, f32) -> FullOutput,
) -> Result<()> {
    let mut out = std::fs::File::create(report)?;
    let n = app.tabs[0].count();
    let ppp = ctx.pixels_per_point();
    writeln!(
        out,
        "pages={n} ppp={ppp} max_texture_side={}",
        ctx.input(|i| i.max_texture_side)
    )?;
    let mut sample = |app: &mut App, name: &str, zoom: f32, delta: f32| -> Result<()> {
        if name == "settled_300" {
            // Simulate reading for two seconds before the first zoom on a fresh page.
            let idle = Instant::now();
            while idle.elapsed() < Duration::from_secs(2) {
                tick(app, 0.);
                std::thread::sleep(Duration::from_millis(8));
            }
        }
        let start = Instant::now();
        if app.tabs[0].zoom != zoom {
            app.tabs[0].change_zoom(zoom);
        }
        let mut first = true;
        let mut drawn = None;
        let mut ui_max = Duration::ZERO;
        let mut initial = [0, 0];
        loop {
            let frame_start = Instant::now();
            let output = tick(app, if first { delta } else { 0. });
            ui_max = ui_max.max(frame_start.elapsed());
            let tab = &app.tabs[0];
            ensure!(tab.error.is_empty(), "{}", tab.error);
            let id = tab.page;
            let paint = |tex: &TextureHandle| {
                output.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Mesh(m) if m.texture_id == tex.id() => Some(m.calc_bounds()),
                    _ => None,
                })
            };
            let body = tab.surfaces.get(&id).or_else(|| tab.previews.get(&id));
            let rect = body.and_then(paint);
            if let Some(r) = rect {
                drawn.get_or_insert(start.elapsed());
                let mut resolution = body.unwrap().size();
                if let Some(tile) = tab.detail_tiles.get(&id) {
                    if paint(&tile.texture)
                        .is_some_and(|t| t.expand(1.).contains_rect(r.intersect(tab.view)))
                    {
                        resolution = tile.full;
                    }
                }
                if first {
                    initial = resolution;
                }
                let extent = r.size() * ppp;
                let native = resolution[0] + 2 >= extent.x.round() as usize
                    && resolution[1] + 2 >= extent.y.round() as usize;
                if native || (zoom > 1.5 && start.elapsed() > Duration::from_secs(4)) {
                    writeln!(out, "{name} page={} first_px={initial:?} displayed_px={:.0}x{:.0} body_ms={:.2} native={} wait_ms={:.2} ui_max_ms={:.2} final_px={resolution:?}",
                        id + 1, extent.x, extent.y, drawn.unwrap().as_secs_f64()*1000.,
                        native, start.elapsed().as_secs_f64()*1000., ui_max.as_secs_f64()*1000.)?;
                    return Ok(());
                }
            }
            first = false;
            ensure!(start.elapsed() < Duration::from_secs(12), "timeout: {name}");
            std::thread::sleep(Duration::from_millis(4));
        }
    };
    sample(app, "next_immediate", 1., -1.)?;
    for (label, page) in [
        ("jump_last", n - 1),
        ("jump_middle", n / 2),
        ("return_cover", 0),
    ] {
        app.tabs[0].go(page)?;
        sample(app, label, 1., 0.)?;
    }
    for (label, page) in [("cover", 0), ("body", (n - 1).min(17))] {
        app.tabs[0].go(page)?;
        sample(app, &format!("{label}_fit"), 1., 0.)?;
        sample(app, &format!("{label}_150"), 1.5, 0.)?;
        sample(app, &format!("{label}_300"), 3., 0.)?;
        sample(app, &format!("{label}_pan"), 3., -8.)?;
        sample(app, &format!("{label}_pan_back"), 3., 8.)?;
        sample(app, &format!("{label}_back"), 1., 0.)?;
        sample(app, &format!("{label}_repeat_300"), 3., 0.)?;
        sample(app, &format!("{label}_reset"), 1., 0.)?;
    }
    sample(app, "body_600", 6., 0.)?;
    app.tabs[0].change_zoom(1.);
    app.tabs[0].go((n - 1).min(18))?;
    sample(app, "settled_fit", 1., 0.)?;
    sample(app, "settled_300", 3., 0.)?;
    if let Some(path) = second {
        let start = Instant::now();
        app.open_path(path.into(), "", ctx)?;
        let mut blank = 0;
        let mut ui_max = Duration::ZERO;
        let has_body = |app: &App, output: &FullOutput| {
            let tab = &app.tabs[app.active];
            tab.surfaces
                .get(&tab.page)
                .or_else(|| tab.previews.get(&tab.page))
                .is_some_and(|tex| {
                    output
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape, Shape::Mesh(m) if m.texture_id == tex.id()))
                })
        };
        loop {
            let frame = Instant::now();
            let output = tick(app, 0.);
            ui_max = ui_max.max(frame.elapsed());
            ensure!(
                app.tabs[app.active].error.is_empty(),
                "second PDF load failed"
            );
            if app.active == 1 {
                if has_body(app, &output) {
                    writeln!(
                        out,
                        "second_pdf body_ms={:.2} blank_frames={} ui_max_ms={:.2}",
                        start.elapsed().as_secs_f64() * 1000.,
                        blank,
                        ui_max.as_secs_f64() * 1000.
                    )?;
                    break;
                }
                blank += 1;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(20),
                "second PDF requires a different readable file"
            );
            std::thread::sleep(Duration::from_millis(8));
        }
        for i in [0, 1, 0] {
            let start = Instant::now();
            app.select(i, ctx);
            let output = tick(app, 0.);
            let body = has_body(app, &output);
            writeln!(
                out,
                "tab_return tab={} first_body={body} ui_ms={:.2}",
                i + 1,
                start.elapsed().as_secs_f64() * 1000.
            )?;
            ensure!(body, "tab returned without its page");
        }
        app.close_tab(1, ctx)?;
    }
    Ok(())
}
