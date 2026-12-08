use oh_script::{evaluate, ScriptError};
use oh_world::action::{Change, Snapshot, API_VERSION};

const STATE: Snapshot = Snapshot {
    actor: 7,
    target: 19,
    energy: 35,
    care: 20,
};

#[test]
fn runs_versioned_scripts_against_a_copy_of_state() {
    let script = r#"
        if _G ~= nil or os ~= nil or io ~= nil or require ~= nil or load ~= nil
            or debug ~= nil or coroutine ~= nil or pcall ~= nil then
            return { version = 92 }
        end
        if state.actor == 7 and state.target == 19 then
            local delta = 50 - state.energy
            state.energy = 12
            return { version = state.version, energy_delta = delta, care_delta = 9 }
        end
    "#;
    assert_eq!(
        evaluate(script, STATE).unwrap(),
        Change {
            energy_delta: 15,
            care_delta: 9
        }
    );
    assert_eq!(STATE.energy, 35);
    assert_eq!(API_VERSION, 1);
}

#[test]
fn rejects_schema_errors_and_enforces_execution_and_memory_limits() {
    for source in [
        "return { version = 2 }",
        "return { version = 1, extra = true }",
        "return { version = 1, energy_delta = 2.5 }",
        "return { version = 1, care_delta = 101 }",
        "return { version = 1, care_delta = '3' }",
        "return { version = 1, care_delta = 0/0 }",
    ] {
        assert!(
            matches!(evaluate(source, STATE), Err(ScriptError::Output(_))),
            "{source}"
        );
    }
    assert!(matches!(
        evaluate("while true do end", STATE),
        Err(ScriptError::ExecutionLimit)
    ));
    let allocate = "local t = {} for i=1,65536 do t[i] = {} end return { version = 1 }";
    assert!(matches!(
        evaluate(allocate, STATE),
        Err(ScriptError::MemoryLimit)
    ));
    assert!(matches!(
        evaluate(&" ".repeat(8193), STATE),
        Err(ScriptError::SourceLimit)
    ));
}
