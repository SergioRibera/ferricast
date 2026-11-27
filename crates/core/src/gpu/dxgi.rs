//! The Windows GPUs: the hardware adapters DXGI enumerates.

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter1,
    IDXGIFactory1, IDXGIFactory6,
};
use windows::core::Interface as _;

use super::{Gpu, GpuKind, GpuVendor, Gpus, Luid};

/// The hardware adapters in DXGI's order (the primary display's first),
/// classified by [`Gpus::classify_adapters`]; empty when DXGI fails.
pub(super) fn scan() -> Gpus {
    // SAFETY: plain factory creation; no arguments to uphold.
    let factory = match unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
        Ok(factory) => factory,
        Err(error) => {
            tracing::debug!(%error, "CreateDXGIFactory1 failed: no GPUs listed");
            return Gpus::default();
        }
    };
    let mut gpus = Vec::new();
    for index in 0.. {
        // SAFETY: `factory` is live; an index past the last adapter
        // returns DXGI_ERROR_NOT_FOUND, which ends the loop.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        if let Some(gpu) = describe(&adapter) {
            gpus.push(gpu);
        }
    }
    let first_by = |high: bool| -> Option<Luid> {
        // Windows 10 1803 and later; before, no ranking.
        let factory = factory.cast::<IDXGIFactory6>().ok()?;
        let preference = if high {
            DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE
        } else {
            DXGI_GPU_PREFERENCE_MINIMUM_POWER
        };
        // SAFETY: `factory` is live; index 0 exists whenever an adapter
        // does (the software adapter is ranked too, and skipped below).
        (0..4)
            .map_while(|index| unsafe {
                factory
                    .EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, preference)
                    .ok()
            })
            .find_map(|adapter| describe(&adapter))
            .and_then(|gpu| gpu.luid)
    };
    Gpus::classify_adapters(gpus, first_by(false), first_by(true))
}

/// A hardware adapter as a [`Gpu`]; `None` for the software rasteriser
/// (Microsoft Basic Render Driver, WARP) or an adapter DXGI cannot
/// describe.
fn describe(adapter: &IDXGIAdapter1) -> Option<Gpu> {
    // SAFETY: `adapter` is live.
    let desc: DXGI_ADAPTER_DESC1 = unsafe { adapter.GetDesc1() }.ok()?;
    if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0.cast_unsigned() != 0 {
        return None;
    }
    let name_len = desc
        .Description
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(desc.Description.len());
    let name = String::from_utf16_lossy(&desc.Description[..name_len])
        .trim()
        .to_owned();
    let luid = Luid::from_parts(desc.AdapterLuid.LowPart, desc.AdapterLuid.HighPart);
    Some(Gpu {
        render_node: luid.to_string(),
        render_dev: None,
        luid: Some(luid),
        name: (!name.is_empty()).then_some(name),
        primary_dev: None,
        pci: None,
        vendor: GpuVendor(u16::try_from(desc.VendorId).unwrap_or(0)),
        device_id: u16::try_from(desc.DeviceId).unwrap_or(0),
        driver: None,
        boot_vga: false,
        kind: GpuKind::Unknown,
    })
}
