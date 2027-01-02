//! Worker-local Enchant adapter for the pure spellcheck checker.
//!
//! Enchant objects are intentionally not shared with GTK or the main thread.
//! The worker loop owns one session and reuses its requested `en_US`
//! dictionary for subsequent snapshots.

use crate::spellcheck::SpellDictionary;
use std::ffi::CString;
use std::os::raw::c_char;
use std::sync::OnceLock;

// Enchant's C API has no lifetime annotation for the prefix pointer. Keep
// the CString alive for the process even if the implementation retains it.
static ENCHANT_PREFIX: OnceLock<CString> = OnceLock::new();

extern "C" {
    fn enchant_set_prefix_dir(prefix: *const c_char);
}

fn configure_relocation_prefix() {
    // AppRun supplies this only inside the AppImage. Normal host installs
    // use Enchant's compiled-in prefix and need no environment variable.
    let Ok(prefix) = std::env::var("INITXY_ENCHANT_PREFIX") else {
        return;
    };
    let Ok(prefix) = CString::new(prefix) else {
        return;
    };
    let prefix = ENCHANT_PREFIX.get_or_init(|| prefix);
    // Enchant's public relocation API is process-global. Production uses a
    // single worker-local session and calls this before creating its broker.
    unsafe { enchant_set_prefix_dir(prefix.as_ptr()) };
}

pub const SPELL_CHECK_LANGUAGE: &str = "en_US";

pub struct EnchantSession {
    // Fields drop in declaration order: free the dictionary before its broker.
    dictionary: Option<enchant::Dict>,
    broker: Option<enchant::Broker>,
}

impl EnchantSession {
    pub fn new() -> Self {
        Self {
            dictionary: None,
            broker: None,
        }
    }

    fn dictionary(&mut self) -> Result<&enchant::Dict, String> {
        if self.dictionary.is_none() {
            configure_relocation_prefix();
            let mut broker = enchant::Broker::new();
            match broker.request_dict(SPELL_CHECK_LANGUAGE) {
                Ok(dictionary) => {
                    // Keep the broker alive for as long as its dictionary.
                    self.broker = Some(broker);
                    self.dictionary = Some(dictionary);
                }
                Err(error) => {
                    // `find_misspellings` stops at the first error. A later
                    // worker job may retry, allowing a dictionary installed
                    // after startup to become available without a restart.
                    return Err(format!(
                        "{SPELL_CHECK_LANGUAGE} dictionary unavailable: {error}"
                    ));
                }
            }
        }
        Ok(self
            .dictionary
            .as_ref()
            .expect("dictionary is initialized above"))
    }
}

impl SpellDictionary for EnchantSession {
    fn is_correct(&mut self, word: &str) -> Result<bool, String> {
        self.dictionary()?.check(word)
    }
}

impl Default for EnchantSession {
    fn default() -> Self {
        Self::new()
    }
}
