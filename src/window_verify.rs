#[cfg_attr(test, test)]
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
    ensure!(app.tabs.len() == 2 && app.floating.len() == 1 && app.floating[0].current().id == b);
    ensure!(
        app.floating[0]
            .current()
            .edit
            .as_ref()
            .is_some_and(|e| e.text.contains("미저장"))
            && app.floating[0].current().page == 1
            && app.floating[0].current().zoom == 1.4
            && app.floating[0].current().session()?.dirty(),
        "분리된 탭의 상태 보존"
    );
    app.drop_tab(DragSource::Floating(b), pos2(800., 300.), target, 1., &ctx)?;
    ensure!(app.floating.len() == 1, "기본 창 밖은 합치지 않음");
    let child = Rect::from_min_size(pos2(900., 200.), vec2(400., 44.));
    let view = app.floating[0].viewport();
    ctx.data_mut(|d| d.insert_temp(strip_id(view), (child, 1.25_f32)));
    app.tab_drag = Some(DragSource::Main(c));
    app.advance_tab_pointer(child.center(), true, target, 1., &ctx)?;
    ensure!(app.floating.len() == 2 && app.tab_drag == Some(DragSource::TornOff(c)));
    let left = pos2(child.left() + 10., child.center().y);
    app.advance_tab_pointer(left, true, target, 1., &ctx)?;
    ensure!(
        dock_preview(&ctx).is_some_and(|p| p.view == view && p.slot == 0 && p.id == c)
            && app.floating[0].tabs.len() == 1,
        "마우스를 놓기 전 왼쪽 삽입 위치 표시"
    );
    app.advance_tab_pointer(pos2(710., 350.), true, target, 1., &ctx)?;
    ensure!(
        dock_preview(&ctx).is_none() && app.floating.len() == 2,
        "탭 줄을 벗어나면 미리보기 해제"
    );
    app.advance_tab_pointer(left, true, target, 1., &ctx)?;
    app.advance_tab_pointer(left, false, target, 1., &ctx)?;
    ensure!(app.floating[0].active == 0 && dock_preview(&ctx).is_none());
    ensure!(
        app.tabs.len() == 1
            && app.tabs[0].id == a
            && app.floating.len() == 1
            && app.floating[0].viewport() == view
            && app.floating[0].tabs.len() == 2
            && app.floating[0].current().id == c,
        "기본 창에서 분리 창으로 탭 이동"
    );
    ensure!(app.focus_open_document(|path| path.ends_with("b.pdf"), &ctx));
    ensure!(app.floating[0].current().id == b && app.floating[0].current().edit.is_some());
    app.tab_drag = Some(DragSource::Grouped(b));
    app.advance_tab_pointer(pos2(750., 350.), true, target, 1., &ctx)?;
    ensure!(app.floating.len() == 2 && app.floating[0].current().id == c);
    app.advance_tab_pointer(target.center(), true, target, 1., &ctx)?;
    ensure!(dock_preview(&ctx).is_some_and(|p| p.view == ViewportId::ROOT));
    app.cancel_tab_drag(&ctx);
    ensure!(dock_preview(&ctx).is_none());
    ensure!(app.floating.len() == 1 && app.floating[0].current().id == b);
    app.drop_tab(DragSource::Grouped(c), target.center(), target, 1., &ctx)?;
    ensure!(app.floating[0].tabs.len() == 1 && app.tabs[app.active].id == c);
    app.drop_tab(DragSource::Main(c), child.center(), target, 1., &ctx)?;
    ensure!(app.floating[0].tabs.len() == 2, "빠르게 놓아도 합치기");
    app.detach(0, None, &ctx)?;
    let other_view = app.floating[1].viewport();
    let other = child.translate(vec2(0., 250.));
    ctx.data_mut(|d| d.insert_temp(strip_id(other_view), (other, 1_f32)));
    app.drop_tab(DragSource::Grouped(c), other.center(), target, 1., &ctx)?;
    ensure!(app.floating.len() == 2 && app.floating[1].current().id == c);
    app.rejoin(a, &ctx);
    app.rejoin(c, &ctx);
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
    app.detach(0, None, &ctx)?;
    let view = app.floating[0].view;
    app.dock_in_window(b, view, &ctx);
    ensure!(!app.tabs[0].occupied() && app.floating[0].tabs.len() == 2);
    app.close_tab(0, &ctx)?;
    ensure!(
        app.floating.is_empty() && app.tabs.len() == 2 && app.tabs[app.active].id == b,
        "빈 기본 창을 닫아도 분리 창의 탭 묶음 유지"
    );
    app.detach(app.active, None, &ctx)?;
    let view = app.floating[0].view;
    app.dock_in_window(a, view, &ctx);
    let window = &mut app.floating[0];
    let i = window.index(a).context("닫을 탭")?;
    ensure!(window.can_close(std::iter::once(i))?);
    window.remove(i, &ctx);
    ensure!(
        window.tabs.len() == 1 && window.current().id == b && window.current().edit.is_some(),
        "분리 창에서 한 탭만 닫아도 다른 탭의 미저장 편집 유지"
    );
    Ok(())
}

