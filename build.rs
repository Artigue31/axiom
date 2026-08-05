use std::env;
use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(axiom_gpu_ptx_available)");

    if env::var("CARGO_FEATURE_GPU").is_err() {
        return;
    }

    let cu_path = "src/gpu_kernels.cu";
    println!("cargo:rerun-if-changed={}", cu_path);
    // Without this, setting AXIOM_NVCC after a failed probe would do nothing until
    // the .cu file changed — the very remedy the warning below suggests.
    println!("cargo:rerun-if-env-changed=AXIOM_NVCC");

    let out_dir = env::var("OUT_DIR").expect("OUT_DIR set by cargo");
    let ptx_path = Path::new(&out_dir).join("axiom_kernels.ptx");
    let nvcc = env::var("AXIOM_NVCC").unwrap_or_else(|_| "nvcc".to_string());

    let mut cmd = Command::new(&nvcc);
    cmd.args(["--ptx", cu_path, "-o"]).arg(&ptx_path);
    // Without this, nvcc silently fuses `alpha * a[i] + b[i]` (saxpy) into a
    // single `fma.rn.f32` — one rounding — while the CPU fallback in gpu.rs
    // does the multiply and add as two separate, separately-rounded f32
    // operations. Found by a fresh adversarial audit, confirmed on real
    // hardware (RTX 5080): 44% of elements differed by 1 ULP between the
    // real GPU kernel and the "always-correct" CPU fallback for the *same*
    // input, contradicting this file's own module doc comment. vector_add/
    // vector_mul have no fusable multiply-add and were already bit-identical
    // either way; only saxpy was affected. `--fmad=false` makes nvcc emit
    // the same separately-rounded mul+add the CPU path does.
    cmd.arg("--fmad=false");

    // On Windows, nvcc shells out to a host C++ compiler (cl.exe) even for
    // device-only PTX generation. Outside a "Developer Command Prompt", cl.exe
    // isn't on PATH, so locate the MSVC toolchain the same way every other
    // Rust crate with a C dependency does and point nvcc at it explicitly.
    if cfg!(target_os = "windows") {
        let tool = cc::Build::new().opt_level(0).get_compiler();
        if tool.is_like_msvc() {
            cmd.arg("-ccbin").arg(tool.path());
        }
    }

    match cmd.status() {
        Ok(status) if status.success() => {
            println!("cargo::rustc-cfg=axiom_gpu_ptx_available");
        }
        Ok(status) => {
            println!(
                "cargo:warning=nvcc failed ({}) compiling {} — the gpu feature will fall back to CPU math at runtime",
                status,
                cu_path
            );
        }
        Err(err) => {
            println!(
                "cargo:warning=could not run '{}' ({}) — the gpu feature will fall back to CPU math at runtime; set AXIOM_NVCC to point at nvcc if it's not on PATH",
                nvcc, err
            );
        }
    }
}
