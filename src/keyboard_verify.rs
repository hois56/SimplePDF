/// Exercise the same update path as the native window, without touching the user's desktop.
pub fn verify_keyboard_navigation() -> Result<()> {
    use eframe::App as _;
    let first = Document::blank()?;
    let doc = Document::blank()?;
    doc.import(&first, &[0; 4])?;
    let ctx = Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(&cc, vec![]);
    app.tabs[0].install_doc(Session::open(doc.bytes()?, None, String::new())?);
    let mut frame = eframe::Frame::_new_kittest();
    let mut tick = |app: &mut App, events: Vec<Event>, modifiers| {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080., 720.))),
                events,
                modifiers,
                ..Default::default()
            },
            |ctx| app.update(ctx, &mut frame),
        );
    };
    let raw = |key, modifiers, pressed, repeat| Event::Key {
        key,
        modifiers,
        physical_key: Some(key),
        pressed,
        repeat,
    };
    let mut send = |app: &mut App, keys: &[(Key, Modifiers)]| {
        let mut events = Vec::new();
        for &(k, m) in keys {
            events.push(raw(k, m, true, false));
            events.push(raw(k, m, false, false));
        }
        tick(
            app,
            events,
            keys.last().map_or(Modifiers::NONE, |(_, m)| *m),
        );
    };
    let n = Modifiers::NONE;
    let c = Modifiers::CTRL | Modifiers::COMMAND;
    let s = Modifiers::SHIFT;
    send(&mut app, &[]);
    send(&mut app, &[(Key::D, c | s)]);
    ensure!(
        matches!(app.tabs[0].prompt, Some(Prompt::Security)),
        "문서 보안 단축키"
    );
    send(&mut app, &[(Key::Escape, n)]);
    ensure!(app.tabs[0].prompt.is_none(), "문서 보안 취소");
    send(&mut app, &[(Key::D, c)]);
    ensure!(
        matches!(app.tabs[0].prompt, Some(Prompt::Bookmark(_))),
        "기존 책갈피 단축키 유지"
    );
    send(&mut app, &[(Key::Escape, n)]);
    for (key, mods, expected) in [
        (Key::PageDown, n, 1),
        (Key::PageDown, n, 2),
        (Key::PageUp, n, 1),
        (Key::End, n, 4),
        (Key::PageDown, n, 4),
        (Key::Home, n, 0),
        (Key::PageUp, n, 0),
        (Key::End, c, 4),
        (Key::Home, c, 0),
        (Key::PageDown, c, 1),
        (Key::PageUp, c, 0),
        (Key::ArrowDown, n, 1),
        (Key::ArrowLeft, n, 0),
        (Key::ArrowRight, n, 1),
        (Key::ArrowUp, n, 0),
        (Key::Space, n, 1),
        (Key::Space, s, 0),
        (Key::PageDown, Modifiers::ALT, 0),
        (Key::End, s, 0),
    ] {
        send(&mut app, &[(key, mods)]);
        ensure!(
            app.tabs[0].page == expected,
            "{key:?} {mods:?}: expected {expected}, got {}",
            app.tabs[0].page
        );
    }
    send(
        &mut app,
        &[(Key::PageDown, n), (Key::PageDown, n), (Key::PageUp, n)],
    );
    ensure!(app.tabs[0].page == 1, "한 프레임에 겹친 키 입력 순서");
    ctx.memory_mut(|m| m.request_focus(app.tabs[0].canvas_id()));
    send(&mut app, &[]);
    send(&mut app, &[(Key::ArrowRight, n)]);
    send(&mut app, &[(Key::ArrowRight, n)]);
    ensure!(
        app.tabs[0].page == 3 && ctx.memory(|m| m.has_focus(app.tabs[0].canvas_id())),
        "본문 포커스에서 방향키 연속 사용"
    );
    send(&mut app, &[(Key::Num2, c)]);
    send(
        &mut app,
        &[(Key::Home, n), (Key::PageDown, n), (Key::PageDown, n)],
    );
    ensure!(
        app.tabs[0].spread && app.tabs[0].page == 4,
        "두 페이지 보기 마지막 홀수 페이지"
    );
    send(&mut app, &[(Key::PageUp, n)]);
    ensure!(app.tabs[0].page == 2, "두 페이지 보기 이전 묶음");
    send(&mut app, &[(Key::Num2, c)]);
    send(
        &mut app,
        &[
            (Key::Home, n),
            (Key::Plus, c | s),
            (Key::Equals, c),
            (Key::Equals, c),
            (Key::Equals, c),
        ],
    );
    let zoom = app.tabs[0].zoom;
    ensure!(zoom > 2., "Ctrl++ 과 Ctrl+=");
    let y = app.tabs[0].pan.y;
    send(&mut app, &[(Key::ArrowDown, n)]);
    ensure!(
        app.tabs[0].page == 0 && app.tabs[0].pan.y < y,
        "확대 시 ↑↓로 세로 스크롤"
    );
    send(&mut app, &[(Key::End, n)]);
    ensure!(
        app.tabs[0].page == 4 && app.tabs[0].pan.y < 0.,
        "확대 상태 마지막 페이지 하단"
    );
    send(&mut app, &[(Key::Minus, c)]);
    ensure!(app.tabs[0].zoom < zoom, "Ctrl+- 축소");
    send(&mut app, &[(Key::G, c)]);
    let id = app.tabs[0].id;
    ensure!(
        ctx.memory(|m| m.has_focus(Id::new(("page_entry", id)))),
        "페이지 번호 입력 포커스"
    );
    send(
        &mut app,
        &[(Key::Home, n), (Key::PageUp, n), (Key::Home, c)],
    );
    ensure!(app.tabs[0].page == 4, "페이지 번호 편집 중 문서 이동 방지");
    send(&mut app, &[(Key::F, c)]);
    send(
        &mut app,
        &[
            (Key::Home, n),
            (Key::PageUp, n),
            (Key::Home, c),
            (Key::Space, n),
        ],
    );
    ensure!(
        app.tabs[0].page == 4 && ctx.memory(|m| m.has_focus(Id::new(("search_entry", id)))),
        "검색창 입력 중 문서 이동 방지"
    );
    send(&mut app, &[(Key::Escape, n)]);
    send(&mut app, &[]);
    app.tabs[0].error = "test".into();
    send(&mut app, &[(Key::Home, n)]);
    ensure!(app.tabs[0].page == 4, "대화상자에서 문서 이동 방지");
    app.tabs[0].error.clear();
    send(&mut app, &[(Key::N, c)]);
    ensure!(app.tabs.len() == 2, "Ctrl+N 새 문서");
    // A newly created PDF is intentionally dirty. Save the fixture before closing,
    // exactly as a user would, so native confirmation dialogs stay out of this test.
    let temp_dir = tempfile::tempdir()?;
    let active = app.active;
    app.tabs[active]
        .doc
        .as_mut()
        .context("새 PDF")?
        .save(&temp_dir.path().join("new.pdf"))?;
    send(&mut app, &[(Key::W, c)]);
    ensure!(app.tabs.len() == 1, "Ctrl+W 탭 닫기");
    drop(send);
    // Native key auto-repeat can arrive before key-up. Never drop or multiply a repeat.
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id)
        }
    });
    tick(
        &mut app,
        vec![
            raw(Key::Home, n, true, false),
            raw(Key::Home, n, false, false),
        ],
        n,
    );
    tick(
        &mut app,
        vec![
            raw(Key::PageDown, n, true, false),
            raw(Key::PageDown, n, true, true),
            raw(Key::PageDown, n, false, false),
        ],
        n,
    );
    ensure!(app.tabs[0].page == 2, "키를 길게 눌렀을 때의 반복 입력");
    tick(
        &mut app,
        vec![
            Event::Ime(ImeEvent::Preedit("ㅎ".into())),
            raw(Key::End, n, true, false),
            raw(Key::End, n, false, false),
        ],
        n,
    );
    ensure!(app.tabs[0].page == 2, "IME 조합 이벤트 문서 이동 방지");
    Ok(())
}
