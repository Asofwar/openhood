//! Embedded Lua (mlua) for content behaviour: object interactions and events.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use mlua::{ChunkMode, HookTriggers, Lua, LuaOptions, StdLib, Table, Value, VmState};
use oh_world::action::{Change, Snapshot, API_VERSION};
use thiserror::Error;

const MAX_SOURCE: usize = 8192;
const MAX_MEMORY: usize = 192 * 1024;
const HOOK_INTERVAL: u32 = 1000;
const MAX_INSTRUCTIONS: u32 = 40_000;
const MAX_TIME: Duration = Duration::from_millis(100);

/// A script was rejected before it could publish any world state.
#[derive(Debug, Error)]
pub enum ScriptError {
    #[error("action source exceeds {MAX_SOURCE} bytes")]
    SourceLimit,
    #[error("action exhausted its Lua memory budget")]
    MemoryLimit,
    #[error("action exhausted its Lua execution budget")]
    ExecutionLimit,
    #[error("invalid Lua action result: {0}")]
    Output(&'static str),
    #[error("Lua action failed: {0}")]
    Lua(String),
}

/// Evaluates a text-only Lua action in a fresh VM with a copied versioned snapshot.
///
/// The caller owns validation and publication of world state. Lua returns a proposal.
pub fn evaluate(source: &str, state: Snapshot) -> Result<Change, ScriptError> {
    evaluate_timed(source, state, |start| start.elapsed())
}

/// Evaluates one action with a fixed elapsed time supplied by a test fixture.
#[cfg(any(test, feature = "test-clock"))]
pub fn evaluate_at_elapsed(
    source: &str,
    state: Snapshot,
    elapsed: Duration,
) -> Result<Change, ScriptError> {
    evaluate_timed(source, state, move |_| elapsed)
}

fn evaluate_timed(
    source: &str,
    state: Snapshot,
    elapsed: impl Fn(Instant) -> Duration + Copy + 'static,
) -> Result<Change, ScriptError> {
    if source.len() > MAX_SOURCE {
        return Err(ScriptError::SourceLimit);
    }
    let lua = Lua::new_with(StdLib::NONE, LuaOptions::default()).map_err(lua_error)?;
    lua.set_memory_limit(MAX_MEMORY).map_err(lua_error)?;
    let environment = lua.create_table().map_err(lua_error)?;
    let snapshot = lua
        .create_table_from([
            ("version", u32::from(API_VERSION)),
            ("actor", state.actor),
            ("target", state.target),
            ("energy", u32::from(state.energy)),
            ("care", u32::from(state.care)),
        ])
        .map_err(lua_error)?;
    environment.raw_set("state", snapshot).map_err(lua_error)?;

    let expired = Rc::new(Cell::new(false));
    let limit = Rc::clone(&expired);
    let executed = Cell::new(0);
    let start = Instant::now();
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(HOOK_INTERVAL),
        move |_, _| {
            executed.set(executed.get() + HOOK_INTERVAL);
            if executed.get() >= MAX_INSTRUCTIONS || elapsed(start) >= MAX_TIME {
                limit.set(true);
                return Err(mlua::Error::RuntimeError("action execution limit".into()));
            }
            Ok(VmState::Continue)
        },
    )
    .map_err(lua_error)?;
    let result = lua
        .load(source)
        .set_name("action")
        .set_mode(ChunkMode::Text)
        .set_environment(environment)
        .eval::<Value>();
    if expired.get() || elapsed(start) >= MAX_TIME {
        return Err(ScriptError::ExecutionLimit);
    }
    match result.map_err(lua_error)? {
        Value::Table(table) => decode(table),
        _ => Err(ScriptError::Output("expected a table")),
    }
}

fn decode(table: Table) -> Result<Change, ScriptError> {
    let mut version = false;
    let mut effect = Change::default();
    for entry in table.pairs::<Value, Value>() {
        let (key, value) = entry.map_err(lua_error)?;
        let Value::String(key) = key else {
            return Err(ScriptError::Output("expected named fields"));
        };
        let Value::Integer(value) = value else {
            return Err(ScriptError::Output("expected integer values"));
        };
        match key.as_bytes().as_ref() {
            b"version" if value == i64::from(API_VERSION) => version = true,
            b"version" => return Err(ScriptError::Output("unsupported version")),
            b"energy_delta" => {
                effect.energy_delta = value
                    .try_into()
                    .map_err(|_| ScriptError::Output("energy_delta outside range"))?
            }
            b"care_delta" => {
                effect.care_delta = value
                    .try_into()
                    .map_err(|_| ScriptError::Output("care_delta outside range"))?
            }
            _ => return Err(ScriptError::Output("unknown field")),
        }
    }
    if !version {
        return Err(ScriptError::Output("missing version"));
    }
    if !effect.is_valid() {
        return Err(ScriptError::Output("change outside -100..=100"));
    }
    Ok(effect)
}

fn lua_error(error: mlua::Error) -> ScriptError {
    match error {
        mlua::Error::MemoryError(_) => ScriptError::MemoryLimit,
        error => ScriptError::Lua(error.to_string().chars().take(200).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deadline_also_applies_to_actions_shorter_than_one_hook_interval() {
        let state = Snapshot {
            actor: 1,
            target: 2,
            energy: 35,
            care: 0,
        };
        let action = "return { version = 1, energy_delta = 20 }";
        let just_before = MAX_TIME - Duration::from_nanos(1);
        assert_eq!(
            evaluate_at_elapsed(action, state, just_before)
                .unwrap()
                .energy_delta,
            20
        );
        assert!(matches!(
            evaluate_at_elapsed(action, state, MAX_TIME),
            Err(ScriptError::ExecutionLimit)
        ));
        assert!(matches!(
            evaluate_at_elapsed("while true do end", state, Duration::ZERO),
            Err(ScriptError::ExecutionLimit)
        ));
    }
}
