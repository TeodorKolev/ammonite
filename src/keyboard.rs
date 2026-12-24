//! The on-screen piano: 61 keys, C2 to C7. Keys light up for notes from the MIDI keyboard as well
//! as the mouse, and the mouse can play them (the harder you click towards the bottom, the louder).

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::shared::{EventSender, HIGHEST_NOTE, LOWEST_NOTE, Msg, Shared};

fn is_black(note: u8) -> bool {
    matches!(note % 12, 1 | 3 | 6 | 8 | 10)
}

/// Black keys lean away from the middle of the gap between two white keys.
fn black_key_shift(note: u8) -> f32 {
    match note % 12 {
        1 | 6 => -0.08,
        3 | 10 => 0.08,
        _ => 0.0,
    }
}

fn white_keys_before(note: u8) -> usize {
    (LOWEST_NOTE..note).filter(|n| !is_black(*n)).count()
}

fn white_key_count() -> usize {
    white_keys_before(HIGHEST_NOTE + 1)
}

struct Geometry {
    area: Rect,
    white_width: f32,
}

impl Geometry {
    fn new(area: Rect) -> Geometry {
        Geometry { area, white_width: area.width() / white_key_count() as f32 }
    }

    fn black_width(&self) -> f32 {
        self.white_width * 0.62
    }

    fn black_height(&self) -> f32 {
        self.area.height() * 0.62
    }

    fn key_rect(&self, note: u8) -> Rect {
        let boundary = self.area.left() + self.white_width * white_keys_before(note) as f32;
        if is_black(note) {
            let x = boundary - self.black_width() / 2.0 + black_key_shift(note) * self.white_width;
            Rect::from_min_size(
                Pos2::new(x, self.area.top()),
                Vec2::new(self.black_width(), self.black_height()),
            )
        } else {
            Rect::from_min_size(
                Pos2::new(boundary, self.area.top()),
                Vec2::new(self.white_width, self.area.height()),
            )
        }
    }

    /// Black keys sit on top, so they are tested first.
    fn note_at(&self, position: Pos2) -> Option<u8> {
        let notes = LOWEST_NOTE..=HIGHEST_NOTE;
        notes
            .clone()
            .filter(|n| is_black(*n))
            .chain(notes.filter(|n| !is_black(*n)))
            .find(|n| self.key_rect(*n).contains(position))
    }
}

const ACCENT: Color32 = Color32::from_rgb(255, 157, 46);

fn mix(a: Color32, b: Color32, amount: f32) -> Color32 {
    let lerp = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * amount).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

/// Draws the keyboard and plays notes from the mouse. `held` remembers the key under the pointer.
pub fn show(ui: &mut egui::Ui, shared: &Shared, sender: Option<&mut EventSender>, held: &mut Option<u8>) {
    let width = ui.available_width();
    // Fill the space below the controls, within sensible limits.
    let height = (ui.available_height() - 8.0).clamp(130.0, 340.0);
    let (response, painter) = ui.allocate_painter(Vec2::new(width, height), Sense::click_and_drag());
    let geometry = Geometry::new(response.rect);

    // Mouse playing.
    let target = if response.is_pointer_button_down_on() {
        response.interact_pointer_pos().and_then(|position| {
            geometry.note_at(position).map(|note| {
                let depth = ((position.y - geometry.area.top()) / geometry.area.height()).clamp(0.0, 1.0);
                (note, (40.0 + 87.0 * depth) as u8)
            })
        })
    } else {
        None
    };
    if target.map(|(note, _)| note) != *held {
        if let Some(sender) = sender {
            if let Some(old) = *held {
                sender.send(Msg::NoteOff { note: old });
            }
            if let Some((note, velocity)) = target {
                sender.send(Msg::NoteOn { note, velocity });
            }
        }
        *held = target.map(|(note, _)| note);
    }

    // White keys, then black keys on top.
    painter.rect_filled(geometry.area.expand(4.0), 6.0, Color32::from_rgb(12, 13, 14));
    let white = Color32::from_rgb(238, 236, 230);
    for note in (LOWEST_NOTE..=HIGHEST_NOTE).filter(|n| !is_black(*n)) {
        let rect = geometry.key_rect(note);
        let velocity = shared.key_velocity(note);
        let fill =
            if velocity > 0 { mix(white, ACCENT, 0.55 + 0.45 * f32::from(velocity) / 127.0) } else { white };
        painter.rect_filled(rect.shrink2(Vec2::new(0.5, 0.0)), 0.0, fill);
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, Color32::from_rgb(124, 122, 116)),
            StrokeKind::Inside,
        );
        if note % 12 == 0 {
            painter.text(
                rect.center_bottom() - Vec2::new(0.0, 8.0),
                Align2::CENTER_BOTTOM,
                format!("C{}", note / 12 - 1),
                FontId::proportional(13.0),
                Color32::from_rgb(85, 83, 79),
            );
        }
    }
    for note in (LOWEST_NOTE..=HIGHEST_NOTE).filter(|n| is_black(*n)) {
        let rect = geometry.key_rect(note);
        let velocity = shared.key_velocity(note);
        let fill = if velocity > 0 {
            mix(Color32::from_rgb(52, 54, 59), ACCENT, 0.7 + 0.3 * f32::from(velocity) / 127.0)
        } else {
            Color32::from_rgb(26, 27, 30)
        };
        painter.rect_filled(rect, 3.0, fill);
        painter.rect_stroke(rect, 3.0, Stroke::new(1.0, Color32::from_rgb(74, 77, 83)), StrokeKind::Inside);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboard_has_61_keys_and_36_white_keys() {
        assert_eq!(usize::from(HIGHEST_NOTE - LOWEST_NOTE) + 1, 61);
        assert_eq!(white_key_count(), 36);
    }

    #[test]
    fn hit_testing_prefers_black_keys_and_finds_white_keys() {
        let geometry = Geometry::new(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 200.0)));

        let c_sharp = geometry.key_rect(37);
        assert_eq!(geometry.note_at(c_sharp.center()), Some(37));

        // Below the black keys the same column is the white key C2/D2.
        let below = Pos2::new(c_sharp.center().x, 180.0);
        assert!(matches!(geometry.note_at(below), Some(36 | 38)));

        assert_eq!(geometry.note_at(Pos2::new(5.0, 180.0)), Some(36));
        assert_eq!(geometry.note_at(Pos2::new(715.0, 180.0)), Some(96));
        assert_eq!(geometry.note_at(Pos2::new(-5.0, 100.0)), None);
    }
}
