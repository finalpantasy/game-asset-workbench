//! Synchronized Compare views and the divider over the shared image.
use super::{badge, title_case, App, Selection};
use crate::doc::Slot;
use crate::theme;
use crate::viewport::{hover_tag, Draw, ViewRegion, Viewport};
use crate::Args;
use eframe::egui::{self, Align2, FontId, Id, Key, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::sync::Arc;

const GAP: f32 = 12.0;
const HEADER: f32 = 30.0;
const DIVIDER_RADIUS: f32 = 11.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompareLayout {
    SideBySide,
    Swipe,
    ThreeWay,
}

impl CompareLayout {
    pub(super) fn from_args(args: &Args, has_third: bool) -> Result<Self, String> {
        match args.opt("--compare-layout") {
            Some("side-by-side") => Ok(Self::SideBySide),
            Some("swipe") => Ok(Self::Swipe),
            Some("three-way") => Ok(Self::ThreeWay),
            None if !args.flag("--compare-layout") => Ok(if has_third {
                Self::ThreeWay
            } else {
                Self::SideBySide
            }),
            _ => Err("--compare-layout requires side-by-side, swipe, or three-way".into()),
        }
    }

    fn count(self) -> usize {
        if self == Self::ThreeWay {
            3
        } else {
            2
        }
    }
}

fn columns(area: Rect, count: usize) -> impl Iterator<Item = Rect> {
    let width = ((area.width() - GAP * (count - 1) as f32) / count as f32).max(1.0);
    (0..count).map(move |index| {
        let offset = index as f32 * (width + GAP);
        Rect::from_min_size(
            area.min + Vec2::new(offset, 0.0),
            Vec2::new(width, area.height()),
        )
    })
}

fn regions(frame: Rect, layout: CompareLayout, split: f32) -> Vec<ViewRegion> {
    if layout == CompareLayout::Swipe {
        let x = divider_x(frame, split);
        return vec![
            ViewRegion {
                frame,
                clip: Rect::from_min_max(frame.min, Pos2::new(x, frame.bottom())),
            },
            ViewRegion {
                frame,
                clip: Rect::from_min_max(Pos2::new(x, frame.top()), frame.max),
            },
        ];
    }
    columns(frame, layout.count())
        .map(|frame| ViewRegion { frame, clip: frame })
        .collect()
}

fn divider_x(frame: Rect, split: f32) -> f32 {
    frame.left() + split * frame.width()
}

fn divider_input(ui: &mut egui::Ui, frame: Rect, split: &mut f32) {
    let x = divider_x(frame, *split);
    let grab = Rect::from_min_max(
        Pos2::new(x - DIVIDER_RADIUS, frame.top()),
        Pos2::new(x + DIVIDER_RADIUS, frame.bottom()),
    )
    .intersect(frame);
    let response = ui
        .interact(
            grab,
            Id::new("compare-swipe-divider"),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    if response.is_pointer_button_down_on() {
        response.request_focus();
        if let Some(pointer) = response.interact_pointer_pos() {
            *split = ((pointer.x - frame.left()) / frame.width()).clamp(0.0, 1.0);
        }
    }
    if response.has_focus() {
        ui.input(|input| {
            if input.key_pressed(Key::Home) {
                *split = 0.0;
            } else if input.key_pressed(Key::End) {
                *split = 1.0;
            } else {
                let step = i32::from(input.key_pressed(Key::ArrowRight))
                    - i32::from(input.key_pressed(Key::ArrowLeft));
                *split = (*split + step as f32 * 0.05).clamp(0.0, 1.0);
            }
        });
    }
    response.widget_info(|| {
        egui::WidgetInfo::slider(ui.is_enabled(), f64::from(*split) * 100.0, "Swipe divider")
    });
}

fn divider_paint(ui: &egui::Ui, frame: Rect, split: f32) {
    let x = divider_x(frame, split);
    let painter = ui.painter_at(frame);
    let center = Pos2::new(x, frame.center().y);
    let stroke = Stroke::new(1.0, theme::GOLD);
    painter.line_segment(
        [Pos2::new(x, frame.top()), Pos2::new(x, frame.bottom())],
        stroke,
    );
    painter.circle(center, DIVIDER_RADIUS, theme::PANEL, stroke);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        "↔",
        FontId::proportional(14.0),
        theme::GOLD,
    );
}

impl App {
    pub(super) fn compare_views(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let Some(a) = self.a.clone() else {
            ui.put(area, egui::Spinner::new().size(32.0));
            return;
        };
        let (b, c) = (self.b.clone(), self.c.clone());
        let layout = self.compare_layout;
        let swipe = layout == CompareLayout::Swipe;
        let docs = [
            Some(a.as_ref()),
            b.as_deref(),
            c.as_deref().filter(|_| layout == CompareLayout::ThreeWay),
        ];
        let slots = [
            (Slot::A, "A", theme::A_COLOR),
            (Slot::B, "B", theme::B_COLOR),
            (Slot::C, "C", theme::TEXT),
        ];
        let header = Rect::from_min_size(area.min, Vec2::new(area.width(), HEADER - 6.0));
        let frame = Rect::from_min_max(area.min + Vec2::new(0.0, HEADER), area.max);
        if frame.width() < 1.0 || frame.height() < 1.0 {
            return;
        }

        for (index, rect) in columns(header, layout.count()).enumerate() {
            let (slot, letter, color) = slots[index];
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.horizontal_centered(|ui| {
                    badge(ui, letter, color);
                    if let Some(doc) = docs[index] {
                        let label =
                            format!("{} · {} triangles", doc.label, doc.model.triangle_count());
                        ui.add(
                            egui::Label::new(RichText::new(label).strong().size(15.0)).truncate(),
                        )
                        .on_hover_text(doc.path.display().to_string());
                    } else if self.is_loading(slot) {
                        ui.add(egui::Spinner::new().size(14.0));
                        ui.label(RichText::new("Opening...").color(theme::WEAK));
                    } else {
                        ui.label(RichText::new("Choose a model above").color(theme::WEAK));
                    }
                });
            });
        }

        if swipe {
            divider_input(ui, frame, &mut self.swipe_split);
        }
        let regions = regions(frame, layout, self.swipe_split);
        if let Some(yaw) = self.reframe.take() {
            let mut camera = a.camera(regions[0].frame.width() / frame.height(), false);
            camera.yaw = yaw;
            self.cam = camera;
        }
        self.advance_time(ctx, self.playback_duration(docs));

        // Apply all pointer input before drawing any model, including input on B or C.
        let responses: Vec<_> = regions
            .iter()
            .enumerate()
            .map(|(index, region)| {
                let mut hit = region.clip;
                if swipe {
                    if index == 0 {
                        hit.max.x = (hit.max.x - DIVIDER_RADIUS).max(hit.min.x);
                    } else {
                        hit.min.x = (hit.min.x + DIVIDER_RADIUS).min(hit.max.x);
                    }
                }
                let response = ui.interact(
                    hit,
                    Id::new(("compare-view", index)),
                    Sense::click_and_drag(),
                );
                if docs[index].is_some() {
                    Viewport::control_camera(ui, &response, &mut self.cam, &self.view);
                }
                response
            })
            .collect();

        let diff = self
            .diff
            .clone()
            .filter(|diff| b.as_ref().is_some_and(|b| diff.matches(&a, b, self.tol)));
        let diff_id = diff.as_ref().map_or(0, |diff| Arc::as_ptr(diff) as usize);
        let selection = self.selection;
        let (show_dead, show_changes) = (self.show_dead, self.show_changes);
        let clip = self.clip.clone();
        let sim = self.sim_click.take();
        let mut hovered = None;
        let mut clicked = None;
        for (index, (region, response)) in regions.into_iter().zip(responses).enumerate() {
            let Some(doc) = docs[index] else { continue };
            if region.clip.width() <= 0.0 {
                continue;
            }
            let clip_index = clip.as_deref().and_then(|name| doc.clip_index(name));
            let mut caption = self.view_caption(doc, clip.is_some() && clip_index.is_none());
            let changed = diff.as_ref().and_then(|diff| match index {
                0 => Some(&diff.changed_a),
                1 => Some(&diff.changed_b),
                _ => None,
            });
            let texture_changed = |mesh, triangle| {
                changed
                    .and_then(|meshes| meshes.get(mesh))
                    .and_then(|triangles: &Vec<bool>| triangles.get(triangle))
                    .copied()
                    .unwrap_or(false)
            };
            let tint = |mesh: usize, triangle: usize| {
                if show_dead && doc.dead[mesh][triangle] {
                    return Some(theme::HL_DEAD);
                }
                if matches!(selection, Selection::Part(part) if doc.tri_parts[mesh][triangle] != part)
                {
                    return Some(theme::HL_DIM);
                }
                if show_changes && texture_changed(mesh, triangle) {
                    return Some(theme::HL_CHANGED);
                }
                None
            };
            let tint_key = self.tint_key(if changed.is_some() { diff_id } else { 0 });
            let (pose_cache, viewport) = match index {
                0 => (&mut self.pose_a, &mut self.vp_a),
                1 => (&mut self.pose_b, &mut self.vp_b),
                _ => (&mut self.pose_c, &mut self.vp_c),
            };
            let (pose, pose_key) = pose_cache.get(doc, clip_index, self.time, &mut caption);
            let shown = viewport.paint(
                ui,
                region,
                &response,
                &self.cam,
                &self.view,
                Draw {
                    doc,
                    frame: &a,
                    pose,
                    pose_key,
                    tint: &tint,
                    tint_key,
                    caption,
                    sim_click: if index == 0 { sim } else { None },
                },
            );
            if let Some((mesh, triangle)) = shown.hovered {
                hovered = Some((doc, mesh, triangle, texture_changed(mesh, triangle)));
            }
            if let Some((mesh, triangle)) = shown.clicked {
                let part = doc.tri_parts[mesh][triangle];
                clicked = Some((part != 0).then_some(part));
            } else if shown.clicked_empty {
                clicked = Some(None);
            }
        }
        if swipe {
            divider_paint(ui, frame, self.swipe_split);
        }
        if let Some(clicked) = clicked {
            self.selection = match clicked {
                Some(part) if self.selection != Selection::Part(part) => Selection::Part(part),
                _ => Selection::None,
            };
        }
        self.hint = if swipe {
            "Drag the divider to swipe · Drag either side to turn · Scroll to zoom in Close-up"
        } else {
            "Drag to turn · Click a part to highlight it across views · Space plays the clip · F1 for help"
        }.into();
        if let Some((doc, mesh, triangle, changed)) = hovered {
            let part = doc.tri_parts[mesh][triangle];
            let name = if part != 0 {
                self.part_name(part)
            } else {
                "no part".into()
            };
            let name = title_case(&name);
            let mut tag = name.clone();
            if changed {
                tag.push_str("  ·  texture changed");
            }
            if doc.dead[mesh][triangle] {
                tag.push_str("  ·  dead triangle");
            }
            if self.advanced {
                tag.push_str(&format!(
                    "  ·  {} tri {triangle}",
                    doc.model.meshes[mesh].name
                ));
            }
            hover_tag(ui, &tag, if changed { theme::MAGENTA } else { theme::LINE });
            self.hint = format!("Click to select {name}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swipe_clips_share_the_same_projection_at_every_split() {
        let frame = Rect::from_min_size(Pos2::new(11.0, 20.0), Vec2::new(400.0, 300.0));
        for split in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let panes = regions(frame, CompareLayout::Swipe, split);
            assert_eq!(panes[0].frame, frame);
            assert_eq!(panes[1].frame, frame);
            assert_eq!(panes[0].clip.right(), panes[1].clip.left());
            assert_eq!(panes[0].clip.union(panes[1].clip), frame);
            assert_eq!(panes[0].clip.width(), frame.width() * split);
        }
    }

    #[test]
    fn three_side_by_side_views_use_equal_frames() {
        let frame = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(924.0, 300.0));
        let panes = regions(frame, CompareLayout::ThreeWay, 0.5);
        assert_eq!(panes.len(), 3);
        for pane in &panes {
            assert_eq!(pane.frame, pane.clip);
            assert_eq!(pane.frame.size(), Vec2::new(300.0, 300.0));
            assert!(frame.contains_rect(pane.frame));
        }
        assert_eq!(panes[1].frame.left(), panes[0].frame.right() + GAP);
        assert_eq!(panes[2].frame.left(), panes[1].frame.right() + GAP);
    }

    #[test]
    fn dragging_the_divider_changes_the_split() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(480.0, 360.0));
        let frame = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(400.0, 300.0));
        let mut split = 0.5;
        let mut run_frame = |events| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| divider_input(ui, frame, &mut split));
                },
            );
        };
        let start = frame.center();
        let end = Pos2::new(frame.left() + frame.width() * 0.75, start.y);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        run_frame(vec![]);
        run_frame(vec![egui::Event::PointerMoved(start), button(start, true)]);
        run_frame(vec![egui::Event::PointerMoved(end)]);
        run_frame(vec![button(end, false)]);
        assert_eq!(split, 0.75);
    }

    #[test]
    fn adding_a_third_cli_source_opens_three_way_unless_a_layout_is_set() {
        assert_eq!(
            CompareLayout::from_args(&Args(vec![]), true).unwrap(),
            CompareLayout::ThreeWay
        );
        let explicit = Args(vec!["--compare-layout".into(), "swipe".into()]);
        assert_eq!(
            CompareLayout::from_args(&explicit, true).unwrap(),
            CompareLayout::Swipe
        );
        let missing = Args(vec!["--compare-layout".into()]);
        assert!(CompareLayout::from_args(&missing, false).is_err());
    }
}
