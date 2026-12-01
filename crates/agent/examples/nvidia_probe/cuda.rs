use std::{
    collections::BTreeSet,
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    fs,
    os::unix::fs::FileTypeExt,
    ptr::{NonNull, null_mut},
};

use goldenhoop_protocol::{
    NVIDIA_PROBE_PROTOCOL, NvidiaProbeDevice, NvidiaProbeReceipt, nvidia_probe_input,
    nvidia_probe_result,
};
use uuid::Uuid;

const CUDA_ERROR_NO_DEVICE: c_int = 100;
const PROBE_PTX: &CStr = c"
.version 7.0
.target sm_70
.address_size 64
.visible .entry goldenhoop_probe(.param .u64 dst, .param .u32 seed) {
    .reg .b64 %address;
    .reg .b32 %in, %out;
    ld.param.u64 %address, [dst];
    ld.param.u32 %in, [seed];
    mad.lo.u32 %out, %in, 1664525, 1013904223;
    st.global.u32 [%address], %out;
    ret;
}
";

type Handle = *mut c_void;
type Device = c_int;
type DevicePointer = u64;
type Launch = unsafe extern "C" fn(
    Handle,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    c_uint,
    Handle,
    *mut *mut c_void,
    *mut *mut c_void,
) -> c_int;

struct Driver(NonNull<c_void>);

impl Driver {
    fn open() -> Option<Self> {
        // Only the pinned image's runtime loader resolves this fixed CUDA name.
        // SAFETY: the name is a valid C string and the flags do not share symbols.
        NonNull::new(unsafe {
            libc::dlopen(c"libcuda.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL)
        })
        .map(Self)
    }

    fn symbol(&self, name: &CStr) -> Result<NonNull<c_void>, String> {
        // SAFETY: the owned library handle remains open for the entire probe.
        NonNull::new(unsafe { libc::dlsym(self.0.as_ptr(), name.as_ptr()) })
            .ok_or_else(|| format!("missing CUDA symbol {}", name.to_string_lossy()))
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: this handle came from a successful dlopen and is closed once.
        unsafe { libc::dlclose(self.0.as_ptr()) };
    }
}

// Each use specifies the NVIDIA Driver API C signature for this exact symbol.
macro_rules! bind {
    ($driver:ident, $name:literal, $signature:ty) => {{
        let symbol = $driver.symbol($name)?;
        // SAFETY: the symbol is non-null, has the stated ABI, and stays live
        // inside the Driver's lifetime. Only the documented symbols are used.
        unsafe { std::mem::transmute::<*mut c_void, $signature>(symbol.as_ptr()) }
    }};
}

fn check(operation: &str, status: c_int) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{operation} returned CUDA status {status}"))
    }
}

#[derive(Debug, PartialEq, Eq)]
struct DeviceNodes {
    any_nvidia: bool,
    numbered: BTreeSet<u32>,
}

fn device_nodes() -> Result<DeviceNodes, String> {
    let mut nodes = DeviceNodes {
        any_nvidia: false,
        numbered: BTreeSet::new(),
    };
    for entry in
        fs::read_dir("/dev").map_err(|_| "cannot enumerate the sandbox device directory")?
    {
        let entry = entry.map_err(|_| "cannot read a sandbox device entry")?;
        let name = entry.file_name();
        let Some(suffix) = name.as_encoded_bytes().strip_prefix(b"nvidia") else {
            continue;
        };
        nodes.any_nvidia = true;
        if suffix.is_empty() || !suffix.iter().all(u8::is_ascii_digit) {
            continue;
        }
        let text = std::str::from_utf8(suffix).map_err(|_| "invalid numbered NVIDIA node")?;
        let index: u32 = text.parse().map_err(|_| "invalid numbered NVIDIA node")?;
        if index.to_string() != text || !entry.file_type().is_ok_and(|kind| kind.is_char_device()) {
            return Err("the numbered NVIDIA entry is not a canonical character device".into());
        }
        nodes.numbered.insert(index);
    }
    Ok(nodes)
}

pub(super) fn observe(count: u32, challenge: Uuid) -> Result<NvidiaProbeReceipt, String> {
    if std::env::var_os("CUDA_VISIBLE_DEVICES").is_some() {
        return Err("the probe cannot run with a CUDA visibility override".into());
    }
    let nodes = device_nodes()?;
    if nodes.numbered.len() != count as usize || (count == 0 && nodes.any_nvidia) {
        return Err("the sandbox NVIDIA device nodes differ from the requested count".into());
    }
    let mut devices = Vec::new();
    if let Some(driver) = Driver::open() {
        let init = bind!(driver, c"cuInit", unsafe extern "C" fn(c_uint) -> c_int);
        let count_devices = bind!(
            driver,
            c"cuDeviceGetCount",
            unsafe extern "C" fn(*mut c_int) -> c_int
        );
        // SAFETY: cuInit requires the reserved zero flags value.
        let status = unsafe { init(0) };
        if status != CUDA_ERROR_NO_DEVICE || count != 0 {
            check("cuInit", status)?;
            let mut visible: c_int = -1;
            // SAFETY: CUDA is initialized and the integer is a writable out parameter.
            check("cuDeviceGetCount", unsafe { count_devices(&mut visible) })?;
            if u32::try_from(visible).ok() != Some(count) {
                return Err("CUDA device count differs from the original request".into());
            }
            for ordinal in 0..count {
                devices.push(compute_on_device(&driver, challenge, ordinal)?);
            }
        }
    } else if count != 0 {
        return Err("the CUDA driver library is unavailable in the sandbox".into());
    }
    if device_nodes()? != nodes {
        return Err("NVIDIA device exposure changed during the probe".into());
    }
    Ok(NvidiaProbeReceipt {
        protocol: NVIDIA_PROBE_PROTOCOL,
        challenge,
        devices,
    })
}

