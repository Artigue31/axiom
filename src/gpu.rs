#![cfg(feature = "gpu")]

//! Real CUDA execution when a compiler+device are available at build/run time,
//! with an honest, always-correct CPU fallback otherwise. Three distinct states:
//! - `CudaKernels`: a CUDA context was created AND the PTX kernels (compiled by
//!   `build.rs` via `nvcc`, see `src/gpu_kernels.cu`) loaded successfully — kernels
//!   actually run on the device.
//! - `CudaContextOnly`: a CUDA device was detected, but `nvcc` wasn't available at
//!   build time (or module load failed), so there is nothing to launch — falls back
//!   to CPU math.
//! - `CpuFallback`: no CUDA device at all.
//!
//! Any runtime failure while actually launching a kernel (not just "kernels were
//! never available") also falls back to CPU math for that call, so a flaky driver
//! never crashes the interpreter — it just gets slower for that one call.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use cust::context::{Context, CurrentContext};
use cust::memory::{CopyDestination, DeviceBuffer};
use cust::module::Module;
use cust::stream::Stream;
#[cfg(axiom_gpu_ptx_available)]
use cust::stream::StreamFlags;

#[cfg(axiom_gpu_ptx_available)]
const KERNEL_PTX: &str = include_str!(concat!(env!("OUT_DIR"), "/axiom_kernels.ptx"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuBackendKind {
    CpuFallback,
    CudaContextOnly,
    CudaKernels,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuDeviceInfo {
    pub kind: GpuBackendKind,
    pub device_label: String,
    pub cuda_available: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KernelReport {
    pub kernel: String,
    pub backend: String,
    pub elements: usize,
    pub iterations: usize,
    pub elapsed_ms: f64,
    pub checksum: f64,
}

struct GpuRuntime {
    ctx: Option<Context>,
    module: Option<Module>,
    stream: Option<Stream>,
    info: GpuDeviceInfo,
}

impl GpuRuntime {
    fn init(device_id: u32) -> Self {
        let ctx = match cust::quick_init() {
            Ok(ctx) => ctx,
            Err(err) => {
                return Self {
                    ctx: None,
                    module: None,
                    stream: None,
                    info: GpuDeviceInfo {
                        kind: GpuBackendKind::CpuFallback,
                        device_label: format!("cpu-fallback(device={} ; cuda unavailable: {})", device_id, err),
                        cuda_available: false,
                    },
                };
            }
        };

        #[cfg(axiom_gpu_ptx_available)]
        {
            match Module::from_ptx(KERNEL_PTX, &[]) {
                Ok(module) => match Stream::new(StreamFlags::NON_BLOCKING, None) {
                    Ok(stream) => {
                        return Self {
                            ctx: Some(ctx),
                            module: Some(module),
                            stream: Some(stream),
                            info: GpuDeviceInfo {
                                kind: GpuBackendKind::CudaKernels,
                                device_label: format!("cuda-real(device={})", device_id),
                                cuda_available: true,
                            },
                        };
                    }
                    Err(err) => {
                        eprintln!("[axiom::gpu] stream creation failed ({}), falling back to CPU math", err);
                    }
                },
                Err(err) => {
                    eprintln!("[axiom::gpu] PTX module load failed ({}), falling back to CPU math", err);
                }
            }
        }

        Self {
            ctx: Some(ctx),
            module: None,
            stream: None,
            info: GpuDeviceInfo {
                kind: GpuBackendKind::CudaContextOnly,
                device_label: format!(
                    "cuda-context-only(device={} ; kernels not compiled — build with nvcc on PATH to enable real execution)",
                    device_id
                ),
                cuda_available: true,
            },
        }
    }
}

static GPU_RUNTIME: OnceLock<Mutex<GpuRuntime>> = OnceLock::new();

fn with_runtime<R>(f: impl FnOnce(&GpuRuntime) -> R) -> R {
    let cell = GPU_RUNTIME.get_or_init(|| Mutex::new(GpuRuntime::init(0)));
    // `.unwrap_or_else(poisoned.into_inner())`, not `.unwrap()`: this module's own
    // doc comment above promises "a flaky driver never crashes the interpreter --
    // it just gets slower for that one call," but a panic anywhere inside this
    // closure (including a host-side allocation panic from an oversized input,
    // not just a CUDA driver error) used to poison this *process-wide* Mutex —
    // every subsequent gpu_kernel call, from any stratum, for the rest of the
    // process, would then panic on this very `.unwrap()` instead of falling back
    // to CPU math as documented. `GpuRuntime`'s fields are handles/context that
    // stay valid even if a panic happened mid-call (this same module already
    // tolerates arbitrary device/driver errors by falling back to CPU), so
    // recovering the guard and continuing is exactly as safe as the fallback
    // path this module already relies on. Found and fixed by a fresh adversarial
    // audit; no test exercises an actual panic here (that needs a real
    // allocation failure or driver-level abort), so this is verified by
    // inspection against the same `.unwrap_or_else` idiom used everywhere else
    // in this codebase's own `Mutex::lock()` calls, not by reproducing the panic
    // itself.
    let guard = cell.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(ctx) = &guard.ctx {
        // cuCtxSetCurrent is a cheap thread-local bind; without it, GPU calls from
        // parfor workers or any thread other than the initializing one fail with
        // CUDA_ERROR_INVALID_CONTEXT and silently fall back to CPU. Errors here can
        // be ignored: any subsequent device call fails and fall_back_after keeps
        // the result correct.
        let _ = CurrentContext::set_current(ctx);
    }
    f(&guard)
}

fn launch_grid(elements: usize) -> Result<(u32, u32), String> {
    const BLOCK: u32 = 256;
    let grid = (elements as u64).div_ceil(BLOCK as u64).max(1);
    let grid: u32 = grid
        .try_into()
        .map_err(|_| format!("{} elements exceeds the maximum launchable CUDA grid", elements))?;
    Ok((grid, BLOCK))
}

/// `None` = kernels unavailable (expected, not an error). `Some(Err(_))` = a real
/// launch was attempted and failed (unexpected — worth logging).
fn gpu_elementwise(
    kernel_name: &str,
    a: &[f32],
    b: &[f32],
    alpha: Option<f32>,
) -> Option<Result<Vec<f32>, String>> {
    with_runtime(|rt| {
        let (module, stream) = match (&rt.module, &rt.stream) {
            (Some(m), Some(s)) => (m, s),
            _ => return None,
        };
        let run = || -> Result<Vec<f32>, String> {
            let (grid, block) = launch_grid(a.len())?;
            let n = a.len() as u64;
            let d_a = DeviceBuffer::from_slice(a).map_err(|e| e.to_string())?;
            let d_b = DeviceBuffer::from_slice(b).map_err(|e| e.to_string())?;
            let d_out = DeviceBuffer::from_slice(&vec![0.0f32; a.len()]).map_err(|e| e.to_string())?;
            let function = module.get_function(kernel_name).map_err(|e| e.to_string())?;
            unsafe {
                let launch_result = match alpha {
                    Some(alpha) => cust::launch!(function<<<grid, block, 0, stream>>>(
                        alpha, d_a.as_device_ptr(), d_b.as_device_ptr(), d_out.as_device_ptr(), n
                    )),
                    None => cust::launch!(function<<<grid, block, 0, stream>>>(
                        d_a.as_device_ptr(), d_b.as_device_ptr(), d_out.as_device_ptr(), n
                    )),
                };
                launch_result.map_err(|e| e.to_string())?;
            }
            stream.synchronize().map_err(|e| e.to_string())?;
            let mut out = vec![0.0f32; a.len()];
            d_out.copy_to(&mut out).map_err(|e| e.to_string())?;
            Ok(out)
        };
        Some(run())
    })
}

fn gpu_sum_reduce(values: &[f32]) -> Option<Result<f32, String>> {
    with_runtime(|rt| {
        let (module, stream) = match (&rt.module, &rt.stream) {
            (Some(m), Some(s)) => (m, s),
            _ => return None,
        };
        let run = || -> Result<f32, String> {
            let (grid, block) = launch_grid(values.len())?;
            let n = values.len() as u64;
            let d_values = DeviceBuffer::from_slice(values).map_err(|e| e.to_string())?;
            let d_result = DeviceBuffer::from_slice(&[0.0f32]).map_err(|e| e.to_string())?;
            let function = module.get_function("sum_reduce").map_err(|e| e.to_string())?;
            unsafe {
                cust::launch!(function<<<grid, block, 0, stream>>>(
                    d_values.as_device_ptr(), n, d_result.as_device_ptr()
                ))
                .map_err(|e| e.to_string())?;
            }
            stream.synchronize().map_err(|e| e.to_string())?;
            let mut out = [0.0f32; 1];
            d_result.copy_to(&mut out).map_err(|e| e.to_string())?;
            Ok(out[0])
        };
        Some(run())
    })
}

fn cpu_add(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b.iter()).map(|(x, y)| x + y).collect()
}
fn cpu_mul(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).collect()
}
fn cpu_saxpy(alpha: f32, a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b.iter()).map(|(x, y)| alpha * x + y).collect()
}
fn cpu_sum_reduce(values: &[f32]) -> f32 {
    values.iter().copied().sum()
}

fn fall_back_after<T>(kernel: &str, outcome: Option<Result<T, String>>, cpu: impl FnOnce() -> T) -> T {
    match outcome {
        Some(Ok(value)) => value,
        Some(Err(err)) => {
            eprintln!("[axiom::gpu] kernel '{}' failed on device, falling back to CPU for this call: {}", kernel, err);
            cpu()
        }
        None => cpu(),
    }
}

#[derive(Debug, Clone)]
pub struct GpuBackend {
    _device_id: u32,
}

impl GpuBackend {
    pub fn detect(device_id: u32) -> Self {
        with_runtime(|_| {}); // ensure the shared runtime is initialized once, up front
        Self { _device_id: device_id }
    }

    pub fn info(&self) -> GpuDeviceInfo {
        with_runtime(|rt| rt.info.clone())
    }

    pub fn backend_name(&self) -> String {
        self.info().device_label
    }

    pub fn run_vector_add(&self, a: &[f32], b: &[f32]) -> Result<Vec<f32>, String> {
        same_len(a, b)?;
        Ok(fall_back_after("vector_add", gpu_elementwise("vector_add", a, b, None), || cpu_add(a, b)))
    }

    pub fn run_vector_mul(&self, a: &[f32], b: &[f32]) -> Result<Vec<f32>, String> {
        same_len(a, b)?;
        Ok(fall_back_after("vector_mul", gpu_elementwise("vector_mul", a, b, None), || cpu_mul(a, b)))
    }

    pub fn run_saxpy(&self, alpha: f32, a: &[f32], b: &[f32]) -> Result<Vec<f32>, String> {
        same_len(a, b)?;
        Ok(fall_back_after("saxpy", gpu_elementwise("saxpy", a, b, Some(alpha)), || cpu_saxpy(alpha, a, b)))
    }

    pub fn run_sum_reduce(&self, values: &[f32]) -> Result<f32, String> {
        Ok(fall_back_after("sum_reduce", gpu_sum_reduce(values), || cpu_sum_reduce(values)))
    }

    pub fn benchmark_suite(&self, size: usize, iterations: usize) -> Result<Vec<KernelReport>, String> {
        let size = size.max(1);
        let iterations = iterations.max(1);
        let left: Vec<f32> = (0..size).map(|i| (i % 1024) as f32 * 0.5).collect();
        let right: Vec<f32> = (0..size).map(|i| ((i * 3) % 2048) as f32 * 0.25).collect();
        let backend = self.backend_name();

        let mut reports = Vec::new();
        reports.push(self.bench_kernel(&backend, "add_vectors", iterations, size, || {
            let out = self.run_vector_add(&left, &right)?;
            Ok(out.iter().map(|v| *v as f64).sum::<f64>())
        })?);
        reports.push(self.bench_kernel(&backend, "mul_vectors", iterations, size, || {
            let out = self.run_vector_mul(&left, &right)?;
            Ok(out.iter().map(|v| *v as f64).sum::<f64>())
        })?);
        reports.push(self.bench_kernel(&backend, "saxpy", iterations, size, || {
            let out = self.run_saxpy(1.75, &left, &right)?;
            Ok(out.iter().map(|v| *v as f64).sum::<f64>())
        })?);
        reports.push(self.bench_kernel(&backend, "sum_reduce", iterations, size, || {
            Ok(self.run_sum_reduce(&left)? as f64)
        })?);
        Ok(reports)
    }

    /// Same suite, forced through the plain CPU math regardless of GPU availability —
    /// used to print an honest side-by-side speedup instead of just one number.
    pub fn benchmark_suite_cpu_only(size: usize, iterations: usize) -> Vec<KernelReport> {
        let size = size.max(1);
        let iterations = iterations.max(1);
        let left: Vec<f32> = (0..size).map(|i| (i % 1024) as f32 * 0.5).collect();
        let right: Vec<f32> = (0..size).map(|i| ((i * 3) % 2048) as f32 * 0.25).collect();

        let bench = |kernel: &str, f: &dyn Fn() -> f64| -> KernelReport {
            let start = Instant::now();
            let mut checksum = 0.0;
            for _ in 0..iterations {
                checksum += f();
            }
            KernelReport {
                kernel: kernel.to_string(),
                backend: "cpu-reference".to_string(),
                elements: size,
                iterations,
                elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                checksum,
            }
        };

        vec![
            bench("add_vectors", &|| cpu_add(&left, &right).iter().map(|v| *v as f64).sum()),
            bench("mul_vectors", &|| cpu_mul(&left, &right).iter().map(|v| *v as f64).sum()),
            bench("saxpy", &|| cpu_saxpy(1.75, &left, &right).iter().map(|v| *v as f64).sum()),
            bench("sum_reduce", &|| cpu_sum_reduce(&left) as f64),
        ]
    }

    fn bench_kernel<F>(&self, backend: &str, kernel: &str, iterations: usize, elements: usize, mut f: F) -> Result<KernelReport, String>
    where
        F: FnMut() -> Result<f64, String>,
    {
        let start = Instant::now();
        let mut checksum = 0.0;
        for _ in 0..iterations {
            checksum += f()?;
        }
        Ok(KernelReport {
            kernel: kernel.to_string(),
            backend: backend.to_string(),
            elements,
            iterations,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            checksum,
        })
    }
}

fn same_len(a: &[f32], b: &[f32]) -> Result<(), String> {
    if a.len() != b.len() {
        Err(format!("Vector lengths differ: left={} right={}", a.len(), b.len()))
    } else {
        Ok(())
    }
}

pub fn init_cuda(device_id: u32) -> Result<GpuDeviceInfo, String> {
    // The process-wide runtime is always initialized on device 0 (cust::quick_init).
    // Claiming success for another id while silently running on 0 was a lie.
    if device_id != 0 {
        return Err(format!(
            "only CUDA device 0 is supported in this build (requested device {})",
            device_id
        ));
    }
    Ok(GpuBackend::detect(device_id).info())
}

pub fn benchmark_suite(size: usize, iterations: usize) -> Result<Vec<KernelReport>, String> {
    GpuBackend::detect(0).benchmark_suite(size, iterations)
}

pub fn benchmark_suite_cpu_only(size: usize, iterations: usize) -> Vec<KernelReport> {
    GpuBackend::benchmark_suite_cpu_only(size, iterations)
}

pub fn run_vector_add(a: &[f32], b: &[f32]) -> Result<Vec<f32>, String> {
    GpuBackend::detect(0).run_vector_add(a, b)
}

pub fn run_vector_mul(a: &[f32], b: &[f32]) -> Result<Vec<f32>, String> {
    GpuBackend::detect(0).run_vector_mul(a, b)
}

pub fn run_saxpy(alpha: f32, a: &[f32], b: &[f32]) -> Result<Vec<f32>, String> {
    GpuBackend::detect(0).run_saxpy(alpha, a, b)
}

pub fn run_sum_reduce(values: &[f32]) -> Result<f32, String> {
    GpuBackend::detect(0).run_sum_reduce(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_kernels_return_expected_values() {
        let add = run_vector_add(&[1.0, 2.0], &[3.0, 4.0]).unwrap();
        assert_eq!(add, vec![4.0, 6.0]);

        let mul = run_vector_mul(&[2.0, 3.0], &[4.0, 5.0]).unwrap();
        assert_eq!(mul, vec![8.0, 15.0]);

        let saxpy = run_saxpy(2.0, &[1.0, 2.0], &[10.0, 20.0]).unwrap();
        assert_eq!(saxpy, vec![12.0, 24.0]);

        let sum = run_sum_reduce(&[1.0, 2.0, 3.0]).unwrap();
        assert_eq!(sum, 6.0);
    }

    #[test]
    fn saxpy_gpu_and_cpu_paths_agree_bit_for_bit() {
        // nvcc used to silently fuse `alpha * a[i] + b[i]` into a single
        // `fma.rn.f32` instruction (one rounding), while the CPU fallback
        // does the multiply and add as two separately-rounded f32
        // operations — found by a fresh adversarial audit, confirmed on real
        // hardware: 44% of elements differed by 1 ULP between the real GPU
        // kernel and the "always-correct" CPU fallback for the *same*
        // input. Fixed with `--fmad=false` in build.rs. vector_add/
        // vector_mul have no fusable multiply-add and were already
        // bit-identical either way — only saxpy was affected.
        //
        // Only meaningful where a real GPU is actually present:
        // gpu_elementwise returns None with no device to compare against,
        // in which case this silently passes rather than asserting nothing.
        let n = 100_000;
        let alpha = 1.000_000_1_f32;
        let a: Vec<f32> = (0..n).map(|i| (i as f32) * 0.1).collect();
        let b: Vec<f32> = (0..n).map(|i| (i as f32) * 0.03).collect();
        if let Some(gpu_result) = gpu_elementwise("saxpy", &a, &b, Some(alpha)) {
            let gpu_result = gpu_result.expect("gpu kernel present but failed");
            let cpu_result = cpu_saxpy(alpha, &a, &b);
            assert_eq!(
                gpu_result, cpu_result,
                "GPU and CPU saxpy diverged — FMA contraction likely reintroduced"
            );
        }
    }

    #[test]
    fn vector_kernels_match_on_a_larger_non_power_of_two_size() {
        // exercises the grid/block boundary (not divisible by the 256-thread block size)
        let n = 1000;
        let a: Vec<f32> = (0..n).map(|i| i as f32 * 0.5).collect();
        let b: Vec<f32> = (0..n).map(|i| (n - i) as f32 * 0.25).collect();

        let add = run_vector_add(&a, &b).unwrap();
        for i in 0..n {
            assert!((add[i] - (a[i] + b[i])).abs() < 1e-3);
        }

        let sum = run_sum_reduce(&a).unwrap();
        let expected: f32 = a.iter().sum();
        assert!((sum - expected).abs() / expected.max(1.0) < 1e-3);
    }

    #[test]
    fn benchmark_suite_emits_reports() {
        let reports = benchmark_suite(64, 2).unwrap();
        assert!(reports.len() >= 4);
        assert!(reports.iter().all(|report| report.elements == 64));
        assert!(reports.iter().all(|report| report.iterations == 2));
    }
}
