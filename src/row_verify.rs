pub fn verify_table_row_drag() -> Result<()> {
    // Some PDFs store a table column by column. Reproduce that order exactly, regardless
    // of how PDFium interprets a particular PDF writer's line-break heuristics.
    let ctx = egui::Context::default();
    let mut tab = DocumentTab::new(1, FontDefinitions::default());
    tab.install_doc(Session::open(
        Document::blank()?.bytes()?,
        None,
        String::new(),
    )?);
    let tick =
        |tab: &mut DocumentTab, events| verify_canvas_tick(&ctx, tab, events, Modifiers::NONE);
    tick(&mut tab, vec![]);
    tab.ensure_layout(0)?;
    let mut glyphs = vec![];
    for (x, col) in [
        (48., ["A1", "A2", "A3"]),
        (138., ["B1", "B2", "B3"]),
        (290., ["C1", "C2", "C3"]),
    ] {
        for (i, cell) in col.iter().enumerate() {
            for (j, ch) in cell.chars().enumerate() {
                let y = 90. + 14. * i as f32 + if x == 138. { 1. } else { 0. };
                glyphs.push(Glyph {
                    ch,
                    rect: Rect::from_min_size(pos2(x + 6. * j as f32, y), vec2(5., 10.)),
                });
            }
            glyphs.push(Glyph {
                ch: '\n',
                rect: Rect::NOTHING,
            });
        }
    }
    tab.layouts.get_mut(&0).unwrap().glyphs = glyphs;
    let layout = tab.row_layout(0, tab.view)?;
    let page = layout.visible_pages(tab.view, tab.pan, ctx.pixels_per_point())[0].rect;
    let screen = |x, y| page.min + vec2(x, y) * layout.scale;
    for (start, end, expected, bands) in [
        (screen(50., 109.), screen(298., 111.), "A2 B2 C2", 3),
        (screen(298., 108.), screen(50., 110.), "A2 B2 C2", 3),
        (screen(22., 109.), screen(318., 110.), "A2 B2 C2", 3),
        (screen(50., 95.), screen(56., 123.), "A1\nA2\nA3", 3),
    ] {
        for events in [
            vec![Event::PointerMoved(start)],
            vec![pointer_event(start, true)],
            vec![Event::PointerMoved(end)],
            vec![pointer_event(end, false)],
        ] {
            tick(&mut tab, events);
        }
        let output = verify_canvas_tick(&ctx, &mut tab, vec![Event::Copy], Modifiers::CTRL);
        let copied = output
            .platform_output
            .commands
            .iter()
            .find_map(|cmd| match cmd {
                egui::OutputCommand::CopyText(t) => Some(t.as_str()),
                _ => None,
            });
        ensure!(
            copied == Some(expected),
            "table/vertical clipboard: {copied:?} expected {expected:?}"
        );
        ensure!(
            output
                .shapes
                .iter()
                .filter(|s| matches!(&s.shape, Shape::Rect(r) if r.fill == SELECTION_COLOR))
                .count()
                == bands,
            "only expected row/text bands are painted"
        );
    }
    Ok(())
}
