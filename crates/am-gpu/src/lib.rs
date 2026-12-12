//! Which graphics card the game would run on, what it can do, and which
//! translation layer to suggest for it.
//!
//! Vendor alone does not decide compatibility: both larp variants need mesh
//! shaders (RX 6000 / RTX 2000 or newer), so the probe creates a D3D12
//! device on the adapter and asks. The suggestion never locks the choice;
//! the user's explicit pick always wins (`am_shared::LayerChoice`).

use serde::Serialize;

#[cfg(windows)]
mod probe;
#[cfg(windows)]
pub use probe::enumerate;

/// Without Windows there is nothing to probe.
#[cfg(not(windows))]
pub fn enumerate() -> Result<Vec<AdapterInfo>, String> {
    Ok(Vec::new())
}

pub const VENDOR_AMD: u32 = 0x1002;
pub const VENDOR_NVIDIA: u32 = 0x10DE;
pub const VENDOR_INTEL: u32 = 0x8086;
pub const VENDOR_MICROSOFT: u32 = 0x1414;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Vendor {
    Amd,
    Nvidia,
    Intel,
    Other(u32),
}

impl Vendor {
    pub fn from_id(id: u32) -> Self {
        match id {
            VENDOR_AMD => Self::Amd,
            VENDOR_NVIDIA => Self::Nvidia,
            VENDOR_INTEL => Self::Intel,
            other => Self::Other(other),
        }
    }
}

/// What D3D12 reports for an adapter. `None`: no device could be created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Caps {
    pub mesh_shader_tier: u32,
    /// `D3D12_RAYTRACING_TIER`: 0 none, 10 = 1.0, 11 = 1.1.
    pub raytracing_tier: u32,
    /// e.g. 0x66 for 6.6.
    pub shader_model: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdapterInfo {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub dedicated_vram: u64,
    pub software: bool,
    /// The user-mode driver version DXGI reports, as `a.b.c.d`.
    pub driver_version: Option<String>,
    pub caps: Option<Caps>,
}

impl AdapterInfo {
    pub fn vendor(&self) -> Vendor {
        Vendor::from_id(self.vendor_id)
    }
    pub fn vram_gib(&self) -> f64 {
        self.dedicated_vram as f64 / (1u64 << 30) as f64
    }
}

/// The layer AmericanM suggests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum SuggestedLayer {
    Amd,
    Nvidia,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Console {
    SeriesX,
    SeriesS,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Recommendation {
    /// Index into the adapter list, in DXGI's high-performance order.
    pub adapter: usize,
    pub layer: Option<SuggestedLayer>,
    pub console: Console,
    /// `false`: a hard requirement is known to be missing.
    pub supported: bool,
    pub notes: Vec<String>,
}

const GIB: u64 = 1 << 30;

/// Commit memory (RAM plus pagefile) Windows can still hand out, in bytes.
#[cfg(windows)]
pub fn free_commit() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: a correctly sized struct with its length set.
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(m.ullAvailPageFile)
}

#[cfg(not(windows))]
pub fn free_commit() -> Option<u64> {
    None
}

/// Free commit below which a layer should build only the pipelines in use
/// (`LARP_LAZY_PIPELINES=1`): the game takes about 10 GB, and replaying
/// the whole pipeline list on top of it ran Windows out of commit memory
/// and hung the driver on a 16 GB PC with a 5 GB pagefile.
pub const LAZY_PIPELINES_BELOW: u64 = 14 * GIB;

pub fn lazy_pipelines_advised(free_commit: Option<u64>) -> bool {
    free_commit.is_some_and(|f| f < LAZY_PIPELINES_BELOW)
}

