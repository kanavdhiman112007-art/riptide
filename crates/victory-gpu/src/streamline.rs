//! NVIDIA Streamline SDK (v2.7.x) integration: DLSS 4 Super Resolution
//! (`sl.dlss`), NVIDIA Reflex + PC Latency (`sl.reflex`, `sl.pcl`), and
//! DLSS 4 Multi-Frame Generation 2x/3x/4x (`sl.dlss_g`).
//!
//! Dynamically loads `sl.interposer.dll` from `VICTORY_STREAMLINE_DIR` (or a
//! `streamline` folder beside `victory.exe`) using manual hooking
//! (`PreferenceFlags::eUseManualHooking | eDisableCLStateTracking`). No
//! proprietary NVIDIA DLLs are shipped or linked at build time; when no
//! Streamline directory is present or `VICTORY_DLSS=off`, this module is a
//! complete no-op.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_void};
use std::mem::{offset_of, size_of};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3};
use windows::core::{Interface, s};

use crate::host::HostList;

const INTERPOSER_DLL: &str = "sl.interposer.dll";

/// Streamline SDK v2.7.1 version token (`(2<<48) | (7<<32) | (1<<16) | 0xfedc`).
const SL_SDK_VERSION: u64 = (2u64 << 48) | (7u64 << 32) | (1u64 << 16) | 0xfedc;

// Feature IDs (`sl_core_types.h`).
const FEATURE_DLSS: u32 = 0;
const FEATURE_REFLEX: u32 = 3;
const FEATURE_PCL: u32 = 4;
const FEATURE_DLSS_G: u32 = 1000;

// BufferType IDs (`sl_core_types.h`).
const BUFFER_DEPTH: u32 = 0;
const BUFFER_MOTION_VECTORS: u32 = 1;
const BUFFER_HUDLESS_COLOR: u32 = 2;
const BUFFER_SCALING_INPUT_COLOR: u32 = 3;
const BUFFER_SCALING_OUTPUT_COLOR: u32 = 4;
const BUFFER_EXPOSURE: u32 = 13;
const BUFFER_UI_COLOR_AND_ALPHA: u32 = 23;
const BUFFER_TRANSPARENCY_HINT: u32 = 27;
const BUFFER_BIAS_CURRENT_COLOR_HINT: u32 = 29;

// ResourceLifecycle (`sl_core_types.h`).
const LIFECYCLE_ONLY_VALID_NOW: u32 = 0;
const LIFECYCLE_VALID_UNTIL_PRESENT: u32 = 1;

// PreferenceFlags (`sl_core_types.h`).
const PREF_DISABLE_CL_STATE_TRACKING: u64 = 1 << 0;
const PREF_USE_MANUAL_HOOKING: u64 = 1 << 2;

// Boolean (`sl_consts.h`).
const SL_FALSE: u8 = 0;
const SL_TRUE: u8 = 1;
const SL_INVALID_BOOL: u8 = 2;

// Result (`sl_result.h`).
const SL_OK: i32 = 0;
const SL_ERR_DUPLICATED_CONSTANTS: i32 = 28;
const SL_WARN_OUT_OF_VRAM: i32 = 39;

/// Non-fatal Streamline results for DLSS-G calls: `eWarnOutOfVRAM (39)` is a
/// warning returned *after* `slDLSSGSetOptions` / `slDLSSGGetState` applies
/// options or populates state, so treating it as an error would desync our
/// tracking from `sl.dlss_g`'s active state.
fn sl_ok_or_vram_warn(res: i32) -> bool {
    res == SL_OK || res == SL_WARN_OUT_OF_VRAM
}

// ReflexMode (`sl_reflex.h`).
const REFLEX_LOW_LATENCY: u32 = 1;
const REFLEX_LOW_LATENCY_WITH_BOOST: u32 = 2;

// PCLMarker (`sl_pcl.h`).
const PCL_SIMULATION_START: u32 = 0;
const PCL_SIMULATION_END: u32 = 1;
const PCL_RENDER_SUBMIT_START: u32 = 2;
const PCL_RENDER_SUBMIT_END: u32 = 3;
const PCL_PRESENT_START: u32 = 4;
const PCL_PRESENT_END: u32 = 5;

// DLSSGMode & DLSSGFlags (`sl_dlss_g.h`).
const DLSSG_MODE_OFF: u32 = 0;
const DLSSG_MODE_ON: u32 = 1;
/// DLSS 4.5 Dynamic Multi Frame Generation (Streamline 2.14+, `DLSSGOptions` v5).
const DLSSG_MODE_DYNAMIC: u32 = 3;
const DLSSG_FLAG_DYNAMIC_RES: u32 = 1 << 1;
const DLSSG_FLAG_RETAIN_RESOURCES: u32 = 1 << 3;

// FFX create-context flags (`ffx_upscale.h`).
const FFX_HDR: u32 = 1 << 0;
const FFX_DISPLAY_RES_MV: u32 = 1 << 1;
const FFX_MV_JITTERED: u32 = 1 << 2;
const FFX_DEPTH_INVERTED: u32 = 1 << 3;
const FFX_AUTO_EXPOSURE: u32 = 1 << 5;

const INVALID_FLOAT: f32 = f32::MAX;

/// User-facing DLSS quality mode (matches `sl::DLSSMode` in `sl_dlss.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum DlssMode {
    Off = 0,
    Performance = 1,      // eMaxPerformance
    Balanced = 2,         // eBalanced
    Quality = 3,          // eMaxQuality
    UltraPerformance = 4, // eUltraPerformance
    UltraQuality = 5,     // eUltraQuality
    Dlaa = 6,             // eDLAA
}

impl DlssMode {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "off" | "0" => Some(Self::Off),
            "dlaa" | "native" | "nativeaa" => Some(Self::Dlaa),
            "ultra-quality" | "ultra_quality" => Some(Self::UltraQuality),
            "quality" => Some(Self::Quality),
            "balanced" => Some(Self::Balanced),
            "performance" | "perf" => Some(Self::Performance),
            "ultra-performance" | "ultra_performance" | "ultra" => Some(Self::UltraPerformance),
            _ => None,
        }
    }

    pub fn from_ffx_quality(quality_mode: u32) -> Self {
        match quality_mode {
            0 => Self::Dlaa,
            1 => Self::Quality,
            2 => Self::Balanced,
            3 => Self::Performance,
            4 => Self::UltraPerformance,
            _ => Self::Quality,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Performance => "performance",
            Self::Balanced => "balanced",
            Self::Quality => "quality",
            Self::UltraPerformance => "ultra-performance",
            Self::UltraQuality => "ultra-quality",
            Self::Dlaa => "dlaa",
        }
    }

    pub fn ratio(self) -> f32 {
        match self {
            Self::Off | Self::Dlaa => 1.0,
            Self::UltraQuality => 1.3,
            Self::Quality => 1.5,
            Self::Balanced => 1.7,
            Self::Performance => 2.0,
            Self::UltraPerformance => 3.0,
        }
    }

    /// Selects a DLSS mode whose nominal ratio matches `render -> output`.
    pub fn for_sizes(render: [u32; 2], output: [u32; 2]) -> Self {
        if render[0] == 0 || output[0] == 0 {
            return Self::Quality;
        }
        let ratio = output[0] as f32 / render[0] as f32;
        if ratio <= 1.05 {
            Self::Dlaa
        } else if ratio <= 1.35 {
            Self::UltraQuality
        } else if ratio <= 1.60 {
            Self::Quality
        } else if ratio <= 1.85 {
            Self::Balanced
        } else if ratio <= 2.40 {
            Self::Performance
        } else {
            Self::UltraPerformance
        }
    }

    /// Next higher-resolution mode (used if a dynamic render size exceeds the
    /// chosen mode's `optimalRenderWidth/Height`).
    fn higher(self) -> Option<Self> {
        match self {
            Self::UltraPerformance => Some(Self::Performance),
            Self::Performance => Some(Self::Balanced),
            Self::Balanced => Some(Self::Quality),
            Self::Quality => Some(Self::UltraQuality),
            Self::UltraQuality => Some(Self::Dlaa),
            Self::Dlaa | Self::Off => None,
        }
    }
}

/// Parameters for one DLSS Super Resolution dispatch (translated from
/// `ffxDispatchDescUpscale`).
pub struct DlssDispatch {
    pub viewport: u32,
    pub create_flags: u32,
    pub color_in: ID3D12Resource,
    pub color_in_state: u32,
    pub color_out: ID3D12Resource,
    pub color_out_state: u32,
    pub depth: ID3D12Resource,
    pub depth_state: u32,
    pub motion: ID3D12Resource,
    pub motion_state: u32,
    pub exposure: Option<(ID3D12Resource, u32)>,
    pub reactive: Option<(ID3D12Resource, u32)>,
    pub transparency: Option<(ID3D12Resource, u32)>,
    pub render_size: [u32; 2],
    pub output_size: [u32; 2],
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    pub sharpen: bool,
    pub sharpness: f32,
    pub pre_exposure: f32,
    pub reset: bool,
    pub camera_near: f32,
    pub camera_far: f32,
    pub camera_fov: f32,
}

// ============================================================================
// Streamline C ABI structures (verified against v2.7.2 headers)
// ============================================================================

