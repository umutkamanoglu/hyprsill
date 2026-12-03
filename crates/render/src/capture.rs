//! Optional preview capture. Native windows remain the interactive source.
//! Never disables the Windows capture indicator or captures without the CLI opt-in.
use crate::gpu::Gpu;
use anyhow::Result;
use hyprsill_core::WindowId;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D11::*,
            Dxgi::*,
        },
        System::WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop},
    },
    core::{Interface, factory},
};
struct Source {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    item: GraphicsCaptureItem,
    device: IDirect3DDevice,
    size: windows::Graphics::SizeInt32,
    copy: Option<(ID3D11Texture2D, ID2D1Bitmap1)>,
}
impl Drop for Source {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
pub struct Capture {
    sources: BTreeMap<WindowId, Source>,
    pending: Arc<AtomicBool>,
    generation: usize,
    target: usize,
}
impl Capture {
    pub fn new(target: windows_sys::Win32::Foundation::HWND) -> Self {
        Self {
            sources: BTreeMap::new(),
            pending: Arc::new(AtomicBool::new(false)),
            generation: 0,
            target: target as usize,
        }
    }
    pub fn close(&mut self) {
        if self.sources.is_empty() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.sources.clear();
        self.pending = Arc::new(AtomicBool::new(false));
    }
    pub fn open(&mut self, gpu: &Gpu, ids: &[WindowId]) -> Result<()> {
        self.close();
        self.generation = self.generation.wrapping_add(1);
        self.pending = Arc::new(AtomicBool::new(false));
        if !GraphicsCaptureSession::IsSupported()? {
            anyhow::bail!("Windows Graphics Capture bu sistemde desteklenmiyor");
        }
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let dxgi: IDXGIDevice = gpu.d3d.cast()?;
        let device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()? };
        let mut failed = 0;
        for &id in ids.iter().take(6) {
            let result = (|| -> Result<Source> {
                let item: GraphicsCaptureItem =
                    unsafe { interop.CreateForWindow(HWND(hyprsill_windows::handle(id)))? };
                let size = item.Size()?;
                anyhow::ensure!(
                    size.Width > 0
                        && size.Height > 0
                        && i64::from(size.Width) * i64::from(size.Height) <= 32_000_000,
                    "Önizleme boyutu desteklenmiyor"
                );
                let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                    &device,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    2,
                    size,
                )?;
                let pending = self.pending.clone();
                let target = self.target;
                let generation = self.generation;
                let token = pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
                    if !pending.swap(true, Ordering::AcqRel) {
                        unsafe {
                            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                                target as _,
                                hyprsill_windows::WM_CAPTURE,
                                generation,
                                0,
                            );
                        }
                    }
                    Ok(())
                }))?;
                let session = match pool.CreateCaptureSession(&item) {
                    Ok(session) => session,
                    Err(error) => {
                        let _ = pool.RemoveFrameArrived(token);
                        let _ = pool.Close();
                        return Err(error.into());
                    }
                };
                // Default OS border/indicator and cursor policy are deliberately retained.
                if let Err(error) = session.StartCapture() {
                    let _ = pool.RemoveFrameArrived(token);
                    let _ = pool.Close();
                    return Err(error.into());
                }
                Ok(Source {
                    pool,
                    session,
                    token,
                    item,
                    device: device.clone(),
                    size,
                    copy: None,
                })
            })();
            match result {
                Ok(source) => {
                    self.sources.insert(id, source);
                }
                Err(_) => failed += 1,
            }
        }
        anyhow::ensure!(
            !self.sources.is_empty(),
            "Pencereler yakalanamadı; yerel pencere seçimini kullanabilirsiniz ({failed})"
        );
        Ok(())
    }
    pub fn frames(&mut self, gpu: &Gpu, generation: usize) -> Vec<(WindowId, ID2D1Bitmap1)> {
        if generation != self.generation {
            return Vec::new();
        }
        self.pending.store(false, Ordering::Release);
        let mut images = Vec::new();
        let mut stale = Vec::new();
        for (&id, source) in &mut self.sources {
            let result = (|| -> Result<Option<ID2D1Bitmap1>> {
                unsafe {
                    if !hyprsill_windows::exists(id) {
                        return Err(anyhow::anyhow!("source closed"));
                    }
                    let frame = match source.pool.TryGetNextFrame() {
                        Ok(frame) => frame,
                        Err(_) => return Ok(None),
                    };
                    let result = (|| -> Result<ID2D1Bitmap1> {
                        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                        let texture: ID3D11Texture2D = access.GetInterface()?;
                        let mut description = D3D11_TEXTURE2D_DESC::default();
                        texture.GetDesc(&mut description);
                        description.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
                        description.MiscFlags = 0;
                        description.CPUAccessFlags = 0;
                        description.Usage = D3D11_USAGE_DEFAULT;
                        if source.copy.is_none() {
                            let mut copy = None;
                            gpu.d3d
                                .CreateTexture2D(&description, None, Some(&mut copy))?;
                            let copy =
                                copy.ok_or_else(|| anyhow::anyhow!("capture texture missing"))?;
                            let surface: IDXGISurface = copy.cast()?;
                            let bitmap = gpu.context.CreateBitmapFromDxgiSurface(
                                &surface,
                                Some(&D2D1_BITMAP_PROPERTIES1 {
                                    pixelFormat: D2D1_PIXEL_FORMAT {
                                        format: description.Format,
                                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                                    },
                                    dpiX: 96.0,
                                    dpiY: 96.0,
                                    ..Default::default()
                                }),
                            )?;
                            source.copy = Some((copy, bitmap));
                        }
                        let (copy, bitmap) = source.copy.as_ref().unwrap();
                        gpu.d3d.GetImmediateContext()?.CopyResource(copy, &texture);
                        Ok(bitmap.clone())
                    })();
                    let _ = frame.Close();
                    let bitmap = result?;
                    let current = source.item.Size()?;
                    if current.Width > 0
                        && current.Height > 0
                        && (current.Width != source.size.Width
                            || current.Height != source.size.Height)
                    {
                        anyhow::ensure!(
                            i64::from(current.Width) * i64::from(current.Height) <= 32_000_000,
                            "capture resize too large"
                        );
                        source.pool.Recreate(
                            &source.device,
                            DirectXPixelFormat::B8G8R8A8UIntNormalized,
                            2,
                            current,
                        )?;
                        source.size = current;
                        source.copy = None;
                    }
                    Ok(Some(bitmap))
                }
            })();
            match result {
                Ok(Some(bitmap)) => images.push((id, bitmap)),
                Ok(None) => {}
                Err(_) => stale.push(id),
            }
        }
        for id in stale {
            self.sources.remove(&id);
        }
        images
    }
}
