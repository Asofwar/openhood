//! Mood feedback for the PC accessory. World visibility and model tint have
//! their own script calls and do not consume this two-channel lamp state.
#[cfg(test)]
mod tests;
#[cfg(all(native_stubs, not(test)))]
#[allow(unsafe_code)]
mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Mode {
    Release = 0,
    Red = 1,
    Green = 2,
    Both = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lamp {
    mode: Mode,
    brightness: u8,
}

impl Lamp {
    const RELEASE: Self = Self {
        mode: Mode::Release,
        brightness: 128,
    };
    const INITIAL: Self = Self {
        mode: Mode::Green,
        brightness: 0,
    };

    fn from_mood([red, green, blue]: [f32; 3], mood: i32) -> Self {
        // The comparison with the average uses the wider PC intermediate.
        if f64::from(blue) > (f64::from(red) + f64::from(green)) * 0.5 * 0.9 {
            return Self {
                mode: Mode::Green,
                brightness: 255,
            };
        }
        // A dominant channel has a linear ramp from half to full power.
        // The low endpoint rounds up to 128. Interior values truncate.
        let (mode, step, span) = if red > 2. * green {
            (Mode::Red, -70 - mood.clamp(-100, -70), 30)
        } else if green > 2. * red {
            (Mode::Green, mood.clamp(-30, 100) + 30, 130)
        } else {
            return Self {
                mode: Mode::Both,
                brightness: 128,
            };
        };
        let brightness = if step == 0 {
            128
        } else {
            ((span + step) * 255 / (span * 2)) as u8
        };
        Self { mode, brightness }
    }

    fn report(self) -> [u8; 5] {
        [0x91, self.brightness, self.mode as u8, 0xb8, 0]
    }
}

trait Devices {
    /// Returns true if the current state needs replay after an arrival.
    fn refresh(&mut self) -> bool;
    fn send(&mut self, report: [u8; 5]);
}

struct Output<T> {
    lamp: Lamp,
    devices: Option<T>,
}

impl<T: Devices> Output<T> {
    const fn new() -> Self {
        Self {
            lamp: Lamp::RELEASE,
            devices: None,
        }
    }

    fn attach(&mut self, mut devices: T) {
        self.lamp = Lamp::INITIAL;
        devices.send(self.lamp.report());
        self.devices = Some(devices);
    }

    fn detach(&mut self) {
        self.lamp = Lamp::RELEASE;
        if let Some(mut devices) = self.devices.take() {
            devices.send(self.lamp.report());
        }
    }

    fn refresh(&mut self) {
        if let Some(devices) = &mut self.devices {
            if devices.refresh() {
                devices.send(self.lamp.report());
            }
        }
    }

    fn update(&mut self, visible: bool, rgb: [f32; 3], mood: i32) {
        let mut next = if rgb[0] < 0. {
            self.lamp
        } else {
            Lamp::from_mood(rgb, mood)
        };
        if !visible {
            next.brightness = 0;
        }
        if next != self.lamp {
            self.lamp = next;
            if let Some(devices) = &mut self.devices {
                devices.send(next.report());
            }
        }
    }
}

#[cfg(all(test, native_stubs))]
pub(crate) use live::reports;
#[cfg(native_stubs)]
pub(crate) use live::{process_device_changes, set_active, update};

#[cfg(native_stubs)]
mod live {
    #[cfg(test)]
    use super::tests::Receiver;
    #[cfg(not(test))]
    use super::windows::Receiver;
    use super::Output;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    fn output() -> MutexGuard<'static, Output<Receiver>> {
        static STATE: Mutex<Output<Receiver>> = Mutex::new(Output::new());
        STATE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(crate) fn reports() -> std::sync::Arc<Mutex<Vec<[u8; 5]>>> {
        output().devices.as_ref().unwrap().reports.clone()
    }

    pub(crate) fn set_active(active: bool) {
        let mut state = output();
        if active {
            state.attach(Receiver::default());
        } else {
            state.detach();
        }
    }

    pub(crate) fn process_device_changes() {
        output().refresh();
    }

    // The PC manager broadcasts to one set of devices regardless of player index.
    pub(crate) fn update(visible: bool, rgb: [f32; 3], mood: i32) {
        output().update(visible, rgb, mood);
    }
}
