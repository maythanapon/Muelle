//! Sensors for the menu bar's System card: the CPU's temperature and clock
//! (from Core Temp), an NVIDIA GPU, physical memory, fixed drives and the
//! active network adapter. Each read is a few cheap calls, made only while
//! the card is open; a missing source reads as `None` or empty.

/// The processor, as the System card shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cpu {
    /// "AMD Ryzen 7 7800X3D 8-Core Processor", from the registry.
    pub name: Option<String>,
    /// The hottest core, in °C, while Core Temp runs with shared memory on.
    pub temperature: Option<f32>,
    /// The current clock, in MHz, from Core Temp.
    pub clock_mhz: Option<f32>,
}

/// The first NVIDIA GPU, through the driver's NVML library.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: Option<String>,
    /// 0 to 100.
    pub usage: Option<u8>,
    /// °C.
    pub temperature: Option<u32>,
    /// Graphics clock, MHz.
    pub clock_mhz: Option<u32>,
    /// Bytes.
    pub memory_used: Option<u64>,
    pub memory_total: Option<u64>,
}

/// Physical memory, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub used: u64,
    pub total: u64,
}

/// A fixed drive, in bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Drive {
    /// "C:".
    pub letter: String,
    /// The volume label, when it has one.
    pub label: Option<String>,
    pub total: u64,
    pub free: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AdapterKind {
    Ethernet,
    Wifi,
    #[default]
    Other,
}

/// The adapter the network section shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Adapter {
    /// Its friendly name, "Ethernet" or "Wi-Fi".
    pub name: String,
    /// The hardware's description, "Intel(R) Ethernet Controller I226-V".
    pub description: String,
    pub kind: AdapterKind,
    pub ipv4: Vec<String>,
    pub gateway: Option<String>,
    /// Negotiated receive link speed, bits per second.
    pub link_bps: Option<u64>,
    /// Bytes received and sent since the adapter started.
    pub received: u64,
    pub sent: u64,
}

use std::{
    ffi::{CStr, c_char, c_void},
    path::PathBuf,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, FreeLibrary, HMODULE},
        NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
        Networking::WinSock::{AF_INET, SOCKADDR_IN, SOCKET_ADDRESS},
        Storage::FileSystem::{
            GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        },
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Memory::{FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile},
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
            SystemInformation::{GetSystemDirectoryW, GlobalMemoryStatusEx, MEMORYSTATUSEX},
        },
    },
    core::{PCSTR, PCWSTR, w},
};

/// Core Temp's shared data up to its two unit flags, which follow the
/// 100-byte CPU name at 2584.
const PREFIX: usize = 2686;

/// Decode Core Temp's shared-memory prefix into hottest Celsius and clock MHz.
pub fn decode_core_temp(bytes: &[u8]) -> (Option<f32>, Option<f32>) {
    if bytes.len() < PREFIX {
        return (None, None);
    }
    let u32_at = |i| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let cores = u32_at(1536);
    let cpus = u32_at(1540);
    if cores == 0
        || cores > 256
        || cpus == 0
        || cpus > 128
        || u64::from(cores) * u64::from(cpus) > 256
    {
        return (None, None);
    }
    let mut hottest: Option<f32> = None;
    for i in 0..cores as usize {
        let mut t = f32::from_bits(u32_at(1544 + i * 4));
        if bytes[2684] != 0 {
            t = (t - 32.0) / 1.8;
        }
        if bytes[2685] != 0 {
            t = u32_at(1024) as f32 - t;
        }
        if t.is_finite() && (-20.0..=150.0).contains(&t) {
            hottest = Some(hottest.map_or(t, |h| h.max(t)));
        }
    }
    let clock = f32::from_bits(u32_at(2572));
    (
        hottest,
        (clock.is_finite() && clock > 0.0 && clock <= 10000.0).then_some(clock),
    )
}

/// Read the CPU name and available Core Temp readings.
pub fn cpu() -> Cpu {
    let mut name = [0u16; 512];
    let mut size = (name.len() * 2) as u32;
    // SAFETY: Buffers are valid and sizes are supplied in bytes; the mapping is closed after copying.
    unsafe {
        let status = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(name.as_mut_ptr().cast()),
            Some(&mut size),
        );
        let name = if status.is_ok() {
            let text = String::from_utf16_lossy(
                &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())],
            );
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        } else {
            None
        };
        let mut result = Cpu {
            name,
            ..Default::default()
        };
        for mapping_name in [w!("CoreTempMappingObjectEx"), w!("CoreTempMappingObject")] {
            if let Ok(handle) = OpenFileMappingW(FILE_MAP_READ.0, false, mapping_name) {
                let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, PREFIX);
                if !view.Value.is_null() {
                    let bytes = std::slice::from_raw_parts(view.Value.cast::<u8>(), PREFIX);
                    (result.temperature, result.clock_mhz) = decode_core_temp(bytes);
                    let _ = UnmapViewOfFile(view);
                    let _ = CloseHandle(handle);
                    break;
                }
                let _ = CloseHandle(handle);
            }
        }
        result
    }
}

