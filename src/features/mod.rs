pub mod autofill;

/// Debounce for keystroke-driven worker jobs (auto-fill, preview).
pub const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);
pub mod find;
pub mod preview;
