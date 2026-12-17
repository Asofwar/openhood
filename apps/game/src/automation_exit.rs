//! Preserve a script-requested exit status through the isolated boot supervisor.
use anyhow::{Context, Result};
use std::fmt;
use std::path::Path;

#[derive(Debug)]
pub(crate) struct Code(pub i32);

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Automation result {}", self.0)
    }
}

impl std::error::Error for Code {}

#[allow(unsafe_code)]
pub(crate) fn finish(library: &Path) -> Result<()> {
    type Read = extern "system" fn() -> i32;
    // SAFETY: use the same trusted ScriptCore library still mapped by Mono.
    let module = unsafe { libloading::Library::new(library) }.context("open the script API")?;
    // SAFETY: versioned scalar export. The module outlives its invocation.
    let read = unsafe { module.get::<Read>(b"oh_automation_exit_code_v1") }
        .context("find the automation result")?;
    let value = read();
    if value != 0 {
        let code = Code(value);
        crate::script_boot::stage(&code.to_string())?;
        return Err(code.into());
    }
    Ok(())
}

/// Only a matching boot stage and exit status identify a requested result.
pub(crate) fn requested(stage: Option<&str>, status: Option<i32>) -> Option<Code> {
    let code = stage?
        .strip_prefix("Automation result ")?
        .parse::<i32>()
        .ok()?;
    if code == 0 {
        return None;
    }
    #[cfg(windows)]
    let expected = code;
    #[cfg(not(windows))]
    let expected = code & 255;
    (status == Some(expected)).then_some(Code(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_failure_is_propagated_only_for_matching_automation_result() {
        assert_eq!(
            requested(Some("Automation result 17"), Some(17)).unwrap().0,
            17
        );
        assert!(requested(Some("Automation result 17"), Some(1)).is_none());
        assert!(requested(Some("Automation result 0"), Some(0)).is_none());
        assert!(requested(None, Some(17)).is_none());
        #[cfg(windows)]
        assert_eq!(
            requested(Some("Automation result -7"), Some(-7)).unwrap().0,
            -7
        );
    }
}