/// Read physical memory usage.
pub fn memory() -> Option<Memory> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: status has the required size and remains writable for the call.
    unsafe {
        GlobalMemoryStatusEx(&mut status).ok()?;
    }
    Some(Memory {
        used: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        total: status.ullTotalPhys,
    })
}

/// Read fixed logical drives in letter order.
pub fn drives() -> Vec<Drive> {
    let mut drives = Vec::new();
    // SAFETY: Root paths and output buffers are valid for each synchronous call.
    unsafe {
        let mask = GetLogicalDrives();
        for i in 0..26 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
            let path = PCWSTR(root.as_ptr());
            if GetDriveTypeW(path) != 3 {
                continue;
            }
            let (mut total, mut free) = (0, 0);
            if GetDiskFreeSpaceExW(path, None, Some(&mut total), Some(&mut free)).is_err() {
                continue;
            }
            let mut label = [0u16; 256];
            let label =
                if GetVolumeInformationW(path, Some(&mut label), None, None, None, None).is_ok() {
                    let end = label.iter().position(|&c| c == 0).unwrap_or(label.len());
                    (end > 0).then(|| String::from_utf16_lossy(&label[..end]))
                } else {
                    None
                };
            drives.push(Drive {
                letter: format!("{letter}:"),
                label,
                total,
                free,
            });
        }
    }
    drives
}

/// Select the first eligible Ethernet adapter, otherwise the first Wi-Fi
/// adapter. Only one with a gateway reaches beyond this PC: virtual switches
/// (Hyper-V, VirtualBox) are Ethernet with an address but none.
pub fn pick_adapter(adapters: Vec<Adapter>) -> Option<Adapter> {
    adapters
        .into_iter()
        .filter(|a| !a.ipv4.is_empty() && a.gateway.is_some())
        .min_by_key(|a| match a.kind {
            AdapterKind::Ethernet => 0,
            AdapterKind::Wifi => 1,
            AdapterKind::Other => 2,
        })
        .filter(|a| a.kind != AdapterKind::Other)
}

fn ipv4(address: SOCKET_ADDRESS) -> Option<String> {
    if address.lpSockaddr.is_null()
        || address.iSockaddrLength < std::mem::size_of::<SOCKADDR_IN>() as i32
    {
        return None;
    }
    // SAFETY: The address is supplied by GetAdaptersAddresses and its length was checked.
    unsafe {
        if (*address.lpSockaddr).sa_family != AF_INET {
            return None;
        }
        let addr = &*address.lpSockaddr.cast::<SOCKADDR_IN>();
        let octets = addr.sin_addr.S_un.S_addr.to_ne_bytes();
        Some(std::net::Ipv4Addr::from(octets).to_string())
    }
}

/// Read the preferred active Ethernet or Wi-Fi adapter.
pub fn active_adapter() -> Option<Adapter> {
    let mut size = 15000u32;
    for _ in 0..3 {
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: The aligned buffer is writable for size bytes; linked records remain in it during traversal.
        unsafe {
            let ptr = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            let status =
                GetAdaptersAddresses(0, GAA_FLAG_INCLUDE_GATEWAYS, None, Some(ptr), &mut size);
            if status == 111 {
                continue;
            }
            if status != 0 {
                return None;
            }
            let mut found = Vec::new();
            let mut current = ptr;
            while let Some(a) = current.as_ref() {
                current = a.Next;
                if a.OperStatus != IfOperStatusUp {
                    continue;
                }
                let kind = match a.IfType {
                    IF_TYPE_ETHERNET_CSMACD => AdapterKind::Ethernet,
                    IF_TYPE_IEEE80211 => AdapterKind::Wifi,
                    _ => continue,
                };
                let mut addresses = Vec::new();
                let mut unicast = a.FirstUnicastAddress;
                while let Some(item) = unicast.as_ref() {
                    if let Some(ip) = ipv4(item.Address) {
                        addresses.push(ip);
                    }
                    unicast = item.Next;
                }
                if addresses.is_empty() {
                    continue;
                }
                let mut gateway = None;
                let mut next = a.FirstGatewayAddress;
                while let Some(item) = next.as_ref() {
                    if let Some(ip) = ipv4(item.Address) {
                        gateway = Some(ip);
                        break;
                    }
                    next = item.Next;
                }
                let mut row = MIB_IF_ROW2 {
                    InterfaceIndex: a.Anonymous1.Anonymous.IfIndex,
                    ..Default::default()
                };
                if GetIfEntry2(&mut row).is_err() {
                    continue;
                }
                found.push(Adapter {
                    name: a.FriendlyName.to_string().unwrap_or_default(),
                    description: a.Description.to_string().unwrap_or_default(),
                    kind,
                    ipv4: addresses,
                    gateway,
                    link_bps: (a.ReceiveLinkSpeed > 0).then_some(a.ReceiveLinkSpeed),
                    received: row.InOctets,
                    sent: row.OutOctets,
                });
            }
            return pick_adapter(found);
        }
    }
    None
}

