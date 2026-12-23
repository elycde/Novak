use crate::config;
use windows::core::{Interface, Result, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1StrokeStyle, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_DASH, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_OPTIONS,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES1,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection,
    IDWriteFontCollection1, IDWriteInMemoryFontFileLoader, IDWriteTextFormat,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};

const CORMORANT_BYTES: &[u8] = include_bytes!("../assets/fonts/CormorantGaramond.ttf");
const MANROPE_BYTES: &[u8] = include_bytes!("../assets/fonts/Manrope.ttf");
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows_numerics::Matrix3x2;

pub struct TextFormats {
    pub brand: IDWriteTextFormat,
    pub page_title: IDWriteTextFormat,
    pub page_subtitle: IDWriteTextFormat,
    pub nav_link: IDWriteTextFormat,
    pub card_title: IDWriteTextFormat,
    pub card_subtitle: IDWriteTextFormat,
    pub path_text: IDWriteTextFormat,
    pub button_text: IDWriteTextFormat,
    pub button_small: IDWriteTextFormat,
    pub splash_status: IDWriteTextFormat,
    pub splash_title: IDWriteTextFormat,
    pub small_muted: IDWriteTextFormat,
    pub badge_text: IDWriteTextFormat,
    pub right_stat: IDWriteTextFormat,
}

pub struct GraphicsEngine {
    pub d2d_factory: ID2D1Factory1,
    pub ctx: ID2D1DeviceContext,
    pub dwrite_factory: IDWriteFactory,
    pub formats: TextFormats,
    pub avatar_bitmap: Option<ID2D1Bitmap1>,
    pub round_stroke: Option<ID2D1StrokeStyle>,
    pub dashed_stroke: Option<ID2D1StrokeStyle>,
    pub dpi: f32,

    _font_loader: Option<IDWriteInMemoryFontFileLoader>,
    _font_collection: Option<IDWriteFontCollection1>,

    _d3d_device: ID3D11Device,
    _dxgi_device: IDXGIDevice,
    _dxgi_factory: IDXGIFactory2,
    swap_chain: IDXGISwapChain1,
    _d2d_device: ID2D1Device,
    target_bitmap: Option<ID2D1Bitmap1>,
    _dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_text_format(
    factory: &IDWriteFactory,
    font_collection: Option<&IDWriteFontCollection>,
    family: &str,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    size: f32,
    text_align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
    para_align: windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    let family_w = to_wide(family);
    let locale_w = to_wide("ru-RU");
    unsafe {
        let fmt = factory.CreateTextFormat(
            PCWSTR(family_w.as_ptr()),
            font_collection,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(locale_w.as_ptr()),
        )?;
        fmt.SetTextAlignment(text_align)?;
        fmt.SetParagraphAlignment(para_align)?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(fmt)
    }
}

fn load_embedded_fonts(
    factory: &IDWriteFactory,
) -> (Option<IDWriteInMemoryFontFileLoader>, Option<IDWriteFontCollection1>) {
    let Ok(factory5) = factory.cast::<IDWriteFactory5>() else {
        return (None, None);
    };
    unsafe {
        let Ok(loader) = factory5.CreateInMemoryFontFileLoader() else {
            return (None, None);
        };
        if factory5.RegisterFontFileLoader(&loader).is_err() {
            return (None, None);
        }
        let Ok(builder) = factory5.CreateFontSetBuilder() else {
            return (Some(loader), None);
        };
        for bytes in [CORMORANT_BYTES, MANROPE_BYTES] {
            if let Ok(file) = loader.CreateInMemoryFontFileReference(
                factory,
                bytes.as_ptr() as *const _,
                bytes.len() as u32,
                None,
            ) {
                let _ = builder.AddFontFile(&file);
            }
        }
        let Ok(font_set) = builder.CreateFontSet() else {
            return (Some(loader), None);
        };
        let collection = factory5.CreateFontCollectionFromFontSet(&font_set).ok();
        (Some(loader), collection)
    }
}

impl GraphicsEngine {
    pub fn initialize(hwnd: HWND, pixel_w: u32, pixel_h: u32, dpi: f32) -> Result<Self> {
        let pixel_w = pixel_w.max(1);
        let pixel_h = pixel_h.max(1);
        let dpi = if dpi > 0.0 { dpi } else { 96.0 };

        let levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];

