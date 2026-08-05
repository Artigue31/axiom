#![no_main]

use axiom::compiler::Compiler;
use libfuzzer_sys::fuzz_target;

// The parser must never panic on arbitrary bytes: reject with a `Result::Err`,
// or accept — but not crash. Malformed input is exactly what a hand-written,
// line-oriented parser is most likely to mishandle (index math, slicing on
// non-ASCII byte boundaries, unbounded recursion on nested constructs).
fuzz_target!(|data: &[u8]| {
    if let Ok(source) = std::str::from_utf8(data) {
        let _ = Compiler::new(source).compile();
    }
});
