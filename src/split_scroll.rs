#[derive(Clone, Copy)]
struct SplitPosition {
    row: usize,
    offset: Option<f32>,
}

impl DocumentTab {
    fn split_position(&mut self, viewport: Rect) -> Result<SplitPosition> {
        let row = self.page / self.group_size();
        let limit = if viewport.is_positive() {
            self.row_layout(row, viewport)?.limit(viewport).y
        } else {
            0.
        };
        let offset =
            (limit > f32::EPSILON).then(|| ((limit - self.pan.y) / (2. * limit)).clamp(0., 1.));
        Ok(SplitPosition { row, offset })
    }

    fn follow_split_scroll(
        &mut self,
        viewport: Rect,
        before: SplitPosition,
        after: SplitPosition,
    ) -> Result<()> {
        // Following must never commit an edit or clear an in-progress pane gesture.
        if self.edit.is_some()
            || self.prompt.is_some()
            || self.job.is_some()
            || self.drag.is_some()
            || !self.error.is_empty()
            || !viewport.is_positive()
        {
            return Ok(());
        }
        let groups = self.group_size();
        let last = self.count().saturating_sub(1) / groups;
        let here = self.split_position(viewport)?;
        let direction = (after.row as i64) - (before.row as i64);
        let target = here.row as i64 + direction;
        if direction != 0 {
            let row = target.clamp(0, last as i64) as usize;
            if row != here.row {
                let horizontal = self.pan.x;
                self.go(row * groups)?;
                self.pan.x = horizontal;
            }
            let end = if direction > 0 { 0. } else { 1. };
            let offset = if target < 0 {
                0.
            } else if target > last as i64 {
                1.
            } else {
                after.offset.unwrap_or(end)
            };
            let y = self.row_layout(row, viewport)?.limit(viewport).y;
            self.pan.y = (1. - 2. * offset) * y;
        } else if let (Some(was), Some(now), Some(cursor)) =
            (before.offset, after.offset, here.offset)
        {
            let delta = now - was;
            if delta.abs() > 1e-5 {
                let y = self.row_layout(here.row, viewport)?.limit(viewport).y;
                self.pan.y = (1. - 2. * (cursor + delta).clamp(0., 1.)) * y;
            }
        }
        Ok(())
    }
}

