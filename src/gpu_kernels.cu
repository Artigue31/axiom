// Real CUDA kernels backing Axiom's `with target gpu` stdlib functions.
// Compiled to PTX by build.rs (via nvcc) and loaded at runtime through cust.
// extern "C" avoids C++ name mangling so cust's Module::get_function("name") matches.

extern "C" __global__ void vector_add(const float* a, const float* b, float* out, unsigned long long n) {
    unsigned long long i = (unsigned long long)blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        out[i] = a[i] + b[i];
    }
}

extern "C" __global__ void vector_mul(const float* a, const float* b, float* out, unsigned long long n) {
    unsigned long long i = (unsigned long long)blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        out[i] = a[i] * b[i];
    }
}

extern "C" __global__ void saxpy(float alpha, const float* a, const float* b, float* out, unsigned long long n) {
    unsigned long long i = (unsigned long long)blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        out[i] = alpha * a[i] + b[i];
    }
}

// Naive grid-stride + atomicAdd reduction: not the fastest possible (a shared-memory
// tree reduction would be), but correct and simple for the element counts Axiom's
// bench/stdlib deal with.
extern "C" __global__ void sum_reduce(const float* values, unsigned long long n, float* result) {
    unsigned long long i = (unsigned long long)blockIdx.x * blockDim.x + threadIdx.x;
    unsigned long long stride = (unsigned long long)blockDim.x * gridDim.x;
    float local = 0.0f;
    for (unsigned long long idx = i; idx < n; idx += stride) {
        local += values[idx];
    }
    atomicAdd(result, local);
}
