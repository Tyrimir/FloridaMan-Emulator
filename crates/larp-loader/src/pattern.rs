//! Short byte patterns that name a place in the title's code, and the one checked code write the trainer menu's
//! game actions make there (`game_actions`, `natives`). Ported from Mandy's `vipatch.rs` and `hooks.rs`
//! (`docs/mod-menu.md`): only what those two need, none of Mandy's build-specific patches.
//!
//! A pattern is text like `"8B 86 ?? ?? 00 00"` (`??`: any byte): it holds a few bytes of an instruction, never
//! data of the title, and must match exactly once. A write checks the bytes it replaces first, so another build
//! is left alone.
#![cfg_attr(not(windows), allow(dead_code))]

/// `IMAGE_SCN_MEM_EXECUTE`: a section of code.
pub(crate) const SCN_MEM_EXECUTE: u32 = 0x2000_0000;

/// A run of bytes to look for; `None` is any byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pattern(Vec<Option<u8>>);

impl Pattern {
    /// From text like `"8B 86 ?? ?? 00 00"`: two hexadecimal digits a byte, `??` any byte. A pattern with no
    /// byte to look for is none.
    pub(crate) fn parse(text: &str) -> Option<Pattern> {
        let bytes = text
            .split_ascii_whitespace()
            .map(|token| match token {
                "??" => Some(None),
                t if t.len() == 2 && t.bytes().all(|c| c.is_ascii_hexdigit()) => {
                    u8::from_str_radix(t, 16).ok().map(Some)
                }
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        bytes.iter().any(Option::is_some).then_some(Pattern(bytes))
    }

    /// Whether `bytes` begins with the pattern.
    pub(crate) fn matches(&self, bytes: &[u8]) -> bool {
        bytes.len() >= self.0.len()
            && self
                .0
                .iter()
                .zip(bytes)
                .all(|(want, have)| want.is_none_or(|w| w == *have))
    }

    /// The offsets in `code` the pattern is at, in order, `limit` of them at most.
    pub(crate) fn find(&self, code: &[u8], limit: usize) -> Vec<usize> {
        let mut found = Vec::new();
        // The first byte that is not `??` leads the search.
        let Some((lead, byte)) = self
            .0
            .iter()
            .enumerate()
            .find_map(|(i, b)| b.map(|b| (i, b)))
        else {
            return found;
        };
        let mut from = lead;
        while found.len() < limit && from < code.len() {
            let Some(step) = code[from..].iter().position(|&b| b == byte) else {
                break;
            };
            let start = from + step - lead;
            if self.matches(&code[start..]) {
                found.push(start);
            }
            from += step + 1;
        }
        found
    }
}

/// One code write: `rva` must hold exactly `expect` before `new` is written.
pub(crate) struct Patch<'a> {
    pub(crate) what: &'static str,
    pub(crate) rva: usize,
    pub(crate) expect: &'a [u8],
    pub(crate) new: &'a [u8],
}

/// Writes `p` into the image at `base`; false (nothing written) when the bytes there are not the expected ones or
/// the page cannot be made writable.
///
/// # Safety
/// `base` is a mapped image, `p.rva..p.rva + p.expect.len()` lies inside it, and no thread runs that code yet.
#[cfg(windows)]
pub(crate) unsafe fn apply(base: usize, p: &Patch<'_>) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let at = (base + p.rva) as *mut u8;
    // SAFETY: the caller's contract: the range is inside the mapped image.
    let now = unsafe { std::slice::from_raw_parts(at, p.expect.len()) };
    if now != p.expect || p.new.len() != p.expect.len() {
        tracing::warn!(what = p.what, "code write skipped: the bytes are not the expected ones");
        return false;
    }
    let mut old = 0;
    // SAFETY: changing the protection of those bytes only, restored below.
    if unsafe { VirtualProtect(at as _, p.new.len(), PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return false;
    }
    // SAFETY: writable now; the bytes are the ones checked above, and nothing runs them yet.
    unsafe {
        std::ptr::copy_nonoverlapping(p.new.as_ptr(), at, p.new.len());
        VirtualProtect(at as _, p.new.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), at as _, p.new.len());
    }
    tracing::info!(what = p.what, "code write applied");
    true
}

#[cfg(test)]
mod tests {
    use super::Pattern;

    #[test]
    fn a_pattern_is_found_wherever_it_is_and_no_further_than_the_limit() {
        let p = Pattern::parse("10 ?? 30").unwrap();
        let code = [0, 0x10, 0x20, 0x30, 0, 0x10, 0xFF, 0x30];
        assert_eq!(p.find(&code, usize::MAX), [1, 5]);
        assert_eq!(p.find(&code, 1), [1]);
        assert!(p.find(&code, 0).is_empty());
        assert!(!p.matches(&[0x10, 0x20]));
    }

    #[test]
    fn a_pattern_needs_a_byte_and_two_digits_a_byte() {
        assert!(Pattern::parse("?? ??").is_none());
        assert!(Pattern::parse("1 20").is_none());
        assert!(Pattern::parse("GG").is_none());
        assert!(Pattern::parse("").is_none());
    }
}
