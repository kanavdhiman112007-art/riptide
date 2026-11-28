//! This PC: its processor, memory, graphics card and screen, as far as the
//! settings depend on them ([`crate::recommend`]).

use serde::Serialize;

/// The graphics card's maker (PCI vendor id).
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

impl Vendor {
    fn of(id: u32) -> Vendor {
        match id {
            0x10de => Vendor::Nvidia,
            0x1002 | 0x1022 => Vendor::Amd,
            0x8086 => Vendor::Intel,
            _ => Vendor::Other,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Vendor::Nvidia => "NVIDIA",
            Vendor::Amd => "AMD",
            Vendor::Intel => "Intel",
            Vendor::Other => "Other",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Hardware {
    pub cpu: String,
    /// Physical cores and logical processors.
    pub cores: u32,
    pub threads: u32,
    /// The largest last-level cache, MB (96 and more: an X3D part).
    pub l3_mb: u32,
    /// Installed memory and what the system lets processes commit (memory
    /// plus page file), GB.
    pub ram_gb: f64,
    pub commit_gb: f64,
    pub gpu: String,
    pub vendor: Vendor,
    /// The card's own memory and the PC memory it may borrow, MB.
    pub vram_mb: u64,
    pub shared_mb: u64,
    /// The main screen.
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
}

impl Default for Hardware {
    fn default() -> Self {
        Hardware {
            cpu: "Unknown processor".into(),
            cores: std::thread::available_parallelism()
                .map_or(4, |n| n.get() as u32 / 2)
                .max(1),
            threads: std::thread::available_parallelism().map_or(8, |n| n.get() as u32),
            l3_mb: 0,
            ram_gb: 0.0,
            commit_gb: 0.0,
            gpu: "Unknown graphics card".into(),
            vendor: Vendor::Other,
            vram_mb: 0,
            shared_mb: 0,
            width: 0,
            height: 0,
            refresh_hz: 60,
        }
    }
}

impl Hardware {
    /// One line per part, for reports.
    pub fn lines(&self) -> Vec<String> {
        vec![
            format!(
                "Processor  {} ({} cores, {} threads{})",
                self.cpu.trim(),
                self.cores,
                self.threads,
                if self.l3_mb > 0 {
                    format!(", {} MB L3", self.l3_mb)
                } else {
                    String::new()
                }
            ),
            format!(
                "Memory     {:.0} GB (commit limit {:.0} GB)",
                self.ram_gb, self.commit_gb
            ),
            format!(
                "Graphics   {} ({}, {:.1} GB video memory)",
                self.gpu.trim(),
                self.vendor.name(),
                self.vram_mb as f64 / 1024.0
            ),
            format!(
                "Screen     {} x {} at {} Hz",
                self.width, self.height, self.refresh_hz
            ),
        ]
    }

    /// The card's own memory in whole GB, as cards are sold (11.9 -> 12).
    pub fn vram_gb(&self) -> u32 {
        ((self.vram_mb as f64) / 1024.0).round() as u32
    }
}

/// This PC as the system describes it.
#[cfg(windows)]
pub fn detect() -> Hardware {
    let mut hw = Hardware::default();
    cpu(&mut hw);
    memory(&mut hw);
    gpu(&mut hw);
    screen(&mut hw);
    hw
}

#[cfg(not(windows))]
pub fn detect() -> Hardware {
    Hardware::default()
}

#[cfg(windows)]
fn cpu(hw: &mut Hardware) {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::Win32::System::SystemInformation::{
        GetLogicalProcessorInformation, RelationCache, RelationProcessorCore,
        SYSTEM_LOGICAL_PROCESSOR_INFORMATION,
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (
        wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
        wide("ProcessorNameString"),
    );
    let mut name = [0u16; 256];
    let mut bytes = (name.len() * 2) as u32;
    // SAFETY: the buffer holds `bytes` bytes; the strings end in zeros.
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            name.as_mut_ptr().cast(),
            &mut bytes,
        )
    } == 0;
    if ok {
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        hw.cpu = String::from_utf16_lossy(&name[..len]).trim().to_string();
    }

    let mut bytes = 0u32;
    // SAFETY: a size query.
    unsafe { GetLogicalProcessorInformation(std::ptr::null_mut(), &mut bytes) };
    let count = bytes as usize / size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
    if count == 0 {
        return;
    }
    // SAFETY: zeroed records are valid; the call fills `bytes` of them.
    let mut info: Vec<SYSTEM_LOGICAL_PROCESSOR_INFORMATION> =
        vec![unsafe { std::mem::zeroed() }; count];
    // SAFETY: the buffer holds `bytes` bytes.
    if unsafe { GetLogicalProcessorInformation(info.as_mut_ptr(), &mut bytes) } == 0 {
        return;
    }
    let mut cores = 0;
    let mut threads = 0;
    let mut l3 = 0u32;
    for record in &info[..bytes as usize / size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>()] {
        if record.Relationship == RelationProcessorCore {
            cores += 1;
            threads += record.ProcessorMask.count_ones();
        } else if record.Relationship == RelationCache {
            // SAFETY: a cache record holds the cache descriptor.
            let cache = unsafe { record.Anonymous.Cache };
            if cache.Level == 3 {
                l3 = l3.max(cache.Size);
            }
        }
    }
    if cores > 0 {
        hw.cores = cores;
        hw.threads = threads.max(cores);
    }
    hw.l3_mb = l3 / (1 << 20);
}

#[cfg(windows)]
fn memory(hw: &mut Hardware) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: zeroed is valid; the length is set before the call.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a valid structure.
    if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
        let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
        hw.ram_gb = gb(status.ullTotalPhys);
        hw.commit_gb = gb(status.ullTotalPageFile);
    }
}

#[cfg(windows)]
fn gpu(hw: &mut Hardware) {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };
    // SAFETY: plain factory creation and adapter queries.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return;
    };
    let mut best: Option<(u64, u64, u32, String)> = None;
    for i in 0.. {
        // SAFETY: as above; the loop ends at the first index with no adapter.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else {
            break;
        };
        // SAFETY: a live adapter.
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len]);
        let vram = desc.DedicatedVideoMemory as u64;
        if best.as_ref().is_none_or(|b| vram > b.0) {
            best = Some((vram, desc.SharedSystemMemory as u64, desc.VendorId, name));
        }
    }
    if let Some((vram, shared, vendor, name)) = best {
        hw.vram_mb = vram >> 20;
        hw.shared_mb = shared >> 20;
        hw.vendor = Vendor::of(vendor);
        hw.gpu = name.trim().to_string();
    }
}

#[cfg(windows)]
fn screen(hw: &mut Hardware) {
    use windows_sys::Win32::Graphics::Gdi::{
        DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
    };
    // SAFETY: zeroed is valid; the size is set before the call.
    let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as u16;
    // SAFETY: the primary display's current mode into a valid structure.
    if unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) } != 0 {
        hw.width = mode.dmPelsWidth;
        hw.height = mode.dmPelsHeight;
        if mode.dmDisplayFrequency > 1 {
            hw.refresh_hz = mode.dmDisplayFrequency;
        }
    }
}
