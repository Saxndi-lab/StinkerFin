//! Gamepads. A thread waits for buttons, because they don't come with the window's events.

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    /// The ones on the shoulders.
    Lb,
    Rb,
    Start,
    Select,
}

const FIRST_REPEAT: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(110);

/// The direction that is held, which counts again and again like a key.
#[derive(Default)]
struct Held {
    pad: Option<Button>,
    stick: [f32; 2],
    from_stick: Option<Button>,
    /// What repeats, and when it does next.
    next: Option<(Button, Instant)>,
}

impl Held {
    /// Returns the new direction if this starts one.
    fn hold(&mut self, now: Instant) -> Option<Button> {
        let direction = self.pad.or(self.from_stick);
        if direction == self.next.map(|n| n.0) {
            return None;
        }
        self.next = direction.map(|d| (d, now + FIRST_REPEAT));
        direction
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn press(&mut self, button: Button, down: bool, now: Instant) -> Option<Button> {
        if down {
            self.pad = Some(button);
        } else if self.pad == Some(button) {
            self.pad = None;
        }
        self.hold(now)
    }

    /// `axis` is 0 for left and right, and 1 for down and up.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn tilt(&mut self, axis: usize, value: f32, now: Instant) -> Option<Button> {
        self.stick[axis] = value;
        let [x, y] = self.stick;
        let most = x.abs().max(y.abs());
        // Leaving takes less than entering, so a direction doesn't flicker.
        if most < 0.4 {
            self.from_stick = None;
        } else if most > 0.6 {
            self.from_stick = Some(match () {
                () if x.abs() > y.abs() && x > 0.0 => Button::Right,
                () if x.abs() > y.abs() => Button::Left,
                () if y > 0.0 => Button::Up,
                () => Button::Down,
            });
        }
        self.hold(now)
    }

    fn repeat(&mut self, now: Instant) -> Option<Button> {
        let (direction, at) = self.next.as_mut().filter(|n| now >= n.1)?;
        *at = now + REPEAT;
        Some(*direction)
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn wait(&self, now: Instant) -> Duration {
        self.next.map_or(Duration::from_secs(5), |n| n.1.saturating_duration_since(now))
    }
}

/// Buttons as they are pressed. Wakes the window for each.
pub fn listen(ctx: &egui::Context) -> Receiver<Button> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    let send = move |b| tx.send(b).map(|()| ctx.request_repaint()).is_ok();
    let _ = std::thread::Builder::new().name("gamepad".into()).spawn(move || match std::env::var_os("STINKERFIN_PAD") {
        Some(file) => from_file(file.as_ref(), send),
        None => from_pads(send),
    });
    rx
}

#[cfg(windows)]
fn from_pads(send: impl Fn(Button) -> bool) {
    use gilrs::{Axis, Button as B, EventType};
    let mut pads = match gilrs::Gilrs::new() {
        Ok(pads) => pads,
        Err(e) => return eprintln!("Gamepads: {e}"),
    };
    let mut held = Held::default();
    loop {
        let event = pads.next_event_blocking(Some(held.wait(Instant::now()).max(Duration::from_millis(5))));
        let now = Instant::now();
        let direction = |b| match b {
            B::DPadUp => Some(Button::Up),
            B::DPadDown => Some(Button::Down),
            B::DPadLeft => Some(Button::Left),
            B::DPadRight => Some(Button::Right),
            _ => None,
        };
        let pressed = match event.map(|e| e.event) {
            Some(EventType::ButtonPressed(b, _)) => match b {
                B::South => Some(Button::A),
                B::East => Some(Button::B),
                B::West => Some(Button::X),
                B::North => Some(Button::Y),
                B::LeftTrigger => Some(Button::Lb),
                B::RightTrigger => Some(Button::Rb),
                B::Start => Some(Button::Start),
                B::Select => Some(Button::Select),
                b => direction(b).and_then(|d| held.press(d, true, now)),
            },
            Some(EventType::ButtonReleased(b, _)) => direction(b).and_then(|d| held.press(d, false, now)),
            Some(EventType::AxisChanged(Axis::LeftStickX, v, _)) => held.tilt(0, v, now),
            Some(EventType::AxisChanged(Axis::LeftStickY, v, _)) => held.tilt(1, v, now),
            Some(EventType::Disconnected) => {
                held = Held::default();
                None
            }
            _ => held.repeat(now),
        };
        if pressed.is_some_and(|b| !send(b)) {
            return;
        }
    }
}

#[cfg(not(windows))]
fn from_pads(_: impl Fn(Button) -> bool) {}

/// For testing without a gamepad: buttons are words that are added to a file, such as
/// "Down Down A". "Hold" makes the one before it repeat until the next word.
fn from_file(path: &std::path::Path, send: impl Fn(Button) -> bool) {
    let mut held = Held::default();
    let mut read = std::fs::read_to_string(path).map_or(0, |t| t.len());
    let mut last = None;
    loop {
        std::thread::sleep(Duration::from_millis(30));
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let new = text.get(read..).unwrap_or_default().to_owned();
        read = text.len();
        let now = Instant::now();
        for word in new.split_whitespace() {
            held.next = None;
            let button = match word {
                "Up" => Button::Up,
                "Down" => Button::Down,
                "Left" => Button::Left,
                "Right" => Button::Right,
                "A" => Button::A,
                "B" => Button::B,
                "X" => Button::X,
                "Y" => Button::Y,
                "Lb" => Button::Lb,
                "Rb" => Button::Rb,
                "Start" => Button::Start,
                "Select" => Button::Select,
                "Hold" => {
                    held.next = last.map(|b| (b, now));
                    continue;
                }
                _ => continue,
            };
            last = Some(button);
            if !send(button) {
                return;
            }
        }
        if held.repeat(now).is_some_and(|b| !send(b)) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_direction_repeats_until_it_is_let_go() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut held = Held::default();
        assert_eq!(held.press(Button::Down, true, at(0)), Some(Button::Down));
        assert_eq!(held.repeat(at(200)), None);
        assert_eq!(held.repeat(at(400)), Some(Button::Down));
        assert_eq!(held.repeat(at(450)), None);
        assert_eq!(held.repeat(at(520)), Some(Button::Down));
        assert_eq!(held.press(Button::Down, false, at(530)), None);
        assert_eq!(held.repeat(at(900)), None);
    }

    #[test]
    fn the_stick_counts_once_per_push() {
        let now = Instant::now();
        let mut held = Held::default();
        assert_eq!(held.tilt(0, 0.5, now), None);
        assert_eq!(held.tilt(0, 0.8, now), Some(Button::Right));
        assert_eq!(held.tilt(0, 1.0, now), None);
        // Shaking near the edge isn't another push.
        assert_eq!(held.tilt(0, 0.5, now), None);
        assert_eq!(held.tilt(0, 0.7, now), None);
        assert_eq!(held.tilt(0, 0.1, now), None);
        assert_eq!(held.tilt(1, -0.9, now), Some(Button::Down));
    }
}