fn save_child_frame(ctx: &egui::Context, path: &Path) -> Result<bool> {
    let shot = ctx.data_mut(|d| d.remove_temp::<ColorImage>(Id::new("workspace_child_frame")));
    let Some(shot) = shot else { return Ok(false) };
    let pixels: Vec<_> = shot.pixels.iter().flat_map(|c| c.to_array()).collect();
    image::save_buffer(
        path,
        &pixels,
        shot.width() as u32,
        shot.height() as u32,
        image::ColorType::Rgba8,
    )?;

    Ok(true)
}

impl App {
    fn capture_child(&mut self, ctx: &egui::Context) {
        // Immediate child viewports do not deliver Screenshot events in eframe 0.31.
        let context = ctx.clone();
        self.floating[0].capture =
            Some(eframe::egui_glow::CallbackFn::new(move |info, painter| {
                let frame = painter.read_screen_rgba(info.screen_size_px);
                context.data_mut(|d| d.insert_temp(Id::new("workspace_child_frame"), frame));
            }));
    }

    // Runs on actual eframe native viewports with synthetic PDFs using --ui-workspace-check.
    pub(crate) fn native_workspace_probe(
        &mut self,
        ctx: &egui::Context,
        stage: &mut u8,
        captured: bool,
        output: &Path,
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
                    let id = f.current().id;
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
                    self.capture_child(ctx);
                    *stage = 38;
                }
            }
            38 => {
                if !save_child_frame(ctx, &output.with_extension("before.png"))? {
                    return Ok(false);
                }
                let child = ctx
                    .data(|d| d.get_temp::<(Rect, f32)>(strip_id(self.floating[0].view)))
                    .context("destination strip")?
                    .0;
                let (target, scale) = native_strip(ctx).context("root window tab strip")?;
                let id = self.tabs[0].id;
                self.tab_drag = Some(DragSource::Main(id));
                self.advance_tab_pointer(child.center(), true, target, scale, ctx)?;
                ensure!(self.tab_drag.take() == Some(DragSource::TornOff(id)));
                self.capture_child(ctx);
                *stage = 39;
            }
            39 => {
                if !save_child_frame(ctx, &output.with_extension("entering.png"))? {
                    return Ok(false);
                }
                *stage = 43;
            }
            43 => {
                let preview = dock_preview(ctx).context("missing held preview")?;
                ensure!(
                    preview.view == self.floating[0].view && self.floating[0].tabs.len() == 1,
                    "preview must not transfer ownership before release"
                );
                if preview.started.elapsed().as_secs_f64() >= DOCK_DURATION {
                    self.capture_child(ctx);
                    *stage = 44;
                }
            }
            44 => {
                if !save_child_frame(ctx, &output.with_extension("held.png"))? {
                    return Ok(false);
                }

                let (target, scale) = native_strip(ctx).context("root after tear-off")?;
                ensure!(
                    self.floating.len() == 2,
                    "native moving window and drop destination"
                );
                let id = self.floating[1].current().id;
                let view = self.floating[0].view;
                if let Some((child, _)) = ctx.data(|d| d.get_temp::<(Rect, f32)>(strip_id(view))) {
                    self.tab_drag = Some(DragSource::TornOff(id));
                    self.advance_tab_pointer(child.center(), true, target, scale, ctx)?;
                    let slot = dock_preview(ctx).context("held tab preview")?.slot;
                    self.advance_tab_pointer(child.center(), false, target, scale, ctx)?;
                    ensure!(
                        dock_preview(ctx).is_none() && self.floating[0].active == slot,
                        "release must keep preview position"
                    );
                    ensure!(
                        self.floating.len() == 1
                            && self.floating[0].view == view
                            && self.floating[0].tabs.len() == 2
                            && self.floating[0].current().id == id,
                        "native dock into detached window"
                    );
                    *stage = 40;
                }
            }
            40 if !self.floating[0].current().surfaces.is_empty() => {
                self.capture_child(ctx);
                *stage = 42;
            }
            42 => {
                if !save_child_frame(ctx, &output.with_extension("docked.png"))? {
                    return Ok(false);
                }
                let (target, scale) = native_strip(ctx).context("empty root tab strip")?;
                let id = self.floating[0].current().id;
                self.tab_drag = Some(DragSource::Grouped(id));
                self.advance_tab_pointer(target.center(), true, target, scale, ctx)?;
                self.advance_tab_pointer(target.center(), false, target, scale, ctx)?;
                ensure!(
                    self.tabs[0].id == id
                        && self.floating.len() == 1
                        && self.floating[0].tabs.len() == 1,
                    "native return one of two tabs"
                );
                *stage = 41;
            }
            41 if !self.floating[0].current().surfaces.is_empty() => {
                let (target, scale) = native_strip(ctx).context("root window tab strip")?;
                self.tab_drag = Some(DragSource::Floating(self.floating[0].current().id));
                self.advance_tab_pointer(target.center(), false, target, scale, ctx)?;
                *stage = 5;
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
                let id = self.floating[0].current().id;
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
                self.rejoin(self.floating[0].current().id, ctx);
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
    let aligned = follow_position(cursor, 1.25, exact);
    ensure!(
        ((aligned.to_vec2() + exact) * 1.25 - cursor.to_vec2()).length() < 0.1,
        "held point remains under the physical cursor at 125% DPI"
    );
    Ok(())
}
