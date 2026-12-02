use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND, POINT},
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D::*,
            Direct3D11::*,
            DirectComposition::*,
            DirectWrite::*,
            Dxgi::{Common::*, *},
        },
        System::Com::*,
    },
    core::{Interface, PCWSTR},
};
use windows_numerics::Matrix3x2;

pub struct Gpu {
    pub composition: IDCompositionDevice,
    pub context: ID2D1DeviceContext,
    pub text: IDWriteFactory,
}

impl Gpu {
    pub fn new() -> Result<Self> {
        unsafe {
            let mut device = None;
            let create = |driver, device: &mut Option<ID3D11Device>| {
                D3D11CreateDevice(
                    None,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&[D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_0]),
                    D3D11_SDK_VERSION,
                    Some(device),
                    None,
                    None,
                )
            };
            if create(D3D_DRIVER_TYPE_HARDWARE, &mut device).is_err() {
                eprintln!("Hardware rendering unavailable; using Direct3D WARP");
                create(D3D_DRIVER_TYPE_WARP, &mut device)?;
            }
            let dxgi: IDXGIDevice = device.context("Direct3D device missing")?.cast()?;
            let composition: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let context = factory
                .CreateDevice(&dxgi)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetDpi(96.0, 96.0); // All surface drawing uses physical pixels.
            let text = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Self {
                composition,
                context,
                text,
            })
        }
    }

    pub fn text_format(&self, font: &str, size: f32) -> Result<IDWriteTextFormat> {
        let name: Vec<u16> = font.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let format = self.text.CreateTextFormat(
                PCWSTR(name.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                windows::core::w!("en-US"),
            )?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(format)
        }
    }

    pub fn surface(&self, hwnd: HWND, width: i32, height: i32) -> Result<Canvas> {
        self.surface_layer(hwnd, width, height, true)
    }

    pub fn surface_layer(
        &self,
        hwnd: HWND,
        width: i32,
        height: i32,
        above_children: bool,
    ) -> Result<Canvas> {
        unsafe {
            let target = self.composition.CreateTargetForHwnd(hwnd, above_children)?;
            let visual = self.composition.CreateVisual()?;
            let capacity_width = allocation_size(width);
            let capacity_height = allocation_size(height);
            let surface = self.composition.CreateSurface(
                capacity_width as u32,
                capacity_height as u32,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )?;
            visual.SetContent(&surface)?;
            target.SetRoot(&visual)?;
            Ok(Canvas {
                surface,
                _visual: visual,
                _target: target,
                width,
                height,
                capacity_width,
                capacity_height,
            })
        }
    }

    pub fn draw(
        &self,
        canvas: &Canvas,
        draw: impl FnOnce(&ID2D1DeviceContext) -> Result<()>,
    ) -> Result<()> {
        unsafe {
            let mut offset = POINT::default();
            let dxgi: IDXGISurface = canvas.surface.BeginDraw(None, &mut offset)?;
            let result = (|| -> Result<()> {
                let bitmap = self.context.CreateBitmapFromDxgiSurface(
                    &dxgi,
                    Some(&D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                        colorContext: std::mem::ManuallyDrop::new(None),
                    }),
                )?;
                self.context.SetTarget(&bitmap);
                self.context.BeginDraw();
                self.context.SetTransform(&Matrix3x2 {
                    M11: 1.0,
                    M12: 0.0,
                    M21: 0.0,
                    M22: 1.0,
                    M31: offset.x as f32,
                    M32: offset.y as f32,
                });
                self.context.PushAxisAlignedClip(
                    &D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: canvas.width as f32,
                        bottom: canvas.height as f32,
                    },
                    D2D1_ANTIALIAS_MODE_ALIASED,
                );
                self.context.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
                let result = draw(&self.context);
                self.context.PopAxisAlignedClip();
                let end = self.context.EndDraw(None, None);
                self.context.SetTarget(None);
                result?;
                end?;
                Ok(())
            })();
            let end = canvas.surface.EndDraw();
            result?;
            end?;
            Ok(())
        }
    }

    pub fn commit(&self) -> Result<()> {
        unsafe {
            self.composition.Commit()?;
        }
        Ok(())
    }
}

pub struct Canvas {
    pub surface: IDCompositionSurface,
    _visual: IDCompositionVisual,
    _target: IDCompositionTarget,
    pub width: i32,
    pub height: i32,
    capacity_width: i32,
    capacity_height: i32,
}

impl Canvas {
    pub fn resize(&mut self, gpu: &Gpu, width: i32, height: i32) -> Result<bool> {
        if self.width == width && self.height == height {
            return Ok(false);
        }
        if width > self.capacity_width || height > self.capacity_height {
            let capacity_width = allocation_size(width).max(self.capacity_width);
            let capacity_height = allocation_size(height).max(self.capacity_height);
            unsafe {
                let surface = gpu.composition.CreateSurface(
                    capacity_width as u32,
                    capacity_height as u32,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_ALPHA_MODE_PREMULTIPLIED,
                )?;
                self._visual.SetContent(&surface)?;
                self.surface = surface;
            }
            self.capacity_width = capacity_width;
            self.capacity_height = capacity_height;
        }
        self.width = width;
        self.height = height;
        Ok(true)
    }
}

// Retain small blocks of spare capacity while animating, rather than allocating
// a new GPU texture for every intermediate pixel size. Reclaimed with the window.
fn allocation_size(value: i32) -> i32 {
    ((value.max(1) + 63) / 64) * 64
}

pub struct ComApartment;
impl ComApartment {
    pub fn new() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub fn color(rgb: [f32; 3], alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgb[0],
        g: rgb[1],
        b: rgb[2],
        a: alpha,
    }
}
pub fn box_rect(x: f32, y: f32, width: f32, height: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    }
}

pub fn text(
    context: &ID2D1DeviceContext,
    format: &IDWriteTextFormat,
    value: &str,
    rect: D2D_RECT_F,
    rgb: [f32; 3],
) -> Result<()> {
    let value: Vec<u16> = value.encode_utf16().collect();
    unsafe {
        let brush = context.CreateSolidColorBrush(&color(rgb, 1.0), None)?;
        context.DrawText(
            &value,
            format,
            &rect,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
    Ok(())
}
