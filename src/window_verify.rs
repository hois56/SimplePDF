pub fn verify_window_workspace() -> Result<()> {
    use eframe::App as _;
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(&cc, vec![]);
    let mut frame = eframe::Frame::_new_kittest();
    let mut tick = |app: &mut App, events: Vec<Event>| {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 700.))),
                events,
                ..Default::default()
            },
            |ctx| app.update(ctx, &mut frame),
        )
    };
    for suffix in ["a", "b", "c"] {
        let d = Document::blank()?;
        d.import(&Document::blank()?, &[0])?;
        let mut s = Session::open(
            d.bytes()?,
            Some(PathBuf::from(format!("{suffix}.pdf"))),
            String::new(),
        )?;
        if suffix == "b" {
            s.apply(|d| d.rotate(1))?;
        }
        app.add(s, &ctx);
    }
    app.tabs[1].go(1)?;
    app.tabs[1].change_zoom(1.4);
    let a = app.tabs[0].id;
    let b = app.tabs[1].id;
    let c = app.tabs[2].id;
    app.tabs[1].begin_edit(
        1,
        pos2(35., 35.),
        Some(Rect::from_min_size(pos2(35., 35.), vec2(200., 40.))),
    )?;
    app.tabs[1].edit.as_mut().unwrap().text = "분리할 미저장 편집".into();
    let target = Rect::from_min_size(pos2(200., 50.), vec2(400., 35.));
    app.drop_tab(DragSource::Main(b), target.center(), target, 1., &ctx)?;
    ensure!(app.floating.is_empty(), "탭 줄 안 드롭은 분리하지 않음");
    app.drop_tab(DragSource::Main(b), pos2(800., 300.), target, 1., &ctx)?;
    ensure!(app.tabs.len() == 2 && app.floating.len() == 1 && app.floating[0].tab.id == b);
    ensure!(
        app.floating[0]
            .tab
            .edit
            .as_ref()
            .is_some_and(|e| e.text.contains("미저장"))
            && app.floating[0].tab.page == 1
            && app.floating[0].tab.zoom == 1.4
            && app.floating[0].tab.session()?.dirty(),
        "분리된 탭의 상태 보존"
    );
    app.drop_tab(DragSource::Floating(b), pos2(800., 300.), target, 1., &ctx)?;
    ensure!(app.floating.len() == 1, "기본 창 밖은 합치지 않음");
    app.drop_tab(DragSource::Floating(b), target.center(), target, 1., &ctx)?;
    ensure!(
        app.floating.is_empty()
            && app.tabs.len() == 3
            && app.tabs[app.active].id == b
            && app.tabs[app.active]
                .edit
                .as_ref()
                .is_some_and(|e| e.text.contains("미저장"))
            && app.tabs[app.active].page == 1,
        "분리·복귀 후 같은 문서 상태 보존"
    );
    let right = app.active;
    app.start_split(0, right, &ctx)?;
    let wait_until = Instant::now() + Duration::from_secs(2);
    loop {
        let _ = tick(&mut app, vec![]);
        if (!app.tabs[0].surfaces.is_empty() && !app.tabs[right].surfaces.is_empty())
            || Instant::now() >= wait_until
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    ensure!(
        app.split == Some([a, b])
            && app.tabs[0].view.is_positive()
            && app.tabs[right].view.is_positive()
            && app.tabs[0].view.right() < app.tabs[right].view.left()
            && !app.tabs[0].surfaces.is_empty()
            && !app.tabs[right].surfaces.is_empty(),
        "같은 창에 두 PDF가 독립 영역으로 표시"
    );
    let center = app.tabs[right].view.center();
    let _ = tick(
        &mut app,
        vec![Event::PointerMoved(center), pointer_event(center, true)],
    );
    // Release away from a page to avoid committing the retained editor during the click.
    let _ = tick(&mut app, vec![Event::PointerGone]);
    ensure!(
        app.active == right && app.split == Some([a, b]),
        "오른쪽 문서 포커스"
    );
    let alt = app
        .tabs
        .iter()
        .position(|t| t.id == c)
        .context("세 번째 탭")?;
    app.select(alt, &ctx);
    ensure!(app.split == Some([a, c]), "다른 탭 선택 시 활성 쪽만 변경");
    app.close_tab(alt, &ctx)?;
    ensure!(
        app.split.is_none() && app.tabs[app.active].id == a && app.tabs.len() == 2,
        "분할 탭 닫기"
    );
    ensure!(
        app.tabs.iter().find(|t| t.id == b).unwrap().edit.is_some(),
        "숨겨진 PDF 편집은 유지"
    );
    Ok(())
}