#[repr(C)]
#[derive(Default)]
struct NvUtil {
    gpu: u32,
    memory: u32,
}
#[repr(C)]
#[derive(Default)]
struct NvMemory {
    total: u64,
    free: u64,
    used: u64,
}
type NvDevice = *mut c_void;
type NvInit = unsafe extern "C" fn() -> i32;
type NvHandle = unsafe extern "C" fn(u32, *mut NvDevice) -> i32;
type NvName = unsafe extern "C" fn(NvDevice, *mut c_char, u32) -> i32;
type NvUtilFn = unsafe extern "C" fn(NvDevice, *mut NvUtil) -> i32;
type NvValue = unsafe extern "C" fn(NvDevice, u32, *mut u32) -> i32;
type NvMemoryFn = unsafe extern "C" fn(NvDevice, *mut NvMemory) -> i32;

/// An initialized NVML library and its first GPU.
pub struct Nvidia {
    module: HMODULE,
    device: NvDevice,
    shutdown: NvInit,
    name: NvName,
    utilization: NvUtilFn,
    clock: NvValue,
    memory: NvMemoryFn,
    temperature: NvValue,
}

impl Nvidia {
    /// Load NVML from a trusted driver location and initialize the first GPU.
    pub fn load() -> Option<Nvidia> {
        let mut system = [0u16; 32768];
        // SAFETY: The buffer is valid and its length is passed to Windows.
        let len = unsafe { GetSystemDirectoryW(Some(&mut system)) } as usize;
        let mut paths = Vec::new();
        if len > 0 && len < system.len() {
            paths.push(PathBuf::from(String::from_utf16_lossy(&system[..len])).join("nvml.dll"));
        }
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            paths.push(
                PathBuf::from(program_files)
                    .join("NVIDIA Corporation")
                    .join("NVSMI")
                    .join("nvml.dll"),
            );
        }
        for path in paths {
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            // SAFETY: Path is NUL-terminated; exported functions are resolved with their documented NVML signatures.
            unsafe {
                let Ok(module) = LoadLibraryW(PCWSTR(wide.as_ptr())) else {
                    continue;
                };
                macro_rules! symbol {
                    ($name:literal, $ty:ty) => {
                        match GetProcAddress(module, PCSTR(concat!($name, "\0").as_ptr())) {
                            Some(p) => {
                                std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(p)
                            }
                            None => {
                                let _ = FreeLibrary(module);
                                continue;
                            }
                        }
                    };
                }
                let init: NvInit = symbol!("nvmlInit_v2", NvInit);
                let shutdown: NvInit = symbol!("nvmlShutdown", NvInit);
                let handle: NvHandle = symbol!("nvmlDeviceGetHandleByIndex_v2", NvHandle);
                let name = symbol!("nvmlDeviceGetName", NvName);
                let utilization = symbol!("nvmlDeviceGetUtilizationRates", NvUtilFn);
                let clock = symbol!("nvmlDeviceGetClockInfo", NvValue);
                let memory = symbol!("nvmlDeviceGetMemoryInfo", NvMemoryFn);
                let temperature = symbol!("nvmlDeviceGetTemperature", NvValue);
                if init() != 0 {
                    let _ = FreeLibrary(module);
                    continue;
                }
                let mut device = std::ptr::null_mut();
                if handle(0, &mut device) != 0 || device.is_null() {
                    shutdown();
                    let _ = FreeLibrary(module);
                    continue;
                }
                return Some(Nvidia {
                    module,
                    device,
                    shutdown,
                    name,
                    utilization,
                    clock,
                    memory,
                    temperature,
                });
            }
        }
        None
    }

    /// Sample the first GPU, returning no GPU if it has been lost.
    pub fn read(&self) -> Option<Gpu> {
        let mut name = [0 as c_char; 128];
        let mut util = NvUtil::default();
        let (mut clock, mut temperature) = (0, 0);
        let mut memory = NvMemory::default();
        // SAFETY: The initialized device and function pointers remain valid until Drop; output buffers have the documented layouts.
        unsafe {
            let n = (self.name)(self.device, name.as_mut_ptr(), name.len() as u32);
            let u = (self.utilization)(self.device, &mut util);
            let c = (self.clock)(self.device, 0, &mut clock);
            let m = (self.memory)(self.device, &mut memory);
            let t = (self.temperature)(self.device, 0, &mut temperature);
            if [n, u, c, m, t].contains(&15) {
                return None;
            }
            name[name.len() - 1] = 0;
            Some(Gpu {
                name: (n == 0)
                    .then(|| CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned()),
                usage: (u == 0).then_some(util.gpu.min(100) as u8),
                temperature: (t == 0).then_some(temperature),
                clock_mhz: (c == 0).then_some(clock),
                memory_used: (m == 0).then_some(memory.used),
                memory_total: (m == 0).then_some(memory.total),
            })
        }
    }
}
impl Drop for Nvidia {
    fn drop(&mut self) {
        // SAFETY: NVML was initialized successfully and the module remains loaded until shutdown returns.
        unsafe {
            (self.shutdown)();
            let _ = FreeLibrary(self.module);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer() -> Vec<u8> {
        let mut bytes = vec![0; 2686];
        bytes[1536..1540].copy_from_slice(&2_u32.to_le_bytes());
        bytes[1540..1544].copy_from_slice(&1_u32.to_le_bytes());
        bytes[1024..1028].copy_from_slice(&100_u32.to_le_bytes());
        bytes[2572..2576].copy_from_slice(&4200_f32.to_le_bytes());
        bytes
    }

    #[test]
    fn decode_core_temp_values() {
        let mut bytes = buffer();
        bytes[1544..1548].copy_from_slice(&50_f32.to_le_bytes());
        bytes[1548..1552].copy_from_slice(&60_f32.to_le_bytes());
        assert_eq!(decode_core_temp(&bytes), (Some(60.0), Some(4200.0)));
        // Core Temp's flags follow its 100-byte CPU name, at 2684 and 2685.
        bytes[2684] = 1;
        assert!((decode_core_temp(&bytes).0.unwrap_or_default() - 15.555555).abs() < 0.001);
        bytes[2684] = 0;
        bytes[2685] = 1;
        assert_eq!(decode_core_temp(&bytes).0, Some(50.0));
    }

    #[test]
    fn decode_core_temp_rejects_invalid_data() {
        let mut bytes = buffer();
        bytes[1536..1540].copy_from_slice(&0_u32.to_le_bytes());
        assert_eq!(decode_core_temp(&bytes), (None, None));
        bytes[1536..1540].copy_from_slice(&257_u32.to_le_bytes());
        assert_eq!(decode_core_temp(&bytes), (None, None));
        bytes = buffer();
        bytes[1544..1548].copy_from_slice(&f32::NAN.to_le_bytes());
        bytes[1548..1552].copy_from_slice(&151_f32.to_le_bytes());
        bytes[2572..2576].copy_from_slice(&10001_f32.to_le_bytes());
        assert_eq!(decode_core_temp(&bytes), (None, None));
        assert_eq!(decode_core_temp(&bytes[..100]), (None, None));
    }

    #[test]
    fn pick_adapter_prefers_ethernet_then_wifi() {
        let adapter = |kind| Adapter {
            kind,
            ipv4: vec!["1.2.3.4".into()],
            gateway: Some("1.2.3.1".into()),
            ..Default::default()
        };
        assert_eq!(
            pick_adapter(vec![
                adapter(AdapterKind::Wifi),
                adapter(AdapterKind::Ethernet)
            ])
            .map(|a| a.kind),
            Some(AdapterKind::Ethernet)
        );
        assert_eq!(
            pick_adapter(vec![
                adapter(AdapterKind::Other),
                adapter(AdapterKind::Wifi)
            ])
            .map(|a| a.kind),
            Some(AdapterKind::Wifi)
        );
        assert_eq!(pick_adapter(vec![adapter(AdapterKind::Other)]), None);
        assert_eq!(
            pick_adapter(vec![Adapter {
                kind: AdapterKind::Ethernet,
                ..Default::default()
            }]),
            None
        );
        // A virtual switch (Hyper-V, VirtualBox) is Ethernet with an address
        // but no gateway: the Wi-Fi that reaches the internet wins.
        let virtual_switch = Adapter {
            gateway: None,
            ..adapter(AdapterKind::Ethernet)
        };
        assert_eq!(
            pick_adapter(vec![virtual_switch.clone(), adapter(AdapterKind::Wifi)]).map(|a| a.kind),
            Some(AdapterKind::Wifi)
        );
        assert_eq!(pick_adapter(vec![virtual_switch]), None);
    }

    #[test]
    #[ignore = "Live hardware, read-only"]
    fn live_readers_print_this_pc() {
        println!("CPU: {:?}", cpu());
        println!("GPU: {:?}", Nvidia::load().and_then(|n| n.read()));
        println!("Memory: {:?}", memory());
        println!("Drives: {:?}", drives());
        println!("Adapter: {:?}", active_adapter());
    }
}
