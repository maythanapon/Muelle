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
