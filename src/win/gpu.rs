//! The one D3D11 device MercIt keeps while idle, shared by capture (DXGI
//! Desktop Duplication) and overlay rendering (Direct2D device context drawing
//! into a flip-model swap chain).
//!
//! Why persistent: creating a D3D device costs ~150 ms on the development
//! machine, three times the whole activation budget, whereas duplication
//! objects and swap chains are created per session in a few milliseconds.
//! After each session all per-session GPU memory is released and the device is
//! trimmed (`IDXGIDevice3::Trim`). Measurements are in ARCHITECTURE.md.

use super::gfx::Gfx;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

pub struct OutputInfo {
    pub output: IDXGIOutput1,
    /// Physical virtual-desktop coordinates.
    pub rect: RECT,
}

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub dxgi_factory: IDXGIFactory2,
    pub dc: ID2D1DeviceContext,
    _d2d_device: ID2D1Device,
    /// Outputs attached to this device's adapter.
    pub outputs: Vec<OutputInfo>,
    /// True when every monitor is driven by this adapter, so duplication can
    /// capture the whole desktop.
    pub covers_all_outputs: bool,
}

pub fn props1(options: D2D1_BITMAP_OPTIONS) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        colorContext: std::mem::ManuallyDrop::new(None),
    }
}

impl Gpu {
    /// Create the device on the adapter that drives the most monitors (on
    /// hybrid laptops this is the one the panels are wired to).
    pub fn new(gfx: &Gfx) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory2 = CreateDXGIFactory1()?;
            let mut best: Option<(IDXGIAdapter1, Vec<OutputInfo>)> = None;
            // Adapters are enumerated in order, primary first.
            let mut total_outputs = 0;
            let mut ai = 0;
            while let Ok(adapter) = factory.EnumAdapters1(ai) {
                ai += 1;
                let mut outs = Vec::new();
                let mut oi = 0;
                while let Ok(o) = adapter.EnumOutputs(oi) {
                    oi += 1;
                    let desc = o.GetDesc()?;
                    if desc.AttachedToDesktop.as_bool() {
                        if let Ok(o1) = o.cast::<IDXGIOutput1>() {
                            outs.push(OutputInfo {
                                output: o1,
                                rect: desc.DesktopCoordinates,
                            });
                        }
                    }
                }
                total_outputs += outs.len();
                if best.as_ref().is_none_or(|(_, b)| outs.len() > b.len()) {
                    best = Some((adapter, outs));
                }
            }
            let (adapter, mut outputs) = match best {
                Some((a, o)) => (Some(a), o),
                None => (None, Vec::new()),
            };
            let mut device = None;
            let mut context = None;
            let hw = match &adapter {
                Some(a) => D3D11CreateDevice(
                    a,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                ),
                None => Err(windows::core::Error::from_win32()),
            };
            if hw.is_err() {
                // No usable hardware device (some VMs / RDP): software
                // rendering via WARP, capture via GDI.
                outputs.clear();
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )?;
            }
            let device = device.expect("device");
            let context = context.expect("context");
            let dxgi_device: IDXGIDevice = device.cast()?;
            let d2d_device = gfx.d2d.CreateDevice(&dxgi_device)?;
            let dc = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetDpi(96.0, 96.0);
            Ok(Self {
                covers_all_outputs: !outputs.is_empty() && outputs.len() == total_outputs,
                device,
                context,
                dxgi_factory: factory,
                dc,
                _d2d_device: d2d_device,
                outputs,
            })
        }
    }

    /// Return per-session memory to the driver.
    pub fn trim(&self) {
        unsafe {
            self.dc.SetTarget(None::<&ID2D1Image>);
            self.context.ClearState();
            self.context.Flush();
            if let Ok(d3) = self.device.cast::<IDXGIDevice3>() {
                d3.Trim();
            }
        }
    }

    pub fn is_lost(&self) -> bool {
        unsafe { self.device.GetDeviceRemovedReason().is_err() }
    }

    pub fn swap_target(&self, hwnd: HWND, w: u32, h: u32) -> Result<SwapTarget> {
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: 0,
            };
            let swapchain =
                self.dxgi_factory
                    .CreateSwapChainForHwnd(&self.device, hwnd, &desc, None, None)?;
            let _ = self
                .dxgi_factory
                .MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            let surface: IDXGISurface = swapchain.GetBuffer(0)?;
            let target = self.dc.CreateBitmapFromDxgiSurface(
                &surface,
                Some(&props1(
                    D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                )),
            )?;
            Ok(SwapTarget { swapchain, target })
        }
    }
}

pub struct SwapTarget {
    pub swapchain: IDXGISwapChain1,
    pub target: ID2D1Bitmap1,
}

impl SwapTarget {
    pub fn present(&self) -> Result<()> {
        unsafe { self.swapchain.Present(1, DXGI_PRESENT(0)).ok() }
    }
}