/// Picks the first hardware adapter (adapters come in DXGI's
/// high-performance order, the order Windows would use for the game) and
/// says what to run on it.
pub fn recommend(adapters: &[AdapterInfo]) -> Option<Recommendation> {
    let (index, a) = adapters
        .iter()
        .enumerate()
        .find(|(_, a)| !a.software && a.vendor_id != VENDOR_MICROSOFT)?;
    let mut notes = Vec::new();
    let mut supported = true;

    let layer = match a.vendor() {
        Vendor::Amd => Some(SuggestedLayer::Amd),
        Vendor::Nvidia => Some(SuggestedLayer::Nvidia),
        Vendor::Intel => {
            notes.push(
                "Intel graphics: larp has only test builds for Intel Arc, and AmericanM has not tested Intel cards.".into(),
            );
            Some(SuggestedLayer::Amd)
        }
        Vendor::Other(id) => {
            notes.push(format!(
                "Unknown GPU vendor {id:#06x}: pick a layer by hand."
            ));
            None
        }
    };

    match a.caps {
        Some(c) if c.mesh_shader_tier == 0 => {
            supported = false;
            notes.push(
                "No mesh shader support: both larp variants need it (RX 6000 / RTX 2000 or newer)."
                    .into(),
            );
        }
        Some(_) => {}
        None => notes.push("Could not create a D3D12 device to check capabilities.".into()),
    }

    let console = if a.dedicated_vram >= 12 * GIB {
        Console::SeriesX
    } else {
        Console::SeriesS
    };
    if a.dedicated_vram < 8 * GIB {
        notes.push(format!(
            "{:.1} GB of video memory is below the 8 GB the layers ask for; expect crashes.",
            a.vram_gib()
        ));
    }
    Some(Recommendation {
        adapter: index,
        layer,
        console,
        supported,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lazy_pipelines_when_commit_is_short() {
        assert!(lazy_pipelines_advised(Some(11 * GIB)));
        assert!(!lazy_pipelines_advised(Some(20 * GIB)));
        assert!(!lazy_pipelines_advised(None), "unknown: the layer decides");
    }

    fn card(vendor_id: u32, vram_gib: u64, mesh: u32) -> AdapterInfo {
        AdapterInfo {
            name: "card".into(),
            vendor_id,
            device_id: 0,
            dedicated_vram: vram_gib * GIB,
            software: false,
            driver_version: None,
            caps: Some(Caps {
                mesh_shader_tier: mesh,
                raytracing_tier: 11,
                shader_model: 0x66,
            }),
        }
    }

    #[test]
    fn vendor_picks_the_layer_and_vram_the_console() {
        let r = recommend(&[card(VENDOR_AMD, 16, 1)]).unwrap();
        assert_eq!(
            (r.layer, r.console, r.supported),
            (Some(SuggestedLayer::Amd), Console::SeriesX, true)
        );
        let r = recommend(&[card(VENDOR_NVIDIA, 8, 1)]).unwrap();
        assert_eq!(
            (r.layer, r.console),
            (Some(SuggestedLayer::Nvidia), Console::SeriesS)
        );
    }

    #[test]
    fn missing_mesh_shaders_is_unsupported_whatever_the_vendor() {
        let r = recommend(&[card(VENDOR_NVIDIA, 11, 0)]).unwrap();
        assert!(!r.supported);
        assert_eq!(r.layer, Some(SuggestedLayer::Nvidia));
    }

    #[test]
    fn software_adapters_are_skipped() {
        let mut basic = card(VENDOR_MICROSOFT, 0, 0);
        basic.software = true;
        let r = recommend(&[basic, card(VENDOR_AMD, 12, 1)]).unwrap();
        assert_eq!(r.adapter, 1);
        assert!(recommend(&[card(VENDOR_MICROSOFT, 0, 0)]).is_none());
    }

    #[test]
    fn unknown_vendor_gets_no_suggestion_and_small_cards_a_warning() {
        let r = recommend(&[card(0x5143, 6, 1)]).unwrap();
        assert_eq!(r.layer, None);
        assert_eq!(r.notes.len(), 2);
    }
}