        let mut d3d_device = None;
        unsafe {
            let hr = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            );
            if hr.is_err() {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut d3d_device),
                    None,
                    None,
                )?;
            }
        }
        let d3d_device = d3d_device.unwrap();
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        let adapter = unsafe { dxgi_device.GetAdapter()? };
        let dxgi_factory: IDXGIFactory2 = unsafe { adapter.GetParent()? };

        let options = D2D1_FACTORY_OPTIONS::default();
        let d2d_factory: ID2D1Factory1 = unsafe {
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&options))?
        };
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device)? };
        let ctx = unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)? };
        unsafe {
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            ctx.SetDpi(dpi, dpi);
        }

        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: pixel_w,
            Height: pixel_h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };

        let swap_chain =
            unsafe { dxgi_factory.CreateSwapChainForComposition(&d3d_device, &desc, None)? };

        let dcomp_device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(&dxgi_device)? };
        let dcomp_target = unsafe { dcomp_device.CreateTargetForHwnd(hwnd, true)? };
        let dcomp_visual = unsafe { dcomp_device.CreateVisual()? };
        unsafe {
            dcomp_visual.SetContent(&swap_chain)?;
            dcomp_target.SetRoot(&dcomp_visual)?;
            dcomp_device.Commit()?;
        }

        let (font_loader, font_collection) = load_embedded_fonts(&dwrite_factory);
        let col_base: Option<IDWriteFontCollection> = font_collection
            .as_ref()
            .and_then(|c| c.cast::<IDWriteFontCollection>().ok());

        let (display_font, text_font, display_col, text_col) = if col_base.is_some() {
            (
                "Cormorant Garamond",
                "Manrope",
                col_base.as_ref(),
                col_base.as_ref(),
            )
        } else {
            ("Segoe UI Variable Display", "Segoe UI Variable Text", None, None)
        };

        let formats = TextFormats {
            brand: create_text_format(
                &dwrite_factory,
                display_col,
                display_font,
                DWRITE_FONT_WEIGHT_BOLD,
                21.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            page_title: create_text_format(
                &dwrite_factory,
                display_col,
                display_font,
                DWRITE_FONT_WEIGHT_BOLD,
                31.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            )?,
            page_subtitle: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_NORMAL,
                13.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            )?,
            nav_link: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                13.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            card_title: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                13.5,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            )?,
            card_subtitle: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            )?,
            path_text: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            button_text: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                13.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            button_small: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                11.5,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            splash_status: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_NORMAL,
                12.5,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            splash_title: create_text_format(
                &dwrite_factory,
                display_col,
                display_font,
                DWRITE_FONT_WEIGHT_BOLD,
                22.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            small_muted: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_NORMAL,
                11.5,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            badge_text: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                11.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
            right_stat: create_text_format(
                &dwrite_factory,
                text_col,
                text_font,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                12.0,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            )?,
        };

        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 2.0,
            ..Default::default()
        };
        let round_stroke = unsafe {
            d2d_factory
                .CreateStrokeStyle(&stroke_props, None)
                .ok()
                .map(|s| s.into())
        };

        let dashed_props = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            dashStyle: D2D1_DASH_STYLE_DASH,
            miterLimit: 2.0,
            ..Default::default()
        };
        let dashes = [4.0f32, 4.0f32];
        let dashed_stroke = unsafe {
            d2d_factory
                .CreateStrokeStyle(&dashed_props, Some(&dashes))
                .ok()
                .map(|s| s.into())
        };

        let mut engine = Self {
            d2d_factory,
            ctx,
            dwrite_factory,
            formats,
            avatar_bitmap: None,
            round_stroke,
            dashed_stroke,
            dpi,
            _font_loader: font_loader,
            _font_collection: font_collection,
            _d3d_device: d3d_device,
            _dxgi_device: dxgi_device,
            _dxgi_factory: dxgi_factory,
            swap_chain,
            _d2d_device: d2d_device,
            target_bitmap: None,
            _dcomp_device: dcomp_device,
            _dcomp_target: dcomp_target,
            _dcomp_visual: dcomp_visual,
        };

        engine.create_target_bitmap()?;
        Ok(engine)
    }

    fn create_target_bitmap(&mut self) -> Result<()> {
        let surface: IDXGISurface = unsafe { self.swap_chain.GetBuffer(0)? };
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: self.dpi,
            dpiY: self.dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let bmp = unsafe { self.ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props))? };
        unsafe {
            self.ctx.SetTarget(&bmp);
            self.ctx.SetDpi(self.dpi, self.dpi);
        }
        self.target_bitmap = Some(bmp);
        Ok(())
    }

    pub fn set_avatar_from_bgra(&mut self, data: &crate::avatar_loader::AvatarImageData) {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
            width: data.width,
            height: data.height,
        };
        self.avatar_bitmap = unsafe {
            self.ctx
                .CreateBitmap(
                    size,
                    Some(data.bgra.as_ptr() as *const _),
                    data.width * 4,
                    &props,
                )
                .ok()
        };
    }

    pub fn resize(&mut self, pixel_w: u32, pixel_h: u32, dpi: f32) -> Result<()> {
        self.dpi = if dpi > 0.0 { dpi } else { 96.0 };
        unsafe {
            self.ctx.SetTarget(None);
        }
        self.target_bitmap = None;
        unsafe {
            self.swap_chain.ResizeBuffers(
                2,
                pixel_w.max(1),
                pixel_h.max(1),
                DXGI_FORMAT_B8G8R8A8_UNORM,
                windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.create_target_bitmap()
    }

    pub fn begin_frame(&self) -> bool {
        let Some(ref target) = self.target_bitmap else {
            return false;
        };
        unsafe {
            self.ctx.SetTarget(target);
            self.ctx.BeginDraw();
            self.ctx.SetTransform(&Matrix3x2::identity());
            self.ctx.Clear(Some(&config::rgba(0x000000, 0.0)));
        }
        true
    }

    pub fn end_frame(&self) -> bool {
        let hr = unsafe { self.ctx.EndDraw(None, None) };
        if hr.is_err() {
            return false;
        }
        let present = unsafe { self.swap_chain.Present(1, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0)) };
        !(present == DXGI_ERROR_DEVICE_REMOVED || present == DXGI_ERROR_DEVICE_RESET)
    }
}