fn compute_on_device(
    driver: &Driver,
    challenge: Uuid,
    ordinal: u32,
) -> Result<NvidiaProbeDevice, String> {
    let get_device = bind!(
        driver,
        c"cuDeviceGet",
        unsafe extern "C" fn(*mut Device, c_int) -> c_int
    );
    let get_uuid = bind!(
        driver,
        c"cuDeviceGetUuid",
        unsafe extern "C" fn(*mut [u8; 16], Device) -> c_int
    );
    let create = bind!(
        driver,
        c"cuCtxCreate_v2",
        unsafe extern "C" fn(*mut Handle, c_uint, Device) -> c_int
    );
    let destroy = bind!(
        driver,
        c"cuCtxDestroy_v2",
        unsafe extern "C" fn(Handle) -> c_int
    );
    let mut device = -1;
    let mut id = [0_u8; 16];
    let mut context = null_mut();
    // SAFETY: the verified enumeration bounds the ordinal. All out parameters
    // are writable for the C types and the device handle is checked at each call.
    unsafe {
        check("cuDeviceGet", get_device(&mut device, ordinal as c_int))?;
        check("cuDeviceGetUuid", get_uuid(&mut id, device))?;
        check("cuCtxCreate", create(&mut context, 0, device))?;
    }
    if context.is_null() {
        return Err("CUDA returned no context".into());
    }
    let result = launch(driver, nvidia_probe_input(challenge, ordinal));
    // SAFETY: the context was created on this thread and no other operation uses it.
    let closed = check("cuCtxDestroy", unsafe { destroy(context) });
    let word = result?;
    closed?;
    Ok(NvidiaProbeDevice {
        id: Uuid::from_bytes(id),
        result: word,
    })
}

fn launch(driver: &Driver, mut seed: u32) -> Result<u32, String> {
    let load = bind!(
        driver,
        c"cuModuleLoadData",
        unsafe extern "C" fn(*mut Handle, *const c_void) -> c_int
    );
    let unload = bind!(
        driver,
        c"cuModuleUnload",
        unsafe extern "C" fn(Handle) -> c_int
    );
    let function = bind!(
        driver,
        c"cuModuleGetFunction",
        unsafe extern "C" fn(*mut Handle, Handle, *const c_char) -> c_int
    );
    let alloc = bind!(
        driver,
        c"cuMemAlloc_v2",
        unsafe extern "C" fn(*mut DevicePointer, usize) -> c_int
    );
    let free = bind!(
        driver,
        c"cuMemFree_v2",
        unsafe extern "C" fn(DevicePointer) -> c_int
    );
    let fill = bind!(
        driver,
        c"cuMemsetD32_v2",
        unsafe extern "C" fn(DevicePointer, c_uint, usize) -> c_int
    );
    let launch = bind!(driver, c"cuLaunchKernel", Launch);
    let synchronize = bind!(driver, c"cuCtxSynchronize", unsafe extern "C" fn() -> c_int);
    let read = bind!(
        driver,
        c"cuMemcpyDtoH_v2",
        unsafe extern "C" fn(*mut c_void, DevicePointer, usize) -> c_int
    );
    let mut module = null_mut();
    // SAFETY: the caller set a current CUDA context; the PTX is fixed and NUL-terminated.
    check("cuModuleLoadData", unsafe {
        load(&mut module, PROBE_PTX.as_ptr().cast())
    })?;
    let mut memory: DevicePointer = 0;
    let expected = nvidia_probe_result(seed);
    let result = (|| -> Result<u32, String> {
        let mut kernel = null_mut();
        let mut received = !expected;
        // SAFETY: the module, memory and function are owned by the current
        // context. The launch parameters match the two PTX parameter sizes.
        // We synchronize before reading the allocated word or freeing it.
        unsafe {
            check(
                "cuModuleGetFunction",
                function(&mut kernel, module, c"goldenhoop_probe".as_ptr()),
            )?;
            check("cuMemAlloc", alloc(&mut memory, size_of::<u32>()))?;
            check("cuMemsetD32", fill(memory, !expected, 1))?;
            let mut parameters = [
                (&mut memory as *mut DevicePointer).cast(),
                (&mut seed as *mut u32).cast(),
            ];
            check(
                "cuLaunchKernel",
                launch(
                    kernel,
                    1,
                    1,
                    1,
                    1,
                    1,
                    1,
                    0,
                    null_mut(),
                    parameters.as_mut_ptr(),
                    null_mut(),
                ),
            )?;
            check("cuCtxSynchronize", synchronize())?;
            check(
                "cuMemcpyDtoH",
                read((&mut received as *mut u32).cast(), memory, size_of::<u32>()),
            )?;
        }
        if received != expected {
            return Err("the CUDA calculation did not return the challenge result".into());
        }
        Ok(received)
    })();
    // SAFETY: both handles belong to the current context and are used once.
    // If any operation is inconclusive, context destruction is still attempted.
    let release = if memory == 0 {
        Ok(())
    } else {
        check("cuMemFree", unsafe { free(memory) })
    };
    let unload = check("cuModuleUnload", unsafe { unload(module) });
    let received = result?;
    release?;
    unload?;
    Ok(received)
}