impl App {
    // Runs on actual eframe native viewports with synthetic PDFs using --ui-workspace-check.
    pub(crate) fn native_workspace_probe(
        &mut self,
        ctx: &egui::Context,
        stage: &mut u8,
        captured: bool,
    ) -> Result<bool> {
        match *stage {
            0 if self.tabs.len() >= 2 => {
                self.start_split(0, 1, ctx)?;
                self.split_sync_scroll = true;
                *stage = 1;
            }
            1 if self.tabs[0].view.right() < self.tabs[1].view.left()
                && !self.tabs[1].surfaces.is_empty() =>
            {
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
                *stage = 2;
            }
            2 if captured => {
                let id = self.tabs[1].id;
                let (target, scale) = native_strip(ctx).context("root window tab strip")?;
                let pointer = target.center() + vec2(-70., 135.) * scale;
                let body = Rect::from_min_size(pos2(100., 8.), vec2(161., 28.));
                self.tab_grab = TabGrab::new(body, pos2(230., 17.), body, 1150.);
                self.tab_drag = Some(DragSource::Main(id));
                self.advance_tab_pointer(pointer, true, target, scale, ctx)?;
                ensure!(
                    self.tab_drag.take() == Some(DragSource::TornOff(id))
                        && self.floating.len() == 1,
                    "floating viewport must be created before mouse release"
                );
                *stage = 3;
            }
            3 => {
                let f = self
                    .floating
                    .first()
                    .context("detached native viewport state")?;
                let key = strip_id(f.viewport());
                let area = ctx.data(|d| d.get_temp::<(Rect, f32)>(key));
                if let Some((r, _)) = area.filter(|(r, _)| r.is_positive()) {
                    let marker = Id::new("initial_workspace_smoke_child");
                    ctx.data_mut(|d| d.insert_temp(marker, r.min));
                    let id = f.tab.id;
                    let (target, scale) = native_strip(ctx).context("root window tab strip")?;
                    self.tab_drag = Some(DragSource::TornOff(id));
                    self.advance_tab_pointer(
                        target.center() + vec2(30., 205.) * scale,
                        true,
                        target,
                        scale,
                        ctx,
                    )?;
                    ensure!(
                        self.tab_drag.take() == Some(DragSource::TornOff(id)),
                        "moving a live detached window still holds the tab"
                    );
                    *stage = 4;
                }
            }
            4 => {
                let f = self
                    .floating
                    .first()
                    .context("moving native viewport state")?;
                let key = strip_id(f.viewport());
                let area = ctx.data(|d| d.get_temp::<(Rect, f32)>(key));
                let marker = Id::new("initial_workspace_smoke_child");
                let before = ctx
                    .data(|d| d.get_temp::<Pos2>(marker))
                    .context("initial native viewport location")?;
                if area.is_some_and(|(r, _)| r.min.distance(before) > 30.) {
                    let id = f.tab.id;
                    let (target, scale) = native_strip(ctx).context("root window tab strip")?;
                    self.tab_drag = Some(DragSource::TornOff(id));
                    self.advance_tab_pointer(target.center(), false, target, scale, ctx)?;
                    *stage = 5;
                }
            }
            5 => {
                ensure!(
                    self.floating.is_empty() && self.tabs.len() == 2,
                    "native document rejoin"
                );
                let motion = ctx.data(|d| d.get_temp::<DockMotion>(Id::new(DOCK_MOTION_ID)));
                ensure!(
                    motion.is_some(),
                    "native rejoin schedules visible docking motion"
                );
                *stage = 6;
            }
            #[cfg(windows)]
            6 => {
                let (target, scale) = native_strip(ctx).context("root window tab strip")?;
                self.detach(1, None, ctx)?;
                let id = self.floating[0].tab.id;
                let (monitor, _) =
                    native_monitor_geometry(target.center()).context("native monitor geometry")?;
                let mut cursor = pos2(monitor.left() + 30., monitor.top() + 1.);
                if target.contains(cursor) {
                    cursor.x = monitor.right() - 30.;
                }
                ensure!(
                    native_snap_target(cursor).is_some(),
                    "top edge is a snap target"
                );
                self.tab_drag = Some(DragSource::TornOff(id));
                self.advance_tab_pointer(cursor, true, target, scale, ctx)?;
                ensure!(
                    self.floating[0].snap_preview,
                    "top edge preview before release"
                );
                self.advance_tab_pointer(cursor, false, target, scale, ctx)?;
                ensure!(
                    self.floating[0].pending_maximize.is_some(),
                    "release queues OS maximize"
                );
                *stage = 7;
            }
            #[cfg(windows)]
            7 if self.floating.first().is_some_and(|f| f.maximized) => {
                self.rejoin(self.floating[0].tab.id, ctx);
                return Ok(true);
            }
            #[cfg(not(windows))]
            6 => return Ok(true),
            _ => {}
        }
        Ok(false)
    }
}

pub fn verify_dock_visuals() -> Result<()> {
    let source = Rect::from_min_size(pos2(100., 160.), vec2(220., 50.));
    let tab = Rect::from_min_size(pos2(230., 4.), vec2(184., 28.));
    let mid = dock_frame(source, tab, 0.5);
    ensure!((dock_frame(source, tab, 0.).center() - source.center()).length() < 0.01);
    ensure!((dock_frame(source, tab, 1.).center() - tab.center()).length() < 0.01);
    ensure!(
        mid.center().distance(tab.center()) < source.center().distance(tab.center())
            && mid.width() > tab.width()
            && mid.width() < source.width()
    );
    let grab = TabGrab::new(
        tab,
        tab.left_top() + vec2(tab.width() * 0.73, 9.),
        tab,
        1150.,
    );
    let exact = grab.in_tab(source);
    let cursor = pos2(640., 530.);
    let aligned = follow_position(cursor, tab, 1., 1.25, exact);
    ensure!(
        ((aligned.to_vec2() + exact) * 1.25 - cursor.to_vec2()).length() < 0.1,
        "held point remains under the physical cursor at 125% DPI"
    );
    Ok(())
}
