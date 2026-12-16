//! The game reads a 32-bit machine preference. Changes belong only to this
//! OpenHood profile and are never sent to a service.
use std::sync::Mutex;

static OVERRIDE: Mutex<Option<i32>> = Mutex::new(None);
const FILE: &str = "Telemetry.dword";

fn preference() -> Option<i32> {
    let file = super::directory()?.join(FILE);
    Some(i32::from_le_bytes(
        std::fs::read(file).ok()?.try_into().ok()?,
    ))
}

pub(crate) fn enabled() -> i8 {
    let current = OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
    let value = (*current).or_else(preference).or_else(|| {
        crate::game_locale::registry_dword(r"SOFTWARE\Sims(Steam)\The Sims 3", "Telemetry")
            .map(|v| v as i32)
    });
    i8::from(value.unwrap_or(0) != 0)
}

pub(crate) fn set(value: i32) {
    let mut current = OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = super::write(FILE, &value.to_le_bytes()) {
        eprintln!("Cannot save the device preference: {e}");
    }
    *current = Some(value);
}