pub fn verify_split_scroll() -> Result<()> {
    let source = Document::blank()?;
    let left = Document::blank()?;
    left.import(&source, &[0; 7])?;
    let right = Document::blank()?;
    right.import(&source, &[0; 4])?;
    let ctx = egui::Context::default();
    let mut tabs = [
        DocumentTab::new(0, FontDefinitions::default()),
        DocumentTab::new(1, FontDefinitions::default()),
    ];
    tabs[0].install_doc(Session::open(left.bytes()?, None, String::new())?);
    tabs[1].install_doc(Session::open(right.bytes()?, None, String::new())?);
    tabs.iter_mut().for_each(|t| t.book = false);
    tabs[0].go(1)?;
    tabs[1].go(2)?;
    let mut active = 0;
    let mut full = false;
    let mut ratio = 0.5;
    let mut sync = false;
    let titles = [
        TabLabel::from_tab(&tabs[0], false, true),
        TabLabel::from_tab(&tabs[1], false, true),
    ];
    let run = |tabs: &mut [DocumentTab],
               full: &mut bool,
               ratio: &mut f32,
               sync: &mut bool,
               active: &mut usize,
               events: Vec<Event>| {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1150., 740.))),
                events,
                ..Default::default()
            },
            |ctx| {
                if let Some(index) = draw_split(
                    ctx,
                    tabs,
                    *active,
                    1 - *active,
                    0,
                    &titles,
                    full,
                    ratio,
                    sync,
                ) {
                    *active = index;
                }
            },
        )
    };
    let wheel = |at: Pos2, delta: f32| {
        vec![
            Event::PointerMoved(at),
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0., delta),
                modifiers: Modifiers::NONE,
            },
        ]
    };
    run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        vec![],
    );
    let [lp, rp] = [tabs[0].view.center(), tabs[1].view.center()];
    run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        wheel(lp, -1.),
    );
    ensure!(
        tabs[0].page == 2 && tabs[1].page == 2,
        "동시 스크롤을 끈 상태에서 가리킨 쪽만 이동"
    );
    tabs[1].go(1)?;
    let controls = run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        vec![],
    );
    let toggle = label_position(&controls, "동시 스크롤").context("분할 동시 스크롤 체크 표시")?;
    for pressed in [true, false] {
        let event = Event::PointerButton {
            pos: toggle,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let _ = run(
            &mut tabs,
            &mut full,
            &mut ratio,
            &mut sync,
            &mut active,
            vec![Event::PointerMoved(toggle), event],
        );
    }
    ensure!(
        sync && tabs[0].page == 2 && tabs[1].page == 1,
        "동시 스크롤을 켜도 기존 위치 유지"
    );
    run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        wheel(rp, -1.),
    );
    ensure!(
        tabs[0].page == 3 && tabs[1].page == 2,
        "오른쪽 휠에서 왼쪽을 같은 양만큼 이동"
    );
    for pressed in [true, false] {
        let event = Event::Key {
            key: Key::PageDown,
            physical_key: Some(Key::PageDown),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        run(
            &mut tabs,
            &mut full,
            &mut ratio,
            &mut sync,
            &mut active,
            vec![event],
        );
    }
    ensure!(
        tabs[0].page == 4 && tabs[1].page == 3,
        "활성 쪽 Page Down 동시 이동"
    );
    run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        wheel(lp, -1.),
    );
    ensure!(
        tabs[0].page == 5 && tabs[1].page == 4,
        "짧은 문서는 마지막 페이지에서 멈춤"
    );
    run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        wheel(lp, 1.),
    );
    ensure!(
        tabs[0].page == 4 && tabs[1].page == 3,
        "끝에서 휠 반전 후 즉시 함께 이동"
    );
    tabs[0].change_zoom(2.);
    tabs[1].change_zoom(3.);
    run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        vec![],
    );
    let [before_l, before_r] = [tabs[0].pan.y, tabs[1].pan.y];
    let positions = [tabs[0].view.center(), tabs[1].view.center()];
    run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        wheel(positions[0], -1.),
    );
    ensure!(
        tabs[0].page == 4
            && tabs[1].page == 3
            && tabs[0].pan.y < before_l
            && tabs[1].pan.y < before_r,
        "서로 다른 줌에서 현재 페이지 안의 스크롤 동시 이동"
    );
    let no_follow = vec![
        Event::PointerMoved(positions[0]),
        Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0., 1.),
            modifiers: Modifiers::CTRL,
        },
    ];
    let zoom = tabs[1].zoom;
    let pan = tabs[1].pan;
    run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        no_follow,
    );
    ensure!(
        tabs[1].zoom == zoom && tabs[1].pan == pan,
        "Ctrl+휠 확대는 개별 적용"
    );
    for (index, unit, delta) in [
        (1, MouseWheelUnit::Line, vec2(0., -1.)),
        (0, MouseWheelUnit::Point, vec2(0., 12.5)),
        (1, MouseWheelUnit::Page, vec2(1., 0.)),
    ] {
        let before = [tabs[0].pan, tabs[1].pan];
        let pages = [tabs[0].page, tabs[1].page];
        let event = Event::MouseWheel {
            unit,
            delta,
            modifiers: Modifiers::SHIFT,
        };
        run(
            &mut tabs,
            &mut full,
            &mut ratio,
            &mut sync,
            &mut active,
            vec![Event::PointerMoved(positions[index]), event],
        );
        let movement = tabs[index].pan - before[index];
        ensure!(
            movement.x.signum() == (delta.y + delta.x).signum()
                && movement.x != 0.
                && movement.y == 0.
                && tabs[1 - index].pan == before[1 - index]
                && [tabs[0].page, tabs[1].page] == pages,
            "동시 스크롤 중 Shift+휠은 가리킨 PDF에서만 가로 이동"
        );
    }
    tabs[1].change_zoom(1.);
    let page = tabs[1].page;
    run(
        &mut tabs,
        &mut full,
        &mut ratio,
        &mut sync,
        &mut active,
        vec![
            Event::PointerMoved(rp),
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0., -4.),
                modifiers: Modifiers::SHIFT,
            },
        ],
    );
    ensure!(
        tabs[1].page == page && tabs[1].pan == Vec2::ZERO,
        "너비가 화면에 맞는 PDF에서 Shift+휠로 페이지가 넘어감"
    );
    Ok(())
}
