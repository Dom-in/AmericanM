//! DXGI enumeration and the D3D12 capability probe.

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D_SHADER_MODEL_6_6, D3D12_FEATURE_D3D12_OPTIONS5, D3D12_FEATURE_D3D12_OPTIONS7,
    D3D12_FEATURE_DATA_D3D12_OPTIONS5, D3D12_FEATURE_DATA_D3D12_OPTIONS7,
    D3D12_FEATURE_DATA_SHADER_MODEL, D3D12_FEATURE_SHADER_MODEL, D3D12CreateDevice, ID3D12Device,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
    IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIFactory6,
};
use windows::core::Interface;

use crate::{AdapterInfo, Caps};

/// Every adapter, in the order Windows ranks them for a high-performance
/// application.
pub fn enumerate() -> Result<Vec<AdapterInfo>, String> {
    // SAFETY: plain COM factory creation and queries; every out-pointer is
    // a local of the right type.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(|e| e.to_string())?;
        let mut adapters: Vec<IDXGIAdapter1> = Vec::new();
        if let Ok(f6) = factory.cast::<IDXGIFactory6>() {
            let mut i = 0;
            while let Ok(a) = f6.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                i,
                DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            ) {
                adapters.push(a);
                i += 1;
            }
        } else {
            let mut i = 0;
            while let Ok(a) = factory.EnumAdapters1(i) {
                adapters.push(a);
                i += 1;
            }
        }
        Ok(adapters.iter().filter_map(|a| describe(a).ok()).collect())
    }
}

unsafe fn describe(adapter: &IDXGIAdapter1) -> windows::core::Result<AdapterInfo> {
    // SAFETY: as in `enumerate`.
    let desc = unsafe { adapter.GetDesc1() }?;
    let len = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    let name = String::from_utf16_lossy(&desc.Description[..len]);
    let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
    // SAFETY: IDXGIDevice's IID; the call only reports the driver version.
    let driver_version = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }
        .ok()
        .map(|v| {
            let v = v as u64;
            format!(
                "{}.{}.{}.{}",
                v >> 48,
                (v >> 32) & 0xffff,
                (v >> 16) & 0xffff,
                v & 0xffff
            )
        });
    let caps = if software {
        None
    } else {
        unsafe { probe_caps(adapter) }
    };
    Ok(AdapterInfo {
        name,
        vendor_id: desc.VendorId,
        device_id: desc.DeviceId,
        dedicated_vram: desc.DedicatedVideoMemory as u64,
        software,
        driver_version,
        caps,
    })
}

unsafe fn probe_caps(adapter: &IDXGIAdapter1) -> Option<Caps> {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: valid adapter; `device` receives the new device.
    unsafe { D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_12_0, &mut device) }.ok()?;
    let device = device?;

    let mut o7 = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
    let mut o5 = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    let mut sm = D3D12_FEATURE_DATA_SHADER_MODEL {
        HighestShaderModel: D3D_SHADER_MODEL_6_6,
    };
    // SAFETY: each pointer and size describe the matching feature struct.
    unsafe {
        let mesh = device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS7,
                &mut o7 as *mut _ as _,
                size_of_val(&o7) as u32,
            )
            .map_or(0, |_| o7.MeshShaderTier.0 as u32);
        let rt = device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS5,
                &mut o5 as *mut _ as _,
                size_of_val(&o5) as u32,
            )
            .map_or(0, |_| o5.RaytracingTier.0 as u32);
        let shader_model = device
            .CheckFeatureSupport(
                D3D12_FEATURE_SHADER_MODEL,
                &mut sm as *mut _ as _,
                size_of_val(&sm) as u32,
            )
            .map_or(0, |_| sm.HighestShaderModel.0 as u32);
        Some(Caps {
            mesh_shader_tier: mesh,
            raytracing_tier: rt,
            shader_model,
        })
    }
}

#[cfg(test)]
mod tests {
    /// Runs on the build machine: enumeration must not fail, and there is
    /// at least the software rasterizer.
    #[test]
    fn enumerates_this_machine() {
        let list = super::enumerate().unwrap();
        assert!(!list.is_empty());
        for a in &list {
            eprintln!("{a:?}");
        }
    }
}
