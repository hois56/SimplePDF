pub fn verify_paragraph_editor() -> Result<()> {
    let doc = Document::blank()?;
    let tint = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        2,
        2,
        image::Rgba([240, 235, 202, 255]),
    ));
    doc.page(0)?
        .add_image(Rect::from_min_size(pos2(40., 290.), vec2(245., 84.)), &tint)?;
    let first = "전원을 투입하기 전에";
    let second = "iiiii WWW 위치 확인";
    let next = "다음 항목";
    for (x, y, text) in [
        (45., 300., "•"),
        (65., 300., first),
        (65., 318., second),
        (45., 336., "•"),
        (65., 336., next),
        (350., 318., "오른쪽 열"),
    ] {
        doc.page(0)?.edit(&Edit {
            page: 0,
            runs: vec![],
            rect: Rect::from_min_size(pos2(x, y), vec2(210., 18.)),
            text: text.into(),
            style: Style {
                size: 14.,
                rgb: [30, 30, 30],
                font: None,
            },
        })?;
    }
    let bytes = doc.bytes()?;
    let ctx = egui::Context::default();
    let mut tab = DocumentTab::new(0, FontDefinitions::default());
    tab.install_doc(Session::open(bytes.clone(), None, String::new())?);
    tab.choose_mode(Mode::Edit)?;
    tab.props = false;
    tab.book = false;
    let tick =
        |tab: &mut DocumentTab, events| verify_canvas_tick(&ctx, tab, events, Modifiers::NONE);
    let id = Id::new(("inline_text", tab.id));
    let key = |key, modifiers| Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    };
    let expected = format!("{first} {second}");
    for zoom in [1., 1.7] {
        tab.change_zoom(zoom);
        tick(&mut tab, vec![]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !tab.surfaces.contains_key(&0) && tab.error.is_empty() && Instant::now() < deadline {
            tick(&mut tab, vec![]);
        }
        ensure!(
            tab.surfaces.contains_key(&0),
            "문단 검증 페이지 표시: {}",
            tab.error
        );
        let screen =
            tab.row_layout(0, tab.view)?
                .visible_pages(tab.view, tab.pan, ctx.pixels_per_point())[0]
                .rect;
        let scale = tab.scale;
        let page = tab.session()?.doc.page(0)?;
        let mut layout = page.layout()?;
        page.measure_edit_runs(&mut layout.runs)?;
        drop(page);
        let a = layout.runs.iter().find(|r| r.text == first).unwrap();
        let b = layout.runs.iter().find(|r| r.text == second).unwrap();
        ensure!(
            b.char_starts.len() == second.chars().count(),
            "검증 문서 글자 원점"
        );
        let screen_pos =
            |r: &Run, column| screen.min + vec2(r.char_starts[column], r.rect.center().y) * scale;
        let clicked = screen_pos(b, 4);
        let base = tab.surfaces[&0].id();
        tick(
            &mut tab,
            vec![Event::PointerMoved(clicked), pointer_event(clicked, true)],
        );
        let frame = tick(&mut tab, vec![pointer_event(clicked, false)]);
        ensure!(
            tab.edit.as_ref().is_some_and(|e| e.text == expected)
                && tab.scale == scale
                && !tab.props
                && !tab.has_pending_edit()
                && tab.edit_preview.as_ref().is_some_and(|p| p.tile.is_none())
                && tab.surfaces[&0].id() == base,
            "문단 선택만으로 원본 표시·배율이 바뀜"
        );
        let cursor = frame
            .platform_output
            .ime
            .context("첫 프레임 편집 커서")?
            .cursor_rect;
        ensure!(
            (cursor.center().x - clicked.x).abs() < 1.6 && cursor.y_range().contains(clicked.y),
            "{zoom}배 커서 위치 {cursor:?} / 클릭 {clicked:?}"
        );
        let range = || {
            let [a, b] = TextEdit::load_state(&ctx, id)
                .unwrap()
                .cursor
                .char_range()
                .unwrap()
                .sorted();
            a.index..b.index
        };
        let offset = first.chars().count() + 1 + 4;
        ensure!(range() == (offset..offset), "클릭으로 글자가 선택됨");
        let from = screen_pos(a, 2);
        let to = screen_pos(b, 3);
        for events in [
            vec![Event::PointerMoved(from), pointer_event(from, true)],
            vec![Event::PointerMoved(to)],
            vec![pointer_event(to, false)],
        ] {
            tick(&mut tab, events);
        }
        ensure!(
            range() == (2..first.chars().count() + 1 + 3),
            "줄을 넘는 선택 범위 {:?}",
            range()
        );
        tick(&mut tab, vec![key(Key::Escape, Modifiers::NONE)]);
        ensure!(
            tab.edit.is_none() && tab.session()?.bytes() == bytes,
            "선택 후 취소로 PDF가 바뀜"
        );
        tick(&mut tab, vec![]);
        for events in [
            vec![Event::PointerMoved(to), pointer_event(to, true)],
            vec![Event::PointerMoved(from)],
            vec![pointer_event(from, false)],
        ] {
            tick(&mut tab, events);
        }
        ensure!(
            tab.edit.is_some() && range() == (2..first.chars().count() + 1 + 3),
            "첫 드래그로 문단 역방향 선택"
        );
        tab.cancel_edit();
        tick(&mut tab, vec![]);
        tick(
            &mut tab,
            vec![
                Event::PointerMoved(clicked),
                pointer_event(clicked, true),
                pointer_event(clicked, false),
            ],
        );
        tick(&mut tab, vec![Event::Text("A".into())]);
        ensure!(
            tab.edit.as_ref().is_some_and(|e| e.text.contains('A')),
            "한 프레임에 끝난 첫 클릭 후 키 입력"
        );
        tab.cancel_edit();
    }
    let page = tab.session()?.doc.page(0)?;
    let layout = page.layout()?;
    let point = layout
        .runs
        .iter()
        .find(|r| r.text == second)
        .unwrap()
        .rect
        .center();
    drop(page);
    let mut ruled = layout.clone();
    let first_run = layout.runs.iter().find(|r| r.text == first).unwrap();
    let y = (first_run.rect.center().y + point.y) * 0.5;
    ruled.rules.push((pos2(40., y), pos2(270., y)));
    ensure!(
        original_text(&session::edit_paragraph(&ruled, point)) == second,
        "구분선을 넘어 문단 결합"
    );
    tab.begin_edit(0, point, None)?;
    tick(&mut tab, vec![]);
    tick(&mut tab, vec![Event::Ime(egui::ImeEvent::Enabled)]);
    for mark in ["ㅎ", "하", "한"] {
        let frame = tick(
            &mut tab,
            vec![Event::Ime(egui::ImeEvent::Preedit(mark.into()))],
        );
        let draft = &tab.edit.as_ref().unwrap().text;
        ensure!(tab.composing && draft.contains(mark) && frame.platform_output.ime.is_some());
        let field = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t)
                    if t.galley.job.text == *draft && t.override_text_color.is_none() =>
                {
                    Some(t)
                }
                _ => None,
            })
            .context("한글 조합 중 편집 영역")?;
        ensure!(
            field
                .galley
                .rows
                .iter()
                .flat_map(|row| &row.visuals.mesh.vertices)
                .all(|v| v.color == Color32::TRANSPARENT),
            "조합 글자를 가리는 선택 배경"
        );
    }
    tick(
        &mut tab,
        vec![Event::Ime(egui::ImeEvent::Commit("한".into()))],
    );
    ensure!(!tab.composing && tab.edit.as_ref().unwrap().text.matches('한').count() == 1);
    tick(&mut tab, vec![key(Key::Backspace, Modifiers::NONE)]);
    ensure!(
        tab.edit.as_ref().unwrap().text == expected,
        "조합 확정 후 한 글자 삭제"
    );
    verify_canvas_tick(
        &ctx,
        &mut tab,
        vec![key(Key::A, Modifiers::COMMAND)],
        Modifiers::COMMAND,
    );
    let copied = tick(&mut tab, vec![Event::Copy]);
    ensure!(
        copied
            .platform_output
            .commands
            .iter()
            .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(t) if t == &expected)),
        "문단 전체 복사"
    );
    tick(&mut tab, vec![Event::Paste("교체한 첫 줄\n둘째 줄".into())]);
    let original_page = tab.surfaces[&0].id();
    tick(&mut tab, vec![Event::Text("!".into())]);
    ensure!(
        tab.surfaces[&0].id() == original_page,
        "입력 중 배경 재생성"
    );
    let tile = tab
        .edit_preview
        .as_ref()
        .and_then(|p| p.tile.as_ref())
        .context("입력 미리보기")?
        .1
        .id();
    for _ in 0..25 {
        let frame = tick(&mut tab, vec![]);
        ensure!(
            !frame.textures_delta.set.iter().any(|(id, _)| *id == tile),
            "변경 없는 편집 화면 재생성"
        );
    }
    ensure!(
        tab.surfaces[&0].id() == original_page && tab.session()?.bytes() == bytes,
        "입력이 멈춘 뒤에도 PDF 다시 생성 방지"
    );
    tick(&mut tab, vec![key(Key::Enter, Modifiers::NONE)]);
    let reopened = Document::open(tab.session()?.bytes().to_vec(), "")?;
    let after = reopened.page(0)?.layout()?;
    for (old, new) in [
        (first, "교체한 첫 줄"),
        (second, "둘째 줄!"),
        (next, next),
        ("오른쪽 열", "오른쪽 열"),
    ] {
        let before = layout.runs.iter().find(|r| r.text == old).unwrap();
        let after = after
            .runs
            .iter()
            .find(|r| r.text == new)
            .context("저장한 문단의 행")?;
        ensure!(
            before.origin.distance(after.origin) < 0.1 && before.size == after.size,
            "행 또는 주변 문구 위치 변경"
        );
    }
    tab.execute(Cmd::Undo)?;
    ensure!(
        tab.session()?.bytes() == bytes,
        "문단 변경 한 번에 실행 취소"
    );
    // An added line can use the original font in free space, including on a one-line source.
    let last = layout.runs.iter().find(|r| r.text == next).unwrap();
    tab.begin_edit(0, last.rect.center(), None)?;
    tick(&mut tab, vec![]);
    verify_canvas_tick(
        &ctx,
        &mut tab,
        vec![key(Key::End, Modifiers::NONE)],
        Modifiers::NONE,
    );
    verify_canvas_tick(
        &ctx,
        &mut tab,
        vec![key(Key::Enter, Modifiers::SHIFT)],
        Modifiers::SHIFT,
    );
    tick(&mut tab, vec![Event::Text("추가한 줄".into())]);
    tab.commit()?;
    let result = tab.session()?.doc.page(0)?.layout()?;
    let added = result
        .runs
        .iter()
        .find(|r| r.text == "추가한 줄")
        .context("추가한 문단 줄")?;
    ensure!(
        added.origin.y > last.origin.y
            && added.size == last.size
            && added.family == last.family
            && (added.origin.x - last.origin.x).abs() < 0.1,
        "추가한 줄의 글꼴과 들여쓰기"
    );
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "SIMPLEPDF_R4_SAMPLE points to the Korean manual with the safety-fence paragraph"]
fn r4_fence_live_font_matches_saved_pdf() -> Result<()> {
    let Some(path) = std::env::var_os("SIMPLEPDF_R4_SAMPLE") else {
        return Ok(());
    };
    let data = std::fs::read(path)?;
    let ctx = egui::Context::default();
    let mut tab = DocumentTab::new(0, FontDefinitions::default());
    tab.install_doc(Session::open(data, None, String::new())?);
    let page = 30;
    tab.go(page)?;
    tab.choose_mode(Mode::Edit)?;
    let click = tab
        .session()?
        .doc
        .page(page)?
        .layout()?
        .runs
        .into_iter()
        .find(|r| r.text.starts_with("안전 펜스는 내"))
        .context("안전 펜스 문단")?
        .rect
        .center();
    for zoom in [1., 1.65] {
        tab.change_zoom(zoom);
        let tick =
            |tab: &mut DocumentTab, events| verify_canvas_tick(&ctx, tab, events, Modifiers::NONE);
        tick(&mut tab, vec![]);
        tab.begin_edit(page, click, None)?;
        let edit = tab.edit.as_ref().unwrap();
        ensure!(tab.inline_lines.len() == 4);
        tab.cursor_at = Some(edit.text.chars().count());
        tick(&mut tab, vec![]);
        tick(&mut tab, vec![Event::Text("jj".into())]);
        let frame = tick(&mut tab, vec![Event::Text("jjj".into())]);
        ensure!(
            tab.edit.as_ref().unwrap().text.ends_with("jjjjj") && tab.error.is_empty(),
            "{}",
            tab.error
        );
        let cache = tab.edit_preview.as_ref().context("편집 미리보기")?;
        let (uv, texture) = cache.tile.as_ref().context("편집 영역")?;
        let screen = cache.pixels;
        let delta = frame
            .textures_delta
            .set
            .iter()
            .find(|(id, _)| *id == texture.id())
            .context("PDF 글자 픽셀")?;
        let ImageData::Color(image) = &delta.1.image else {
            anyhow::bail!("PDF 미리보기 색상");
        };
        let mut live = tab.session()?.doc.page(page)?.render_for_screen(screen)?;
        let before = live.clone();
        let x0 = (uv.left() * screen[0] as f32).round() as u32;
        let y0 = (uv.top() * screen[1] as f32).round() as u32;
        for y in 0..image.size[1] {
            for x in 0..image.size[0] {
                live.put_pixel(
                    x0 + x as u32,
                    y0 + y as u32,
                    image::Rgba(image[(x, y)].to_array()),
                );
            }
        }
        ensure!(live != before);
        let first_three_rows = tab.inline_lines[2].bounds.bottom()
            / tab.session()?.doc.page(page)?.size.y
            * screen[1] as f32;
        let leading_changes = live
            .pixels()
            .zip(before.pixels())
            .take(first_three_rows.ceil() as usize * screen[0])
            .filter(|(a, b)| a != b)
            .count();
        tab.commit()?;
        let reopened = Document::open(tab.session()?.bytes().to_vec(), "")?;
        let after = reopened.page(page)?.render_for_screen(screen)?;
        let mismatches = live
            .pixels()
            .zip(after.pixels())
            .filter(|(a, b)| a.0.iter().zip(b.0).any(|(x, y)| x.abs_diff(y) > 2))
            .count();
        if let Some(dir) = std::env::var_os("SIMPLEPDF_R4_CHECK_DIR").map(PathBuf::from) {
            std::fs::create_dir_all(&dir)?;
            before.save(dir.join(format!("fence-before-{zoom}.png")))?;
            live.save(dir.join(format!("fence-live-{zoom}.png")))?;
            after.save(dir.join(format!("fence-saved-{zoom}.png")))?;
        }
        ensure!(leading_changes == 0, "문장 끝 입력으로 앞 세 줄의 글씨가 바뀜: {leading_changes} 픽셀, 저장본 차이 {mismatches}");
        ensure!(
            mismatches == 0,
            "{zoom}배에서 미리보기·저장본 픽셀 차이 {mismatches}"
        );
        ensure!(reopened
            .page(page)?
            .layout()?
            .runs
            .iter()
            .any(|r| r.text.ends_with("jjjjj")));
        tab.execute(Cmd::Undo)?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "SIMPLEPDF_R7H_SAMPLE points to the optional 99-page Korean manual"]
fn r7h_manual_paragraph() -> Result<()> {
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
    tab.go(17)?;
    tab.choose_mode(Mode::Edit)?;
    let tick =
        |tab: &mut DocumentTab, events| verify_canvas_tick(&ctx, tab, events, Modifiers::NONE);
    tick(&mut tab, vec![]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !tab.surfaces.contains_key(&17) && tab.error.is_empty() && Instant::now() < deadline {
        tick(&mut tab, vec![]);
    }
    ensure!(tab.surfaces.contains_key(&17), "18쪽 표시: {}", tab.error);
    let first = "본 제품은";
    let last = "대책을 적용하십시오.";
    let layout = tab.session()?.doc.page(17)?.layout()?;
    let clicked = layout
        .runs
        .iter()
        .find(|r| r.text.starts_with(first))
        .context("첫 줄")?;
    let baseline = clicked.origin.y;
    let screen =
        tab.row_layout(17, tab.view)?
            .visible_pages(tab.view, tab.pan, ctx.pixels_per_point())[0]
            .rect;
    let point = screen.min + vec2(clicked.origin.x + 2., clicked.rect.center().y) * tab.scale;
    tick(
        &mut tab,
        vec![Event::PointerMoved(point), pointer_event(point, true)],
    );
    tick(&mut tab, vec![pointer_event(point, false)]);
    let original = tab.edit.as_ref().context("18쪽 본문 클릭")?.text.clone();
    ensure!(
        tab.inline_lines.len() == 3 && original.starts_with(first) && original.ends_with(last),
        "세 줄 문단 범위: {original}"
    );
    tick(&mut tab, vec![]);
    let original_page = tab.surfaces[&17].id();
    let mut timing = vec![];
    for _ in 0..24 {
        for event in [
            Event::Ime(egui::ImeEvent::Enabled),
            Event::Ime(egui::ImeEvent::Preedit("ㅎ".into())),
            Event::Ime(egui::ImeEvent::Preedit("하".into())),
            Event::Ime(egui::ImeEvent::Commit("한".into())),
            Event::Key {
                key: Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ] {
            let start = Instant::now();
            tick(&mut tab, vec![event]);
            timing.push(start.elapsed());
        }
        ensure!(tab.edit.as_ref().unwrap().text == original && tab.error.is_empty());
    }
    timing.sort();
    eprintln!(
        "18쪽 입력·삭제 {} 프레임 p50={:?}, p95={:?}, max={:?}",
        timing.len(),
        timing[timing.len() / 2],
        timing[timing.len() * 95 / 100],
        timing.last().unwrap()
    );
    ensure!(tab.surfaces[&17].id() == original_page && !tab.session()?.dirty());
    verify_canvas_tick(
        &ctx,
        &mut tab,
        vec![Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
        Modifiers::COMMAND,
    );
    let copied = tick(&mut tab, vec![Event::Copy]);
    ensure!(copied
        .platform_output
        .commands
        .iter()
        .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(value) if value == &original)));
    let replacement = original.replacen("네트워크에", "현장 네트워크에 안전하게", 1);
    tick(&mut tab, vec![Event::Paste(replacement.clone())]);
    let edit = tab.edit.as_ref().unwrap();
    let physical = tab.paragraph.as_ref().unwrap().pdf_text(&edit.text, 1.);
    ensure!(physical.lines().count() == 3 && physical.replace('\n', " ") == replacement);
    let output = tempfile::tempdir()?;
    let file = output.path().join("manual.pdf");
    let start = Instant::now();
    tab.commit()?;
    let applied = start.elapsed();
    tab.doc.as_mut().unwrap().save(&file)?;
    eprintln!(
        "18쪽 적용 {applied:?}, 파일 저장 {:?}, 합계 {:?}",
        start.elapsed() - applied,
        start.elapsed()
    );
    ensure!(!tab.session()?.dirty());
    let saved = Document::open(std::fs::read(&file)?, "")?;
    let page = saved.page(17)?;
    let after = page.layout()?;
    for (i, expected) in physical.lines().enumerate() {
        ensure!(
            after.runs.iter().any(|r| r.text == expected
                && r.rect.right() < page.size.x
                && (r.origin.y - baseline - i as f32 * 12.).abs() < 0.1),
            "저장 후 위치 또는 문구: {expected}"
        );
    }
    for other in layout
        .runs
        .iter()
        .filter(|r| r.origin.y < baseline - 1. || r.origin.y > baseline + 25.)
    {
        ensure!(
            after
                .runs
                .iter()
                .any(|r| r.text == other.text && r.origin.distance(other.origin) < 0.1),
            "문단 밖 문구가 바뀜: {}",
            other.text
        );
    }
    if let Some(output) = std::env::var_os("SIMPLEPDF_R7H_CHECK_DIR").map(PathBuf::from) {
        std::fs::create_dir_all(&output)?;
        std::fs::write(output.join("edited-page18.pdf"), saved.extract(&[17])?)?;
    }
    tab.execute(Cmd::Undo)?;
    ensure!(tab.session()?.dirty());
    tab.execute(Cmd::Redo)?;
    ensure!(!tab.session()?.dirty());
    Ok(())
}
