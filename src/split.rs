// The two panes share window chrome but not page, zoom, selection, or edit state.
fn split_rects(area: Rect, ratio: f32) -> [Rect; 3] {
    let gap = 8.0_f32.min(area.width().max(0.));
    let usable = (area.width() - gap).max(0.);
    // Allow small windows without inverted rectangles, while keeping a useful minimum
    // on both sides whenever there is room. 0.5 remains the fallback for bad state.
    let min = 160.0_f32.min(usable * 0.36);
    let fraction = if ratio.is_finite() { ratio } else { 0.5 };
    let divide = area.left() + (usable * fraction).clamp(min, usable - min);
    [
        Rect::from_min_max(area.min, pos2(divide, area.bottom())),
        Rect::from_min_max(pos2(divide, area.top()), pos2(divide + gap, area.bottom())),
        Rect::from_min_max(pos2(divide + gap, area.top()), area.max),
    ]
}

fn draw_split(
    ctx: &egui::Context,
    tabs: &mut [DocumentTab],
    current: usize,
    other: usize,
    left_id: u64,
    titles: &[TabLabel],
    full: &mut bool,
    ratio: &mut f32,
) -> Option<usize> {
    if current >= tabs.len() {
        return None;
    }
    if current == other
        || other >= tabs.len()
        || tabs[other].doc.is_none()
        || tabs[current].doc.is_none()
    {
        tabs[current].draw(ctx, titles, current, full);
        return None;
    }
    let (left, right) = if tabs[current].id == left_id {
        (current, other)
    } else {
        (other, current)
    };
    if let Err(err) = tabs[current].shortcuts(ctx, full) {
        tabs[current].error = err.to_string();
    }
    if !*full {
        tabs[current].toolbar(ctx, titles, current);
    }
    if tabs[current].book {
        tabs[current].bookmarks(ctx);
    }
    if tabs[current].props {
        tabs[current].properties(ctx);
    }

    let mut selected = None;
    let modal = tabs[current].prompt.is_some() || !tabs[current].error.is_empty();
    CentralPanel::default()
        .frame(Frame::NONE.fill(Color32::from_gray(231)))
        .show(ctx, |ui| {
            let area = ui.max_rect();
            if !area.is_positive() {
                return;
            }
            let [_, handle, _] = split_rects(area, *ratio);
            let divider = ui.interact(handle, Id::new("pdf_split_divider"), Sense::drag());
            if !modal && divider.dragged_by(PointerButton::Primary) {
                if let Some(p) = divider.interact_pointer_pos() {
                    let available = area.width() - handle.width();
                    if available > 0. {
                        *ratio =
                            ((p.x - area.left() - handle.width() * 0.5) / available).clamp(0., 1.);
                    }
                }
            }
            let divider = if modal {
                divider
            } else {
                divider.on_hover_cursor(CursorIcon::ResizeHorizontal)
            };
            let [left_rect, handle, right_rect] = split_rects(area, *ratio);

            // Widget focus and the global toolbar still belong to the previously active
            // document until the owner applies the returned press. The clicked pane gets
            // its own canvas gestures immediately.
            let pressed = !modal
                && ctx.input(|i| {
                    i.pointer.button_pressed(PointerButton::Primary)
                        || i.pointer.button_pressed(PointerButton::Secondary)
                });
            if pressed {
                if let Some(pos) = ctx.pointer_interact_pos() {
                    if !handle.contains(pos) {
                        if left_rect.contains(pos) && left != current {
                            selected = Some(left);
                        } else if right_rect.contains(pos) && right != current {
                            selected = Some(right);
                        }
                    }
                }
            }
            let active = selected.unwrap_or(current);
            let level = if divider.hovered() || divider.dragged() {
                174
            } else {
                204
            };
            ui.painter()
                .rect_filled(handle, 0., Color32::from_gray(level));

            for (index, inner) in [(left, left_rect), (right, right_rect)] {
                if !inner.is_positive() {
                    continue;
                }
                let clip = ui.clip_rect().intersect(inner);
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .id_salt(("pdf_split_pane", tabs[index].id))
                        .max_rect(inner),
                );
                child.set_clip_rect(clip);
                if let Err(err) = tabs[index].canvas_with_overlay(&mut child, index == active) {
                    tabs[index].error = err.to_string();
                }
                let color = if index == active {
                    Color32::from_rgb(55, 98, 153)
                } else {
                    Color32::from_gray(197)
                };
                child.painter().line_segment(
                    [inner.left_top(), inner.right_top()],
                    Stroke::new(2_f32, color),
                );
            }
        });
    // Do not run two shared search/dialog overlays. Once activated, the second pane's
    // own search text, edit/cursor and modal state are restored by the owner.
    if tabs[current].find.open {
        if let Err(err) = tabs[current].search_ui(ctx) {
            tabs[current].error = err.to_string();
        }
    }
    if tabs[current].job.is_some() {
        Area::new(Id::new(("busy", tabs[current].id)))
            .anchor(Align2::CENTER_TOP, vec2(0., 43.))
            .show(ctx, |ui| {
                Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("변환 중");
                    });
                });
            });
    }
    tabs[current].dialogs(ctx);
    selected
}

pub fn verify_split_layout() -> Result<()> {
    for width in [2., 236., 400., 1480.] {
        let area = Rect::from_min_size(pos2(81., 53.), vec2(width, 690.));
        for ratio in [-0.5, 0.22, 0.5, 0.88, 1.5, f32::NAN] {
            let [left, bar, right] = split_rects(area, ratio);
            ensure!(
                area.contains_rect(left) && area.contains_rect(bar) && area.contains_rect(right),
                "분할 영역이 창 밖으로 나감"
            );
            ensure!(
                left.right() == bar.left() && bar.right() == right.left(),
                "분할 영역 사이가 겹치거나 비어 있음"
            );
            ensure!(
                left.width() >= 0. && right.width() >= 0. && bar.width() <= 8.01,
                "작은 창에서 분할 영역 뒤집힘"
            );
            if width >= 900. {
                ensure!(
                    left.width() >= 160. && right.width() >= 160.,
                    "한쪽 영역이 조절 한계 아래로 줄어듦"
                );
            }
        }
    }
    Ok(())
}
