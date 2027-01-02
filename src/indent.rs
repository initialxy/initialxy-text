//! Pure indentation policy, detection, and line-editing calculations.
//!
//! GTK state and `EditorTab` lifetime management live in `editor.rs`; this
//! module deliberately has no GTK or `RefCell` dependencies.

pub const MAX_TAB_SIZE: u32 = 1000;
pub const DETECT_MAX_LINES: usize = 200;
pub const DETECT_MAX_BYTES: usize = 16 * 1024;
pub const DETECT_MAX_SAMPLES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndentUnit {
    Tabs,
    Spaces,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndentPolicy {
    pub unit: IndentUnit,
    pub tab_size: u32,
}

impl IndentPolicy {
    pub fn new(unit: IndentUnit, tab_size: u32) -> Self {
        Self {
            unit,
            tab_size: tab_size.clamp(1, MAX_TAB_SIZE),
        }
    }

    pub fn prefix(&self, levels: usize) -> String {
        match self.unit {
            IndentUnit::Tabs => "\t".repeat(levels),
            IndentUnit::Spaces => " ".repeat((self.tab_size as usize).saturating_mul(levels)),
        }
    }
}

impl Default for IndentPolicy {
    fn default() -> Self {
        Self::new(IndentUnit::Tabs, 2)
    }
}

/// Detection can determine only the properties supported by the samples.
/// In particular, tabs do not reveal their rendered width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndentDetection {
    pub unit: Option<IndentUnit>,
    pub tab_size: Option<u32>,
}

/// Manual choices are field-level so changing tab size does not freeze an
/// automatically detected indentation unit (and vice versa).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndentOverrides {
    pub unit: Option<IndentUnit>,
    pub tab_size: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndentState {
    pub defaults: IndentPolicy,
    pub detected: Option<IndentDetection>,
    pub manual: IndentOverrides,
}

impl IndentState {
    pub fn new(defaults: IndentPolicy) -> Self {
        Self {
            defaults,
            detected: None,
            manual: IndentOverrides::default(),
        }
    }

    pub fn resolve(&self) -> IndentPolicy {
        let detected = self.detected.unwrap_or_default();
        IndentPolicy::new(
            self.manual
                .unit
                .or(detected.unit)
                .unwrap_or(self.defaults.unit),
            self.manual
                .tab_size
                .or(detected.tab_size)
                .unwrap_or(self.defaults.tab_size),
        )
    }

    pub fn set_defaults(&mut self, defaults: IndentPolicy) {
        self.defaults = defaults;
    }

    pub fn detect(&mut self, text: &str) {
        self.detected = detect_indentation(text);
    }

    pub fn set_unit(&mut self, unit: IndentUnit) {
        self.manual.unit = Some(unit);
    }

    pub fn set_tab_size(&mut self, tab_size: u32) {
        self.manual.tab_size = Some(tab_size.clamp(1, MAX_TAB_SIZE));
    }
}

/// Inspect a bounded prefix and return a deterministic detection, or `None`
/// for blank, unindented, mixed, or ambiguous input. At most five useful
/// indented samples participate; no whole-file scan is performed.
pub fn detect_indentation(text: &str) -> Option<IndentDetection> {
    let prefix = bounded_prefix(text);
    let mut samples = Vec::new();
    for line in prefix.lines().take(DETECT_MAX_LINES) {
        if line.trim().is_empty() {
            continue;
        }
        let leading: String = line
            .chars()
            .take_while(|ch| matches!(ch, ' ' | '\t'))
            .collect();
        if leading.is_empty() {
            continue;
        }
        let tabs = leading.chars().filter(|ch| *ch == '\t').count();
        let spaces = leading.chars().filter(|ch| *ch == ' ').count();
        if tabs > 0 && spaces > 0 {
            return None;
        }
        samples.push((tabs > 0, spaces as u32));
        if samples.len() >= DETECT_MAX_SAMPLES {
            break;
        }
    }
    if samples.is_empty() {
        return None;
    }
    let tabbed = samples.iter().any(|(tabs, _)| *tabs);
    let spaced = samples.iter().any(|(tabs, _)| !*tabs);
    if tabbed && spaced {
        return None;
    }
    if tabbed {
        return Some(IndentDetection {
            unit: Some(IndentUnit::Tabs),
            tab_size: None,
        });
    }

    let mut unit = 0;
    for (_, spaces) in &samples {
        unit = gcd(unit, *spaces);
    }
    if unit == 0 {
        return None;
    }
    // Different counts with only a one-space gcd are ambiguous; a uniform
    // one-space indent remains a valid, explicit detection.
    if unit == 1 && samples.iter().any(|(_, spaces)| *spaces != 1) {
        return None;
    }
    Some(IndentDetection {
        unit: Some(IndentUnit::Spaces),
        tab_size: Some(unit),
    })
}

fn bounded_prefix(text: &str) -> &str {
    let mut end = 0;
    for (index, ch) in text.char_indices() {
        if index + ch.len_utf8() > DETECT_MAX_BYTES {
            break;
        }
        end = index + ch.len_utf8();
    }
    &text[..end]
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let remainder = a % b;
        a = b;
        b = remainder;
    }
    a
}

/// Apply one indentation level to a single line without its terminator.
/// Blank lines are left alone. Existing tabs are never converted.
pub fn indent_line(line: &str, policy: IndentPolicy, unindent: bool) -> String {
    if line.trim().is_empty() {
        return line.to_string();
    }
    if !unindent {
        return format!("{}{}", policy.prefix(1), line);
    }
    match policy.unit {
        IndentUnit::Tabs => line.strip_prefix('\t').unwrap_or(line).to_string(),
        IndentUnit::Spaces => {
            if line.starts_with('\t') {
                return line.to_string();
            }
            let spaces = line.chars().take_while(|ch| *ch == ' ').count();
            let remove = spaces.min(policy.tab_size as usize);
            format!("{}{}", " ".repeat(spaces - remove), &line[spaces..])
        }
    }
}

pub fn indent_lines(lines: &mut [String], policy: IndentPolicy, unindent: bool) {
    for line in lines {
        *line = indent_line(line, policy, unindent);
    }
}
