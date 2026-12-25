//! Controller input. Sleeps until something is pressed, so it costs nothing while idle.

use gilrs::{Axis, Button, EventType, Gilrs};
use std::time::{Duration, Instant};

const FIRST_REPEAT: Duration = Duration::from_millis(380);
const REPEAT: Duration = Duration::from_millis(110);

pub fn start(send: impl Fn(&'static str) + Send + 'static) {
    std::thread::spawn(move || {
        let mut pads = match Gilrs::new() {
            Ok(g) => g,
            Err(e) => return eprintln!("Controllers aren't available: {e}"),
        };
        let mut held: Option<(&'static str, Instant)> = None;
        let mut stick = (0.0f32, 0.0f32);
        let mut stick_dir = None;
        loop {
            let wait = held.map(|(_, at)| at.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)));
            let Some(ev) = pads.next_event_blocking(wait) else {
                if let Some((a, at)) = &mut held {
                    if Instant::now() >= *at {
                        send(a);
                        *at = Instant::now() + REPEAT;
                    }
                }
                continue;
            };
            let mut press = |a: &'static str| {
                send(a);
                held = Some((a, Instant::now() + FIRST_REPEAT));
            };
            match ev.event {
                EventType::ButtonPressed(b, _) => match b {
                    Button::DPadUp => press("up"),
                    Button::DPadDown => press("down"),
                    Button::DPadLeft => press("left"),
                    Button::DPadRight => press("right"),
                    Button::South => send("a"),
                    Button::East => send("b"),
                    Button::West => send("x"),
                    Button::North => send("y"),
                    Button::LeftTrigger => send("lb"),
                    Button::RightTrigger => send("rb"),
                    Button::Start => send("menu"),
                    _ => {}
                },
                EventType::ButtonReleased(Button::DPadUp | Button::DPadDown | Button::DPadLeft | Button::DPadRight, _)
                | EventType::Disconnected => held = None,
                EventType::AxisChanged(axis, v, _) => {
                    match axis {
                        Axis::LeftStickX => stick.0 = v,
                        Axis::LeftStickY => stick.1 = v,
                        _ => continue,
                    }
                    // Easier to stay in a direction than to enter it, so it never flickers at the edge.
                    let need = if stick_dir.is_some() { 0.4 } else { 0.6 };
                    let (x, y) = stick;
                    let dir = if x.abs().max(y.abs()) < need {
                        None
                    } else if x.abs() > y.abs() {
                        Some(if x > 0.0 { "right" } else { "left" })
                    } else {
                        Some(if y > 0.0 { "up" } else { "down" })
                    };
                    if dir != stick_dir {
                        stick_dir = dir;
                        match dir {
                            Some(d) => press(d),
                            None => held = None,
                        }
                    }
                }
                _ => {}
            }
        }
    });
}
