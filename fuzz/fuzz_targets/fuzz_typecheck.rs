#![no_main]

use axiom::compiler::Compiler;
use axiom::type_checker::TypeChecker;
use libfuzzer_sys::fuzz_target;

// Anything that survives parsing must also survive type-checking without a
// panic — same contract as fuzz_parse, one layer deeper. This is the same
// `compile_and_check` path `axiom check`/`inspect`/`graph` use, and it never
// executes the program, so a hang here can only mean unbounded recursion in
// the checker itself, not an infinite `.ax` loop.
fuzz_target!(|data: &[u8]| {
    if let Ok(source) = std::str::from_utf8(data) {
        if let Ok((strata, globals)) = Compiler::new(source).compile() {
            let mut checker = TypeChecker::new();
            let _ = checker.check_program(&strata, &globals);
        }
    }
});
