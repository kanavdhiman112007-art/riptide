//! Bridge between HLE graphics-library modules (such as `fidelityfx` routing
//! `amd_fidelityfx_loader_xbox.dll` to NVIDIA Streamline DLSS 4) and the host
//! D3D12 translation layer.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::path::Path;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};

use crate::object::Object;

pub use crate::streamline::DlssMode;

/// The host D3D12 device, created on first use; `None` without a host GPU.
pub fn host_device() -> Option<ID3D12Device> {
    crate::host::host().map(|h| h.device.clone())
}

/// Resolves a title command list to the list that owns its `HostList`
/// (flushing `VICTORY_THIN=1` worker chunks when thin lists are active).
pub fn resolve_list(list: *const Object) -> Option<*const Object> {
    crate::list::resolve_host(list)
}

/// A title texture's host copy, moved to the host resource `state` in the
/// resolved list `list`, and the legal host state it ended up in.
pub fn host_texture(
    list: *const Object,
    resource: *const Object,
    state: u32,
) -> Option<(ID3D12Resource, u32)> {
    let list = crate::list::resolve_host(list)?;
    let host = crate::list::host_list(list)?;
    let texture = crate::resource::host_resource(resource)?.clone();
    crate::list::ensure_state(host, resource, state);
    host.keep(&texture);
    let legal = crate::host::legal_state(&texture, state);
    Some((texture, legal))
}

/// Brings a title texture up to date before an external host library reads it:
/// resolves aliases, uploads CPU-written title textures, and synchronizes depth
/// twins.
pub fn prepare_input(list: *const Object, resource: *const Object) -> Option<()> {
    let list = crate::list::resolve_host(list)?;
    let host = crate::list::host_list(list)?;
    let texture = crate::resource::host_resource(resource)?;
    let aliased = crate::resource::alias_of(resource)
        .is_some_and(|source| crate::texture::alias(host, resource, source));
    if !aliased && crate::texture::title_written(texture) {
        crate::texture::upload_from(host, resource, 0);
    }
    host.twin_use(resource, false, false);
    Some(())
}

/// Records that an external host library wrote `resource` on the host GPU.
pub fn output_written(resource: *const Object) {
    crate::texture::host_written(resource);
}

/// Settles submitted host GPU work before freeing external library resources.
pub fn finish_submitted() {
    crate::host::settle_for_fence();
}

/// Runs `f` with the host D3D12 command list behind `list`, marking cached host
/// pipeline/root/heap state dirty afterwards so subsequent draws re-bind cleanly.
pub fn record<R>(
    list: *const Object,
    f: impl FnOnce(&ID3D12GraphicsCommandList) -> R,
) -> Option<R> {
    let list = crate::list::resolve_host(list)?;
    let mut out = None;
    crate::list::with_state(list, |host, state| {
        out = Some(f(&host.list));
        state.host_state_lost();
    });
    out
}

// ============================================================================
// NVIDIA Streamline DLSS 4 facade (used by `victory-hle::modules::fidelityfx`)
// ============================================================================

/// Initializes NVIDIA Streamline from `VICTORY_STREAMLINE_DIR` (or `<exe_dir>\streamline`).
/// Must be called before the host D3D12 device is created.
pub fn dlss_init(exe_dir: Option<&Path>) -> bool {
    crate::streamline::init_from_env(exe_dir)
}

/// Whether NVIDIA Streamline DLSS is initialized and serving upscaling.
pub fn dlss_enabled() -> bool {
    crate::streamline::enabled()
}

/// User-forced DLSS mode (`VICTORY_DLSS`), or `None` when automatic.
pub fn dlss_forced_mode() -> Option<DlssMode> {
    crate::streamline::forced_mode()
}

/// Optimal DLSS render resolution for `output` and `mode`.
pub fn dlss_optimal_render_size(output: [u32; 2], mode: DlssMode) -> [u32; 2] {
    crate::streamline::optimal_render_size(output, mode)
}

/// Estimated VRAM bytes used by DLSS for `viewport`.
pub fn dlss_vram_estimate(viewport: u32) -> u64 {
    crate::streamline::vram_estimate(viewport)
}

/// Frees Streamline DLSS resources for `viewport` after settling GPU work.
pub fn dlss_free_resources(viewport: u32) {
    finish_submitted();
    crate::streamline::free_resources(viewport);
}

/// Console-object inputs for one DLSS 4 Super Resolution dispatch.
pub struct TitleDlssDispatch {
    pub viewport: u32,
    pub create_flags: u32,
    pub list: *const Object,
    pub color_in: (*const Object, u32),
    pub depth: (*const Object, u32),
    pub motion: (*const Object, u32),
    pub exposure: Option<(*const Object, u32)>,
    pub reactive: Option<(*const Object, u32)>,
    pub transparency: Option<(*const Object, u32)>,
    pub color_out: (*const Object, u32),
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

/// Prepares title textures, transitions them into the expected states on the
/// resolved host command list, evaluates NVIDIA DLSS 4 Super Resolution, and
/// marks the output texture host-written.
pub fn dlss_evaluate(req: TitleDlssDispatch) -> Result<(), String> {
    let resolved = resolve_list(req.list).ok_or("title command list has no open host list")?;

    let prep_tex = |res: *const Object, state: u32, is_input: bool| -> Result<(ID3D12Resource, u32), String> {
        if is_input {
            prepare_input(resolved, res).ok_or("could not prepare input texture")?;
        }
        host_texture(resolved, res, state).ok_or_else(|| "missing host texture".into())
    };

    let (color_in, color_in_state) = prep_tex(req.color_in.0, req.color_in.1, true)?;
    let (depth, depth_state) = prep_tex(req.depth.0, req.depth.1, true)?;
    let (motion, motion_state) = prep_tex(req.motion.0, req.motion.1, true)?;
    let exposure = match req.exposure {
        Some((r, s)) if !r.is_null() => Some(prep_tex(r, s, true)?),
        _ => None,
    };
    let reactive = match req.reactive {
        Some((r, s)) if !r.is_null() => Some(prep_tex(r, s, true)?),
        _ => None,
    };
    let transparency = match req.transparency {
        Some((r, s)) if !r.is_null() => Some(prep_tex(r, s, true)?),
        _ => None,
    };
    let (color_out, color_out_state) = prep_tex(req.color_out.0, req.color_out.1, false)?;

    let depth_copy = crate::resource::host_copy(req.depth.0);
    let motion_copy = crate::resource::host_copy(req.motion.0);

    let dispatch = crate::streamline::DlssDispatch {
        viewport: req.viewport,
        create_flags: req.create_flags,
        color_in,
        color_in_state,
        color_out,
        color_out_state,
        depth,
        depth_state,
        depth_copy,
        motion,
        motion_state,
        motion_copy,
        exposure,
        reactive,
        transparency,
        render_size: req.render_size,
        output_size: req.output_size,
        jitter: req.jitter,
        motion_scale: req.motion_scale,
        sharpen: req.sharpen,
        sharpness: req.sharpness,
        pre_exposure: req.pre_exposure,
        reset: req.reset,
        camera_near: req.camera_near,
        camera_far: req.camera_far,
        camera_fov: req.camera_fov,
    };

    let mut result = Err("host list closed before DLSS evaluate".into());
    crate::list::with_state(resolved, |host, state| {
        result = crate::streamline::evaluate_dlss(host, dispatch);
        state.host_state_lost();
    });
    if result.is_ok() {
        output_written(req.color_out.0);
    }
    result
}
