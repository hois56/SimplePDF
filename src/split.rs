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
    sync_scroll: &mut bool,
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
    let reading_key = *sync_scroll
        && ctx.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    Event::Key {
                        pressed: true,
                        key: Key::PageUp
                            | Key::PageDown
                            | Key::Home
                            | Key::End
                            | Key::Space
                            | Key::ArrowUp
                            | Key::ArrowDown
                            | Key::ArrowLeft
                            | Key::ArrowRight,
                        ..
                    }
                )
            })
        });
    let before_key = if reading_key {
        let view = tabs[current].view;
        tabs[current].split_position(view).ok()
    } else {
        None
    };
    let previous_mode = tabs[current].mode;
    if let Err(err) = tabs[current].shortcuts(ctx, full) {
        tabs[current].error = err.to_string();
    }
    if !*full {
        tabs[current].toolbar(ctx, titles, current);
    }
    // The shared editing tool must already be armed when the other canvas receives
    // its first click. A suspended editor keeps ownership of its own draft.
    let mode = tabs[current].mode;
    let peer = &mut tabs[other];
    if peer.edit.is_none() && peer.job.is_none() {
        let next = if matches!(mode, Mode::Edit | Mode::EditImage)
            && peer.mode != mode
            && peer.doc.as_ref().is_some_and(|s| s.doc.editable())
        {
            Some(mode)
        } else if matches!(previous_mode, Mode::Edit | Mode::EditImage)
            && mode != previous_mode
            && peer.mode == previous_mode
        {
            Some(Mode::View)
        } else {
            None
        };
        if let Some(next) = next {
            if let Err(err) = peer.choose_mode(next) {
                peer.error = err.to_string();
            }
        }
    }
    if tabs[current].book {
        tabs[current].bookmarks(ctx);
    }
    if tabs[current].props {
        tabs[current].properties(ctx);
    }

    let mut selected = None;
    let modal = tabs[current].prompt.is_some()
        || tabs[current].workspace_open()
        || !tabs[current].error.is_empty();
    CentralPanel::default()
        .frame(Frame::NONE.fill(Color32::from_gray(231)))
        .show(ctx, |ui| {
            let changed = ui.horizontal(|ui| {
                ui.label(RichText::new("분할 보기").color(Color32::from_gray(94)));
                ui.separator();
                ui.add_enabled(!modal, Checkbox::new(sync_scroll, "동시 스크롤"))
                    .on_hover_text("두 문서의 현재 위치를 유지하고, 이후 스크롤과 페이지 이동을 다른 쪽에도 적용합니다.")
                    .changed()
            }).inner;
            // Mouse toggling should not require clicking the PDF again for Page Down.
            // Keyboard-activated toggles retain their focus for accessibility.
            if changed && ctx.input(|i| i.pointer.button_released(PointerButton::Primary)) {
                ctx.memory_mut(|m| m.request_focus(tabs[current].canvas_id()));
            }
            let area = ui.available_rect_before_wrap();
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
            let activate = !modal
                && ctx.input(|i| {
                    // Keep the page under the pointer until the edit click completes.
                    // Activating on press could resize the canvas between press and release
                    // if the two tabs have different bookmarks or properties panels.
                    let primary = if matches!(mode, Mode::Edit | Mode::EditImage) {
                        i.pointer.button_clicked(PointerButton::Primary)
                    } else {
                        i.pointer.button_pressed(PointerButton::Primary)
                    };
                    primary || i.pointer.button_pressed(PointerButton::Secondary)
                });
            if activate {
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
            if !modal && ctx.input(|i| i.pointer.button_released(PointerButton::Primary))
                && tabs[other].mode == Mode::Edit && tabs[other].drag.is_some() {
                selected = Some(other);
            }
            let active = selected.unwrap_or(current);
            let level = if divider.hovered() || divider.dragged() {
                174
            } else {
                204
            };
            ui.painter()
                .rect_filled(handle, 0., Color32::from_gray(level));

            let vertical_wheel = !modal && *sync_scroll && !changed && ctx.input(|i| {
                i.events.iter().any(|event| matches!(event, Event::MouseWheel {delta, modifiers, ..}
                    if delta.y.abs() > f32::EPSILON && !modifiers.ctrl && !modifiers.command && !modifiers.shift))
            });
            let wheel_source = vertical_wheel.then(|| ctx.pointer_hover_pos()).flatten()
                .and_then(|pos| if left_rect.contains(pos) { Some(left) }
                    else if right_rect.contains(pos) { Some(right) } else { None });
            let mut follow = if !modal && *sync_scroll && !changed {
                if let Some(index) = wheel_source {
                    let view = if index == left { left_rect } else { right_rect };
                    let before = if index == current { before_key } else { None };
                    before.or_else(||tabs[index].split_position(view).ok()).map(|p| (index,p))
                } else {
                    before_key.map(|p|(current,p))
                }
            } else { None };
            let mut order = [(left, left_rect), (right, right_rect)];
            // Draw the reader side first so the follower is already at the new position
            // when its own canvas first paints in this same frame.
            if follow.is_some_and(|(index, _)| index == right) { order.swap(0,1); }
            for (index, inner) in order {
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
                if follow.is_some_and(|(source, _)| source == index) {
                    let (_, before) = follow.take().unwrap();
                    if tabs[index].error.is_empty() {
                        if let Ok(after) = tabs[index].split_position(inner) {
                            let (follower, view) = if index == left { (right, right_rect) } else { (left, left_rect) };
                            if let Err(err) = tabs[follower].follow_split_scroll(view, before, after) {
                                tabs[follower].error = err.to_string();
                            }
                        }
                    }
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

include!("split_scroll.rs");