#[repr(C)]
#[derive(Clone, Copy)]
struct StructType {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BaseStructure {
    next: *mut BaseStructure,
    struct_type: StructType,
    struct_version: usize,
}

impl BaseStructure {
    const fn new(struct_type: StructType, struct_version: usize) -> Self {
        Self {
            next: null_mut(),
            struct_type,
            struct_version,
        }
    }
}

const GUID_PREFERENCES: StructType = StructType {
    data1: 0x1ca1_0965,
    data2: 0xbf8e,
    data3: 0x432b,
    data4: [0x8d, 0xa1, 0x67, 0x16, 0xd8, 0x79, 0xfb, 0x14],
};
const GUID_ADAPTER_INFO: StructType = StructType {
    data1: 0x0677_315f,
    data2: 0xa746,
    data3: 0x4492,
    data4: [0x9f, 0x42, 0xcb, 0x61, 0x42, 0xc9, 0xc3, 0xd4],
};
const GUID_VIEWPORT_HANDLE: StructType = StructType {
    data1: 0x171b_6435,
    data2: 0x9b3c,
    data3: 0x4fc8,
    data4: [0x99, 0x94, 0xfb, 0xe5, 0x25, 0x69, 0xaa, 0xa4],
};
const GUID_RESOURCE: StructType = StructType {
    data1: 0x3a9d_70cf,
    data2: 0x2418,
    data3: 0x4b72,
    data4: [0x83, 0x91, 0x13, 0xf8, 0x72, 0x1c, 0x72, 0x61],
};
const GUID_RESOURCE_TAG: StructType = StructType {
    data1: 0x4c6a_5aad,
    data2: 0xb445,
    data3: 0x496c,
    data4: [0x87, 0xff, 0x1a, 0xf3, 0x84, 0x5b, 0xe6, 0x53],
};
const GUID_CONSTANTS: StructType = StructType {
    data1: 0xdcd3_5ad7,
    data2: 0x4e4a,
    data3: 0x4bad,
    data4: [0xa9, 0x0c, 0xe0, 0xc4, 0x9e, 0xb2, 0x3a, 0xfe],
};
const GUID_DLSS_OPTIONS: StructType = StructType {
    data1: 0x6ac8_26e4,
    data2: 0x4c61,
    data3: 0x4101,
    data4: [0xa9, 0x2d, 0x63, 0x8d, 0x42, 0x10, 0x57, 0xb8],
};
const GUID_DLSS_OPTIMAL: StructType = StructType {
    data1: 0xef1d_0957,
    data2: 0xfd58,
    data3: 0x4df7,
    data4: [0xb5, 0x04, 0x8b, 0x69, 0xd8, 0xaa, 0x6b, 0x76],
};
const GUID_DLSS_STATE: StructType = StructType {
    data1: 0x9366_b056,
    data2: 0x8c01,
    data3: 0x463c,
    data4: [0xbb, 0x91, 0xe6, 0x87, 0x82, 0x63, 0x6c, 0xe9],
};
const GUID_DLSSG_OPTIONS: StructType = StructType {
    data1: 0xfac5_f1cb,
    data2: 0x2dfd,
    data3: 0x4f36,
    data4: [0xa1, 0xe6, 0x3a, 0x9e, 0x86, 0x52, 0x56, 0xc5],
};
const GUID_DLSSG_STATE: StructType = StructType {
    data1: 0xcc8a_c8e1,
    data2: 0xa179,
    data3: 0x44f5,
    data4: [0x97, 0xfa, 0xe7, 0x41, 0x12, 0xf9, 0xbc, 0x61],
};
const GUID_REFLEX_OPTIONS: StructType = StructType {
    data1: 0xf03a_f81a,
    data2: 0x6d0b,
    data3: 0x4902,
    data4: [0xa6, 0x51, 0xc4, 0x96, 0x5e, 0x21, 0x54, 0x34],
};
const GUID_PCL_OPTIONS: StructType = StructType {
    data1: 0xcfa3_2f9b,
    data2: 0x023c,
    data3: 0x420e,
    data4: [0x90, 0x56, 0x68, 0x32, 0xb7, 0x4f, 0x89, 0xb4],
};
const GUID_FEATURE_VERSION: StructType = StructType {
    data1: 0x6d5b_51f0,
    data2: 0x076b,
    data3: 0x486d,
    data4: [0x99, 0x95, 0x5a, 0x56, 0x10, 0x43, 0xf5, 0xc1],
};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Version {
    major: u32,
    minor: u32,
    build: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FeatureVersion {
    base: BaseStructure,
    version_sl: Version,
    version_ngx: Version,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Extent {
    top: u32,
    left: u32,
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Float2 {
    x: f32,
    y: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Float3 {
    x: f32,
    y: f32,
    z: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Float4 {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Float4x4 {
    row: [Float4; 4],
}

impl Float4x4 {
    const IDENTITY: Self = Self {
        row: [
            Float4 { x: 1.0, y: 0.0, z: 0.0, w: 0.0 },
            Float4 { x: 0.0, y: 1.0, z: 0.0, w: 0.0 },
            Float4 { x: 0.0, y: 0.0, z: 1.0, w: 0.0 },
            Float4 { x: 0.0, y: 0.0, z: 0.0, w: 1.0 },
        ],
    };
}

#[repr(C)]
struct Preferences {
    base: BaseStructure,
    show_console: bool,
    log_level: u32,
    paths_to_plugins: *const *const u16,
    num_paths_to_plugins: u32,
    path_to_logs_and_data: *const u16,
    allocate_callback: *const c_void,
    release_callback: *const c_void,
    log_message_callback: Option<unsafe extern "C" fn(u32, *const c_char)>,
    flags: u64,
    features_to_load: *const u32,
    num_features_to_load: u32,
    application_id: u32,
    engine: u32,
    engine_version: *const c_char,
    project_id: *const c_char,
    render_api: u32,
}

#[repr(C)]
struct AdapterInfo {
    base: BaseStructure,
    device_luid: *mut u8,
    device_luid_size: u32,
    vk_physical_device: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ViewportHandle {
    base: BaseStructure,
    value: u32,
}

impl ViewportHandle {
    const fn new(value: u32) -> Self {
        Self {
            base: BaseStructure::new(GUID_VIEWPORT_HANDLE, 1),
            value,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SlResource {
    base: BaseStructure,
    kind: u8,
    native: *mut c_void,
    memory: *mut c_void,
    view: *mut c_void,
    state: u32,
    width: u32,
    height: u32,
    native_format: u32,
    mip_levels: u32,
    array_layers: u32,
    gpu_virtual_address: u64,
    flags: u32,
    usage: u32,
    reserved: u32,
}

impl SlResource {
    fn tex2d(native: *mut c_void, state: u32) -> Self {
        Self {
            base: BaseStructure::new(GUID_RESOURCE, 1),
            kind: 0, // ResourceType::eTex2d
            native,
            memory: null_mut(),
            view: null_mut(),
            state,
            width: 0,
            height: 0,
            native_format: 0,
            mip_levels: 0,
            array_layers: 0,
            gpu_virtual_address: 0,
            flags: 0,
            usage: 0,
            reserved: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ResourceTag {
    base: BaseStructure,
    resource: *mut SlResource,
    buffer_type: u32,
    lifecycle: u32,
    extent: Extent,
}

impl ResourceTag {
    fn new(
        resource: *mut SlResource,
        buffer_type: u32,
        lifecycle: u32,
        extent: Extent,
    ) -> Self {
        Self {
            base: BaseStructure::new(GUID_RESOURCE_TAG, 1),
            resource,
            buffer_type,
            lifecycle,
            extent,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    base: BaseStructure,
    camera_view_to_clip: Float4x4,
    clip_to_camera_view: Float4x4,
    clip_to_lens_clip: Float4x4,
    clip_to_prev_clip: Float4x4,
    prev_clip_to_clip: Float4x4,
    jitter_offset: Float2,
    mvec_scale: Float2,
    camera_pinhole_offset: Float2,
    camera_pos: Float3,
    camera_up: Float3,
    camera_right: Float3,
    camera_fwd: Float3,
    camera_near: f32,
    camera_far: f32,
    camera_fov: f32,
    camera_aspect_ratio: f32,
    motion_vectors_invalid_value: f32,
    depth_inverted: u8,
    camera_motion_included: u8,
    motion_vectors_3d: u8,
    reset: u8,
    orthographic_projection: u8,
    motion_vectors_dilated: u8,
    motion_vectors_jittered: u8,
    min_relative_linear_depth_object_separation: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DlssOptions {
    base: BaseStructure,
    mode: u32,
    output_width: u32,
    output_height: u32,
    sharpness: f32,
    pre_exposure: f32,
    exposure_scale: f32,
    color_buffers_hdr: u8,
    indicator_invert_axis_x: u8,
    indicator_invert_axis_y: u8,
    dlaa_preset: u32,
    quality_preset: u32,
    balanced_preset: u32,
    performance_preset: u32,
    ultra_performance_preset: u32,
    ultra_quality_preset: u32,
    use_auto_exposure: u8,
    alpha_upscaling_enabled: u8,
}

impl DlssOptions {
    fn new(mode: DlssMode, output: [u32; 2], preset: u32) -> Self {
        Self {
            base: BaseStructure::new(GUID_DLSS_OPTIONS, 3),
            mode: mode as u32,
            output_width: output[0],
            output_height: output[1],
            sharpness: 0.0,
            pre_exposure: 1.0,
            exposure_scale: 1.0,
            color_buffers_hdr: SL_TRUE,
            indicator_invert_axis_x: SL_FALSE,
            indicator_invert_axis_y: SL_FALSE,
            dlaa_preset: preset,
            quality_preset: preset,
            balanced_preset: preset,
            performance_preset: preset,
            ultra_performance_preset: preset,
            ultra_quality_preset: preset,
            use_auto_exposure: SL_FALSE,
            alpha_upscaling_enabled: SL_FALSE,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DlssOptimalSettings {
    base: BaseStructure,
    optimal_render_width: u32,
    optimal_render_height: u32,
    optimal_sharpness: f32,
    render_width_min: u32,
    render_height_min: u32,
    render_width_max: u32,
    render_height_max: u32,
}

impl DlssOptimalSettings {
    fn zeroed() -> Self {
        Self {
            base: BaseStructure::new(GUID_DLSS_OPTIMAL, 1),
            optimal_render_width: 0,
            optimal_render_height: 0,
            optimal_sharpness: 0.0,
            render_width_min: 0,
            render_height_min: 0,
            render_width_max: 0,
            render_height_max: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DlssState {
    base: BaseStructure,
    estimated_vram_bytes: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DlssgOptions {
    base: BaseStructure,
    mode: u32,
    num_frames_to_generate: u32,
    flags: u32,
    dynamic_res_width: u32,
    dynamic_res_height: u32,
    num_back_buffers: u32,
    mvec_depth_width: u32,
    mvec_depth_height: u32,
    color_width: u32,
    color_height: u32,
    color_buffer_format: u32,
    mvec_buffer_format: u32,
    depth_buffer_format: u32,
    hud_less_buffer_format: u32,
    ui_buffer_format: u32,
    on_error_callback: Option<unsafe extern "C" fn(*const i32)>,
    b_reserved15: u8,
    queue_parallelism_mode: u32,
    // kStructVersion4 (Streamline 2.14): read only when the version says so.
    enable_user_interface_recomposition: u8,
    // kStructVersion5: the target for `DLSSG_MODE_DYNAMIC` (0: the display's rate).
    dynamic_target_frame_rate: f32,
}

impl DlssgOptions {
    fn new(mode: u32, num_frames_to_generate: u32, flags: u32) -> Self {
        Self {
            base: BaseStructure::new(GUID_DLSSG_OPTIONS, 3),
            mode,
            num_frames_to_generate,
            flags,
            dynamic_res_width: 0,
            dynamic_res_height: 0,
            num_back_buffers: 0,
            mvec_depth_width: 0,
            mvec_depth_height: 0,
            color_width: 0,
            color_height: 0,
            color_buffer_format: 0,
            mvec_buffer_format: 0,
            depth_buffer_format: 0,
            hud_less_buffer_format: 0,
            ui_buffer_format: 0,
            on_error_callback: Some(dlssg_api_error_cb),
            b_reserved15: SL_INVALID_BOOL,
            queue_parallelism_mode: 0,
            enable_user_interface_recomposition: 0,
            dynamic_target_frame_rate: 0.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DlssgState {
    base: BaseStructure,
    estimated_vram_bytes: u64,
    status: u32,
    min_width_or_height: u32,
    num_frames_actually_presented: u32,
    num_frames_to_generate_max: u32,
    b_reserved4: u8,
    b_is_vsync_support_available: u8,
    inputs_processing_completion_fence: *mut c_void,
    last_present_inputs_processing_completion_fence_value: u64,
}

impl DlssgState {
    fn zeroed() -> Self {
        Self {
            base: BaseStructure::new(GUID_DLSSG_STATE, 3),
            estimated_vram_bytes: 0,
            status: 0,
            min_width_or_height: 0,
            num_frames_actually_presented: 0,
            num_frames_to_generate_max: 0,
            b_reserved4: 0,
            b_is_vsync_support_available: 0,
            inputs_processing_completion_fence: null_mut(),
            last_present_inputs_processing_completion_fence_value: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ReflexOptions {
    base: BaseStructure,
    mode: u32,
    frame_limit_us: u32,
    use_markers_to_optimize: bool,
    virtual_key: u16,
    id_thread: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PclOptions {
    base: BaseStructure,
    virtual_key: i16,
    id_thread: u32,
}

// Compile-time ABI layout verification against MSVC x86_64 C++ Streamline v2.7.2 headers.
const _: () = {
    assert!(size_of::<StructType>() == 16);
    assert!(size_of::<BaseStructure>() == 32);
    assert!(size_of::<ViewportHandle>() == 40);
    assert!(size_of::<AdapterInfo>() == 56);
    assert!(size_of::<Preferences>() == 144);
    assert!(offset_of!(Preferences, flags) == 88);
    assert!(offset_of!(Preferences, render_api) == 136);
    assert!(size_of::<SlResource>() == 112);
    assert!(offset_of!(SlResource, native) == 40);
    assert!(offset_of!(SlResource, state) == 64);
    assert!(size_of::<ResourceTag>() == 64);
    assert!(offset_of!(ResourceTag, extent) == 48);
    assert!(size_of::<Constants>() == 456);
    assert!(offset_of!(Constants, jitter_offset) == 352);
    assert!(offset_of!(Constants, camera_near) == 424);
    assert!(offset_of!(Constants, depth_inverted) == 444);
    assert!(offset_of!(Constants, min_relative_linear_depth_object_separation) == 452);
    assert!(size_of::<DlssOptions>() == 88);
    assert!(offset_of!(DlssOptions, dlaa_preset) == 60);
    assert!(offset_of!(DlssOptions, use_auto_exposure) == 84);
    assert!(size_of::<DlssOptimalSettings>() == 64);
    assert!(size_of::<DlssState>() == 40);
    assert!(size_of::<DlssgOptions>() == 120);
    assert!(offset_of!(DlssgOptions, enable_user_interface_recomposition) == 112);
    assert!(offset_of!(DlssgOptions, dynamic_target_frame_rate) == 116);
    assert!(offset_of!(DlssgOptions, on_error_callback) == 96);
    assert!(offset_of!(DlssgOptions, queue_parallelism_mode) == 108);
    assert!(size_of::<DlssgState>() == 80);
    assert!(offset_of!(DlssgState, num_frames_to_generate_max) == 52);
    assert!(offset_of!(DlssgState, inputs_processing_completion_fence) == 64);
    assert!(size_of::<ReflexOptions>() == 48);
    assert!(size_of::<PclOptions>() == 40);
};

// ============================================================================
// Function pointer types (`sl_core_api.h` + feature headers)
// ============================================================================

type SlInitFn = unsafe extern "C" fn(*const Preferences, u64) -> i32;
type SlIsFeatureSupportedFn = unsafe extern "C" fn(u32, *const AdapterInfo) -> i32;
type SlGetFeatureVersionFn = unsafe extern "C" fn(u32, *mut FeatureVersion) -> i32;
type SlSetD3dDeviceFn = unsafe extern "C" fn(*mut c_void) -> i32;
type SlUpgradeInterfaceFn = unsafe extern "C" fn(*mut *mut c_void) -> i32;
type SlGetFeatureFunctionFn = unsafe extern "C" fn(u32, *const c_char, *mut *mut c_void) -> i32;
type SlGetNewFrameTokenFn = unsafe extern "C" fn(*mut *mut c_void, *const u32) -> i32;
type SlSetConstantsFn = unsafe extern "C" fn(*const Constants, *const c_void, *const ViewportHandle) -> i32;
type SlSetTagFn = unsafe extern "C" fn(*const ViewportHandle, *const ResourceTag, u32, *mut c_void) -> i32;
type SlEvaluateFeatureFn = unsafe extern "C" fn(u32, *const c_void, *const *const BaseStructure, u32, *mut c_void) -> i32;
type SlFreeResourcesFn = unsafe extern "C" fn(u32, *const ViewportHandle) -> i32;

type SlDlssGetOptimalSettingsFn = unsafe extern "C" fn(*const DlssOptions, *mut DlssOptimalSettings) -> i32;
type SlDlssGetStateFn = unsafe extern "C" fn(*const ViewportHandle, *mut DlssState) -> i32;
type SlDlssSetOptionsFn = unsafe extern "C" fn(*const ViewportHandle, *const DlssOptions) -> i32;

type SlDlssgGetStateFn = unsafe extern "C" fn(*const ViewportHandle, *mut DlssgState, *const DlssgOptions) -> i32;
type SlDlssgSetOptionsFn = unsafe extern "C" fn(*const ViewportHandle, *const DlssgOptions) -> i32;

type SlReflexSetOptionsFn = unsafe extern "C" fn(*const ReflexOptions) -> i32;
type SlReflexSleepFn = unsafe extern "C" fn(*const c_void) -> i32;
type SlPclSetOptionsFn = unsafe extern "C" fn(*const PclOptions) -> i32;
type SlPclSetMarkerFn = unsafe extern "C" fn(u32, *const c_void) -> i32;

struct CoreApi {
    _module: windows_sys::Win32::Foundation::HMODULE,
    sl_init: SlInitFn,
    sl_is_feature_supported: SlIsFeatureSupportedFn,
    sl_get_feature_version: SlGetFeatureVersionFn,
    sl_set_d3d_device: SlSetD3dDeviceFn,
    sl_upgrade_interface: SlUpgradeInterfaceFn,
    sl_get_feature_function: SlGetFeatureFunctionFn,
    sl_get_new_frame_token: SlGetNewFrameTokenFn,
    sl_set_constants: SlSetConstantsFn,
    sl_set_tag: SlSetTagFn,
    sl_evaluate_feature: SlEvaluateFeatureFn,
    sl_free_resources: SlFreeResourcesFn,
}

// SAFETY: Streamline core entry points are code pointers loaded for process lifetime.
unsafe impl Send for CoreApi {}
unsafe impl Sync for CoreApi {}

struct FeatureFns {
    dlss_get_optimal: Option<SlDlssGetOptimalSettingsFn>,
    dlss_get_state: Option<SlDlssGetStateFn>,
    dlss_set_options: Option<SlDlssSetOptionsFn>,
    dlssg_get_state: Option<SlDlssgGetStateFn>,
    dlssg_set_options: Option<SlDlssgSetOptionsFn>,
    reflex_set_options: Option<SlReflexSetOptionsFn>,
    reflex_sleep: Option<SlReflexSleepFn>,
    pcl_set_options: Option<SlPclSetOptionsFn>,
    pcl_set_marker: Option<SlPclSetMarkerFn>,
}

// SAFETY: function pointers live for process lifetime.
unsafe impl Send for FeatureFns {}
unsafe impl Sync for FeatureFns {}

#[derive(Clone, Debug)]
pub struct Config {
    pub dir: PathBuf,
    /// `None` = auto (follow title's requested quality/resolution), `Some` = force preset.
    pub forced_mode: Option<DlssMode>,
    /// `0` = off, `2` = 2x, `3` = 3x MFG, `4` = 4x MFG.
    pub fg_multiplier: u32,
    /// `sl::DLSSPreset` enum value (default `10` = `ePresetJ`, DLSS 4 Transformer).
    pub preset: u32,
    pub sharpness_override: Option<f32>,
    pub jitter_sign: f32,
    pub mv_sign: f32,
    pub hudless_tags: bool,
    pub verbose_log: bool,
}

const EVAL_FRAME_ID_BASE: u32 = 0x4000_0000;
const EVAL_FRAME_ID_MASK: u32 = 0x3FFF_FFFF;

struct Runtime {
    api: CoreApi,
    cfg: Config,
    /// Populated once `attach_device` completes.
    fns: OnceLock<FeatureFns>,
    /// Kept alive so Streamline's `D3D12Device` proxy stays valid while the
    /// presenting queue and proxy swap chain exist.
    proxy_device: Mutex<Option<ID3D12Device>>,
    dlss_ready: AtomicBool,
    dlssg_ready: AtomicBool,
    dlssg_faulted: AtomicBool,
    reflex_ready: AtomicBool,
    dlssg_max_gen: AtomicU32,
    /// Strictly monotonic per-dispatch frame ID for `evaluate_dlss` (`vp = 1`),
    /// kept in `0x4000_0000..=0x7FFF_FFFF` so async worker threads recording
    /// Frame N+1 ahead of `Present` never collide with `prepare_present`'s
    /// `1..=0x3FFF_FFFF` sequence or trigger `slSetConstants` error 27.
    next_eval_frame_id: AtomicU32,
    /// Whether DLSS-G is armed for active 3D gameplay (stays true while paused
    /// for unfocused window so the HUD shows `(FG: NO FOCUS)`).
    fg_armed: AtomicBool,
    /// Logged once if Streamline ever returns `SL_WARN_OUT_OF_VRAM (39)`.
    logged_vram_warn: AtomicBool,
    /// Total frames actually presented (real + generated) since last query.
    fg_presented_accum: AtomicU64,
    /// Real frames submitted to Present since last query.
    fg_real_accum: AtomicU64,
    /// Most recent DLSS-G multiplier reported (`1` when off, `2..=4` when active).
    last_mult: AtomicU32,
}

fn next_eval_frame_id(counter: &AtomicU32) -> u32 {
    let seq = counter.fetch_add(1, Ordering::Relaxed);
    EVAL_FRAME_ID_BASE | (seq & EVAL_FRAME_ID_MASK)
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static LAST_API_ERROR: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" fn sl_log_cb(log_type: u32, msg: *const c_char) {
    if msg.is_null() {
        return;
    }
    // SAFETY: Streamline passes a NUL-terminated UTF-8/ASCII log line.
    let text = unsafe { CStr::from_ptr(msg) }.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    match log_type {
        2 => tracing::error!(target: "victory_gpu::streamline", "{trimmed}"),
        1 => tracing::warn!(target: "victory_gpu::streamline", "{trimmed}"),
        _ => tracing::info!(target: "victory_gpu::streamline", "{trimmed}"),
    }
}

unsafe extern "C" fn dlssg_api_error_cb(err: *const i32) {
    if !err.is_null() {
        // SAFETY: Streamline passes a valid pointer to `sl::APIError`.
        let code = unsafe { *err } as u32;
        LAST_API_ERROR.store(code, Ordering::Relaxed);
    }
}

// ============================================================================
// Scratch format bridge (handles typeless, missing-UAV, and R9G9B9E5_SHAREDEXP)
// ============================================================================

struct FormatBridge {
    in_scratch: Option<(ID3D12Resource, u32, u32, DXGI_FORMAT)>,
    out_scratch: Option<(ID3D12Resource, u32, u32, DXGI_FORMAT)>,
    r9e5_u32: Option<(ID3D12Resource, u32, u32)>,
    pack_pipeline: Option<R9E5Packer>,
}

struct R9E5Packer {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    step: u32,
}

// SAFETY: guarded by `EVAL_LOCK`; D3D12 objects are free-threaded.
unsafe impl Send for FormatBridge {}

const R9E5_HLSL: &str = r#"
#define RS "DescriptorTable(SRV(t0, numDescriptors=1), UAV(u0, numDescriptors=1)), RootConstants(num32BitConstants=2, b0)"
Texture2D<float4> src : register(t0);
RWTexture2D<uint> dst : register(u0);
cbuffer Info : register(b0) { uint width; uint height; };

uint pack_rgb9e5(float3 rgb) {
    rgb = clamp(rgb, 0.0, 65408.0);
    float max_c = max(rgb.r, max(rgb.g, rgb.b));
    int exp_shared = max(-16, (int)floor(log2(max(max_c, 1e-10))) + 1) + 15;
    float denom = exp2((float)(exp_shared - 15 - 9));
    int max_m = (int)floor(max_c / denom + 0.5);
    if (max_m == 512) {
        exp_shared += 1;
        denom *= 2.0;
    }
    exp_shared = clamp(exp_shared, 0, 31);
    uint r = min((uint)floor(rgb.r / denom + 0.5), 511u);
    uint g = min((uint)floor(rgb.g / denom + 0.5), 511u);
    uint b = min((uint)floor(rgb.b / denom + 0.5), 511u);
    return r | (g << 9) | (b << 18) | ((uint)exp_shared << 27);
}

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void cs(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= width || tid.y >= height) return;
    dst[tid.xy] = pack_rgb9e5(src.Load(int3(tid.xy, 0)).rgb);
}
"#;

impl R9E5Packer {
    fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let mut blob: Option<ID3DBlob> = None;
        // SAFETY: constant ASCII HLSL source.
        unsafe {
            D3DCompile(
                R9E5_HLSL.as_ptr().cast(),
                R9E5_HLSL.len(),
                s!("dlss_r9e5"),
                None,
                None,
                s!("cs"),
                s!("cs_5_1"),
                0,
                0,
                &mut blob,
                None,
            )?;
        }
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        // SAFETY: valid compiled shader blob and live D3D12 device.
        unsafe {
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: blob.GetBufferPointer(),
                    BytecodeLength: blob.GetBufferSize(),
                },
                ..Default::default()
            };
            let pso: ID3D12PipelineState = device.CreateComputePipelineState(&desc)?;
            let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(
                &D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    ..Default::default()
                },
            )?;
            let step =
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            Ok(Self {
                root,
                pso,
                heap,
                step,
            })
        }
    }

    fn dispatch(
        &self,
        device: &ID3D12Device,
        cmd: &ID3D12GraphicsCommandList,
        src_fp16: &ID3D12Resource,
        dst_u32: &ID3D12Resource,
        w: u32,
        h: u32,
    ) {
        // SAFETY: live device, command list, resources, and descriptor heap.
        unsafe {
            let cpu0 = self.heap.GetCPUDescriptorHandleForHeapStart();
            let cpu1 = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: cpu0.ptr + self.step as usize,
            };
            let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(src_fp16, Some(&srv), cpu0);
            let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_UINT,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            device.CreateUnorderedAccessView(dst_u32, None, Some(&uav), cpu1);

            cmd.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            cmd.SetComputeRootSignature(&self.root);
            cmd.SetPipelineState(&self.pso);
            cmd.SetComputeRootDescriptorTable(0, self.heap.GetGPUDescriptorHandleForHeapStart());
            let dims = [w, h];
            cmd.SetComputeRoot32BitConstants(1, 2, dims.as_ptr().cast(), 0);
            cmd.Dispatch(w.div_ceil(8), h.div_ceil(8), 1);
        }
    }
}

fn concrete_color_format(fmt: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match fmt {
        DXGI_FORMAT_R16G16B16A16_TYPELESS => Some(DXGI_FORMAT_R16G16B16A16_FLOAT),
        DXGI_FORMAT_R8G8B8A8_TYPELESS => Some(DXGI_FORMAT_R8G8B8A8_UNORM),
        DXGI_FORMAT_B8G8R8A8_TYPELESS => Some(DXGI_FORMAT_B8G8R8A8_UNORM),
        DXGI_FORMAT_R10G10B10A2_TYPELESS => Some(DXGI_FORMAT_R10G10B10A2_UNORM),
        DXGI_FORMAT_R32G32B32A32_TYPELESS => Some(DXGI_FORMAT_R32G32B32A32_FLOAT),
        _ => None,
    }
}

fn create_scratch_tex(
    device: &ID3D12Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
    flags: D3D12_RESOURCE_FLAGS,
    initial_state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(w),
        Height: h,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: flags,
        ..Default::default()
    };
    let mut out: Option<ID3D12Resource> = None;
    // SAFETY: valid default-heap 2D texture creation.
    unsafe {
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, initial_state, None, &mut out)
            .ok()?;
    }
    out
}

/// Copies `src` (in `src_state`, restored afterwards) into a 1-mip, 1-slice
/// private `dst` texture (kept in `D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE`).
fn copy_into_snapshot(
    cmd: &ID3D12GraphicsCommandList,
    dst: &ID3D12Resource,
    src: &ID3D12Resource,
    src_state: u32,
    src_desc: &D3D12_RESOURCE_DESC,
) {
    let src_st = D3D12_RESOURCE_STATES(src_state as i32);
    let mut pre = Vec::with_capacity(2);
    if src_st != D3D12_RESOURCE_STATE_COPY_SOURCE {
        pre.push(crate::host::transition(
            src,
            src_st,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        ));
    }
    pre.push(crate::host::transition(
        dst,
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        D3D12_RESOURCE_STATE_COPY_DEST,
    ));
    let mut post = Vec::with_capacity(2);
    if src_st != D3D12_RESOURCE_STATE_COPY_SOURCE {
        post.push(crate::host::transition(
            src,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            src_st,
        ));
    }
    post.push(crate::host::transition(
        dst,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    ));
    // SAFETY: valid D3D12 command list, live textures, and matching dimensions/formats.
    unsafe {
        cmd.ResourceBarrier(&pre);
        if src_desc.MipLevels == 1 && src_desc.DepthOrArraySize == 1 {
            cmd.CopyResource(dst, src);
        } else {
            let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(dst),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let src_loc = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(src),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            cmd.CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, None);
        }
        cmd.ResourceBarrier(&post);
    }
}

impl FormatBridge {
    const fn new() -> Self {
        Self {
            in_scratch: None,
            out_scratch: None,
            r9e5_u32: None,
            pack_pipeline: None,
        }
    }
}

// ============================================================================
// Latched frame state (upscale -> present handoff for DLSS-G)
// ============================================================================

/// One slot in the 3-deep private snapshot ring of Depth + MotionVectors
/// copied at `ffxDispatch` time so neither post-upscale passes nor Frame N+1
/// can overwrite them before `Present` / DLSS-G consumes them.
struct FgSnapSlot {
    depth: Option<(ID3D12Resource, u32, u32, DXGI_FORMAT, D3D12_RESOURCE_FLAGS)>,
    motion: Option<(ID3D12Resource, u32, u32, DXGI_FORMAT)>,
}

impl FgSnapSlot {
    const fn new() -> Self {
        Self {
            depth: None,
            motion: None,
        }
    }
}

// SAFETY: guarded by `EVAL` mutex; D3D12 resources are free-threaded.
unsafe impl Send for FgSnapSlot {}

#[derive(Clone)]
struct LatchedFrame {
    /// Private Depth snapshot, always in `D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE`.
    depth: ID3D12Resource,
    /// Private MotionVectors snapshot, always in `D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE`.
    motion: ID3D12Resource,
    frame_num: u64,
    render_size: [u32; 2],
    mvec_size: [u32; 2],
    consts: Constants,
}

// SAFETY: D3D12 resources are free-threaded; the rest is plain data.
unsafe impl Send for LatchedFrame {}
unsafe impl Sync for LatchedFrame {}

struct EvalState {
    bridge: FormatBridge,
    fg_snaps: [FgSnapSlot; 4],
    snap_cursor: usize,
    logged_first: bool,
    logged_snap_fail: bool,
}

struct PresentState {
    latched: VecDeque<LatchedFrame>,
    fg_active: bool,
    /// True while DLSS-G is cleanly paused because another window/monitor has focus.
    unfocused_paused: bool,
    /// Forces `consts.reset = SL_TRUE` on the next armed DLSS-G frame (after
    /// focus regain, menu transition, or self-heal cycle).
    needs_fg_reset: bool,
    /// Runs one clean `DLSSG_MODE_OFF` frame so the following frame re-arms `eOn`.
    force_cycle_off: bool,
    /// Frame cooldown between focused-1x self-heal cycles.
    recovery_cooldown: u32,
    /// Consecutive focused frames with non-zero `DlssgState::status` or Present error.
    status_err_streak: u32,
    last_render: [u32; 2],
    dynamic_res: bool,
    dynamic_res_target: [u32; 2],
    logged_active: bool,
    transition_logs: u32,
    one_x_streak: u32,
    logged_one_x: bool,
    /// Strictly monotonic frame ID for the presenting thread (`sl.dlss_g`,
    /// `sl.reflex`, `sl.pcl`), matching `slReflexSleep` -> `slSetConstants` ->
    /// `PCL_*` -> `Present`.
    next_frame_id: u32,
    hudless_scratch: Option<(ID3D12Resource, u32, u32, DXGI_FORMAT)>,
    ui_scratch: Option<(ID3D12Resource, u32, u32, DXGI_FORMAT)>,
}

// SAFETY: guarded by `PRESENT` mutex; D3D12 resources are free-threaded.
unsafe impl Send for PresentState {}

static EVAL: Mutex<EvalState> = Mutex::new(EvalState {
    bridge: FormatBridge::new(),
    fg_snaps: [
        FgSnapSlot::new(),
        FgSnapSlot::new(),
        FgSnapSlot::new(),
        FgSnapSlot::new(),
    ],
    snap_cursor: 0,
    logged_first: false,
    logged_snap_fail: false,
});

static PRESENT: Mutex<PresentState> = Mutex::new(PresentState {
    latched: VecDeque::new(),
    fg_active: false,
    unfocused_paused: false,
    needs_fg_reset: false,
    force_cycle_off: false,
    recovery_cooldown: 0,
    status_err_streak: 0,
    last_render: [0; 2],
    dynamic_res: false,
    dynamic_res_target: [0; 2],
    logged_active: false,
    transition_logs: 0,
    one_x_streak: 0,
    logged_one_x: false,
    next_frame_id: 1,
    hudless_scratch: None,
    ui_scratch: None,
});

/// Token passed from `prepare_present` to `before_present_call` and `after_present`.
pub(crate) struct PresentToken {
    frame_id: u32,
    next_frame_id: u32,
    fg_enabled: bool,
    viewport: u32,
}

// SAFETY: only used synchronously inside `Host::present_planes` on one thread.
unsafe impl Send for PresentToken {}

// ============================================================================
// Config parsing & initialization
// ============================================================================

fn parse_preset(val: Option<&str>) -> u32 {
    match val.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("default" | "0") => 0,
        Some("a" | "1") => 1,
        Some("b" | "2") => 2,
        Some("c" | "3") => 3,
        Some("d" | "4") => 4,
        Some("e" | "5") => 5,
        Some("f" | "6") => 6,
        // Preset J = DLSS 4 Transformer model in nvngx_dlss 310.x.
        None | Some("" | "j" | "10" | "transformer") => 10,
        _ => 10,
    }
}

/// DLSS 4.5 Dynamic Multi Frame Generation (`VICTORY_DLSS_FG_DYNAMIC=1`):
/// `DLSSG_MODE_DYNAMIC`, the driver choosing the multiplier up to
/// `VICTORY_DLSS_FG` for `VICTORY_DLSS_FG_TARGET_FPS` (0 or unset: the
/// display's rate). Needs Streamline 2.14+ in `VICTORY_STREAMLINE_DIR`.
fn fg_dynamic_native() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_DLSS_FG_DYNAMIC").is_some_and(|v| v == "1"))
}

/// The frame rate on screen that frame generation aims at
/// (`VICTORY_DLSS_FG_TARGET_FPS=<fps>`, unset: the fixed multiplier of
/// `VICTORY_DLSS_FG`). With it, `VICTORY_DLSS_FG` is the most frames a real
/// one may become, and [`dynamic_gen`] picks the multiplier per moment.
fn fg_target_fps() -> Option<f32> {
    static TARGET: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *TARGET.get_or_init(|| {
        std::env::var("VICTORY_DLSS_FG_TARGET_FPS")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|f| f.is_finite() && *f > 0.0)
    })
}

/// Frames to generate per real frame (multiplier - 1, at most `ceiling`):
/// with a target ([`fg_target_fps`]), the multiplier nearest to target / real
/// frame rate, the real rate measured between presents (smoothed); a new
/// multiplier is taken once it has been the choice for 20 frames in a row.
fn dynamic_gen(ceiling: u32) -> u32 {
    let ceiling = ceiling.max(1);
    if fg_dynamic_native() {
        return ceiling;
    }
    let Some(target) = fg_target_fps() else {
        return ceiling;
    };
    // (last present, smoothed real frame time in ms, current, candidate, its streak)
    static DYN: Mutex<(Option<std::time::Instant>, f32, u32, u32, u32)> = Mutex::new((None, 0.0, 0, 0, 0));
    let now = std::time::Instant::now();
    let mut d = DYN.lock().unwrap_or_else(|e| e.into_inner());
    let (last, ema, cur, cand, streak) = &mut *d;
    if let Some(at) = *last {
        let ms = (now - at).as_secs_f32() * 1000.0;
        if ms > 0.0 && ms < 1000.0 {
            *ema = if *ema == 0.0 { ms } else { *ema * 0.9 + ms * 0.1 };
        }
    }
    *last = Some(now);
    if *cur == 0 {
        *cur = 1;
    }
    if *ema > 0.0 {
        let real_fps = 1000.0 / *ema;
        let want = ((target / real_fps).round() as u32).saturating_sub(1).clamp(1, ceiling);
        if want == *cur {
            *streak = 0;
        } else if want == *cand {
            *streak += 1;
            if *streak >= 20 {
                tracing::info!(
                    real_fps = format_args!("{real_fps:.1}"),
                    from = *cur + 1,
                    to = want + 1,
                    target,
                    "NVIDIA DLSS-G: dynamic multiplier"
                );
                *cur = want;
                *streak = 0;
            }
        } else {
            *cand = want;
            *streak = 1;
        }
    }
    (*cur).clamp(1, ceiling)
}

fn parse_fg_multiplier(val: Option<&str>) -> u32 {
    match val.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("" | "0" | "off" | "1") => 0,
        Some("on" | "2" | "2x") => 2,
        Some("3" | "3x") => 3,
        Some("4" | "4x") => 4,
        Some(other) => other.parse::<u32>().ok().map_or(0, |n| n.clamp(2, 4)),
    }
}

fn locate_streamline_dir(exe_dir: Option<&Path>) -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("VICTORY_STREAMLINE_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.join(INTERPOSER_DLL).is_file() {
                return Some(p);
            }
            tracing::warn!(
                dir = %p.display(),
                "VICTORY_STREAMLINE_DIR does not contain {INTERPOSER_DLL}; Streamline DLSS off"
            );
            return None;
        }
    }
    if let Some(dir) = exe_dir {
        let beside = dir.join("streamline");
        if beside.join(INTERPOSER_DLL).is_file() {
            return Some(beside);
        }
    }
    None
}

/// Loads `sl.interposer.dll` and calls `slInit` BEFORE any D3D12/DXGI API runs.
/// Returns `true` when Streamline initialized and is ready to serve DLSS.
pub fn init_from_env(exe_dir: Option<&Path>) -> bool {
    if RUNTIME.get().is_some() {
        return true;
    }
    let dlss_env = std::env::var("VICTORY_DLSS").ok();
    let forced_mode = match dlss_env.as_deref().map(str::trim) {
        None | Some("") | Some("auto") | Some("on") | Some("1") => None,
        Some(v) => match DlssMode::from_name(v) {
            Some(DlssMode::Off) => {
                tracing::info!("Streamline DLSS: VICTORY_DLSS=off");
                return false;
            }
            Some(mode) => Some(mode),
            None => {
                tracing::warn!(
                    value = v,
                    "VICTORY_DLSS unrecognized (expected off|auto|dlaa|quality|balanced|performance|ultra-performance); using auto"
                );
                None
            }
        },
    };
    let Some(dir) = locate_streamline_dir(exe_dir) else {
        if dlss_env.is_some() {
            tracing::warn!(
                "VICTORY_DLSS is set, but {INTERPOSER_DLL} was not found (set VICTORY_STREAMLINE_DIR)"
            );
        }
        return false;
    };
    let cfg = Config {
        dir: std::path::absolute(&dir).unwrap_or(dir),
        forced_mode,
        fg_multiplier: parse_fg_multiplier(std::env::var("VICTORY_DLSS_FG").ok().as_deref()),
        preset: parse_preset(std::env::var("VICTORY_DLSS_PRESET").ok().as_deref()),
        sharpness_override: std::env::var("VICTORY_DLSS_SHARPNESS")
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .map(|v| v.clamp(0.0, 1.0)),
        jitter_sign: if std::env::var("VICTORY_DLSS_JITTER_SIGN").ok().as_deref() == Some("-1") {
            -1.0
        } else {
            1.0
        },
        mv_sign: if std::env::var("VICTORY_DLSS_MV_SIGN").ok().as_deref() == Some("-1") {
            -1.0
        } else {
            1.0
        },
        hudless_tags: std::env::var_os("VICTORY_DLSS_HUDLESS").is_none_or(|v| v != "0"),
        verbose_log: std::env::var("VICTORY_DLSS_LOG")
            .ok()
            .is_some_and(|v| v.eq_ignore_ascii_case("verbose")),
    };
    match load_and_init(&cfg) {
        Ok(api) => {
            tracing::info!(
                dir = %cfg.dir.display(),
                mode = cfg.forced_mode.map_or("auto", DlssMode::name),
                fg_multiplier = cfg.fg_multiplier,
                preset = cfg.preset,
                "NVIDIA Streamline initialized (manual hooking)"
            );
            let _ = RUNTIME.set(Runtime {
                api,
                cfg,
                fns: OnceLock::new(),
                proxy_device: Mutex::new(None),
                dlss_ready: AtomicBool::new(false),
                dlssg_ready: AtomicBool::new(false),
                dlssg_faulted: AtomicBool::new(false),
                reflex_ready: AtomicBool::new(false),
                dlssg_max_gen: AtomicU32::new(1),
                next_eval_frame_id: AtomicU32::new(0),
                fg_armed: AtomicBool::new(false),
                logged_vram_warn: AtomicBool::new(false),
                fg_presented_accum: AtomicU64::new(0),
                fg_real_accum: AtomicU64::new(0),
                last_mult: AtomicU32::new(1),
            });
            true
        }
        Err(why) => {
            tracing::warn!(dir = %cfg.dir.display(), "NVIDIA Streamline did not initialize: {why}");
            false
        }
    }
}

pub fn enabled() -> bool {
    RUNTIME.get().is_some()
}

pub fn forced_mode() -> Option<DlssMode> {
    RUNTIME.get().and_then(|r| r.cfg.forced_mode)
}

pub(crate) fn fg_requested() -> bool {
    RUNTIME
        .get()
        .is_some_and(|r| r.cfg.fg_multiplier >= 2 && r.dlssg_ready.load(Ordering::Acquire))
}

/// Swap chain back-buffer count: triple buffering when DLSS Frame Generation is
/// active so DLSS-G's async pacer never contends with DXGI flip presentation.
pub(crate) fn swap_chain_buffers(default_buffers: u32) -> u32 {
    if fg_requested() {
        default_buffers.max(3)
    } else {
        default_buffers
    }
}

fn load_and_init(cfg: &Config) -> Result<CoreApi, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        LoadLibraryExW,
    };

    let dll_path = cfg.dir.join(INTERPOSER_DLL);
    let wide_dll: Vec<u16> = dll_path.as_os_str().encode_wide().chain([0]).collect();
    let search = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    // SAFETY: NUL-terminated path to the user's `sl.interposer.dll`.
    let module = unsafe { LoadLibraryExW(wide_dll.as_ptr(), null_mut(), search) };
    if module.is_null() {
        return Err(format!(
            "LoadLibraryExW({INTERPOSER_DLL}) failed: {}",
            std::io::Error::last_os_error()
        ));
    }

    let find = |name: &CStr| -> Result<*const c_void, String> {
        // SAFETY: live module and NUL-terminated export name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{INTERPOSER_DLL} missing export {}", name.to_string_lossy()))
    };

    // SAFETY: exact signatures from `sl_core_api.h`.
    let api = unsafe {
        CoreApi {
            _module: module,
            sl_init: std::mem::transmute::<*const c_void, SlInitFn>(find(c"slInit")?),
            sl_is_feature_supported: std::mem::transmute::<*const c_void, SlIsFeatureSupportedFn>(
                find(c"slIsFeatureSupported")?,
            ),
            sl_get_feature_version: std::mem::transmute::<*const c_void, SlGetFeatureVersionFn>(
                find(c"slGetFeatureVersion")?,
            ),
            sl_set_d3d_device: std::mem::transmute::<*const c_void, SlSetD3dDeviceFn>(find(
                c"slSetD3DDevice",
            )?),
            sl_upgrade_interface: std::mem::transmute::<*const c_void, SlUpgradeInterfaceFn>(find(
                c"slUpgradeInterface",
            )?),
            sl_get_feature_function: std::mem::transmute::<*const c_void, SlGetFeatureFunctionFn>(
                find(c"slGetFeatureFunction")?,
            ),
            sl_get_new_frame_token: std::mem::transmute::<*const c_void, SlGetNewFrameTokenFn>(
                find(c"slGetNewFrameToken")?,
            ),
            sl_set_constants: std::mem::transmute::<*const c_void, SlSetConstantsFn>(find(
                c"slSetConstants",
            )?),
            sl_set_tag: std::mem::transmute::<*const c_void, SlSetTagFn>(find(c"slSetTag")?),
            sl_evaluate_feature: std::mem::transmute::<*const c_void, SlEvaluateFeatureFn>(find(
                c"slEvaluateFeature",
            )?),
            sl_free_resources: std::mem::transmute::<*const c_void, SlFreeResourcesFn>(find(
                c"slFreeResources",
            )?),
        }
    };

    let wide_plugin_dir: Vec<u16> = cfg.dir.as_os_str().encode_wide().chain([0]).collect();
    let plugin_ptrs = [wide_plugin_dir.as_ptr()];
    let log_dir = cfg.dir.join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let wide_log_dir: Vec<u16> = log_dir.as_os_str().encode_wide().chain([0]).collect();

    let mut features = vec![FEATURE_DLSS, FEATURE_PCL, FEATURE_REFLEX];
    if cfg.fg_multiplier >= 2 {
        features.push(FEATURE_DLSS_G);
    }

    let engine_ver = CString::new("1.0").unwrap();
    let project_id = CString::new("a0f57b54-1daf-4934-90ae-c4035c19df04").unwrap();

    let prefs = Preferences {
        base: BaseStructure::new(GUID_PREFERENCES, 1),
        show_console: false,
        log_level: if cfg.verbose_log { 2 } else { 1 },
        paths_to_plugins: plugin_ptrs.as_ptr(),
        num_paths_to_plugins: plugin_ptrs.len() as u32,
        path_to_logs_and_data: wide_log_dir.as_ptr(),
        allocate_callback: null(),
        release_callback: null(),
        log_message_callback: Some(sl_log_cb),
        flags: PREF_DISABLE_CL_STATE_TRACKING | PREF_USE_MANUAL_HOOKING,
        features_to_load: features.as_ptr(),
        num_features_to_load: features.len() as u32,
        application_id: 0,
        engine: 0, // EngineType::eCustom
        engine_version: engine_ver.as_ptr(),
        project_id: project_id.as_ptr(),
        render_api: 1, // RenderAPI::eD3D12
    };

    // SAFETY: `prefs` and every pointer inside it live through `slInit`.
    let res = unsafe { (api.sl_init)(&prefs, SL_SDK_VERSION) };
    if res != SL_OK {
        return Err(format!("slInit returned error {res}"));
    }
    Ok(api)
}

// ============================================================================
// Device, Queue, and SwapChain manual hooking (called from `host.rs`)
// ============================================================================

/// Registers the native `ID3D12Device` with Streamline immediately after
/// `D3D12CreateDevice`, checks feature support, resolves plugin entry points,
/// and enables Reflex Low Latency.
pub(crate) fn attach_device(device: &ID3D12Device) {
    let Some(rt) = RUNTIME.get() else { return };
    // SAFETY: native `ID3D12Device` right after creation.
    let res = unsafe { (rt.api.sl_set_d3d_device)(device.as_raw()) };
    if res != SL_OK {
        tracing::error!(res, "Streamline: slSetD3DDevice failed");
        return;
    }

    // SAFETY: querying adapter LUID on live D3D12 device.
    let mut luid = unsafe { device.GetAdapterLuid() };
    let adapter = AdapterInfo {
        base: BaseStructure::new(GUID_ADAPTER_INFO, 1),
        device_luid: (&raw mut luid).cast::<u8>(),
        device_luid_size: size_of_val(&luid) as u32,
        vk_physical_device: null_mut(),
    };

    let supported = |feat: u32| -> i32 {
        // SAFETY: valid `AdapterInfo`.
        unsafe { (rt.api.sl_is_feature_supported)(feat, &adapter) }
    };
    let get_fn = |feat: u32, name: &CStr| -> Option<*mut c_void> {
        let mut ptr: *mut c_void = null_mut();
        // SAFETY: called after `slSetD3DDevice`.
        let r = unsafe { (rt.api.sl_get_feature_function)(feat, name.as_ptr(), &mut ptr) };
        (r == SL_OK && !ptr.is_null()).then_some(ptr)
    };
    let version_str = |feat: u32| -> String {
        let mut v = FeatureVersion {
            base: BaseStructure::new(GUID_FEATURE_VERSION, 1),
            version_sl: Version::default(),
            version_ngx: Version::default(),
        };
        // SAFETY: valid `FeatureVersion` out struct.
        if unsafe { (rt.api.sl_get_feature_version)(feat, &mut v) } == SL_OK {
            format!(
                "SL {}.{}.{} / NGX {}.{}.{}",
                v.version_sl.major,
                v.version_sl.minor,
                v.version_sl.build,
                v.version_ngx.major,
                v.version_ngx.minor,
                v.version_ngx.build,
            )
        } else {
            "unknown".into()
        }
    };

    let dlss_res = supported(FEATURE_DLSS);
    let reflex_res = supported(FEATURE_REFLEX);
    let pcl_res = supported(FEATURE_PCL);
    let dlssg_res = if rt.cfg.fg_multiplier >= 2 {
        supported(FEATURE_DLSS_G)
    } else {
        -1
    };

    // SAFETY: function pointers match `sl_dlss.h`, `sl_dlss_g.h`, `sl_reflex.h`, `sl_pcl.h`.
    let fns = unsafe {
        FeatureFns {
            dlss_get_optimal: get_fn(FEATURE_DLSS, c"slDLSSGetOptimalSettings")
                .map(|p| std::mem::transmute::<*mut c_void, SlDlssGetOptimalSettingsFn>(p)),
            dlss_get_state: get_fn(FEATURE_DLSS, c"slDLSSGetState")
                .map(|p| std::mem::transmute::<*mut c_void, SlDlssGetStateFn>(p)),
            dlss_set_options: get_fn(FEATURE_DLSS, c"slDLSSSetOptions")
                .map(|p| std::mem::transmute::<*mut c_void, SlDlssSetOptionsFn>(p)),
            dlssg_get_state: if dlssg_res == SL_OK {
                get_fn(FEATURE_DLSS_G, c"slDLSSGGetState")
                    .map(|p| std::mem::transmute::<*mut c_void, SlDlssgGetStateFn>(p))
            } else {
                None
            },
            dlssg_set_options: if dlssg_res == SL_OK {
                get_fn(FEATURE_DLSS_G, c"slDLSSGSetOptions")
                    .map(|p| std::mem::transmute::<*mut c_void, SlDlssgSetOptionsFn>(p))
            } else {
                None
            },
            reflex_set_options: get_fn(FEATURE_REFLEX, c"slReflexSetOptions")
                .map(|p| std::mem::transmute::<*mut c_void, SlReflexSetOptionsFn>(p)),
            reflex_sleep: get_fn(FEATURE_REFLEX, c"slReflexSleep")
                .map(|p| std::mem::transmute::<*mut c_void, SlReflexSleepFn>(p)),
            pcl_set_options: get_fn(FEATURE_PCL, c"slPCLSetOptions")
                .map(|p| std::mem::transmute::<*mut c_void, SlPclSetOptionsFn>(p)),
            pcl_set_marker: get_fn(FEATURE_PCL, c"slPCLSetMarker")
                .map(|p| std::mem::transmute::<*mut c_void, SlPclSetMarkerFn>(p)),
        }
    };

    let dlss_ok = dlss_res == SL_OK && fns.dlss_set_options.is_some();
    let reflex_ok = reflex_res == SL_OK && fns.reflex_set_options.is_some();
    let pcl_ok = pcl_res == SL_OK && fns.pcl_set_marker.is_some();
    let dlssg_ok = dlssg_res == SL_OK
        && fns.dlssg_set_options.is_some()
        && fns.dlssg_get_state.is_some()
        && reflex_ok
        && pcl_ok;

    if let Some(set_pcl) = fns.pcl_set_options {
        let pcl = PclOptions {
            base: BaseStructure::new(GUID_PCL_OPTIONS, 1),
            virtual_key: 0,
            id_thread: 0,
        };
        // SAFETY: valid `PclOptions`.
        let _ = unsafe { set_pcl(&pcl) };
    }
    if let Some(set_reflex) = fns.reflex_set_options {
        let reflex = ReflexOptions {
            base: BaseStructure::new(GUID_REFLEX_OPTIONS, 1),
            mode: if dlssg_ok {
                REFLEX_LOW_LATENCY_WITH_BOOST
            } else {
                REFLEX_LOW_LATENCY
            },
            frame_limit_us: 0,
            use_markers_to_optimize: false,
            virtual_key: 0,
            id_thread: 0,
        };
        // SAFETY: valid `ReflexOptions`.
        let r = unsafe { set_reflex(&reflex) };
        if r != SL_OK {
            tracing::warn!(r, "Streamline: slReflexSetOptions returned error");
        }
    }

    rt.dlss_ready.store(dlss_ok, Ordering::Release);
    rt.reflex_ready.store(reflex_ok && pcl_ok, Ordering::Release);
    rt.dlssg_ready.store(dlssg_ok, Ordering::Release);
    let _ = rt.fns.set(fns);

    tracing::info!(
        dlss_ok,
        dlss_ver = version_str(FEATURE_DLSS),
        reflex_ok,
        pcl_ok,
        dlssg_ok,
        dlssg_res,
        dlssg_ver = if dlssg_ok { version_str(FEATURE_DLSS_G) } else { "off".into() },
        "NVIDIA Streamline attached to D3D12 device"
    );
    if rt.cfg.fg_multiplier >= 2 && !dlssg_ok {
        tracing::warn!(
            dlssg_res,
            reflex_res,
            pcl_res,
            "DLSS Frame Generation requested (VICTORY_DLSS_FG={}), but unavailable (check Windows Hardware-Accelerated GPU Scheduling / HAGS)",
            rt.cfg.fg_multiplier
        );
    }
}

/// Creates the main presenting command queue through Streamline's proxy device
/// when DLSS Frame Generation is active (manual hooking requirement), or
/// directly on `device` otherwise.
pub(crate) fn create_presenting_queue(
    device: &ID3D12Device,
    desc: &D3D12_COMMAND_QUEUE_DESC,
) -> windows::core::Result<ID3D12CommandQueue> {
    if fg_requested()
        && let Some(rt) = RUNTIME.get()
    {
        let mut raw = device.clone().into_raw();
        // SAFETY: `raw` is a valid `ID3D12Device*` with an owned reference;
        // `slUpgradeInterface` wraps it in a Streamline proxy with refcount 1.
        let res = unsafe { (rt.api.sl_upgrade_interface)(&mut raw) };
        if res == SL_OK && !raw.is_null() {
            // SAFETY: owned COM pointer returned by `slUpgradeInterface`.
            let proxy: ID3D12Device = unsafe { ID3D12Device::from_raw(raw) };
            // SAFETY: creating the presenting command queue through the SL proxy.
            let queue = unsafe { proxy.CreateCommandQueue(desc) }?;
            *rt.proxy_device.lock().unwrap_or_else(|e| e.into_inner()) = Some(proxy);
            tracing::info!("Streamline: presenting command queue created via proxy device");
            return Ok(queue);
        }
        tracing::warn!(res, "Streamline: slUpgradeInterface(ID3D12Device) failed; falling back to native queue");
        rt.dlssg_ready.store(false, Ordering::Release);
    }
    // SAFETY: standard native queue creation.
    unsafe { device.CreateCommandQueue(desc) }
}

/// Creates the swap chain through Streamline's proxy `IDXGIFactory2` when DLSS
/// Frame Generation is active, or directly on `factory` otherwise.
pub(crate) fn create_swap_chain(
    factory: &IDXGIFactory2,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> windows::core::Result<IDXGISwapChain3> {
    if fg_requested()
        && let Some(rt) = RUNTIME.get()
    {
        let mut raw = factory.clone().into_raw();
        // SAFETY: `raw` is a valid `IDXGIFactory2*` with an owned reference.
        let res = unsafe { (rt.api.sl_upgrade_interface)(&mut raw) };
        if res == SL_OK && !raw.is_null() {
            // SAFETY: owned COM pointer returned by `slUpgradeInterface`.
            let proxy_factory: IDXGIFactory2 = unsafe { IDXGIFactory2::from_raw(raw) };
            // SAFETY: creating swap chain via Streamline factory proxy + proxy queue.
            match unsafe { proxy_factory.CreateSwapChainForHwnd(queue, hwnd, desc, None, None) }
                .and_then(|sc| sc.cast::<IDXGISwapChain3>())
            {
                Ok(sc) => {
                    // Query max multi-frame generation capability (RTX 50-series = 3 -> 4x MFG!).
                    let mut state = DlssgState::zeroed();
                    let vp = ViewportHandle::new(0);
                    if let Some(get_state) = rt.fns.get().and_then(|f| f.dlssg_get_state) {
                        // SAFETY: valid viewport + state out struct.
                        if sl_ok_or_vram_warn(unsafe { get_state(&vp, &mut state, null()) })
                            && state.num_frames_to_generate_max > 0
                        {
                            rt.dlssg_max_gen
                                .store(state.num_frames_to_generate_max, Ordering::Release);
                        }
                    }
                    let max_gen = rt.dlssg_max_gen.load(Ordering::Acquire);
                    let wanted_gen = (rt.cfg.fg_multiplier - 1).min(max_gen);
                    tracing::info!(
                        requested_multiplier = rt.cfg.fg_multiplier,
                        active_multiplier = wanted_gen + 1,
                        max_multiplier = max_gen + 1,
                        vsync_supported = state.b_is_vsync_support_available != 0,
                        "NVIDIA DLSS Frame Generation proxy swap chain active"
                    );
                    return Ok(sc);
                }
                Err(err) => {
                    tracing::warn!(%err, "Streamline: proxy CreateSwapChainForHwnd failed; falling back to native swap chain");
                    rt.dlssg_ready.store(false, Ordering::Release);
                }
            }
        } else {
            tracing::warn!(res, "Streamline: slUpgradeInterface(IDXGIFactory2) failed; disabling DLSS-G");
            rt.dlssg_ready.store(false, Ordering::Release);
        }
    }
    // SAFETY: standard native swap chain creation.
    unsafe { factory.CreateSwapChainForHwnd(queue, hwnd, desc, None, None)?.cast() }
}

// ============================================================================
// DLSS Super Resolution queries & evaluation (called from `fidelityfx.rs`)
// ============================================================================

/// Returns NVIDIA DLSS's optimal render resolution `[w, h]` for `output` and
/// `mode` (or computes the ratio fallback if called before device attach).
pub fn optimal_render_size(output: [u32; 2], mode: DlssMode) -> [u32; 2] {
    if let Some(rt) = RUNTIME.get()
        && rt.dlss_ready.load(Ordering::Acquire)
        && let Some(get_opt) = rt.fns.get().and_then(|f| f.dlss_get_optimal)
    {
        let opts = DlssOptions::new(mode, output, rt.cfg.preset);
        let mut settings = DlssOptimalSettings::zeroed();
        // SAFETY: valid options and output settings structs.
        if unsafe { get_opt(&opts, &mut settings) } == SL_OK
            && settings.optimal_render_width > 0
            && settings.optimal_render_height > 0
        {
            return [settings.optimal_render_width, settings.optimal_render_height];
        }
    }
    let ratio = mode.ratio().max(1.0);
    [
        ((output[0] as f32 / ratio).round() as u32).max(1) & !1,
        ((output[1] as f32 / ratio).round() as u32).max(1) & !1,
    ]
}

/// Estimated VRAM bytes used by DLSS for `viewport`.
pub fn vram_estimate(viewport: u32) -> u64 {
    if let Some(rt) = RUNTIME.get()
        && rt.dlss_ready.load(Ordering::Acquire)
        && let Some(get_state) = rt.fns.get().and_then(|f| f.dlss_get_state)
    {
        let vp = ViewportHandle::new(viewport + 1);
        let mut st = DlssState {
            base: BaseStructure::new(GUID_DLSS_STATE, 1),
            estimated_vram_bytes: 0,
        };
        // SAFETY: valid viewport and output state struct.
        if unsafe { get_state(&vp, &mut st) } == SL_OK && st.estimated_vram_bytes > 0 {
            return st.estimated_vram_bytes;
        }
    }
    64 << 20
}

/// Releases DLSS resources for `viewport` after the GPU has settled.
pub fn free_resources(viewport: u32) {
    let Some(rt) = RUNTIME.get() else { return };
    if !rt.dlss_ready.load(Ordering::Acquire) {
        return;
    }
    let vp = ViewportHandle::new(viewport + 1);
    // SAFETY: caller already settled submitted GPU work.
    let _ = unsafe { (rt.api.sl_free_resources)(FEATURE_DLSS, &vp) };
}

/// Builds a valid row-major perspective projection matrix (`cameraViewToClip`)
/// and its exact inverse (`clipToCameraView`) from camera scalar parameters.
fn perspective_matrices(
    near: f32,
    far: f32,
    fov_y: f32,
    aspect: f32,
    depth_inverted: bool,
) -> (Float4x4, Float4x4) {
    let f = 1.0 / (0.5 * fov_y).tan();
    let sx = f / aspect;
    let sy = f;
    // Left-handed DirectX [0, 1] clip depth (or reversed [1, 0] when inverted).
    let (a, b) = if depth_inverted {
        // z_clip = (-near * z + near * far) / (z * (far - near))
        let denom = (far - near).max(1e-3);
        (-near / denom, (far * near) / denom)
    } else {
        let denom = (far - near).max(1e-3);
        (far / denom, -(far * near) / denom)
    };
    let proj = Float4x4 {
        row: [
            Float4 { x: sx, y: 0.0, z: 0.0, w: 0.0 },
            Float4 { x: 0.0, y: sy, z: 0.0, w: 0.0 },
            Float4 { x: 0.0, y: 0.0, z: a, w: 1.0 },
            Float4 { x: 0.0, y: 0.0, z: b, w: 0.0 },
        ],
    };
    let inv_b = if b.abs() > 1e-12 { 1.0 / b } else { 1.0 };
    let inv = Float4x4 {
        row: [
            Float4 { x: 1.0 / sx, y: 0.0, z: 0.0, w: 0.0 },
            Float4 { x: 0.0, y: 1.0 / sy, z: 0.0, w: 0.0 },
            Float4 { x: 0.0, y: 0.0, z: 0.0, w: inv_b },
            Float4 { x: 0.0, y: 0.0, z: 1.0, w: -a * inv_b },
        ],
    };
    (proj, inv)
}

/// Normalizes FidelityFX `(cameraNear, cameraFar)` into Streamline's expected
/// `0 < near < far` convention. FidelityFX titles using `FFX_DEPTH_INVERTED`
/// (including GTA VI) frequently pass swapped `(far, near)` such as
/// `(10000.0, 0.15)` or infinite reverse-Z `(0.0 / inf, 0.15)`.
fn normalize_clip_planes(raw_near: f32, raw_far: f32) -> (f32, f32) {
    let (a, b) = if raw_near.is_finite()
        && raw_far.is_finite()
        && raw_far > 1e-4
        && raw_near > raw_far
    {
        (raw_far, raw_near)
    } else if (raw_near == 0.0 || raw_near.is_infinite())
        && raw_far.is_finite()
        && raw_far > 1e-4
        && raw_far < 1e3
    {
        (raw_far, 10_000.0)
    } else {
        (raw_near, raw_far)
    };
    let near = if a.is_finite() && a > 1e-4 && a < 1e3 {
        a
    } else {
        0.1
    };
    let far = if b.is_finite() && b > near + 0.1 && b < 1e7 {
        b
    } else {
        10_000.0
    };
    (near, far)
}

fn build_constants(d: &DlssDispatch, cfg: &Config) -> Constants {
    let depth_inverted = d.create_flags & FFX_DEPTH_INVERTED != 0;
    let mv_jittered = d.create_flags & FFX_MV_JITTERED != 0;

    let (near, far) = normalize_clip_planes(d.camera_near, d.camera_far);
    let fov = if d.camera_fov.is_finite() && d.camera_fov > 0.05 && d.camera_fov < 3.0 {
        d.camera_fov
    } else {
        1.047_197_6 // 60 deg fallback
    };
    let aspect = (d.output_size[0] as f32 / d.output_size[1].max(1) as f32).clamp(0.25, 8.0);
    let (proj, inv_proj) = perspective_matrices(near, far, fov, aspect, depth_inverted);

    // Streamline `dlssEntry.cpp` multiplies `mvecScale * renderSize` to produce
    // NGX pixel-space `MV_Scale`. FFX `motionVectorScale` is already in pixel space.
    let rw = d.render_size[0].max(1) as f32;
    let rh = d.render_size[1].max(1) as f32;
    let mv_scale = Float2 {
        x: (d.motion_scale[0] / rw) * cfg.mv_sign,
        y: (d.motion_scale[1] / rh) * cfg.mv_sign,
    };
    let jitter = Float2 {
        x: d.jitter[0] * cfg.jitter_sign,
        y: d.jitter[1] * cfg.jitter_sign,
    };

    Constants {
        base: BaseStructure::new(GUID_CONSTANTS, 2),
        camera_view_to_clip: proj,
        clip_to_camera_view: inv_proj,
        clip_to_lens_clip: Float4x4::IDENTITY,
        clip_to_prev_clip: Float4x4::IDENTITY,
        prev_clip_to_clip: Float4x4::IDENTITY,
        jitter_offset: jitter,
        mvec_scale: mv_scale,
        camera_pinhole_offset: Float2 { x: 0.0, y: 0.0 },
        camera_pos: Float3 { x: 0.0, y: 0.0, z: 0.0 },
        camera_up: Float3 { x: 0.0, y: 1.0, z: 0.0 },
        camera_right: Float3 { x: 1.0, y: 0.0, z: 0.0 },
        camera_fwd: Float3 { x: 0.0, y: 0.0, z: 1.0 },
        camera_near: near,
        camera_far: far,
        camera_fov: fov,
        camera_aspect_ratio: aspect,
        motion_vectors_invalid_value: INVALID_FLOAT,
        depth_inverted: u8::from(depth_inverted),
        camera_motion_included: SL_TRUE,
        motion_vectors_3d: SL_FALSE,
        reset: u8::from(d.reset),
        orthographic_projection: SL_FALSE,
        motion_vectors_dilated: SL_FALSE,
        motion_vectors_jittered: u8::from(mv_jittered),
        min_relative_linear_depth_object_separation: 40.0,
    }
}

/// Picks a `DlssMode` whose NGX creation width/height (`optimalRenderWidth/Height`)
/// can accommodate `render_size`, preventing NGX subrect overflow when a title
/// uses dynamic resolution or a larger render size than the user's preset.
fn select_mode_for_dispatch(rt: &Runtime, render: [u32; 2], output: [u32; 2]) -> DlssMode {
    let mut mode = rt
        .cfg
        .forced_mode
        .unwrap_or_else(|| DlssMode::for_sizes(render, output));
    while let Some(opt) = rt
        .fns
        .get()
        .and_then(|f| f.dlss_get_optimal)
        .and_then(|get_opt| {
            let opts = DlssOptions::new(mode, output, rt.cfg.preset);
            let mut s = DlssOptimalSettings::zeroed();
            // SAFETY: valid structs.
            (unsafe { get_opt(&opts, &mut s) } == SL_OK).then_some(s)
        })
    {
        if render[0] <= opt.optimal_render_width && render[1] <= opt.optimal_render_height {
            break;
        }
        match mode.higher() {
            Some(next) => mode = next,
            None => break,
        }
    }
    mode
}

/// Evaluates NVIDIA DLSS 4 Super Resolution onto `host_list`, handling any
/// typeless / non-UAV / `R9G9B9E5` format bridging and latching depth/motion
/// for DLSS 4 Multi-Frame Generation at `Present`.
pub(crate) fn evaluate_dlss(host_list: &HostList, d: DlssDispatch) -> Result<(), String> {
    let Some(rt) = RUNTIME.get() else {
        return Err("Streamline not initialized".into());
    };
    if !rt.dlss_ready.load(Ordering::Acquire) {
        return Err("DLSS feature not ready on this device".into());
    }
    let Some(fns) = rt.fns.get() else {
        return Err("Streamline device functions not attached".into());
    };
    let Some(set_dlss_opts) = fns.dlss_set_options else {
        return Err("slDLSSSetOptions missing".into());
    };
    let Some(host) = crate::host::host() else {
        return Err("no host D3D12 device".into());
    };

    let mut eval = EVAL.lock().unwrap_or_else(|e| e.into_inner());
    let cmd = &host_list.list;

    // SAFETY: live D3D12 resources.
    let (in_desc, out_desc, depth_desc, mv_desc) = unsafe {
        (
            d.color_in.GetDesc(),
            d.color_out.GetDesc(),
            d.depth.GetDesc(),
            d.motion.GetDesc(),
        )
    };

    let consts = build_constants(&d, &rt.cfg);

    if !eval.logged_first {
        eval.logged_first = true;
        tracing::info!(
            render = ?d.render_size,
            output = ?d.output_size,
            create_flags = format_args!("{:#x}", d.create_flags),
            color_in_fmt = in_desc.Format.0,
            color_out_fmt = out_desc.Format.0,
            color_out_flags = format_args!("{:#x}", out_desc.Flags.0),
            depth_fmt = depth_desc.Format.0,
            mv_fmt = mv_desc.Format.0,
            jitter = ?d.jitter,
            mv_scale = ?d.motion_scale,
            camera_raw = ?[d.camera_near, d.camera_far, d.camera_fov],
            camera_norm = ?[consts.camera_near, consts.camera_far],
            "NVIDIA DLSS 4: first upscale dispatch"
        );
    }

    // ---- Input color bridge (only if typeless) ----
    let (dlss_in, dlss_in_state) = if let Some(concrete) = concrete_color_format(in_desc.Format) {
        let w = in_desc.Width as u32;
        let h = in_desc.Height;
        let needs_new = eval
            .bridge
            .in_scratch
            .as_ref()
            .is_none_or(|(_, sw, sh, sf)| *sw != w || *sh != h || *sf != concrete);
        if needs_new {
            let tex = create_scratch_tex(
                &host.device,
                w,
                h,
                concrete,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )
            .ok_or("could not allocate DLSS typeless input scratch texture")?;
            eval.bridge.in_scratch = Some((tex, w, h, concrete));
        }
        let scratch = eval.bridge.in_scratch.as_ref().unwrap().0.clone();
        host_list.keep(&scratch);
        copy_into_snapshot(cmd, &scratch, &d.color_in, d.color_in_state, &in_desc);
        (scratch, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 as u32)
    } else {
        (d.color_in.clone(), d.color_in_state)
    };

    // ---- Output color bridge (if missing UAV, typeless, or R9G9B9E5_SHAREDEXP) ----
    let out_is_r9e5 = out_desc.Format == DXGI_FORMAT_R9G9B9E5_SHAREDEXP;
    let out_concrete = concrete_color_format(out_desc.Format);
    let out_has_uav = out_desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0;
    let out_bridged = out_is_r9e5 || out_concrete.is_some() || !out_has_uav;

    let (dlss_out, dlss_out_state) = if out_bridged {
        let target_fmt = if out_is_r9e5 {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        } else {
            out_concrete.unwrap_or(out_desc.Format)
        };
        let w = out_desc.Width as u32;
        let h = out_desc.Height;
        let needs_new = eval
            .bridge
            .out_scratch
            .as_ref()
            .is_none_or(|(_, sw, sh, sf)| *sw != w || *sh != h || *sf != target_fmt);
        if needs_new {
            let tex = create_scratch_tex(
                &host.device,
                w,
                h,
                target_fmt,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )
            .ok_or("could not allocate DLSS output UAV scratch texture")?;
            eval.bridge.out_scratch = Some((tex, w, h, target_fmt));
        }
        let scratch = eval.bridge.out_scratch.as_ref().unwrap().0.clone();
        host_list.keep(&scratch);
        (scratch, D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0 as u32)
    } else {
        (d.color_out.clone(), d.color_out_state)
    };

    // ---- Frame token + Common Constants + DLSS Options ----
    // Run `sl.dlss` on `viewport = d.viewport + 1` (isolated from `sl.dlss_g`'s
    // `viewport = 0`) with its own strictly monotonic disjoint frame ID so
    // async recording threads never pass two different `Constants` structs
    // under the same frame ID (which Streamline rejects with error 27).
    // `before_present_call` re-acquires the presenting frame's token right
    // before `Present()` so `sl.interposer`'s active handle always matches.
    let eval_frame_id = next_eval_frame_id(&rt.next_eval_frame_id);
    let mut token: *mut c_void = null_mut();
    // SAFETY: valid out pointer and strictly unique monotonic eval frame index.
    let tok_res = unsafe { (rt.api.sl_get_new_frame_token)(&mut token, &eval_frame_id) };
    if tok_res != SL_OK || token.is_null() {
        return Err(format!("slGetNewFrameToken failed ({tok_res})"));
    }

    let vp = ViewportHandle::new(d.viewport + 1);
    // SAFETY: valid constants, frame token, and viewport.
    let const_res = unsafe { (rt.api.sl_set_constants)(&consts, token, &vp) };
    if !sl_ok_or_vram_warn(const_res) && const_res != SL_ERR_DUPLICATED_CONSTANTS {
        return Err(format!("slSetConstants failed ({const_res})"));
    }

    let mode = select_mode_for_dispatch(rt, d.render_size, d.output_size);
    let mut opts = DlssOptions::new(mode, d.output_size, rt.cfg.preset);
    opts.color_buffers_hdr = u8::from(d.create_flags & FFX_HDR != 0);
    opts.pre_exposure = if d.pre_exposure.is_finite() && d.pre_exposure > 0.0 {
        d.pre_exposure
    } else {
        1.0
    };
    opts.sharpness = rt
        .cfg
        .sharpness_override
        .unwrap_or_else(|| if d.sharpen { d.sharpness.clamp(0.0, 1.0) } else { 0.0 });
    opts.use_auto_exposure =
        u8::from(d.exposure.is_none() || (d.create_flags & FFX_AUTO_EXPOSURE != 0));

    // SAFETY: valid viewport and DLSS options.
    let opt_res = unsafe { set_dlss_opts(&vp, &opts) };
    if !sl_ok_or_vram_warn(opt_res) {
        return Err(format!("slDLSSSetOptions failed ({opt_res})"));
    }

    // ---- Local resource tags passed directly to slEvaluateFeature ----
    // Use `LIFECYCLE_VALID_UNTIL_PRESENT` on local tags so `sl.common` reads
    // them directly inside `slEvaluateFeature` without calling `slSetTagInternal`
    // (avoiding redundant pool clones and global tag races with `Present`).
    let render_ext = Extent {
        top: 0,
        left: 0,
        width: d.render_size[0],
        height: d.render_size[1],
    };
    let output_ext = Extent {
        top: 0,
        left: 0,
        width: d.output_size[0],
        height: d.output_size[1],
    };
    let mvec_size = if d.create_flags & FFX_DISPLAY_RES_MV != 0 {
        d.output_size
    } else {
        d.render_size
    };
    let mvec_ext = Extent {
        top: 0,
        left: 0,
        width: mvec_size[0],
        height: mvec_size[1],
    };

    let mut res_in = SlResource::tex2d(dlss_in.as_raw(), dlss_in_state);
    let mut res_out = SlResource::tex2d(dlss_out.as_raw(), dlss_out_state);
    let mut res_depth = SlResource::tex2d(d.depth.as_raw(), d.depth_state);
    let mut res_mv = SlResource::tex2d(d.motion.as_raw(), d.motion_state);

    let tag_in = ResourceTag::new(
        &mut res_in,
        BUFFER_SCALING_INPUT_COLOR,
        LIFECYCLE_VALID_UNTIL_PRESENT,
        render_ext,
    );
    let tag_out = ResourceTag::new(
        &mut res_out,
        BUFFER_SCALING_OUTPUT_COLOR,
        LIFECYCLE_VALID_UNTIL_PRESENT,
        output_ext,
    );
    let tag_depth = ResourceTag::new(
        &mut res_depth,
        BUFFER_DEPTH,
        LIFECYCLE_VALID_UNTIL_PRESENT,
        render_ext,
    );
    let tag_mv = ResourceTag::new(
        &mut res_mv,
        BUFFER_MOTION_VECTORS,
        LIFECYCLE_VALID_UNTIL_PRESENT,
        mvec_ext,
    );

    let mut res_exp = d
        .exposure
        .as_ref()
        .map(|(t, s)| SlResource::tex2d(t.as_raw(), *s));
    let mut res_bias = d
        .reactive
        .as_ref()
        .map(|(t, s)| SlResource::tex2d(t.as_raw(), *s));
    let mut res_trans = d
        .transparency
        .as_ref()
        .map(|(t, s)| SlResource::tex2d(t.as_raw(), *s));

    let tag_exp = res_exp.as_mut().map(|r| {
        ResourceTag::new(
            r,
            BUFFER_EXPOSURE,
            LIFECYCLE_VALID_UNTIL_PRESENT,
            Extent {
                top: 0,
                left: 0,
                width: 1,
                height: 1,
            },
        )
    });
    let tag_bias = res_bias.as_mut().map(|r| {
        ResourceTag::new(
            r,
            BUFFER_BIAS_CURRENT_COLOR_HINT,
            LIFECYCLE_VALID_UNTIL_PRESENT,
            render_ext,
        )
    });
    let tag_trans = res_trans.as_mut().map(|r| {
        ResourceTag::new(
            r,
            BUFFER_TRANSPARENCY_HINT,
            LIFECYCLE_VALID_UNTIL_PRESENT,
            render_ext,
        )
    });

    let mut inputs: Vec<*const BaseStructure> = Vec::with_capacity(8);
    inputs.push((&raw const vp).cast());
    inputs.push((&raw const tag_in).cast());
    inputs.push((&raw const tag_out).cast());
    inputs.push((&raw const tag_depth).cast());
    inputs.push((&raw const tag_mv).cast());
    if let Some(t) = &tag_exp {
        inputs.push((t as *const ResourceTag).cast());
    }
    if let Some(t) = &tag_bias {
        inputs.push((t as *const ResourceTag).cast());
    }
    if let Some(t) = &tag_trans {
        inputs.push((t as *const ResourceTag).cast());
    }

    // SAFETY: all tagged resources, viewport, frame token, and command list live through evaluate.
    let eval_res = unsafe {
        (rt.api.sl_evaluate_feature)(
            FEATURE_DLSS,
            token,
            inputs.as_ptr(),
            inputs.len() as u32,
            cmd.as_raw(),
        )
    };
    if eval_res == SL_WARN_OUT_OF_VRAM && !rt.logged_vram_warn.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            res = eval_res,
            "Streamline: slEvaluateFeature(DLSS) returned eWarnOutOfVRAM (39); DLSS still executed, continuing"
        );
    }
    if !sl_ok_or_vram_warn(eval_res) {
        return Err(format!("slEvaluateFeature(DLSS) failed ({eval_res})"));
    }

    // ---- Copy/pack bridged output back to title's `color_out` ----
    if out_bridged {
        let out_st = D3D12_RESOURCE_STATES(d.color_out_state as i32);
        if out_is_r9e5 {
            let w = out_desc.Width as u32;
            let h = out_desc.Height;
            let need_u32 = eval
                .bridge
                .r9e5_u32
                .as_ref()
                .is_none_or(|(_, sw, sh)| *sw != w || *sh != h);
            if need_u32 {
                let tex = create_scratch_tex(
                    &host.device,
                    w,
                    h,
                    DXGI_FORMAT_R32_UINT,
                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )
                .ok_or("could not allocate R9G9B9E5 pack scratch")?;
                eval.bridge.r9e5_u32 = Some((tex, w, h));
            }
            if eval.bridge.pack_pipeline.is_none() {
                eval.bridge.pack_pipeline = Some(
                    R9E5Packer::new(&host.device)
                        .map_err(|e| format!("R9G9B9E5 packer compile failed: {e}"))?,
                );
            }
            let u32_tex = eval.bridge.r9e5_u32.as_ref().unwrap().0.clone();
            host_list.keep(&u32_tex);
            // SAFETY: valid barriers, packer dispatch, and bit-exact 32-bit copy into R9G9B9E5.
            unsafe {
                cmd.ResourceBarrier(&[crate::host::transition(
                    &dlss_out,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                )]);
                eval.bridge.pack_pipeline.as_ref().unwrap().dispatch(
                    &host.device,
                    cmd,
                    &dlss_out,
                    &u32_tex,
                    w,
                    h,
                );
                cmd.ResourceBarrier(&[
                    crate::host::transition(
                        &u32_tex,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                    ),
                    crate::host::transition(&d.color_out, out_st, D3D12_RESOURCE_STATE_COPY_DEST),
                ]);
                cmd.CopyResource(&d.color_out, &u32_tex);
                cmd.ResourceBarrier(&[
                    crate::host::transition(
                        &u32_tex,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    ),
                    crate::host::transition(&d.color_out, D3D12_RESOURCE_STATE_COPY_DEST, out_st),
                    crate::host::transition(
                        &dlss_out,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    ),
                ]);
            }
        } else {
            // SAFETY: same-family CopyResource from UAV scratch back to title output.
            unsafe {
                cmd.ResourceBarrier(&[
                    crate::host::transition(
                        &dlss_out,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                    ),
                    crate::host::transition(&d.color_out, out_st, D3D12_RESOURCE_STATE_COPY_DEST),
                ]);
                cmd.CopyResource(&d.color_out, &dlss_out);
                cmd.ResourceBarrier(&[
                    crate::host::transition(
                        &dlss_out,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    ),
                    crate::host::transition(&d.color_out, D3D12_RESOURCE_STATE_COPY_DEST, out_st),
                ]);
            }
        }
    }

    // ---- Snapshot Depth + MotionVectors into private ring for DLSS 4 FG ----
    // Copying immediately on `host_list` guarantees neither post-upscale passes
    // nor Frame N+1 can overwrite Depth/MV before `Present` / DLSS-G reads them.
    if rt.dlssg_ready.load(Ordering::Acquire) && !rt.dlssg_faulted.load(Ordering::Acquire) {
        let slot_idx = eval.snap_cursor % eval.fg_snaps.len();
        eval.snap_cursor = eval.snap_cursor.wrapping_add(1);
        let slot = &mut eval.fg_snaps[slot_idx];

        let dw = depth_desc.Width as u32;
        let dh = depth_desc.Height;
        let dfmt = depth_desc.Format;
        let dflags = depth_desc.Flags & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        let need_depth = slot
            .depth
            .as_ref()
            .is_none_or(|(_, w, h, f, fl)| *w != dw || *h != dh || *f != dfmt || *fl != dflags);
        if need_depth {
            slot.depth = create_scratch_tex(
                &host.device,
                dw,
                dh,
                dfmt,
                dflags,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )
            .map(|t| (t, dw, dh, dfmt, dflags));
        }

        let mw = mv_desc.Width as u32;
        let mh = mv_desc.Height;
        let mfmt = mv_desc.Format;
        let need_mv = slot
            .motion
            .as_ref()
            .is_none_or(|(_, w, h, f)| *w != mw || *h != mh || *f != mfmt);
        if need_mv {
            slot.motion = create_scratch_tex(
                &host.device,
                mw,
                mh,
                mfmt,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )
            .map(|t| (t, mw, mh, mfmt));
        }

        if let (Some((snap_depth, ..)), Some((snap_mv, ..))) = (&slot.depth, &slot.motion) {
            copy_into_snapshot(cmd, snap_depth, &d.depth, d.depth_state, &depth_desc);
            copy_into_snapshot(cmd, snap_mv, &d.motion, d.motion_state, &mv_desc);
            host_list.keep(snap_depth);
            host_list.keep(snap_mv);
            let frame_num = crate::frame::current();
            let latched = LatchedFrame {
                depth: snap_depth.clone(),
                motion: snap_mv.clone(),
                frame_num,
                render_size: d.render_size,
                mvec_size,
                consts,
            };
            host_list.defer_host(move || {
                let mut p = PRESENT.lock().unwrap_or_else(|e| e.into_inner());
                if p.latched.back().is_some_and(|b| b.frame_num == latched.frame_num) {
                    p.latched.pop_back();
                } else if p.latched.len() >= 4 {
                    p.latched.pop_front();
                }
                p.latched.push_back(latched.clone());
            });
        } else {
            let (depth_ok, mv_ok) = (slot.depth.is_some(), slot.motion.is_some());
            if !eval.logged_snap_fail {
                eval.logged_snap_fail = true;
                tracing::warn!(
                    depth_ok,
                    mv_ok,
                    depth = ?[dw, dh, dfmt.0 as u32],
                    mv = ?[mw, mh, mfmt.0 as u32],
                    "Streamline: failed to allocate DLSS-G Depth/MV snapshot texture"
                );
            }
        }
    }

    Ok(())
}

// ============================================================================
// Present-time DLSS-G + Reflex hooks (called from `host.rs::present_planes`)
// ============================================================================

/// Turns DLSS-G off and clears global tags before `SwapChain::ResizeBuffers`
/// (mandatory per DLSS-G Programming Guide Section 13.0).
pub(crate) fn before_resize() {
    let Some(rt) = RUNTIME.get() else { return };
    if !rt.dlssg_ready.load(Ordering::Acquire) {
        return;
    }
    let vp = ViewportHandle::new(0);
    clear_global_tags(rt, &vp);
    if let Some(set_opts) = rt.fns.get().and_then(|f| f.dlssg_set_options) {
        let opts = DlssgOptions::new(DLSSG_MODE_OFF, 1, 0);
        // SAFETY: called on the presenting thread before `ResizeBuffers`.
        let _ = unsafe { set_opts(&vp, &opts) };
    }
    let mut p = PRESENT.lock().unwrap_or_else(|e| e.into_inner());
    p.fg_active = false;
    p.unfocused_paused = false;
    p.needs_fg_reset = true;
    p.force_cycle_off = false;
    p.status_err_streak = 0;
    rt.fg_armed.store(false, Ordering::Release);
    p.latched.clear();
    p.hudless_scratch = None;
    p.ui_scratch = None;
}

fn clear_global_tags(rt: &Runtime, vp: &ViewportHandle) {
    let empty = Extent::default();
    // Omit `BUFFER_BACKBUFFER`: full-screen clients never tag it (DLSS-G Guide
    // Section 5.0), and passing a null backbuffer tag with 0x0 extent triggers
    // `present.cpp:421[sanitizeResourceExtent]` warnings.
    let tags = [
        ResourceTag::new(null_mut(), BUFFER_DEPTH, LIFECYCLE_VALID_UNTIL_PRESENT, empty),
        ResourceTag::new(null_mut(), BUFFER_MOTION_VECTORS, LIFECYCLE_VALID_UNTIL_PRESENT, empty),
        ResourceTag::new(null_mut(), BUFFER_HUDLESS_COLOR, LIFECYCLE_VALID_UNTIL_PRESENT, empty),
        ResourceTag::new(null_mut(), BUFFER_UI_COLOR_AND_ALPHA, LIFECYCLE_VALID_UNTIL_PRESENT, empty),
    ];
    // SAFETY: null resource tags require no command list.
    let _ = unsafe { (rt.api.sl_set_tag)(vp, tags.as_ptr(), tags.len() as u32, null_mut()) };
}

fn is_valid_hudless_format(fmt: DXGI_FORMAT) -> bool {
    matches!(
        fmt,
        DXGI_FORMAT_R8G8B8A8_UNORM
            | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
            | DXGI_FORMAT_B8G8R8A8_UNORM
            | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
            | DXGI_FORMAT_R10G10B10A2_UNORM
    )
}

fn is_valid_ui_alpha_format(fmt: DXGI_FORMAT) -> bool {
    // DLSS-G Section 12.0: UI alpha must have >= 8-bit precision (not R10G10B10A2).
    matches!(
        fmt,
        DXGI_FORMAT_R8G8B8A8_UNORM
            | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
            | DXGI_FORMAT_B8G8R8A8_UNORM
            | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
    )
}

/// Resolves a screen-sized display plane (`base` or `overlay`) to a concrete
/// typed resource acceptable to DLSS-G, bridging typeless formats (such as
/// Series S `R8G8B8A8_TYPELESS` UI overlays) via a cached 1-slot scratch copy.
#[allow(clippy::too_many_arguments)]
fn prepare_plane_for_tag(
    copy: &HostList,
    src: &ID3D12Resource,
    src_state: u32,
    src_desc: &D3D12_RESOURCE_DESC,
    screen: (u32, u32),
    accept: fn(DXGI_FORMAT) -> bool,
    scratch: &mut Option<(ID3D12Resource, u32, u32, DXGI_FORMAT)>,
) -> Option<(ID3D12Resource, u32)> {
    if src_desc.Width as u32 != screen.0 || src_desc.Height != screen.1 {
        return None;
    }
    if accept(src_desc.Format) {
        return Some((src.clone(), src_state));
    }
    let concrete = concrete_color_format(src_desc.Format).filter(|&f| accept(f))?;
    let host = crate::host::host()?;
    let needs_new = scratch
        .as_ref()
        .is_none_or(|(_, w, h, f)| *w != screen.0 || *h != screen.1 || *f != concrete);
    if needs_new {
        let tex = create_scratch_tex(
            &host.device,
            screen.0,
            screen.1,
            concrete,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        )?;
        *scratch = Some((tex, screen.0, screen.1, concrete));
    }
    let dst = scratch.as_ref()?.0.clone();
    copy.keep(&dst);
    copy_into_snapshot(&copy.list, &dst, src, src_state, src_desc);
    Some((dst, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 as u32))
}

/// Updates DLSS-G dynamic-resolution tracking from consecutive upscale render
/// sizes. On the first resolution change, latches `target` to the larger
/// (nominal) resolution rather than a dipped DRS frame so DLSS-G never rejects
/// subsequent higher-resolution frames (per DLSS-G Programming Guide Section 11).
/// Returns `true` on the frame DRS first activates.
fn resolve_dynamic_res(
    last_render: &mut [u32; 2],
    cur_render: [u32; 2],
    dynamic_res: &mut bool,
    target: &mut [u32; 2],
) -> bool {
    let activated = if *last_render != [0, 0] && *last_render != cur_render && !*dynamic_res {
        *dynamic_res = true;
        *target = [
            last_render[0].max(cur_render[0]),
            last_render[1].max(cur_render[1]),
        ];
        true
    } else {
        false
    };
    *last_render = cur_render;
    activated
}

/// Called inside `Host::present_planes` just before `copy.close()`.
/// Tags Depth, MotionVectors, HUDLess world plane, and UI overlay plane for
/// DLSS 4 Multi-Frame Generation (when a 3D upscale ran), or disables DLSS-G
/// cleanly for menu/loading/video frames, and emits Reflex/PCL markers.
pub(crate) fn prepare_present(
    copy: &HostList,
    base: &ID3D12Resource,
    base_state: u32,
    overlay: Option<(&ID3D12Resource, u32)>,
    screen: (u32, u32),
) -> Option<PresentToken> {
    let rt = RUNTIME.get()?;
    let fns = rt.fns.get()?;
    if !rt.reflex_ready.load(Ordering::Acquire) && !rt.dlssg_ready.load(Ordering::Acquire) {
        return None;
    }

    let mut p = PRESENT.lock().unwrap_or_else(|e| e.into_inner());
    // Always pair `Present` with the most recently submitted 3D upscale
    // (`pop_back` + clear any earlier unpresented entries) so Depth,
    // MotionVectors, and Jitter stay strictly 1:1 with the `base` frame being
    // presented (prevents 1..3-frame stale MV phase jitter after pauses/stalls).
    let latched = p.latched.pop_back();
    p.latched.clear();

    let fg_can_run = rt.dlssg_ready.load(Ordering::Acquire)
        && !rt.dlssg_faulted.load(Ordering::Acquire)
        && rt.cfg.fg_multiplier >= 2;
    let (has_focus, fg_pid, my_pid) = window_has_focus();
    p.recovery_cooldown = p.recovery_cooldown.saturating_sub(1);

    // Strictly monotonic present-thread frame ID (`1..=0x3FFF_FFFF`, disjoint
    // from `evaluate_dlss`'s `0x4000_0000..=0x7FFF_FFFF`), matching the previous
    // frame's `slReflexSleep(next_frame_id)` call.
    let frame_id = p.next_frame_id.clamp(1, EVAL_FRAME_ID_MASK);
    let next_frame_id = if frame_id >= EVAL_FRAME_ID_MASK {
        1
    } else {
        frame_id + 1
    };
    p.next_frame_id = next_frame_id;

    let mut token: *mut c_void = null_mut();
    // SAFETY: valid token out ptr and strictly monotonic present frame index.
    if unsafe { (rt.api.sl_get_new_frame_token)(&mut token, &frame_id) } != SL_OK
        || token.is_null()
    {
        return None;
    }

    let vp = ViewportHandle::new(0);

    if let Some(mut frame) = latched {
        // When another monitor/app owns foreground focus (e.g. texting on a
        // second display), cleanly pause DLSS-G with `RETAIN_RESOURCES` instead
        // of pumping `eOn` while unfocused. As soon as the user clicks back
        // into the game window, the next frame transitions `eOff -> eOn` with
        // `consts.reset = SL_TRUE` so 2x Frame Generation reliably resumes.
        if fg_can_run && (!has_focus || p.force_cycle_off) {
            let cycling = has_focus && p.force_cycle_off;
            p.force_cycle_off = false;
            if p.fg_active || cycling {
                clear_global_tags(rt, &vp);
                if let Some(set_dlssg) = fns.dlssg_set_options {
                    let opts = DlssgOptions::new(DLSSG_MODE_OFF, 1, DLSSG_FLAG_RETAIN_RESOURCES);
                    // SAFETY: serialized before `Present`.
                    let _ = unsafe { set_dlssg(&vp, &opts) };
                }
                p.fg_active = false;
                p.needs_fg_reset = true;
                p.one_x_streak = 0;
                p.logged_one_x = false;
                if !has_focus {
                    p.unfocused_paused = true;
                    p.status_err_streak = 0;
                    tracing::info!(
                        fg_pid,
                        my_pid,
                        "NVIDIA DLSS-G paused (window unfocused; will auto-resume on focus)"
                    );
                }
            }
            // Keep `fg_armed = true` while unfocused during 3D gameplay so the
            // HUD displays `(FG: NO FOCUS)` until focus returns.
            rt.fg_armed.store(!has_focus, Ordering::Release);
            // SAFETY: valid constants, frame token, and viewport.
            let _ = unsafe { (rt.api.sl_set_constants)(&frame.consts, token, &vp) };
            if let Some(mark) = fns.pcl_set_marker {
                // SAFETY: live frame token.
                unsafe {
                    let _ = mark(PCL_SIMULATION_START, token);
                    let _ = mark(PCL_SIMULATION_END, token);
                    let _ = mark(PCL_RENDER_SUBMIT_START, token);
                }
            }
            return Some(PresentToken {
                frame_id,
                next_frame_id,
                fg_enabled: false,
                viewport: 0,
            });
        }

        if p.needs_fg_reset {
            frame.consts.reset = SL_TRUE;
            p.needs_fg_reset = false;
        }
        // Publish common constants for `vp = 0` on this exact `present_token` so
        // `sl.dlss_g` always sees the matching normalized camera/MV constants.
        // SAFETY: valid constants, frame token, and viewport.
        let _ = unsafe { (rt.api.sl_set_constants)(&frame.consts, token, &vp) };

        if let Some(mark) = fns.pcl_set_marker {
            // SAFETY: live frame token.
            unsafe {
                let _ = mark(PCL_SIMULATION_START, token);
                let _ = mark(PCL_SIMULATION_END, token);
                let _ = mark(PCL_RENDER_SUBMIT_START, token);
            }
        }
        if fg_can_run && let Some(set_dlssg) = fns.dlssg_set_options {
            copy.keep(&frame.depth);
            copy.keep(&frame.motion);

            let snap_state = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 as u32;
            let mut r_depth = SlResource::tex2d(frame.depth.as_raw(), snap_state);
            let mut r_mv = SlResource::tex2d(frame.motion.as_raw(), snap_state);
            let depth_ext = Extent {
                top: 0,
                left: 0,
                width: frame.render_size[0],
                height: frame.render_size[1],
            };
            let mv_ext = Extent {
                top: 0,
                left: 0,
                width: frame.mvec_size[0],
                height: frame.mvec_size[1],
            };
            let screen_ext = Extent {
                top: 0,
                left: 0,
                width: screen.0,
                height: screen.1,
            };

            // `frame.depth` and `frame.motion` are already private 3-slot ring
            // snapshots that remain immutable through `Present`, so tag them
            // `LIFECYCLE_VALID_UNTIL_PRESENT` (avoids redundant VRAM clones inside
            // `sl.common`). Omit `BUFFER_BACKBUFFER` when running full-screen per
            // DLSS-G Programming Guide Section 5.0 (only tag it for a subrect).
            let mut tags = Vec::with_capacity(4);
            tags.push(ResourceTag::new(
                &mut r_depth,
                BUFFER_DEPTH,
                LIFECYCLE_VALID_UNTIL_PRESENT,
                depth_ext,
            ));
            tags.push(ResourceTag::new(
                &mut r_mv,
                BUFFER_MOTION_VECTORS,
                LIFECYCLE_VALID_UNTIL_PRESENT,
                mv_ext,
            ));

            // Series S presents two separate planes: world (`base`) + premultiplied UI (`overlay`),
            // matching NVIDIA DLSS-G's `HUDLessColor` + `UIColorAndAlpha` contract 1:1.
            let mut hudless_res: Option<(ID3D12Resource, u32)> = None;
            let mut ui_res: Option<(ID3D12Resource, u32)> = None;
            let mut plane_diag = (0i32, 0i32, [0u32; 2]);
            if rt.cfg.hudless_tags
                && let Some((over, over_state)) = overlay
            {
                // SAFETY: live D3D12 textures.
                let (base_desc, over_desc) = unsafe { (base.GetDesc(), over.GetDesc()) };
                plane_diag = (
                    base_desc.Format.0,
                    over_desc.Format.0,
                    [over_desc.Width as u32, over_desc.Height],
                );
                hudless_res = prepare_plane_for_tag(
                    copy,
                    base,
                    base_state,
                    &base_desc,
                    screen,
                    is_valid_hudless_format,
                    &mut p.hudless_scratch,
                );
                ui_res = prepare_plane_for_tag(
                    copy,
                    over,
                    over_state,
                    &over_desc,
                    screen,
                    is_valid_ui_alpha_format,
                    &mut p.ui_scratch,
                );
            }
            let mut r_hudless = hudless_res
                .as_ref()
                .map(|(tex, st)| SlResource::tex2d(tex.as_raw(), *st));
            let mut r_ui = ui_res
                .as_ref()
                .map(|(tex, st)| SlResource::tex2d(tex.as_raw(), *st));

            if let Some(h) = r_hudless.as_mut() {
                tags.push(ResourceTag::new(
                    h,
                    BUFFER_HUDLESS_COLOR,
                    LIFECYCLE_ONLY_VALID_NOW,
                    screen_ext,
                ));
            } else {
                tags.push(ResourceTag::new(
                    null_mut(),
                    BUFFER_HUDLESS_COLOR,
                    LIFECYCLE_VALID_UNTIL_PRESENT,
                    Extent::default(),
                ));
            }
            if let Some(u) = r_ui.as_mut() {
                tags.push(ResourceTag::new(
                    u,
                    BUFFER_UI_COLOR_AND_ALPHA,
                    LIFECYCLE_ONLY_VALID_NOW,
                    screen_ext,
                ));
            } else {
                tags.push(ResourceTag::new(
                    null_mut(),
                    BUFFER_UI_COLOR_AND_ALPHA,
                    LIFECYCLE_VALID_UNTIL_PRESENT,
                    Extent::default(),
                ));
            }

            // SAFETY: all `SlResource` pointers and backing textures live through `slSetTag`.
            let _ = unsafe {
                (rt.api.sl_set_tag)(&vp, tags.as_ptr(), tags.len() as u32, copy.list.as_raw())
            };

            // Detect dynamic render resolution changes automatically, keeping
            // `dynamicResWidth/Height` fixed at the nominal (max) resolution
            // once latched (per DLSS-G Section 11).
            let prev_render = p.last_render;
            let mut dyn_res = p.dynamic_res;
            let mut dyn_target = p.dynamic_res_target;
            if resolve_dynamic_res(
                &mut p.last_render,
                frame.render_size,
                &mut dyn_res,
                &mut dyn_target,
            ) {
                p.dynamic_res = dyn_res;
                p.dynamic_res_target = dyn_target;
                tracing::info!(
                    prev = ?prev_render,
                    cur = ?frame.render_size,
                    target = ?p.dynamic_res_target,
                    "NVIDIA DLSS-G: dynamic resolution scaling enabled"
                );
            }

            let max_gen = rt.dlssg_max_gen.load(Ordering::Acquire).max(1);
            let num_gen = dynamic_gen((rt.cfg.fg_multiplier - 1).clamp(1, max_gen));
            // Omit `DLSSG_FLAG_FULLSCREEN_MENU_DETECTION`: Series S's 4K UI overlay
            // does not match the 1080p backbuffer (`ui_alpha=false`), so menu
            // detection falsely suppresses FG as soon as gameplay HUD appears.
            // True non-3D/menu frames already turn DLSS-G off via `latched == None`.
            let mut flags = DLSSG_FLAG_RETAIN_RESOURCES;
            if p.dynamic_res {
                flags |= DLSSG_FLAG_DYNAMIC_RES;
            }
            let mut opts = DlssgOptions::new(DLSSG_MODE_ON, num_gen, flags);
            if fg_dynamic_native() {
                // The driver picks the multiplier, up to `num_frames_to_generate`.
                opts.mode = DLSSG_MODE_DYNAMIC;
                opts.base.struct_version = 5;
                opts.num_frames_to_generate = (rt.cfg.fg_multiplier - 1).clamp(1, max_gen);
                opts.dynamic_target_frame_rate = fg_target_fps().unwrap_or(0.0);
            }
            if p.dynamic_res {
                opts.dynamic_res_width = p.dynamic_res_target[0];
                opts.dynamic_res_height = p.dynamic_res_target[1];
            }
            // SAFETY: serialized by `Host::presenter` lock before `Present`.
            let res = unsafe { set_dlssg(&vp, &opts) };
            if res == SL_WARN_OUT_OF_VRAM && !rt.logged_vram_warn.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    res,
                    "Streamline: slDLSSGSetOptions(eOn) returned eWarnOutOfVRAM (39); keeping DLSS-G active state synced"
                );
            }
            if sl_ok_or_vram_warn(res) {
                let was_active = p.fg_active;
                let was_unfocused = p.unfocused_paused;
                p.fg_active = true;
                p.unfocused_paused = false;
                rt.fg_armed.store(true, Ordering::Release);
                if !p.logged_active {
                    p.logged_active = true;
                    tracing::info!(
                        multiplier = num_gen + 1,
                        hudless = r_hudless.is_some(),
                        ui_alpha = r_ui.is_some(),
                        base_fmt = plane_diag.0,
                        over_fmt = plane_diag.1,
                        over_size = ?plane_diag.2,
                        render = ?frame.render_size,
                        screen = ?screen,
                        has_focus,
                        fg_pid,
                        my_pid,
                        "NVIDIA DLSS 4 Multi-Frame Generation ACTIVE"
                    );
                } else if !was_active && was_unfocused {
                    tracing::info!(
                        multiplier = num_gen + 1,
                        render = ?frame.render_size,
                        dynamic_res = p.dynamic_res,
                        "NVIDIA DLSS-G resumed (window focus restored)"
                    );
                } else if !was_active && p.transition_logs < 16 {
                    p.transition_logs += 1;
                    tracing::info!(
                        multiplier = num_gen + 1,
                        render = ?frame.render_size,
                        dynamic_res = p.dynamic_res,
                        "NVIDIA DLSS-G resumed"
                    );
                }
                return Some(PresentToken {
                    frame_id,
                    next_frame_id,
                    fg_enabled: true,
                    viewport: 0,
                });
            }
            tracing::warn!(res, "Streamline: slDLSSGSetOptions(eOn) failed");
        }
        return Some(PresentToken {
            frame_id,
            next_frame_id,
            fg_enabled: false,
            viewport: 0,
        });
    }

    // No 3D upscale ran for this frame (loading / intro video / menu):
    // disable DLSS-G cleanly while retaining resources, and clear global tags.
    p.unfocused_paused = false;
    rt.fg_armed.store(false, Ordering::Release);
    if p.fg_active {
        clear_global_tags(rt, &vp);
        if let Some(set_dlssg) = fns.dlssg_set_options {
            let opts = DlssgOptions::new(DLSSG_MODE_OFF, 1, DLSSG_FLAG_RETAIN_RESOURCES);
            // SAFETY: serialized before `Present`.
            let _ = unsafe { set_dlssg(&vp, &opts) };
        }
        p.fg_active = false;
        p.needs_fg_reset = true;
        if p.transition_logs < 16 {
            p.transition_logs += 1;
            tracing::info!("NVIDIA DLSS-G paused (no 3D upscale submitted for this present)");
        }
    }

    if let Some(mark) = fns.pcl_set_marker {
        // SAFETY: live frame token.
        unsafe {
            let _ = mark(PCL_SIMULATION_START, token);
            let _ = mark(PCL_SIMULATION_END, token);
            let _ = mark(PCL_RENDER_SUBMIT_START, token);
        }
    }
    Some(PresentToken {
        frame_id,
        next_frame_id,
        fg_enabled: false,
        viewport: 0,
    })
}

/// Emits `RenderSubmitEnd` + `PresentStart` right before `SwapChain::Present`.
/// Re-acquires the Streamline frame token for `tok.frame_id` so `sl.interposer`'s
/// active frame handle always matches `tok.frame_id` when `Present()` runs.
pub(crate) fn before_present_call(tok: Option<&PresentToken>) {
    let (Some(rt), Some(tok)) = (RUNTIME.get(), tok) else {
        return;
    };
    let mut token: *mut c_void = null_mut();
    // SAFETY: valid token out ptr and current presenting frame ID.
    if unsafe { (rt.api.sl_get_new_frame_token)(&mut token, &tok.frame_id) } != SL_OK
        || token.is_null()
    {
        return;
    }
    if let Some(mark) = rt.fns.get().and_then(|f| f.pcl_set_marker) {
        // SAFETY: live frame token just re-fetched for `tok.frame_id`.
        unsafe {
            let _ = mark(PCL_RENDER_SUBMIT_END, token);
            let _ = mark(PCL_PRESENT_START, token);
        }
    }
}

/// Emits `PresentEnd`, checks `slDLSSGGetState` for runtime faults and actual
/// presented frame count, and runs `slReflexSleep` for the upcoming frame.
/// Returns total frames presented for this `Present()` call (`1` when FG off,
/// `2..=4` when active).
/// Whether `slReflexSleep` is called after each present
/// (`VICTORY_REFLEX_SLEEP=1`; off by default until measured: the presenting
/// thread is the one that limits the frame rate here).
fn reflex_sleep_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_REFLEX_SLEEP").is_some_and(|v| v == "1"))
}

pub(crate) fn after_present(tok: Option<PresentToken>, present_ok: bool) -> u32 {
    let (Some(rt), Some(tok)) = (RUNTIME.get(), tok) else {
        return 1;
    };
    let Some(fns) = rt.fns.get() else {
        return 1;
    };
    if let Some(mark) = fns.pcl_set_marker {
        let mut token: *mut c_void = null_mut();
        // SAFETY: re-acquire `tok.frame_id`'s live token before `PCL_PRESENT_END`.
        if unsafe { (rt.api.sl_get_new_frame_token)(&mut token, &tok.frame_id) } == SL_OK
            && !token.is_null()
        {
            let _ = unsafe { mark(PCL_PRESENT_END, token) };
        }
    }
    // Reflex: the sleep for the frame after this one, on the presenting
    // thread, with the id its present will use (`VICTORY_REFLEX_SLEEP=1`).
    if reflex_sleep_on()
        && rt.reflex_ready.load(Ordering::Acquire)
        && let Some(sleep) = fns.reflex_sleep
    {
        let mut token: *mut c_void = null_mut();
        // SAFETY: a token for the next present's id, as `prepare_present` asks for.
        if unsafe { (rt.api.sl_get_new_frame_token)(&mut token, &tok.next_frame_id) } == SL_OK && !token.is_null() {
            // SAFETY: a live frame token.
            let _ = unsafe { sleep(token) };
        }
    }

    let mut presented = 1u32;
    let mut last_status = 0u32;
    let mut status_fault = false;
    if tok.fg_enabled
        && let Some(get_state) = fns.dlssg_get_state
    {
        let vp = ViewportHandle::new(tok.viewport);
        let mut st = DlssgState::zeroed();
        // SAFETY: called on presenting thread without `eRequestVRAMEstimate`.
        let st_res = unsafe { get_state(&vp, &mut st, null()) };
        if sl_ok_or_vram_warn(st_res) {
            last_status = st.status;
            if st.status != 0 {
                status_fault = true;
            } else if st.num_frames_actually_presented > 0 {
                presented = st.num_frames_actually_presented;
            }
        }
    }

    if tok.fg_enabled {
        let (has_focus, fg_pid, my_pid) = window_has_focus();
        let mut p = PRESENT.lock().unwrap_or_else(|e| e.into_inner());
        if status_fault || !present_ok {
            if !has_focus {
                // Transient status/occlusion while focus left the window: pause
                // cleanly on next frame rather than permanently faulting FG.
                p.force_cycle_off = true;
                p.needs_fg_reset = true;
                p.status_err_streak = 0;
            } else {
                p.status_err_streak = p.status_err_streak.saturating_add(1);
                if p.status_err_streak >= 3 {
                    tracing::warn!(
                        status = format_args!("{:#x}", last_status),
                        present_ok,
                        api_error = format_args!("{:#x}", LAST_API_ERROR.swap(0, Ordering::Relaxed)),
                        "NVIDIA DLSS-G reported persistent runtime fault while focused; disabling FG"
                    );
                    rt.dlssg_faulted.store(true, Ordering::Release);
                    rt.fg_armed.store(false, Ordering::Release);
                    p.fg_active = false;
                    let vp = ViewportHandle::new(tok.viewport);
                    if let Some(set_dlssg) = fns.dlssg_set_options {
                        let off = DlssgOptions::new(DLSSG_MODE_OFF, 1, 0);
                        // SAFETY: serialized on presenting thread.
                        let _ = unsafe { set_dlssg(&vp, &off) };
                    }
                    clear_global_tags(rt, &vp);
                } else {
                    tracing::warn!(
                        streak = p.status_err_streak,
                        status = format_args!("{:#x}", last_status),
                        present_ok,
                        "NVIDIA DLSS-G transient runtime status; cycling eOff -> eOn"
                    );
                    p.force_cycle_off = true;
                    p.needs_fg_reset = true;
                }
            }
        } else {
            p.status_err_streak = 0;
            if presented >= 2 {
                if p.logged_one_x {
                    tracing::info!(
                        presented,
                        after_frames = p.one_x_streak,
                        "NVIDIA DLSS-G generating frames again"
                    );
                }
                p.one_x_streak = 0;
                p.logged_one_x = false;
            } else if !has_focus {
                p.one_x_streak = 0;
            } else {
                p.one_x_streak = p.one_x_streak.saturating_add(1);
                if p.one_x_streak == 15 {
                    if p.recovery_cooldown == 0 {
                        p.force_cycle_off = true;
                        p.recovery_cooldown = 90;
                        p.one_x_streak = 0;
                        tracing::warn!(
                            render = ?p.last_render,
                            dynamic_res = p.dynamic_res,
                            target = ?p.dynamic_res_target,
                            status = format_args!("{:#x}", last_status),
                            api_error = format_args!("{:#x}", LAST_API_ERROR.load(Ordering::Relaxed)),
                            has_focus,
                            fg_pid,
                            my_pid,
                            "NVIDIA DLSS-G enabled while focused (status=0) but presenting 1x for 15 frames; cycling eOff -> eOn to resume"
                        );
                    } else if !p.logged_one_x {
                        p.logged_one_x = true;
                        tracing::warn!(
                            render = ?p.last_render,
                            dynamic_res = p.dynamic_res,
                            target = ?p.dynamic_res_target,
                            status = format_args!("{:#x}", last_status),
                            api_error = format_args!("{:#x}", LAST_API_ERROR.load(Ordering::Relaxed)),
                            has_focus,
                            fg_pid,
                            my_pid,
                            "NVIDIA DLSS-G enabled while focused (status=0) but presenting 1x for 15 consecutive frames"
                        );
                    }
                }
            }
        }
    }

    rt.fg_presented_accum
        .fetch_add(u64::from(presented), Ordering::Relaxed);
    rt.fg_real_accum.fetch_add(1, Ordering::Relaxed);
    rt.last_mult.store(presented, Ordering::Relaxed);

    if let Some(sleep) = fns.reflex_sleep {
        let mut next_tok: *mut c_void = null_mut();
        // SAFETY: valid token out ptr for the upcoming frame (`tok.next_frame_id`).
        if unsafe { (rt.api.sl_get_new_frame_token)(&mut next_tok, &tok.next_frame_id) } == SL_OK
            && !next_tok.is_null()
        {
            // SAFETY: Reflex sleep on the upcoming frame's token per Reflex Programming Guide.
            let _ = unsafe { sleep(next_tok) };
        }
    }
    presented
}

/// Returns `(total_presented, real_presents)` accumulated since the previous
/// call (for the 1 Hz FPS meter / HUD).
pub(crate) fn take_fg_stats() -> Option<(u64, u64)> {
    let rt = RUNTIME.get()?;
    if !rt.dlssg_ready.load(Ordering::Acquire) {
        return None;
    }
    let presented = rt.fg_presented_accum.swap(0, Ordering::Relaxed);
    let real = rt.fg_real_accum.swap(0, Ordering::Relaxed);
    (real > 0 && presented > real).then_some((presented, real))
}

/// Checks whether this process owns the current Windows foreground window
/// (matching Streamline `sl.common`'s `extra::keyboard::hasFocus()` check).
/// Returns `(has_focus, foreground_pid, current_pid)`.
pub(crate) fn window_has_focus() -> (bool, u32, u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    let my_pid = std::process::id();
    // SAFETY: plain Win32 query; null HWND leaves `fg_pid == 0`.
    let fg_pid = unsafe {
        let wnd = GetForegroundWindow();
        let mut pid = 0u32;
        if !wnd.is_null() {
            GetWindowThreadProcessId(wnd, &mut pid);
        }
        pid
    };
    (fg_pid == my_pid, fg_pid, my_pid)
}

/// True when DLSS Frame Generation is armed for gameplay (`eOn`) yet Windows
/// foreground focus belongs to another process (so `sl.dlss_g` pauses frame
/// generation until the user clicks the game window).
pub(crate) fn fg_armed_without_focus() -> bool {
    let Some(rt) = RUNTIME.get() else {
        return false;
    };
    if !rt.dlssg_ready.load(Ordering::Acquire)
        || rt.dlssg_faulted.load(Ordering::Acquire)
        || !rt.fg_armed.load(Ordering::Acquire)
    {
        return false;
    }
    !window_has_focus().0
}

/// Most recently observed DLSS Frame Generation multiplier (`1` when off,
/// `2..=4` when active), shown on the FPS HUD.
pub(crate) fn last_fg_multiplier() -> u32 {
    RUNTIME
        .get()
        .filter(|r| r.dlssg_ready.load(Ordering::Acquire) && !r.dlssg_faulted.load(Ordering::Acquire))
        .map_or(1, |r| r.last_mult.load(Ordering::Relaxed).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dlss_mode_parsing_and_ratios() {
        assert_eq!(DlssMode::from_name("off"), Some(DlssMode::Off));
        assert_eq!(DlssMode::from_name("DLAA"), Some(DlssMode::Dlaa));
        assert_eq!(DlssMode::from_name("quality"), Some(DlssMode::Quality));
        assert_eq!(DlssMode::from_name("Balanced"), Some(DlssMode::Balanced));
        assert_eq!(DlssMode::from_name("performance"), Some(DlssMode::Performance));
        assert_eq!(
            DlssMode::from_name("ultra-performance"),
            Some(DlssMode::UltraPerformance)
        );
        assert_eq!(DlssMode::for_sizes([1280, 720], [1920, 1080]), DlssMode::Quality);
        assert_eq!(DlssMode::for_sizes([960, 540], [1920, 1080]), DlssMode::Performance);
        assert_eq!(DlssMode::for_sizes([1920, 1080], [1920, 1080]), DlssMode::Dlaa);
    }

    #[test]
    fn inverted_depth_clip_planes_normalize_cleanly() {
        // GTA VI inverted-depth FidelityFX convention: (far, near).
        assert_eq!(normalize_clip_planes(10_000.0, 0.15), (0.15, 10_000.0));
        assert_eq!(normalize_clip_planes(3_000.0, 0.15), (0.15, 3_000.0));
        // Standard near < far stays unchanged.
        assert_eq!(normalize_clip_planes(0.15, 10_000.0), (0.15, 10_000.0));
        // Infinite reverse-Z conventions.
        assert_eq!(normalize_clip_planes(0.0, 0.15), (0.15, 10_000.0));
        assert_eq!(normalize_clip_planes(f32::INFINITY, 0.15), (0.15, 10_000.0));
        assert_eq!(normalize_clip_planes(0.15, 0.0), (0.15, 10_000.0));
    }

    #[test]
    fn perspective_matrix_and_inverse_multiply_to_identity() {
        for inverted in [false, true] {
            let (near, far) = normalize_clip_planes(10_000.0, 0.15);
            let (p, inv) = perspective_matrices(near, far, 0.471, 16.0 / 9.0, inverted);
            let a = [
                [p.row[0].x, p.row[0].y, p.row[0].z, p.row[0].w],
                [p.row[1].x, p.row[1].y, p.row[1].z, p.row[1].w],
                [p.row[2].x, p.row[2].y, p.row[2].z, p.row[2].w],
                [p.row[3].x, p.row[3].y, p.row[3].z, p.row[3].w],
            ];
            let b = [
                [inv.row[0].x, inv.row[0].y, inv.row[0].z, inv.row[0].w],
                [inv.row[1].x, inv.row[1].y, inv.row[1].z, inv.row[1].w],
                [inv.row[2].x, inv.row[2].y, inv.row[2].z, inv.row[2].w],
                [inv.row[3].x, inv.row[3].y, inv.row[3].z, inv.row[3].w],
            ];
            for i in 0..4 {
                for j in 0..4 {
                    let sum: f32 = (0..4).map(|k| a[i][k] * b[k][j]).sum();
                    let expected = if i == j { 1.0 } else { 0.0 };
                    assert!(
                        (sum - expected).abs() < 1e-3,
                        "inverted={inverted} cell ({i},{j}) = {sum} != {expected}"
                    );
                }
            }
        }
    }

    #[test]
    fn fg_multiplier_and_preset_parsing() {
        assert_eq!(parse_fg_multiplier(None), 0);
        assert_eq!(parse_fg_multiplier(Some("0")), 0);
        assert_eq!(parse_fg_multiplier(Some("on")), 2);
        assert_eq!(parse_fg_multiplier(Some("3x")), 3);
        assert_eq!(parse_fg_multiplier(Some("4")), 4);
        assert_eq!(parse_preset(None), 10);
        assert_eq!(parse_preset(Some("j")), 10);
        assert_eq!(parse_preset(Some("default")), 0);
    }

    #[test]
    fn dynamic_res_latches_nominal_max_on_first_dip() {
        let mut last = [0, 0];
        let mut dyn_res = false;
        let mut target = [0, 0];
        assert!(!resolve_dynamic_res(&mut last, [1280, 720], &mut dyn_res, &mut target));
        assert!(!dyn_res);
        assert!(!resolve_dynamic_res(&mut last, [1280, 720], &mut dyn_res, &mut target));
        assert!(!dyn_res);
        // First DRS dip: must latch the nominal [1280, 720], not the dipped [1024, 576].
        assert!(resolve_dynamic_res(&mut last, [1024, 576], &mut dyn_res, &mut target));
        assert!(dyn_res);
        assert_eq!(target, [1280, 720]);
        // Recovery to [1280, 720]: target stays fixed per DLSS-G Section 11.
        assert!(!resolve_dynamic_res(&mut last, [1280, 720], &mut dyn_res, &mut target));
        assert_eq!(target, [1280, 720]);
    }

    #[test]
    fn eval_frame_ids_are_strictly_unique_and_disjoint_from_present_ids() {
        let counter = AtomicU32::new(0);
        let a = next_eval_frame_id(&counter);
        let b = next_eval_frame_id(&counter);
        assert_eq!(a, EVAL_FRAME_ID_BASE);
        assert_eq!(b, EVAL_FRAME_ID_BASE + 1);
        assert!(a > EVAL_FRAME_ID_MASK && b > EVAL_FRAME_ID_MASK);
        // Wrapping at the top of the high range stays strictly inside the disjoint space.
        let wrap = AtomicU32::new(EVAL_FRAME_ID_MASK);
        assert_eq!(next_eval_frame_id(&wrap), EVAL_FRAME_ID_BASE | EVAL_FRAME_ID_MASK);
        assert_eq!(next_eval_frame_id(&wrap), EVAL_FRAME_ID_BASE);
    }

    #[test]
    fn live_streamline_device_and_optimal_settings_smoke() {
        if std::env::var_os("VICTORY_STREAMLINE_TEST").is_none() {
            return;
        }
        assert!(init_from_env(None), "Streamline failed to initialize");
        let host = crate::host::host().expect("host D3D12 device required");
        // Verify R32G8X24_TYPELESS depth snapshot + R16G16_FLOAT MV snapshot allocation works live.
        let depth_snap = create_scratch_tex(
            &host.device,
            1280,
            720,
            DXGI_FORMAT_R32G8X24_TYPELESS,
            D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        );
        assert!(depth_snap.is_some(), "R32G8X24_TYPELESS depth snapshot creation failed");
        let mv_snap = create_scratch_tex(
            &host.device,
            1280,
            720,
            DXGI_FORMAT_R16G16_FLOAT,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        );
        assert!(mv_snap.is_some(), "R16G16_FLOAT MV snapshot creation failed");
        let rt = RUNTIME.get().expect("runtime initialized");
        assert!(rt.dlss_ready.load(Ordering::Acquire), "DLSS should be ready on RTX GPU");
        assert!(rt.reflex_ready.load(Ordering::Acquire), "Reflex + PCL should be ready");
        let q = optimal_render_size([1920, 1080], DlssMode::Quality);
        let b = optimal_render_size([1920, 1080], DlssMode::Balanced);
        let p = optimal_render_size([1920, 1080], DlssMode::Performance);
        let d = optimal_render_size([1920, 1080], DlssMode::Dlaa);
        eprintln!(
            "LIVE STREAMLINE RTX OK: dlss={} reflex={} dlssg={} max_fg={}x | 1080p optimal: DLAA={d:?} Quality={q:?} Balanced={b:?} Perf={p:?}",
            rt.dlss_ready.load(Ordering::Acquire),
            rt.reflex_ready.load(Ordering::Acquire),
            rt.dlssg_ready.load(Ordering::Acquire),
            rt.dlssg_max_gen.load(Ordering::Acquire) + 1,
        );
        assert_eq!(d, [1920, 1080]);
        assert!(q[0] > 1000 && q[0] < 1920);
        assert!(p[0] == 960 && p[1] == 540);
    }
}
