fn pointer_event(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
fn verify_canvas_tick(
    ctx: &egui::Context,
    tab: &mut DocumentTab,
    events: Vec<Event>,
    mods: Modifiers,
) -> FullOutput {
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080., 720.))),
        events,
        modifiers: mods,
        ..Default::default()
    };
    ctx.run(raw, |ctx| tab.draw(ctx, &[], 0, &mut false))
}

pub fn verify_blur_drag() -> Result<()> {
    let ctx = egui::Context::default();
    let mut tab = DocumentTab::new(1, FontDefinitions::default());
    let d = Document::blank()?;
    d.import(&Document::blank()?, &[0])?;
    tab.install_doc(Session::open(d.bytes()?, None, String::new())?);
    tab.spread = true;
    tab.choose_mode(Mode::Blur)?;
    let tick =
        |tab: &mut DocumentTab, events| verify_canvas_tick(&ctx, tab, events, Modifiers::NONE);
    tick(&mut tab, vec![]);
    let layout = tab.row_layout(0, tab.view)?;
    let pages = layout.visible_pages(tab.view, tab.pan, ctx.pixels_per_point());
    ensure!(pages.len() == 2);
    let first = pages[0].rect;
    let second = pages[1].rect;
    let start = first.center();
    let end = second.center() - vec2(0., 55.);
    for events in [
        vec![Event::PointerMoved(start)],
        vec![pointer_event(start, true)],
        vec![Event::PointerMoved(end)],
    ] {
        tick(&mut tab, events);
    }
    ensure!(tab.drag.is_some(), "블러 선택 박스");
    tick(&mut tab, vec![pointer_event(end, false)]);
    let Some(Cmd::Blur(p, clipped)) = tab.cmd.take() else {
        anyhow::bail!("사각형 드래그 결과가 없습니다.");
    };
    ensure!(
        p == 0
            && clipped.height() > 10.
            && (clipped.right() - first.width() / layout.scale).abs() < 1.,
        "두 페이지에서 선택 시작 페이지 경계로 제한"
    );
    tab.blur_notice = true; // Native confirmation is separate from simulated pointer input.
    tab.execute(Cmd::Blur(p, clipped))?;
    ensure!(tab.blur_applied && tab.error.is_empty());
    Ok(())
}

#[cfg(windows)]
pub fn verify_ocr_drag() -> Result<()> {
    let ctx = egui::Context::default();
    let mut tab = DocumentTab::new(1, FontDefinitions::default());
    let doc = Document::blank()?;
    let p = doc.page(0)?;
    p.edit(&Edit {
        page: 0,
        runs: vec![],
        rect: Rect::from_min_size(pos2(45., 98.), vec2(440., 80.)),
        text: "한국어 로봇 안내".into(),
        style: Style {
            size: 40.,
            rgb: [12, 33, 75],
            font: None,
        },
    })?;
    let bounds = p.layout()?.runs[0].rect;
    drop(p);
    let bytes = crate::blur::apply(
        &doc.bytes()?,
        &doc,
        0,
        Rect::from_min_size(pos2(20., 500.), vec2(100., 100.)),
    )?;
    tab.install_doc(Session::open(bytes, None, String::new())?);
    let tick =
        |tab: &mut DocumentTab, events| verify_canvas_tick(&ctx, tab, events, Modifiers::NONE);
    tick(&mut tab, vec![]);
    let layout = tab.row_layout(0, tab.view)?;
    let page = layout.visible_pages(tab.view, tab.pan, ctx.pixels_per_point())[0].rect;
    let screen = |p: Pos2| page.min + p.to_vec2() * layout.scale;
    let start = screen(pos2(bounds.left() + 10., bounds.center().y));
    let end = screen(pos2(bounds.right() - 9., bounds.center().y));
    for events in [
        vec![Event::PointerMoved(start)],
        vec![pointer_event(start, true)],
        vec![Event::PointerMoved(end)],
        vec![pointer_event(end, false)],
    ] {
        tick(&mut tab, events);
    }
    ensure!(
        tab.ocr.is_some() || tab.selection.is_some(),
        "윤곽/이미지 드래그는 Windows OCR을 시작해야 합니다."
    );
    let deadline = Instant::now() + Duration::from_secs(18);
    while tab.ocr.is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(30));
        tick(&mut tab, vec![]);
    }
    ensure!(tab.error.is_empty(), "Windows OCR: {}", tab.error);
    let output = verify_canvas_tick(&ctx, &mut tab, vec![Event::Copy], Modifiers::CTRL);
    ensure!(
        output
            .platform_output
            .commands
            .iter()
            .any(|cmd| matches!(cmd,
        egui::OutputCommand::CopyText(t) if t.contains("로봇"))),
        "인식한 한글을 실제 드래그 후 복사"
    );
    Ok(())
}
