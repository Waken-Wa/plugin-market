use extism_pdk::*;

/// Minimal entry point required by Extism for a UI-only theme plugin.
#[plugin_fn]
pub fn noop() -> FnResult<()> {
    Ok(())
}
