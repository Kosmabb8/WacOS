//! ui.cpp (+ comum\gpu.h e docicone.h): desenho comum do Shell. Direct2D numa DIB de 32 bits com UpdateLayeredWindow
//! (Surface), Direct2D + DirectComposition na GPU (GpuSurface, um dispositivo para o processo todo), o relógio de
//! quadros (DwmFlush), o acrílico, fontes, o estilo dos ícones do macOS 26 (Escuro, Transparente, Tingido) e as
//! imagens do shell (ícones, miniaturas, PNGs do pacote, fotos com EXIF).
//!
//! Modo foto (--foto): não há janela nem GPU; `gpu()` devolve o contexto de um bitmap WIC e GpuBegin/Begin desenham
//! nele no lugar da janela (`foto_pos` diz onde ela estaria na tela).
#![allow(dead_code)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::Direct3D::*;
use comum::windows::Win32::Graphics::Direct3D11::*;
use comum::windows::Win32::Graphics::DirectComposition::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Dxgi::Common::*;
use comum::windows::Win32::Graphics::Dxgi::*;
use comum::windows::Win32::Graphics::Gdi::*;
use comum::windows::Win32::Graphics::Imaging::*;
use comum::windows::Win32::System::Com::*;
use comum::windows::Win32::System::LibraryLoader::*;
use comum::windows::Win32::System::Registry::*;
use comum::windows::Win32::System::SystemInformation::GetTickCount;
use comum::windows::Win32::System::Threading::*;
use comum::windows::Win32::UI::HiDpi::GetDpiForWindow;
use comum::windows::Win32::UI::Shell::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

use crate::{log, shell};

pub static FAMILY: Global<String> = Global::new(String::new());
pub static ICON_FAMILY: Global<String> = Global::new(String::new());
pub fn family() -> String {
    FAMILY.get().clone()
}
pub fn icon_family() -> String {
    ICON_FAMILY.get().clone()
}
pub fn d2d() -> &'static ID2D1Factory {
    app2d::d2d()
}
pub fn dw() -> &'static IDWriteFactory {
    app2d::dw()
}
fn has_family(name: &str) -> bool {
    app2d::has_font(name)
}
pub fn init() -> bool {
    if !app2d::init() {
        return false;
    }
    // issue #283: no tema Mac OS X (Leopard) todo o texto é em Lucida (a Lucida Sans Unicode do Windows), não a SF
    let primeira = if comum::semaforo::leopard() { "Lucida Sans Unicode" } else { "SF Pro Text" };
    *FAMILY.get() = [primeira, "SF Pro Text", "Inter", "Segoe UI Variable Text", "Segoe UI"].iter().find(|f| has_family(f)).unwrap_or(&"Segoe UI").to_string();
    *ICON_FAMILY.get() = if has_family("Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" }.into();
    log!("fonte: {}, ícones: {}", family(), icon_family());
    // fontes carregadas numa thread: o DirectWrite abre o arquivo de cada fonte no primeiro texto desenhado com ela
    let (fam, ic) = (family(), icon_family());
    std::thread::spawn(move || unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        let t0 = GetTickCount();
        let Ok(dwf) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) else { return };
        for f in [fam.as_str(), ic.as_str(), "SF Pro Display", "SF Pro Rounded", "Segoe UI"] {
            for wt in [DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_WEIGHT_BOLD] {
                let Some(tf) = cjk::format(&dwf, f, wt, DWRITE_FONT_STYLE_NORMAL, 13.0, "") else { continue };
                let txt = w("Ag 0123 \u{E7B8}\u{E8C8}\u{E73E}\u{E7C3}");
                if let Ok(tl) = dwf.CreateTextLayout(&txt, &tf, 400.0, 40.0) {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    let _ = tl.GetMetrics(&mut m);
                }
                if f == ic {
                    break; // ícones: um peso basta
                }
            }
        }
        log!("fontes: carregadas em {} ms (fora da interface)", GetTickCount() - t0);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
    });
    true
}
/// tema escuro do Windows, relido só quando a chave muda (aviso do Registro)
fn tema_do_windows_escuro() -> bool {
    struct T {
        k: isize,
        mudou: isize,
        pronto: bool,
        escuro: bool,
    }
    static ST: Mutex<Option<T>> = Mutex::new(None);
    unsafe {
        let mut g = ST.lock().unwrap();
        if let Some(t) = g.as_ref() {
            if t.pronto && (t.mudou == 0 || WaitForSingleObject(HANDLE(t.mudou as *mut c_void), 0) != WAIT_OBJECT_0) {
                return t.escuro;
            }
        }
        if g.is_none() {
            let mut k = HKEY::default();
            let ok = RegOpenKeyExW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), 0, KEY_QUERY_VALUE | KEY_NOTIFY, &mut k).is_ok();
            let mudou = if ok { CreateEventW(None, false, false, PCWSTR::null()).unwrap_or_default() } else { HANDLE::default() };
            *g = Some(T { k: if ok { k.0 as isize } else { 0 }, mudou: mudou.0 as isize, pronto: false, escuro: false });
        }
        let t = g.as_mut().unwrap();
        if t.k != 0 {
            let k = HKEY(t.k as *mut c_void);
            if t.mudou != 0 {
                let _ = RegNotifyChangeKeyValue(k, false, REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_THREAD_AGNOSTIC, HANDLE(t.mudou as *mut c_void), true);
            }
            let (mut v, mut cb) = (1u32, 4u32);
            let _ = RegGetValueW(k, PCWSTR::null(), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut c_void), Some(&mut cb));
            t.escuro = v == 0;
        }
        t.pronto = true;
        t.escuro
    }
}
/// ajuste "tema": auto (segue o Windows), claro ou escuro
pub fn dark() -> bool {
    match shell::setting("tema", "auto").as_str() {
        "claro" => false,
        "escuro" => true,
        _ => tema_do_windows_escuro(),
    }
}
pub fn scale(h: HWND) -> f32 {
    if h.0.is_null() {
        return foto_scale();
    }
    unsafe { GetDpiForWindow(h) as f32 / 96.0 }
}
// ---------------------------------------------------------------------------
// modo foto: um bitmap WIC no lugar da tela
pub struct Foto {
    pub dc: ID2D1DeviceContext,
    pub bmp: IWICBitmap,
    pub scale: f32,
}
static FOTO: Global<Option<Foto>> = Global::new(None);
pub fn foto() -> Option<&'static Foto> {
    FOTO.get().as_ref()
}
pub fn em_foto() -> bool {
    FOTO.get().is_some()
}
pub fn foto_scale() -> f32 {
    foto().map(|f| f.scale).unwrap_or(1.0)
}
/// cria a "tela" da foto: w × h pixels, desenho a scale × 96 dpi
pub fn foto_begin(wpx: u32, hpx: u32, scale: f32) -> Result<()> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bmp = wic.CreateBitmap(wpx, hpx, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        let rt = d2d().CreateWicBitmapRenderTarget(&bmp, &props)?;
        let dc: ID2D1DeviceContext = rt.cast()?;
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        dc.BeginDraw();
        dc.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
        *FOTO.get() = Some(Foto { dc, bmp, scale });
    }
    Ok(())
}
pub fn foto_end(caminho: &str) -> Result<()> {
    let f = FOTO.get().take().ok_or(Error::from(E_FAIL))?;
    unsafe {
        f.dc.EndDraw(None, None)?;
    }
    app2d::salvar_png(&f.bmp, caminho)
}
/// posiciona o desenho de uma janela na foto: origem (px de tela) e escala
unsafe fn foto_place(dc: &ID2D1DeviceContext, x: f32, y: f32, scale: f32) {
    dc.SetDpi(96.0, 96.0);
    dc.SetTransform(&mat::mul(&mat::scale(scale, scale, 0.0, 0.0), &mat::trans(x, y)));
}
// ---------------------------------------------------------------------------
// Surface: Direct2D em DIB (alfa preservado) + UpdateLayeredWindow
#[derive(Default)]
pub struct Surface {
    pub hwnd: HWND,
    pub mem: HDC,
    pub dib: HBITMAP,
    pub bits: *mut c_void,
    pub w: i32,
    pub h: i32,
    pub rt: Option<ID2D1DCRenderTarget>,
    pub scale: f32,
    /// modo foto: onde a janela estaria (px de tela)
    pub foto_pos: (f32, f32),
}
pub fn begin(s: &mut Surface, w: i32, h: i32, scale: f32) -> Option<ID2D1RenderTarget> {
    let (w, h) = (w.max(1), h.max(1));
    unsafe {
        if let Some(f) = foto() {
            s.w = w;
            s.h = h;
            s.scale = scale;
            foto_place(&f.dc, s.foto_pos.0, s.foto_pos.1, scale);
            return f.dc.cast().ok();
        }
        if s.w != w || s.h != h || s.mem.is_invalid() {
            s.rt = None;
            if !s.dib.is_invalid() {
                let _ = DeleteObject(s.dib);
            }
            if s.mem.is_invalid() {
                s.mem = CreateCompatibleDC(None);
            }
            let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
            s.dib = CreateDIBSection(s.mem, &bi, DIB_RGB_COLORS, &mut s.bits, None, 0).unwrap_or_default();
            SelectObject(s.mem, s.dib);
            s.w = w;
            s.h = h;
        }
        if s.rt.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            let rt = d2d().CreateDCRenderTarget(&props).ok()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            s.rt = Some(rt);
        }
        s.scale = scale;
        let rt = s.rt.clone()?;
        let rc = RECT { left: 0, top: 0, right: w, bottom: h };
        rt.BindDC(s.mem, &rc).ok()?;
        rt.SetDpi(96.0 * scale, 96.0 * scale);
        rt.BeginDraw();
        rt.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
        Some(rt.into())
    }
}
/// layered = UpdateLayeredWindow (alfa por pixel, partes vazias deixam o clique passar); senão BitBlt
pub fn end(s: &mut Surface, layered: bool, pos: POINT) {
    unsafe {
        if let Some(f) = foto() {
            f.dc.SetTransform(&mat::ident());
            return;
        }
        let Some(rt) = s.rt.clone() else { return };
        if rt.EndDraw(None, None).is_err() {
            s.rt = None;
            return;
        }
        if layered {
            let sz = SIZE { cx: s.w, cy: s.h };
            let src = POINT::default();
            let bf = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(s.hwnd, None, Some(&pos), Some(&sz), s.mem, Some(&src), COLORREF(0), Some(&bf), ULW_ALPHA);
        } else {
            let dc = GetDC(s.hwnd);
            let _ = BitBlt(dc, 0, 0, s.w, s.h, s.mem, 0, 0, SRCCOPY);
            ReleaseDC(s.hwnd, dc);
        }
    }
}
pub fn free(s: &mut Surface) {
    unsafe {
        s.rt = None;
        if !s.dib.is_invalid() {
            let _ = DeleteObject(s.dib);
        }
        if !s.mem.is_invalid() {
            let _ = DeleteDC(s.mem);
        }
    }
    let h = s.hwnd;
    *s = Surface { hwnd: h, ..Default::default() };
}
// ---------------------------------------------------------------------------
// GPU: um dispositivo para o processo todo; cada janela tem sua swap chain na composição
struct Gpu {
    d3d: ID3D11Device,
    dxgi: IDXGIDevice,
    dc: ID2D1DeviceContext,
    dcomp: IDCompositionDevice,
}
static GPU: Global<Option<Gpu>> = Global::new(None);
/// o adaptador que liga o monitor principal (o mesmo do DWM): num notebook híbrido o "padrão" pode ser a placa dedicada
/// e cada quadro atravessava as duas (issue #33)
unsafe fn adaptador_da_tela() -> Option<IDXGIAdapter> {
    #[repr(C)]
    struct AbrirPorNome {
        device_name: [u16; 32],
        h_adapter: u32,
        luid: LUID,
        vid_pn_source_id: u32,
    }
    #[repr(C)]
    struct Fechar {
        h_adapter: u32,
    }
    let gdi = GetModuleHandleW(w!("gdi32.dll")).ok()?;
    let abrir: unsafe extern "system" fn(*mut AbrirPorNome) -> i32 = std::mem::transmute(GetProcAddress(gdi, s!("D3DKMTOpenAdapterFromGdiDisplayName"))?);
    let fechar = GetProcAddress(gdi, s!("D3DKMTCloseAdapter"));
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if !GetMonitorInfoW(MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY), &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
        return None;
    }
    let mut a = AbrirPorNome { device_name: [0; 32], h_adapter: 0, luid: LUID::default(), vid_pn_source_id: 0 };
    a.device_name.copy_from_slice(&mi.szDevice);
    if abrir(&mut a) != 0 {
        return None;
    }
    if let Some(f) = fechar {
        let f: unsafe extern "system" fn(*mut Fechar) -> i32 = std::mem::transmute(f);
        let mut x = Fechar { h_adapter: a.h_adapter };
        f(&mut x);
    }
    let f4: IDXGIFactory4 = CreateDXGIFactory1().ok()?;
    f4.EnumAdapterByLuid(a.luid).ok()
}
unsafe fn nome_do_adaptador(dev: &ID3D11Device) -> String {
    let Ok(dx) = dev.cast::<IDXGIDevice>() else { return String::new() };
    let Ok(ad) = dx.GetAdapter() else { return String::new() };
    ad.GetDesc().map(|d| from_w(&d.Description)).unwrap_or_default()
}
fn gpu_init() -> Option<&'static Gpu> {
    if GPU.get().is_some() {
        return GPU.get().as_ref();
    }
    unsafe {
        // o dispositivo do processo, se os menus ou o vidro real já criaram (comum::gpu: um só, ~32 MB do driver cada)
        let mut d3d: Option<ID3D11Device> = comum::gpu::compartilhado();
        let mut na_tela = d3d.is_some();
        if d3d.is_some() {
        } else if let Some(ad) = adaptador_da_tela() {
            na_tela = D3D11CreateDevice(&ad, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None).is_ok();
        }
        if d3d.is_none() {
            let _ = D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None);
        }
        if d3d.is_none() {
            let _ = D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None);
        }
        let Some(d3d) = d3d else {
            log!("erro: D3D11");
            return None;
        };
        let d3d = comum::gpu::compartilhar(d3d);
        log!("GPU: interface em {}{}", nome_do_adaptador(&d3d), if na_tela { " (a placa da tela)" } else { " (padrão)" });
        let dxgi: IDXGIDevice = d3d.cast().ok()?;
        // a captura de janelas escreve quadros neste dispositivo de outras threads
        if let Ok(mt) = d3d.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }
        // a MESMA fábrica do ui::d2d(): as geometrias e os traços (ilha, Central, Dock...) saem dela, e o D2D recusa
        // no EndDraw (D2DERR_WRONG_FACTORY 88990012) o que veio de outra fábrica; só cria uma nova se não der o cast
        let f1: ID2D1Factory1 = match d2d().cast::<ID2D1Factory1>() {
            Ok(f) => f,
            Err(_) => D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?,
        };
        let dev = f1.CreateDevice(&dxgi).ok()?;
        let dc = dev.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE).ok()?;
        dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi).ok()?;
        *GPU.get() = Some(Gpu { d3d, dxgi, dc, dcomp });
    }
    GPU.get().as_ref()
}
/// contexto compartilhado (bitmaps criados nele valem para todas as superfícies); na foto, o do bitmap da foto
pub fn gpu() -> Option<ID2D1DeviceContext> {
    if let Some(f) = foto() {
        return Some(f.dc.clone());
    }
    gpu_init().map(|g| g.dc.clone())
}
pub fn comp() -> Option<IDCompositionDevice> {
    if em_foto() {
        return None;
    }
    gpu_init().map(|g| g.dcomp.clone())
}
pub fn d3d() -> Option<ID3D11Device> {
    if em_foto() {
        return None;
    }
    gpu_init().map(|g| g.d3d.clone())
}
#[derive(Default)]
pub struct GpuSurface {
    pub hwnd: HWND,
    pub swap: Option<IDXGISwapChain1>,
    pub target: Option<IDCompositionTarget>,
    pub visual: Option<IDCompositionVisual>,
    pub back: Option<ID2D1Bitmap1>,
    pub w: i32,
    pub h: i32,
    /// When true, caller binds `swap` to its own WinRT Compositor target instead of creating a second DComp target.
    pub no_target: bool,
    /// modo foto: onde a janela estaria (px de tela)
    pub foto_pos: (f32, f32),
}
unsafe fn bind_back(s: &mut GpuSurface, dc: &ID2D1DeviceContext) {
    let Some(sw) = &s.swap else { return };
    let Ok(surf) = sw.GetBuffer::<IDXGISurface>(0) else { return };
    let props = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW, colorContext: std::mem::ManuallyDrop::new(None) };
    s.back = dc.CreateBitmapFromDxgiSurface(&surf, Some(&props)).ok();
}
/// já limpo e com BeginDraw
pub fn gpu_begin(s: &mut GpuSurface, w: i32, h: i32, scale: f32) -> Option<ID2D1DeviceContext> {
    let (w, h) = (w.max(1), h.max(1));
    unsafe {
        if let Some(f) = foto() {
            s.w = w;
            s.h = h;
            foto_place(&f.dc, s.foto_pos.0, s.foto_pos.1, scale);
            return Some(f.dc.clone());
        }
        let g = gpu_init()?;
        if s.swap.is_none() {
            let fac: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
            let d = DXGI_SWAP_CHAIN_DESC1 {
                Width: w as u32,
                Height: h as u32,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let sw = match fac.CreateSwapChainForComposition(&g.d3d, &d, None) {
                Ok(sw) => sw,
                Err(e) => {
                    log!("erro: swap chain {:08X}", e.code().0 as u32);
                    return None;
                }
            };
            if !s.no_target {
                let target = g.dcomp.CreateTargetForHwnd(s.hwnd, true).ok()?;
                let visual = g.dcomp.CreateVisual().ok()?;
                let _ = visual.SetContent(&sw);
                let _ = target.SetRoot(&visual);
                let _ = g.dcomp.Commit();
                s.target = Some(target);
                s.visual = Some(visual);
            }
            s.swap = Some(sw);
            s.w = w;
            s.h = h;
            bind_back(s, &g.dc);
        } else if s.w != w || s.h != h {
            g.dc.SetTarget(None);
            s.back = None;
            if let Some(sw) = &s.swap {
                let _ = sw.ResizeBuffers(2, w as u32, h as u32, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0));
            }
            s.w = w;
            s.h = h;
            bind_back(s, &g.dc);
        }
        match &s.back {
            Some(b) => g.dc.SetTarget(b),
            None => g.dc.SetTarget(None),
        }
        g.dc.SetDpi(96.0 * scale, 96.0 * scale);
        g.dc.BeginDraw();
        g.dc.SetTransform(&mat::ident());
        g.dc.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
        Some(g.dc.clone())
    }
}
/// EndDraw + Present (sem esperar a tela: o ritmo vem do FrameClock)
pub fn gpu_end(s: &mut GpuSurface) {
    gpu_end_draw(s);
    gpu_present(s);
}
/// EndDraw without Present yet (allows presenting a paired backdrop mask + foreground swapchain back-to-back)
pub fn gpu_end_draw(_s: &mut GpuSurface) {
    unsafe {
        if let Some(f) = foto() {
            f.dc.SetTransform(&mat::ident());
            return;
        }
        let Some(g) = GPU.get().as_ref() else { return };
        if let Err(e) = g.dc.EndDraw(None, None) {
            log!("erro: EndDraw {:08X}", e.code().0 as u32);
        }
        g.dc.SetTarget(None);
    }
}
/// Present a swapchain whose EndDraw already completed
pub fn gpu_present(s: &GpuSurface) {
    unsafe {
        if foto().is_some() {
            return;
        }
        if let Some(sw) = &s.swap {
            let _ = sw.Present(0, DXGI_PRESENT(0));
        }
    }
}
pub fn gpu_free(s: &mut GpuSurface) {
    let h = s.hwnd;
    *s = GpuSurface { hwnd: h, ..Default::default() };
}
/// superfície do compositor desenhada uma vez com Direct2D (pixels, 96 dpi)
pub fn comp_surface(w: i32, h: i32, draw: &dyn Fn(&ID2D1DeviceContext)) -> Option<IDCompositionSurface> {
    let g = if em_foto() { None } else { gpu_init() }?;
    if w < 1 || h < 1 {
        return None;
    }
    unsafe {
        let cs = g.dcomp.CreateSurface(w as u32, h as u32, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ALPHA_MODE_PREMULTIPLIED).ok()?;
        let mut off = POINT::default();
        let ds: IDXGISurface = cs.BeginDraw(None, &mut off).ok()?;
        let props = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW, colorContext: std::mem::ManuallyDrop::new(None) };
        let mut ok = false;
        if let Ok(bm) = g.dc.CreateBitmapFromDxgiSurface(&ds, Some(&props)) {
            g.dc.SetTarget(&bm);
            g.dc.SetDpi(96.0, 96.0);
            g.dc.BeginDraw();
            g.dc.SetTransform(&mat::trans(off.x as f32, off.y as f32));
            g.dc.PushAxisAlignedClip(&rf(0.0, 0.0, w as f32, h as f32), D2D1_ANTIALIAS_MODE_ALIASED);
            g.dc.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
            draw(&g.dc);
            g.dc.PopAxisAlignedClip();
            g.dc.SetTransform(&mat::ident());
            ok = g.dc.EndDraw(None, None).is_ok();
            g.dc.SetTarget(None);
        }
        let _ = cs.EndDraw();
        ok.then_some(cs)
    }
}
/// curva suave pelos pontos (igualmente espaçados em dur): Hermite com inclinações de Catmull-Rom
pub fn comp_curve(v: &[f32], dur: f32) -> Option<IDCompositionAnimation> {
    let g = comp()?;
    if v.len() < 2 {
        return None;
    }
    unsafe {
        let an = g.CreateAnimation().ok()?;
        let k_ = v.len();
        let dt = dur / (k_ - 1) as f32;
        let slope = |k: usize| {
            if k == 0 {
                (v[1] - v[0]) / dt
            } else if k == k_ - 1 {
                (v[k_ - 1] - v[k_ - 2]) / dt
            } else {
                (v[k + 1] - v[k - 1]) / (2.0 * dt)
            }
        };
        for k in 0..k_ - 1 {
            let (p0, p1, m0, m1) = (v[k], v[k + 1], slope(k), slope(k + 1));
            let d = (p1 - p0) / dt;
            let _ = an.AddCubic(k as f64 * dt as f64, p0, m0, (3.0 * d - 2.0 * m0 - m1) / dt, (m0 + m1 - 2.0 * d) / (dt * dt));
        }
        let _ = an.End(dur as f64, v[k_ - 1]);
        Some(an)
    }
}
pub fn gpu_scale(s: &GpuSurface, scale: f32, cx: f32, cy: f32) {
    let (Some(v), Some(g)) = (&s.visual, comp()) else { return };
    unsafe {
        let _ = v.SetTransform2(&mat::scale(scale, scale, cx, cy));
        let _ = g.Commit();
    }
}
/// escala e opacidade (a mola dos painéis)
pub fn gpu_motion(s: &GpuSurface, scale: f32, cx: f32, cy: f32, opacity: f32) {
    let (Some(v), Some(g)) = (&s.visual, comp()) else { return };
    unsafe {
        let _ = v.SetTransform2(&mat::scale(scale, scale, cx, cy));
        if let Ok(e) = g.CreateEffectGroup() {
            let _ = e.SetOpacity2(opacity.clamp(0.0, 1.0));
            let _ = v.SetEffect(&e);
        }
        let _ = g.Commit();
    }
}
/// a mesma coisa animada pelo compositor: a curva amostrada a cada passo_ms, tocada pelo DWM no vsync
pub fn gpu_motion_anim(s: &GpuSurface, cx: f32, cy: f32, escala: &[f32], opac: &[f32], passo_ms: f32) {
    let (Some(v), Some(g)) = (&s.visual, comp()) else { return };
    if escala.len() < 2 || opac.len() < 2 {
        return;
    }
    let dt = passo_ms.max(1.0) / 1000.0;
    unsafe {
        let curva = |vv: &[f32]| -> Option<IDCompositionAnimation> {
            let an = g.CreateAnimation().ok()?;
            for i in 0..vv.len() - 1 {
                let _ = an.AddCubic(i as f64 * dt as f64, vv[i], (vv[i + 1] - vv[i]) / dt, 0.0, 0.0);
            }
            let _ = an.End((vv.len() - 1) as f64 * dt as f64, *vv.last().unwrap());
            Some(an)
        };
        if let Ok(st) = g.CreateScaleTransform() {
            let _ = st.SetCenterX2(cx);
            let _ = st.SetCenterY2(cy);
            if let Some(a) = curva(escala) {
                let _ = st.SetScaleX(&a);
                let _ = st.SetScaleY(&a);
            }
            let _ = v.SetTransform(&st);
        }
        if let Ok(e) = g.CreateEffectGroup() {
            if let Some(a) = curva(opac) {
                let _ = e.SetOpacity(&a);
            }
            let _ = v.SetEffect(&e);
        }
        let _ = g.Commit();
    }
}
/// desloca o conteúdo dentro da janela (px)
pub fn gpu_offset(s: &GpuSurface, x: f32, y: f32) {
    let (Some(v), Some(g)) = (&s.visual, comp()) else { return };
    unsafe {
        let _ = v.SetOffsetX2(x);
        let _ = v.SetOffsetY2(y);
        let _ = g.Commit();
    }
}
/// desliza o conteúdo de (fx, fy) até (tx, ty) em ms, com ease-out cúbico, pelo próprio compositor
pub fn gpu_slide(s: &GpuSurface, fx: f32, fy: f32, tx: f32, ty: f32, ms: f32) {
    let (Some(v), Some(g)) = (&s.visual, comp()) else { return };
    let t = ms.max(1.0) / 1000.0;
    unsafe {
        let curve = |a: f32, b: f32| -> Option<IDCompositionAnimation> {
            let an = g.CreateAnimation().ok()?;
            let d = b - a;
            let _ = an.AddCubic(0.0, a, 3.0 * d / t, -3.0 * d / (t * t), d / (t * t * t));
            let _ = an.End(t as f64, b);
            Some(an)
        };
        match curve(fx, tx) {
            Some(a) => drop(v.SetOffsetX(&a)),
            None => drop(v.SetOffsetX2(tx)),
        }
        match curve(fy, ty) {
            Some(a) => drop(v.SetOffsetY(&a)),
            None => drop(v.SetOffsetY2(ty)),
        }
        let _ = g.Commit();
    }
}
/// painéis de tela cheia: solta os buffers depois de 2 min escondidos (a próxima pintura cria de novo)
pub fn gpu_soltar_escondida(s: *mut GpuSurface) {
    struct Soltavel {
        s: *mut GpuSurface,
        escondida: u64,
    }
    static LISTA: Global<Vec<Soltavel>> = Global::new(Vec::new());
    if LISTA.get().iter().any(|x| x.s == s) {
        return;
    }
    LISTA.get().push(Soltavel { s, escondida: 0 });
    unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
        let agora = comum::windows::Win32::System::SystemInformation::GetTickCount64();
        for x in LISTA.get().iter_mut() {
            let s = &mut *x.s;
            if s.swap.is_none() || s.hwnd.0.is_null() || IsWindowVisible(s.hwnd).as_bool() {
                x.escondida = 0;
                continue;
            }
            if x.escondida == 0 {
                x.escondida = agora;
                continue;
            }
            if agora - x.escondida < 120_000 {
                continue;
            }
            log!("GPU: janela escondida há 2 min: buffers de {}x{} soltos", s.w, s.h);
            gpu_free(s);
            if let Some(g) = comp() {
                let _ = g.Commit();
            }
            x.escondida = 0;
        }
    }
    if LISTA.get().len() == 1 {
        unsafe {
            SetTimer(None, 0, 20000, Some(tick));
        }
    }
}
// ---------------------------------------------------------------------------
// relógio de quadros: uma thread espera a composição da tela (DwmFlush) e avisa a janela
struct Clock {
    hwnd: isize,
    msg: u32,
    on: AtomicBool,
    wake: isize,
    pending: AtomicBool,
    acks: AtomicBool,
    posted_at: AtomicU32,
}
static CLOCKS: Global<Vec<&'static Clock>> = Global::new(Vec::new());
/// no começo do tratamento do quadro: o próximo só vem depois deste (sem fila)
pub fn frame_ack(hwnd: HWND, msg: u32) {
    for c in CLOCKS.get().iter() {
        if c.hwnd == hwnd.0 as isize && c.msg == msg {
            c.acks.store(true, Ordering::Relaxed);
            c.pending.store(false, Ordering::Relaxed);
            return;
        }
    }
}
unsafe extern "system" fn quadro_saiu(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 && w.0 == PM_REMOVE.0 as usize && l.0 != 0 {
        let m = &*(l.0 as *const MSG);
        if m.message >= WM_USER {
            for c in CLOCKS.get().iter() {
                if c.hwnd == m.hwnd.0 as isize && c.msg == m.message {
                    c.pending.store(false, Ordering::Relaxed);
                    break;
                }
            }
        }
    }
    CallNextHookEx(None, code, w, l)
}
/// quadros no ritmo do monitor: enquanto `on`, manda `msg` para `hwnd` a cada atualização da tela
pub fn frame_clock(hwnd: HWND, msg: u32, on: bool) {
    if em_foto() || hwnd.0.is_null() {
        return;
    }
    for c in CLOCKS.get().iter() {
        if c.hwnd == hwnd.0 as isize && c.msg == msg {
            if on && !c.on.load(Ordering::Relaxed) {
                c.on.store(true, Ordering::Relaxed);
                unsafe {
                    let _ = SetEvent(HANDLE(c.wake as *mut c_void));
                }
            } else if !on {
                c.on.store(false, Ordering::Relaxed);
            }
            return;
        }
    }
    if !on {
        return;
    }
    unsafe {
        let wake = CreateEventW(None, false, false, PCWSTR::null()).unwrap_or_default();
        let c: &'static Clock = Box::leak(Box::new(Clock { hwnd: hwnd.0 as isize, msg, on: AtomicBool::new(true), wake: wake.0 as isize, pending: AtomicBool::new(false), acks: AtomicBool::new(false), posted_at: AtomicU32::new(0) }));
        thread_local!(static GANCHO: std::cell::Cell<isize> = const { std::cell::Cell::new(0) });
        let me = GetCurrentThreadId();
        if GetWindowThreadProcessId(hwnd, None) == me {
            if GANCHO.with(|g| g.get()) == 0 {
                if let Ok(h) = SetWindowsHookExW(WH_GETMESSAGE, Some(quadro_saiu), None, me) {
                    GANCHO.with(|g| g.set(h.0 as isize));
                }
            }
            c.acks.store(GANCHO.with(|g| g.get()) != 0, Ordering::Relaxed);
        }
        CLOCKS.get().push(c);
        std::thread::spawn(move || {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            let (mut since, mut frames, mut vsync, mut passo) = (GetTickCount(), 0u32, 0u32, 1u32);
            // modo leve: numa tela rápida, um quadro a cada `passo` da tela (~60 por segundo)
            let mede_passo = |passo: &mut u32| {
                *passo = 1;
                let mut ti = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
                if DwmGetCompositionTimingInfo(HWND::default(), &mut ti).is_ok() && ti.rateRefresh.uiDenominator != 0 {
                    let hz = ti.rateRefresh.uiNumerator as f64 / ti.rateRefresh.uiDenominator as f64;
                    if hz > 75.0 {
                        *passo = (hz / 60.0).round() as u32;
                    }
                }
            };
            if crate::leve::ativo() {
                mede_passo(&mut passo);
            }
            let h = HWND(c.hwnd as *mut c_void);
            loop {
                if !c.on.load(Ordering::Relaxed) {
                    WaitForSingleObject(HANDLE(c.wake as *mut c_void), INFINITE);
                    since = GetTickCount();
                    frames = 0;
                    vsync = 0;
                    if crate::leve::ativo() {
                        mede_passo(&mut passo);
                    } else {
                        passo = 1;
                    }
                    continue;
                }
                let _ = DwmFlush();
                if !c.on.load(Ordering::Relaxed) {
                    continue;
                }
                if passo > 1 {
                    vsync += 1;
                    if (vsync - 1) % passo != 0 {
                        continue; // modo leve: pula este quadro da tela
                    }
                }
                if !IsWindow(h).as_bool() {
                    c.on.store(false, Ordering::Relaxed);
                    continue;
                }
                // issue #490: na bateria, um relógio ligado há mais de 2 s (visualizador, mola que não assenta, painel
                // animado) vai a ~30 quadros por segundo; as animações curtas (abrir, Dock) continuam inteiras
                if crate::leve::economia() && GetTickCount().wrapping_sub(since) > 2000 && GetTickCount().wrapping_sub(c.posted_at.load(Ordering::Relaxed)) < 30 {
                    continue;
                }
                if c.acks.load(Ordering::Relaxed) && c.pending.load(Ordering::Relaxed) && GetTickCount().wrapping_sub(c.posted_at.load(Ordering::Relaxed)) < 250 {
                    continue; // o anterior ainda não foi tratado
                }
                c.pending.store(true, Ordering::Relaxed);
                c.posted_at.store(GetTickCount(), Ordering::Relaxed);
                let _ = PostMessageW(h, c.msg, WPARAM(0), LPARAM(0));
                frames += 1;
                if frames == 60 * 20 {
                    log!("relógio de quadros: msg {} ligado há {} s", c.msg, GetTickCount().wrapping_sub(since) / 1000);
                }
            }
        });
    }
}
// ---------------------------------------------------------------------------
// estilo dos ícones do macOS 26 (Aparência > Estilo de ícones e widgets)
const ACCENTS: [(&str, u32); 9] = [("azul", 0x007AFF), ("roxo", 0x953D96), ("rosa", 0xF74F9E), ("vermelho", 0xE0383E), ("laranja", 0xF7821B), ("amarelo", 0xFCB827), ("verde", 0x62BA46), ("grafite", 0x8C8C8C), ("lavanda", 0x98A8D9)];
/// Ajustes > Aparência > Cor de destaque (destaque=); "multicor" = azul
pub fn accent() -> Cor {
    let d = shell::setting("destaque", "azul");
    let c = ACCENTS.iter().find(|(n, _)| *n == d).map(|x| x.1).unwrap_or(0x007AFF);
    col(((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0, 1.0)
}
/// estilo + cor de destaque (para os caches: trocar a cor refaz os ícones Tingidos)
pub fn icon_style_key() -> String {
    let st = icon_style();
    if st == "padrao" {
        st
    } else {
        format!("{st}/{}{}", shell::setting("destaque", "azul"), if dark() { "/e" } else { "/c" })
    }
}
/// padrao | escuro | transparente | tingido (só com o Liquid Glass)
pub fn icon_style() -> String {
    if !crate::liquid::on() {
        return "padrao".into();
    }
    let st = shell::setting("estilo_icones", "padrao");
    // macOS 27: Escuro com "Auto" só vale no modo escuro
    if st == "escuro" && shell::setting("estilo_escuro_auto", "0") == "1" && !dark() {
        return "padrao".into();
    }
    st
}
fn lr(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}
/// Transparente e Tingido: o ícone vira uma peça de Liquid Glass (corpo translúcido, desenho branco gravado, brilho
/// especular na borda). Tudo nos pixels (BGRA pré-multiplicado).
fn glass_icon(w: u32, h: u32, px: &mut [u8], tinted: bool, tr: f32, tg: f32, tb: f32, dark: bool) {
    let (w_, h_) = (w as usize, h as usize);
    let n = w_ * h_;
    // 1) cor de fundo do ícone: a média numa faixa a ~14 % da borda do desenho
    let (mut sr, mut sg, mut sb, mut cnt) = (0f64, 0f64, 0f64, 0);
    let mut at = |x: usize, y: usize| {
        let q = &px[(y * w_ + x) * 4..(y * w_ + x) * 4 + 4];
        if q[3] < 200 {
            return;
        }
        let a = q[3] as f64 / 255.0;
        sb += q[0] as f64 / 255.0 / a;
        sg += q[1] as f64 / 255.0 / a;
        sr += q[2] as f64 / 255.0 / a;
        cnt += 1;
    };
    let m = (w_ * 14 / 100).max(2);
    let mut k = m;
    while k + m < w_ {
        at(k, m);
        at(k, h_ - 1 - m);
        k += 1;
    }
    k = m;
    while k + m < h_ {
        at(m, k);
        at(w_ - 1 - m, k);
        k += 1;
    }
    let (br_, bg_, bb_) = if cnt > 0 { ((sr / cnt as f64) as f32, (sg / cnt as f64) as f32, (sb / cnt as f64) as f32) } else { (1.0, 1.0, 1.0) };
    let bg_l = 0.2126 * br_ + 0.7152 * bg_ + 0.0722 * bb_;
    // 2) distância até a borda do formato (chamfer, duas passadas)
    let inf = 1e9f32;
    let mut dist: Vec<f32> = (0..n).map(|i| if px[i * 4 + 3] >= 128 { inf } else { 0.0 }).collect();
    for y in 0..h_ {
        for x in 0..w_ {
            let i = y * w_ + x;
            if dist[i] == 0.0 {
                continue;
            }
            let mut d = dist[i];
            if x > 0 {
                d = d.min(dist[i - 1] + 1.0);
            }
            if y > 0 {
                d = d.min(dist[i - w_] + 1.0);
            }
            if x > 0 && y > 0 {
                d = d.min(dist[i - w_ - 1] + 1.4142);
            }
            if x + 1 < w_ && y > 0 {
                d = d.min(dist[i - w_ + 1] + 1.4142);
            }
            if x == 0 || y == 0 || x + 1 == w_ {
                d = d.min(1.0);
            }
            dist[i] = d;
        }
    }
    for y in (0..h_).rev() {
        for x in (0..w_).rev() {
            let i = y * w_ + x;
            if dist[i] == 0.0 {
                continue;
            }
            let mut d = dist[i];
            if x + 1 < w_ {
                d = d.min(dist[i + 1] + 1.0);
            }
            if y + 1 < h_ {
                d = d.min(dist[i + w_] + 1.0);
            }
            if x + 1 < w_ && y + 1 < h_ {
                d = d.min(dist[i + w_ + 1] + 1.4142);
            }
            if x > 0 && y + 1 < h_ {
                d = d.min(dist[i + w_ - 1] + 1.4142);
            }
            if y + 1 == h_ || x == 0 {
                d = d.min(1.0);
            }
            dist[i] = d;
        }
    }
    let s = w as f32 / 128.0;
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let body_a = if tinted {
        if dark {
            0.30
        } else {
            0.36
        }
    } else if dark {
        0.10
    } else {
        0.16
    };
    let (b_r, b_g, b_b) = if tinted { (tr, tg, tb) } else { (1.0, 1.0, 1.0) };
    // o desenho: o quanto cada pixel foge da cor de fundo do ícone
    let mut fm = vec![0f32; n];
    let mut lm = vec![0f32; n];
    for i in 0..n {
        let p = &px[i * 4..i * 4 + 4];
        let a = p[3] as f32 / 255.0;
        if a <= 0.004 {
            continue;
        }
        let (b, g, r) = (p[0] as f32 / 255.0 / a, p[1] as f32 / 255.0 / a, p[2] as f32 / 255.0 / a);
        lm[i] = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let dc = ((r - br_).powi(2) + (g - bg_).powi(2) + (b - bb_).powi(2)).sqrt();
        fm[i] = ((dc - 0.10) / 0.30).clamp(0.0, 1.0);
        // Tingido: o que é claro no original vira branco de verdade (o fundo do ícone escuro vira o vidro colorido)
        if tinted && bg_l < 0.62 {
            fm[i] = fm[i].max(((lm[i] - 0.62) / 0.22).clamp(0.0, 1.0));
        }
    }
    if dark {
        // escuro: peça de vidro grafite com o desenho em cinza-claro em degradê vertical
        for i in 0..n {
            let p = &mut px[i * 4..i * 4 + 4];
            let a = p[3] as f32 / 255.0;
            if a <= 0.004 {
                continue;
            }
            if dist[i] == 0.0 {
                let k = if a > 0.25 { a * 0.35 } else { 0.0 }; // serrilhado fora do formato: fio cinza fraco
                let v = lr(k * 0.8);
                p[0] = v;
                p[1] = v;
                p[2] = v;
                p[3] = lr(k);
                continue;
            }
            let (x, y) = ((i % w_) as f32, (i / w_) as f32);
            let (yy, l, f, d) = (y / h as f32, lm[i], fm[i], dist[i]);
            let (mut o_r, mut o_g, mut o_b, mut oa) = (0.06f32, 0.06f32, 0.065f32, 0.24f32);
            if tinted {
                o_r = tr * 0.30;
                o_g = tg * 0.30;
                o_b = tb * 0.30;
                oa = 0.62;
            }
            let top = 0.015 * (1.0 - yy / 0.45).clamp(0.0, 1.0);
            o_r += (1.0 - o_r) * top;
            o_g += (1.0 - o_g) * top;
            o_b += (1.0 - o_b) * top;
            let grad = 0.93 - 0.27 * yy;
            let gv = (grad * (0.58 + 0.48 * l)).clamp(0.30, 0.97);
            let (mut g_r, mut g_g, mut g_b) = (gv, gv, (gv + 0.01).min(1.0));
            if tinted {
                g_r = gv * (0.62 + 0.38 * tr);
                g_g = gv * (0.62 + 0.38 * tg);
                g_b = gv * (0.62 + 0.38 * tb);
            }
            o_r += (g_r - o_r) * f;
            o_g += (g_g - o_g) * f;
            o_b += (g_b - o_b) * f;
            oa += (0.96 - oa) * f;
            let (mut nx, mut ny) = (x + 0.5 - cx, y + 0.5 - cy);
            let nl = (nx * nx + ny * ny).sqrt();
            if nl > 0.0 {
                nx /= nl;
                ny /= nl;
            }
            let key = (-(nx + ny) * 0.70711).max(0.0);
            let mut rim = if d <= 1.2 * s { 0.22 + 0.22 * key } else { 0.0 };
            rim += (-(d - 1.0).max(0.0) / (1.0 * s)).exp() * 0.10 * key;
            let rim = rim.clamp(0.0, 0.5);
            o_r += (0.85 - o_r) * rim;
            o_g += (0.85 - o_g) * rim;
            o_b += (0.87 - o_b) * rim;
            oa += (1.0 - oa) * rim * 0.6;
            let oa = oa.clamp(0.0, 1.0) * a;
            p[0] = lr(o_b.clamp(0.0, 1.0) * oa);
            p[1] = lr(o_g.clamp(0.0, 1.0) * oa);
            p[2] = lr(o_r.clamp(0.0, 1.0) * oa);
            p[3] = lr(oa);
        }
        return;
    }
    let sh = (2.0 * s).round().max(1.0) as usize; // sombra do desenho, 2 px (a 128) para baixo
    for i in 0..n {
        let a = px[i * 4 + 3] as f32 / 255.0;
        if a <= 0.004 {
            continue;
        }
        if dist[i] == 0.0 {
            let k = if a > 0.25 { a * 0.6 } else { 0.0 };
            let v = lr(k);
            px[i * 4..i * 4 + 4].copy_from_slice(&[v, v, v, v]);
            continue;
        }
        let (l, f) = (lm[i], fm[i]);
        let (x, y) = (i % w_, i / w_);
        let shadow = if y >= sh { fm[i - sh * w_] * (1.0 - f) } else { 0.0 };
        let d = dist[i];
        let (mut nx, mut ny) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
        let nl = (nx * nx + ny * ny).sqrt();
        if nl > 0.0 {
            nx /= nl;
            ny /= nl;
        }
        let key = (-(nx + ny) * 0.70711).max(0.0);
        let fill = ((nx + ny) * 0.70711).max(0.0) * 0.5;
        let edge = (-(d - 1.0).max(0.0) / (2.2 * s)).exp();
        let rim = ((if d <= 1.3 * s { 0.70 } else { 0.0 }) + edge * (0.30 + 0.70 * (key + fill).powf(1.5))).clamp(0.0, 1.0);
        let yy = y as f32 / h as f32;
        let top = 0.16 * (1.0 - yy / 0.55).clamp(0.0, 1.0);
        let mut oa = body_a + top;
        let (mut o_r, mut o_g, mut o_b) = (b_r, b_g, b_b);
        o_r *= 1.0 - 0.55 * shadow;
        o_g *= 1.0 - 0.55 * shadow;
        o_b *= 1.0 - 0.55 * shadow;
        oa += 0.16 * shadow;
        let gv = (0.92 + 0.16 * (l - 0.5)).clamp(0.0, 1.0);
        let ga = if tinted { 1.0 } else { 0.96 };
        o_r += (gv - o_r) * f;
        o_g += (gv - o_g) * f;
        o_b += (gv - o_b) * f;
        oa += (ga - oa) * f;
        o_r += (1.0 - o_r) * rim;
        o_g += (1.0 - o_g) * rim;
        o_b += (1.0 - o_b) * rim;
        oa += (1.0 - oa) * rim * 0.9;
        let oa = oa.clamp(0.0, 1.0) * a;
        px[i * 4] = lr(o_b.clamp(0.0, 1.0) * oa);
        px[i * 4 + 1] = lr(o_g.clamp(0.0, 1.0) * oa);
        px[i * 4 + 2] = lr(o_r.clamp(0.0, 1.0) * oa);
        px[i * 4 + 3] = lr(oa);
    }
}
/// Escuro: o fundo claro do ícone vira grafite; Transparente e Tingido: o ícone vira vidro (glass_icon)
pub fn style_icon(w: u32, h: u32, px: &mut [u8], style: &str) {
    if style == "padrao" || style.is_empty() || px.len() < (w * h * 4) as usize {
        return;
    }
    let (mut tr, mut tg, mut tb) = (0.04f32, 0.52f32, 1.0f32); // azul do Mac
    let d = shell::setting("destaque", "azul");
    if let Some((_, c)) = ACCENTS.iter().skip(1).find(|(n, _)| *n == d) {
        tr = ((c >> 16) & 255) as f32 / 255.0;
        tg = ((c >> 8) & 255) as f32 / 255.0;
        tb = (c & 255) as f32 / 255.0;
    }
    let dk = dark();
    if style == "transparente" || style == "tingido" {
        glass_icon(w, h, px, style == "tingido", tr, tg, tb, dk);
        return;
    }
    // Escuro: só ícone de fundo claro tem o fundo trocado
    let (w_, h_) = (w as usize, h as usize);
    let mut light_bg = false;
    if style == "escuro" {
        let (mut sum, mut n) = (0f64, 0);
        let mut at = |x: usize, y: usize| {
            let q = &px[(y * w_ + x) * 4..(y * w_ + x) * 4 + 4];
            if q[3] < 200 {
                return;
            }
            sum += (0.2126 * q[2] as f64 + 0.7152 * q[1] as f64 + 0.0722 * q[0] as f64) / q[3] as f64;
            n += 1;
        };
        let m = (w_ * 12 / 100).max(2);
        let mut k = m;
        while k + m < w_ {
            at(k, m);
            at(k, h_ - 1 - m);
            k += 1;
        }
        k = m;
        while k + m < h_ {
            at(m, k);
            at(w_ - 1 - m, k);
            k += 1;
        }
        light_bg = n > 0 && sum / n as f64 > 0.6;
    }
    for i in 0..w_ * h_ {
        let p = &mut px[i * 4..i * 4 + 4];
        let a = p[3] as f32 / 255.0;
        if a <= 0.0 {
            continue;
        }
        let (b, g, r) = (p[0] as f32 / 255.0 / a, p[1] as f32 / 255.0 / a, p[2] as f32 / 255.0 / a);
        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        let sat = if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
        let (mut nr, mut ng, mut nb, mut na) = (r, g, b, a);
        if style == "escuro" {
            if !light_bg {
                continue;
            }
            let bgk = ((l - 0.62) / 0.3).clamp(0.0, 1.0) * (1.0 - sat / 0.3).clamp(0.0, 1.0);
            let dd = 0.13 + 0.10 * (1.0 - l);
            nr = r + (dd - r) * bgk;
            ng = g + (dd - g) * bgk;
            nb = b + (dd - b) * bgk;
        } else if style == "transparente" {
            let v = ((if dk { 0.72 } else { 0.86 }) + 0.70 * (l - 0.5)).clamp(0.0, 1.0);
            nr = v;
            ng = v;
            nb = (v + 0.02).min(1.0);
            na = a * if dk { 0.74 } else { 0.80 };
        } else if style == "tingido" {
            let v = (0.25 + 0.85 * l).clamp(0.0, 1.0);
            let k = ((v - 0.75) / 0.25).clamp(0.0, 1.0);
            nr = tr * v + (1.0 - tr * v) * k * 0.8;
            ng = tg * v + (1.0 - tg * v) * k * 0.8;
            nb = tb * v + (1.0 - tb * v) * k * 0.8;
            if dk {
                nr *= 0.85;
                ng *= 0.85;
                nb *= 0.85;
            }
        }
        p[0] = lr(nb.clamp(0.0, 1.0) * na);
        p[1] = lr(ng.clamp(0.0, 1.0) * na);
        p[2] = lr(nr.clamp(0.0, 1.0) * na);
        p[3] = lr(na);
    }
}
/// desfoque atrás da janela (SetWindowCompositionAttribute), com a mesma regra de tinta do vidro
pub fn acrylic(h: HWND, tint: u32) {
    #[repr(C)]
    struct AccentPolicy {
        state: i32,
        flags: i32,
        gradient: u32,
        anim: i32,
    }
    #[repr(C)]
    struct WcaData {
        attr: i32,
        data: *mut c_void,
        size: usize,
    }
    unsafe {
        let Ok(u) = GetModuleHandleW(w!("user32.dll")) else { return };
        let Some(f) = GetProcAddress(u, s!("SetWindowCompositionAttribute")) else { return };
        let f: unsafe extern "system" fn(HWND, *mut WcaData) -> BOOL = std::mem::transmute(f);
        let a = crate::backdrop::adjust_alpha((tint >> 24) as f32 / 255.0);
        let tint = (tint & 0x00FF_FFFF) | (((a.clamp(0.0, 1.0) * 255.0).round() as u32) << 24);
        let mut ap = AccentPolicy { state: 4, flags: 0, gradient: tint, anim: 0 }; // ACCENT_ENABLE_ACRYLICBLURBEHIND
        if crate::backdrop::sem_transparencia() {
            // issue #335: sem transparência no Windows o acrílico vira a cor da tinta, opaca (preta no escuro)
            ap.state = 1; // ACCENT_ENABLE_GRADIENT
            ap.gradient = if dark() { 0xFF26_2423 } else { 0xFFED_EBEB };
        }
        let mut d = WcaData { attr: 19, data: &mut ap as *mut _ as *mut c_void, size: std::mem::size_of::<AccentPolicy>() };
        let _ = f(h, &mut d);
    }
}
pub fn format(size: f32, wt: DWRITE_FONT_WEIGHT, icons: bool, a: DWRITE_TEXT_ALIGNMENT) -> IDWriteTextFormat {
    let fam = if icons { icon_family() } else { family() };
    let tf = cjk::format(dw(), &fam, wt, DWRITE_FONT_STYLE_NORMAL, size, "pt-br").or_else(|| cjk::format(dw(), "Segoe UI", wt, DWRITE_FONT_STYLE_NORMAL, size, "pt-br")).expect("fonte");
    unsafe {
        let _ = tf.SetTextAlignment(a);
        let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }
    tf
}
pub fn fmt(size: f32, wt: DWRITE_FONT_WEIGHT) -> IDWriteTextFormat {
    format(size, wt, false, DWRITE_TEXT_ALIGNMENT_LEADING)
}
/// família escolhida (Leopard: Lucida)
pub fn format_face(face: &str, size: f32, wt: DWRITE_FONT_WEIGHT) -> IDWriteTextFormat {
    match cjk::format(dw(), face, wt, DWRITE_FONT_STYLE_NORMAL, size, "pt-br") {
        Some(tf) => unsafe {
            let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            tf
        },
        None => fmt(size, wt),
    }
}
pub fn text_width(tf: &IDWriteTextFormat, s: &str) -> f32 {
    unsafe {
        let ws = w(s);
        match dw().CreateTextLayout(&ws, tf, 10000.0, 100.0) {
            Ok(tl) => {
                let mut m = DWRITE_TEXT_METRICS::default();
                let _ = tl.GetMetrics(&mut m);
                m.widthIncludingTrailingWhitespace
            }
            Err(_) => 0.0,
        }
    }
}
/// texto num retângulo (com recorte)
pub unsafe fn text(rt: &ID2D1RenderTarget, s: &str, tf: &IDWriteTextFormat, r: RectF, b: &ID2D1Brush) {
    if s.is_empty() {
        return;
    }
    let ws = w(s);
    rt.DrawText(&ws, tf, &r, b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
}
pub fn bitmap(rt: &ID2D1RenderTarget, w: u32, h: u32, bgra: &[u8]) -> Option<ID2D1Bitmap> {
    if w == 0 || h == 0 || bgra.len() < (w * h * 4) as usize {
        return None;
    }
    unsafe { bitmap_bgra(rt, w, h, bgra) }
}
// ---------------------------------------------------------------------------
// imagens do shell
pub struct Img {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}
unsafe fn imagem_do_item(f: &IShellItemImageFactory, px: i32, icon_only: bool) -> Option<Img> {
    let flags = SIIGBF_RESIZETOFIT | if icon_only { SIIGBF_ICONONLY } else { SIIGBF(0) };
    let hb = f.GetImage(SIZE { cx: px, cy: px }, flags).ok()?;
    let mut bm = BITMAP::default();
    GetObjectW(hb, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
    let (w, h) = (bm.bmWidth as u32, bm.bmHeight.unsigned_abs());
    let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(h as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
    let mut v = vec![0u8; (w * h * 4) as usize];
    let screen = GetDC(None);
    GetDIBits(screen, hb, 0, h, Some(v.as_mut_ptr() as *mut c_void), &bi as *const _ as *mut _, DIB_RGB_COLORS);
    ReleaseDC(None, screen);
    let _ = DeleteObject(hb);
    let any_alpha = v.chunks_exact(4).any(|p| p[3] != 0);
    let straight = v.chunks_exact(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
    if !any_alpha {
        v.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    } else if straight {
        // alfa "reto": pré-multiplica (sem isso fica uma borda clara serrilhada)
        for p in v.chunks_exact_mut(4) {
            for c in 0..3 {
                p[c] = (p[c] as u32 * p[3] as u32 / 255) as u8;
            }
        }
    }
    Some(Img { w, h, px: v })
}
/// issue #499: app da Loja com fundo "transparent" (WhatsApp): o Windows entrega o ícone "com placa", o logo pequeno num
/// quadrado da cor de destaque (vermelho no PC de quem relatou). A barra de tarefas usa o logo sem placa do pacote
/// (<logo>.targetsize-N_altform-unplated.png): o mesmo aqui, o menor que cubra px (ou o maior que houver)
fn logo_sem_placa(aumid: &str, px: i32) -> Option<Img> {
    use comum::windows::Win32::Storage::Packaging::Appx::{GetPackagePathByFullName, GetPackagesByPackageFamily};
    let (familia, app_id) = aumid.split_once('!')?;
    let dir = unsafe {
        let fam = wz(familia);
        let (mut n, mut buf) = (0u32, 0u32);
        let _ = GetPackagesByPackageFamily(pc(&fam), &mut n, None, &mut buf, PWSTR::null());
        if n == 0 || buf == 0 {
            return None;
        }
        let mut nomes = vec![PWSTR::null(); n as usize];
        let mut b = vec![0u16; buf as usize];
        if GetPackagesByPackageFamily(pc(&fam), &mut n, Some(nomes.as_mut_ptr()), &mut buf, PWSTR(b.as_mut_ptr())).is_err() || n == 0 {
            return None;
        }
        let mut len = 0u32;
        let _ = GetPackagePathByFullName(PCWSTR(nomes[0].0), &mut len, PWSTR::null());
        if len == 0 {
            return None;
        }
        let mut p = vec![0u16; len as usize];
        if GetPackagePathByFullName(PCWSTR(nomes[0].0), &mut len, PWSTR(p.as_mut_ptr())).is_err() {
            return None;
        }
        from_w(&p)
    };
    let man = std::fs::read_to_string(format!("{dir}\\AppxManifest.xml")).ok()?;
    // o Square44x44Logo da <Application Id="..."> deste app (ou o primeiro do manifesto)
    let bloco = man.find(&format!("Id=\"{app_id}\"")).map(|i| &man[i..]).unwrap_or(&man);
    let k = bloco.find("Square44x44Logo=\"")? + "Square44x44Logo=\"".len();
    let logo = &bloco[k..k + bloco[k..].find('"')?];
    let (pasta, nome) = match logo.rfind(['\\', '/']) {
        Some(i) => (format!("{dir}\\{}", &logo[..i].replace('/', "\\")), &logo[i + 1..]),
        None => (dir.clone(), logo),
    };
    let base = nome.strip_suffix(".png").unwrap_or(nome).to_lowercase();
    let mut opcoes: Vec<(i32, String)> = Vec::new();
    for e in std::fs::read_dir(&pasta).ok()?.flatten() {
        let f = e.file_name().to_string_lossy().to_lowercase();
        let Some(resto) = f.strip_prefix(&format!("{base}.targetsize-")) else { continue };
        let Some(n) = resto.strip_suffix("_altform-unplated.png") else { continue };
        if let Ok(n) = n.parse::<i32>() {
            opcoes.push((n, e.path().to_string_lossy().to_string()));
        }
    }
    opcoes.sort();
    let escolha = opcoes.iter().find(|o| o.0 >= px).or(opcoes.last())?;
    load_png(&escolha.1)
}
/// pixels BGRA pré-multiplicados de um item do shell (exe, atalho, pasta, shell:AppsFolder\...)
pub fn shell_image(name: &str, px: i32, icon_only: bool) -> Option<Img> {
    if let Some(aumid) = name.strip_prefix("shell:AppsFolder\\").filter(|a| a.contains('!') && !a.contains('\\')) {
        if let Some(i) = logo_sem_placa(aumid, px) {
            return Some(i);
        }
    }
    unsafe {
        let wn = wz(name);
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(pc(&wn), None).ok()?;
        imagem_do_item(&f, px, icon_only)
    }
}
/// o mesmo pelos bytes do PIDL (itens cujo nome não volta a virar item)
pub fn shell_image_id(id_list: &[u8], px: i32) -> Option<Img> {
    if id_list.is_empty() {
        return None;
    }
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromIDList(id_list.as_ptr() as *const comum::windows::Win32::UI::Shell::Common::ITEMIDLIST).ok()?;
        imagem_do_item(&f, px, true)
    }
}
pub fn doc_ext(name: &str) -> String {
    let (dot, sl) = (name.rfind('.'), name.rfind(['\\', '/']));
    match dot {
        Some(d) if sl.map_or(true, |s| d > s) => name[d + 1..].to_lowercase(),
        _ => String::new(),
    }
}
/// programas e atalhos mostram o próprio ícone (como os apps no Mac)
pub fn doc_is_app(path: &str) -> bool {
    ["exe", "msi", "lnk", "url", "appref-ms", "scr", "com", "cpl"].contains(&doc_ext(path).as_str())
}
/// arquivo como no Finder do Mac: miniatura de verdade; sem ela, a folha do Mac com o tipo; pastas e programas: o ícone
pub fn file_image(path: &str, px: i32) -> Option<Img> {
    let p = std::path::Path::new(path);
    let plain = p.is_file() && !doc_is_app(path);
    if plain {
        let tem_mini = unsafe {
            let wp = wz(path);
            SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(pc(&wp), None).and_then(|f| f.GetImage(SIZE { cx: px, cy: px }, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)).map(|hb| DeleteObject(hb)).is_ok()
        };
        if tem_mini {
            return shell_image(path, px, false);
        }
        if let Some(i) = doc_pixels(path, px) {
            return Some(i);
        }
    }
    shell_image(path, px, false).or_else(|| shell_image(path, px, true))
}
/// ícone de documento do Mac para arquivo sem miniatura (comum\docicone.h): folha com o canto dobrado e o tipo
pub fn doc_pixels(name: &str, px: i32) -> Option<Img> {
    if px < 8 {
        return None;
    }
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let f: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
        let dwf: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let bmp = wic.CreateBitmap(px as u32, px as u32, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).ok()?;
        let props = D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
        let rt = f.CreateWicBitmapRenderTarget(&bmp, &props).ok()?;
        let br = rt.CreateSolidColorBrush(&col(0.0, 0.0, 0.0, 1.0), None).ok()?;
        let s = px as f32;
        let (pw, ph) = (0.74 * s, 0.94 * s);
        let fold = 0.24 * pw;
        let r = (0.04 * s).max(1.0);
        let mut pg = rf(s / 2.0 - pw / 2.0, s - ph, s / 2.0 + pw / 2.0, s - 0.5);
        rt.BeginDraw();
        rt.Clear(Some(&col(0.0, 0.0, 0.0, 0.0)));
        let arc = |p: Ponto, cw: bool| D2D1_ARC_SEGMENT { point: p, size: D2D_SIZE_F { width: r, height: r }, rotationAngle: 0.0, sweepDirection: if cw { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE }, arcSize: D2D1_ARC_SIZE_SMALL };
        let page = |pg: &RectF, dy: f32| -> Option<ID2D1PathGeometry> {
            let g = f.CreatePathGeometry().ok()?;
            let sk = g.Open().ok()?;
            sk.BeginFigure(pt(pg.left, pg.top + r + dy), D2D1_FIGURE_BEGIN_FILLED);
            sk.AddArc(&arc(pt(pg.left + r, pg.top + dy), true));
            sk.AddLine(pt(pg.right - fold, pg.top + dy));
            sk.AddLine(pt(pg.right, pg.top + fold + dy));
            sk.AddLine(pt(pg.right, pg.bottom - r + dy));
            sk.AddArc(&arc(pt(pg.right - r, pg.bottom + dy), true));
            sk.AddLine(pt(pg.left + r, pg.bottom + dy));
            sk.AddArc(&arc(pt(pg.left, pg.bottom - r + dy), true));
            sk.EndFigure(D2D1_FIGURE_END_CLOSED);
            sk.Close().ok()?;
            Some(g)
        };
        pg.bottom -= 0.8;
        if let Some(sh) = page(&pg, 0.8) {
            br.SetColor(&col(0.0, 0.0, 0.0, 0.22));
            rt.FillGeometry(&sh, &br, None);
        }
        if let Some(body) = page(&pg, 0.0) {
            br.SetColor(&col(0.985, 0.985, 0.985, 1.0));
            rt.FillGeometry(&body, &br, None);
            br.SetColor(&col(0.0, 0.0, 0.0, 0.18));
            rt.DrawGeometry(&body, &br, 0.8, None);
        }
        if let Ok(tri) = f.CreatePathGeometry() {
            if let Ok(sk) = tri.Open() {
                // canto dobrado
                sk.BeginFigure(pt(pg.right - fold, pg.top), D2D1_FIGURE_BEGIN_FILLED);
                sk.AddLine(pt(pg.right - fold, pg.top + fold - r));
                sk.AddArc(&arc(pt(pg.right - fold + r, pg.top + fold), false));
                sk.AddLine(pt(pg.right, pg.top + fold));
                sk.EndFigure(D2D1_FIGURE_END_CLOSED);
                let _ = sk.Close();
                br.SetColor(&col(0.86, 0.86, 0.87, 1.0));
                rt.FillGeometry(&tri, &br, None);
                br.SetColor(&col(0.0, 0.0, 0.0, 0.18));
                rt.DrawGeometry(&tri, &br, 0.8, None);
            }
        }
        let ext = doc_ext(name);
        let is = |l: &[&str]| l.contains(&ext.as_str());
        let mx = (pg.left + pg.right) / 2.0;
        let text = |t: &str, fam: &str, size: f32, wt: DWRITE_FONT_WEIGHT, bx: RectF| {
            let Some(tf) = cjk::format(&dwf, fam, wt, DWRITE_FONT_STYLE_NORMAL, size, "pt-br") else { return };
            let _ = tf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let ws = w(t);
            rt.DrawText(&ws, &tf, &bx, &br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        };
        if is(&["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "cab", "iso"]) {
            // zíper
            let zw = 0.16 * pw;
            let zx = mx - zw / 2.0;
            let step = (0.05 * s).max(2.0);
            br.SetColor(&col(0.55, 0.55, 0.57, 1.0));
            let (mut y, mut k) = (pg.top + step * 0.5, 0);
            while y < pg.top + 0.55 * ph {
                let left = k % 2 == 0;
                rt.FillRectangle(&rf(if left { zx } else { mx }, y, if left { mx } else { zx + zw }, y + step * 0.55), &br);
                y += step;
                k += 1;
            }
            let pull = rf(zx - 0.02 * s, pg.top + 0.56 * ph, zx + zw + 0.02 * s, pg.top + 0.72 * ph);
            rt.FillRoundedRectangle(&comum::rr(pull, 0.02 * s, 0.02 * s), &br);
        } else if is(&["txt", "md", "log", "json", "xml", "csv", "ini", "cfg", "yaml", "yml", "cpp", "c", "h", "hpp", "py", "js", "ts", "html", "css", "rtf", "cmd", "bat", "ps1", "sh", "toml"]) {
            // linhas de texto
            br.SetColor(&col(0.62, 0.62, 0.64, 1.0));
            let (lx, lw, lh, gap) = (pg.left + 0.16 * pw, pw * 0.68, (0.018 * s).max(0.8), 0.065 * s);
            let bottom = if ext == "md" || ext == "json" || ext == "csv" { pg.bottom - 0.30 * ph } else { pg.bottom - 0.12 * ph };
            let (mut y, mut lines) = (pg.top + 0.30 * ph, 0);
            while y < bottom {
                rt.FillRectangle(&rf(lx, y, lx + if lines % 4 == 3 { lw * 0.55 } else { lw }, y + lh), &br);
                y += gap;
                lines += 1;
            }
            if bottom < pg.bottom - 0.2 * ph && s >= 28.0 {
                br.SetColor(&col(0.50, 0.50, 0.52, 1.0));
                text(&ext.to_uppercase(), "SF Pro Text", (0.13 * s).max(6.0).round(), DWRITE_FONT_WEIGHT_BOLD, rf(pg.left, pg.bottom - 0.27 * ph, pg.right, pg.bottom - 0.06 * ph));
            }
        } else {
            let mut glyph = 0u16;
            let mut gc = col(0.45, 0.45, 0.48, 1.0);
            if is(&["wav", "mp3", "flac", "aac", "m4a", "ogg", "aif", "aiff", "wma", "mid", "midi", "opus"]) {
                glyph = 0xE8D6;
                gc = col(0.93, 0.27, 0.45, 1.0);
            } else if is(&["mp4", "mov", "mkv", "avi", "webm", "wmv", "m4v"]) {
                glyph = 0xE714;
                gc = col(0.35, 0.45, 0.95, 1.0);
            } else if is(&["png", "jpg", "jpeg", "gif", "bmp", "webp", "heic", "tif", "tiff", "svg", "ico"]) {
                glyph = 0xE91B;
                gc = col(0.25, 0.62, 0.95, 1.0);
            }
            if ext == "pdf" {
                gc = col(0.86, 0.22, 0.20, 1.0);
            }
            if glyph != 0 {
                br.SetColor(&gc);
                text(&String::from_utf16_lossy(&[glyph]), "Segoe Fluent Icons", (0.34 * s).round(), DWRITE_FONT_WEIGHT_NORMAL, rf(pg.left, pg.top + 0.15 * ph, pg.right, pg.top + 0.65 * ph));
            }
            let label: String = ext.chars().take(4).collect::<String>().to_uppercase();
            if !label.is_empty() && s >= 28.0 {
                br.SetColor(&if glyph != 0 { col(0.50, 0.50, 0.52, 1.0) } else { gc });
                let bx = if glyph != 0 { rf(pg.left, pg.top + 0.66 * ph, pg.right, pg.top + 0.86 * ph) } else { rf(pg.left, pg.top + 0.45 * ph, pg.right, pg.top + 0.75 * ph) };
                text(&label, "SF Pro Text", (0.15 * s).max(6.0).round(), DWRITE_FONT_WEIGHT_BOLD, bx);
            }
        }
        rt.EndDraw(None, None).ok()?;
        let mut v = vec![0u8; (px * px * 4) as usize];
        bmp.CopyPixels(std::ptr::null(), (px * 4) as u32, &mut v).ok()?;
        Some(Img { w: px as u32, h: px as u32, px: v })
    }
}
/// BGRA pré-multiplicado de um PNG
pub fn load_png(path: &str) -> Option<Img> {
    let (w, h, px) = png_pixels(std::path::Path::new(path))?;
    Some(Img { w, h, px })
}
pub fn png_pixels(file: &std::path::Path) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wf = wz(&file.to_string_lossy());
        let dec = wic.CreateDecoderFromFilename(pc(&wf), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let fr = dec.GetFrame(0).ok()?;
        let cv = wic.CreateFormatConverter().ok()?;
        cv.Initialize(&fr, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let (mut w, mut h) = (0, 0);
        cv.GetSize(&mut w, &mut h).ok()?;
        let mut px = vec![0u8; (w * h * 4) as usize];
        cv.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
        Some((w, h, px))
    }
}
/// foto inteira (JPG, PNG, WebP, HEIC...) pelo WIC, girada pelo EXIF e reduzida até max_side (o Quick Look)
pub fn load_photo(path: &str, max_side: u32) -> Option<Img> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wf = wz(path);
        let dec = wic.CreateDecoderFromFilename(pc(&wf), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let fr = dec.GetFrame(0).ok()?;
        let (mut fw, mut fh) = (0, 0);
        let _ = fr.GetSize(&mut fw, &mut fh);
        let mut orient = 1u16; // 1 normal, 3 = 180°, 6 = 90° horário, 8 = 90° anti-horário (2/4/5/7: espelhadas)
        if let Ok(q) = fr.GetMetadataQueryReader() {
            for key in ["/app1/ifd/{ushort=274}", "/ifd/{ushort=274}", "System.Photo.Orientation"] {
                let kw = wz(key);
                let mut v = PROPVARIANT::default();
                if q.GetMetadataByName(pc(&kw), &mut v).is_ok() {
                    if let Ok(x) = u16::try_from(&v) {
                        orient = x;
                        break;
                    }
                }
            }
        }
        let mut src: IWICBitmapSource = fr.cast().ok()?;
        if fw > 0 && fh > 0 && max_side > 0 && (fw > max_side || fh > max_side) {
            let k = max_side as f64 / fw.max(fh) as f64;
            if let Ok(sc) = wic.CreateBitmapScaler() {
                if sc.Initialize(&src, ((fw as f64 * k) as u32).max(1), ((fh as f64 * k) as u32).max(1), WICBitmapInterpolationModeFant).is_ok() {
                    src = sc.cast().ok()?;
                }
            }
        }
        let tr = match orient {
            2 => WICBitmapTransformFlipHorizontal,
            3 => WICBitmapTransformRotate180,
            4 => WICBitmapTransformFlipVertical,
            5 => WICBitmapTransformOptions(WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0),
            6 => WICBitmapTransformRotate90,
            7 => WICBitmapTransformOptions(WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0),
            8 => WICBitmapTransformRotate270,
            _ => WICBitmapTransformRotate0,
        };
        if tr != WICBitmapTransformRotate0 {
            if let Ok(rot) = wic.CreateBitmapFlipRotator() {
                if rot.Initialize(&src, tr).is_ok() {
                    src = rot.cast().ok()?;
                }
            }
        }
        let cv = wic.CreateFormatConverter().ok()?;
        cv.Initialize(&src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let (mut w, mut h) = (0, 0);
        cv.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 || w as u64 * h as u64 > 80_000_000 {
            return None;
        }
        let mut px = vec![0u8; (w * h * 4) as usize];
        cv.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
        Some(Img { w, h, px })
    }
}
/// "icones\<tema>\<nome>.png" se existir (Leopard, extra, Golden Gate, Tahoe, o pacote do Sequoia), senão ""
pub fn pack_icon(name: &str) -> String {
    let root = install_dir().join("icones");
    let ex = |p: std::path::PathBuf| p.exists().then(|| p.to_string_lossy().into_owned());
    let file = format!("{name}.png");
    if crate::liquid::leopard() {
        if let Some(p) = ex(root.join("leopard").join(&file)) {
            return p;
        }
    }
    if let Some(p) = ex(root.join("extra").join(&file)) {
        return p; // escolhidos pelo usuário vencem
    }
    if crate::liquid::golden() {
        if let Some(p) = ex(root.join("goldengate").join(&file)) {
            return p;
        }
    }
    if crate::liquid::on() {
        if let Some(p) = ex(root.join("tahoe").join(&file)) {
            return p;
        }
    }
    let dir = shell::setting("icones", "");
    let dir = if dir.is_empty() { root.join("sequoia") } else { std::path::PathBuf::from(dir) };
    ex(dir.join(&file)).unwrap_or_default()
}
/// corta a margem transparente e centraliza num quadrado (todos os ícones ocupam o mesmo espaço, como no Mac)
/// quando o app só tem ícone pequeno (32/48 px) e se pede 256, o Windows devolve o desenho do modo "Ícones extra
/// grandes" do Explorador: uma moldura de sombra fraca colada na borda, o miolo transparente e o ícone pequeno no centro
/// (PR #262: 7-Zip, Cheat Engine, Cloudflare WARP minúsculos dentro de um quadro). Reconhece a moldura pelo meio de cada
/// lado (fraca na borda, vazia logo depois) e devolve a largura a pular; 0 = não é a moldura.
fn moldura_do_windows(img: &Img) -> i32 {
    let (w, h) = (img.w as i32, img.h as i32);
    if w != h || w < 96 || img.px.len() < (w * h * 4) as usize {
        return 0;
    }
    let n = w;
    let t = 3.max((n as f64 * 6.0 / 256.0).round() as i32);
    let a = |x: i32, y: i32| img.px[((y * w + x) * 4 + 3) as usize] as i32;
    for lado in 0..4 {
        let (mut max_borda, mut max_miolo) = (0, 0);
        for d in 0..n / 4 {
            let x = if lado < 2 { n / 2 } else if lado == 2 { d } else { n - 1 - d };
            let y = if lado == 0 { d } else if lado == 1 { n - 1 - d } else { n / 2 };
            if d < t {
                max_borda = max_borda.max(a(x, y));
            } else {
                max_miolo = max_miolo.max(a(x, y));
            }
        }
        if max_borda == 0 || max_borda > 100 || max_miolo > 8 {
            return 0;
        }
    }
    t + 2
}
/// amplia (bilinear, pixels pré-multiplicados) um quadrado pequeno
fn amplia(img: &mut Img, alvo: u32) {
    let s = img.w;
    if s >= alvo || s < 2 {
        return;
    }
    let mut out = vec![0u8; (alvo * alvo * 4) as usize];
    let k = s as f32 / alvo as f32;
    for y in 0..alvo {
        for x in 0..alvo {
            let sx = ((x as f32 + 0.5) * k - 0.5).clamp(0.0, s as f32 - 1.0);
            let sy = ((y as f32 + 0.5) * k - 0.5).clamp(0.0, s as f32 - 1.0);
            let (ix, iy) = ((sx as u32).min(s - 2), (sy as u32).min(s - 2));
            let (fx, fy) = (sx - ix as f32, sy - iy as f32);
            let p00 = ((iy * s + ix) * 4) as usize;
            let (p01, p10) = (p00 + 4, p00 + (s * 4) as usize);
            let p11 = p10 + 4;
            let o = ((y * alvo + x) * 4) as usize;
            for c in 0..4 {
                let v = (img.px[p00 + c] as f32 * (1.0 - fx) + img.px[p01 + c] as f32 * fx) * (1.0 - fy)
                    + (img.px[p10 + c] as f32 * (1.0 - fx) + img.px[p11 + c] as f32 * fx) * fy;
                out[o + c] = v.round() as u8;
            }
        }
    }
    img.px = out;
    img.w = alvo;
    img.h = alvo;
}
pub fn trim_to_square(img: &mut Img) {
    let (w, h) = (img.w as i32, img.h as i32);
    let m = moldura_do_windows(img); // > 0: a moldura do Windows fica de fora
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, -1, -1);
    for y in m..h - m {
        for x in m..w - m {
            if img.px[((y * w + x) * 4 + 3) as usize] > 24 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x1 < 0 {
        return;
    }
    let (cw, ch) = (x1 - x0 + 1, y1 - y0 + 1);
    let s = cw.max(ch);
    if m == 0 && s >= w - 1 && s >= h - 1 {
        return; // já sem margem
    }
    let mut out = vec![0u8; (s * s * 4) as usize];
    let (ox, oy) = ((s - cw) / 2, (s - ch) / 2);
    for y in 0..ch {
        let d = (((y + oy) * s + ox) * 4) as usize;
        let o = (((y + y0) * w + x0) * 4) as usize;
        out[d..d + (cw * 4) as usize].copy_from_slice(&img.px[o..o + (cw * 4) as usize]);
    }
    img.px = out;
    img.w = s as u32;
    img.h = s as u32;
    if m > 0 {
        let alvo = 4 * img.w;
        amplia(img, alvo); // o ícone pequeno de dentro da moldura (32/48 px): 4x
    }
}
/// pasta azul (as cores medidas do Arquivos), com símbolo opcional
pub unsafe fn draw_folder(rt: &ID2D1RenderTarget, bx: RectF, glyph: u16) {
    let s = bx.right - bx.left;
    let (x0, y0) = (bx.left, bx.top);
    let r_ = |a: f32, b: f32, c: f32, d: f32| rf(x0 + a * s, y0 + b * s, x0 + c * s, y0 + d * s);
    let rad = 0.06 * s;
    let Ok(br) = rt.CreateSolidColorBrush(&col(0.06, 0.49, 0.78, 1.0), None) else { return };
    rt.FillRoundedRectangle(&comum::rr(r_(0.03, 0.08, 0.38, 0.20), 0.035 * s, 0.035 * s), &br);
    rt.FillRoundedRectangle(&comum::rr(r_(0.03, 0.13, 0.97, 0.90), rad, rad), &br);
    let front = r_(0.03, 0.19, 0.97, 0.90);
    let st = [D2D1_GRADIENT_STOP { position: 0.0, color: col(0.32, 0.78, 0.98, 1.0) }, D2D1_GRADIENT_STOP { position: 1.0, color: col(0.14, 0.63, 0.87, 1.0) }];
    if let Ok(sc) = rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
        let lp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: pt(0.0, front.top), endPoint: pt(0.0, front.bottom) };
        if let Ok(lg) = rt.CreateLinearGradientBrush(&lp, None, &sc) {
            rt.FillRoundedRectangle(&comum::rr(front, rad, rad), &lg);
        }
    }
    br.SetColor(&col(1.0, 1.0, 1.0, 0.28));
    rt.DrawLine(pt(front.left + rad, front.top + 0.6), pt(front.right - rad, front.top + 0.6), &br, 1.0, None);
    if glyph != 0 {
        let tf = format((0.40 * s).round(), DWRITE_FONT_WEIGHT_NORMAL, true, DWRITE_TEXT_ALIGNMENT_CENTER);
        br.SetColor(&col(0.05, 0.42, 0.72, 0.9));
        let g = [glyph];
        rt.DrawText(&g, &tf, &r_(0.03, 0.25, 0.97, 0.86), &br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
    }
}
/// lixeira: cesto de tela translúcido (vazio) ou com papéis (cheio)
pub unsafe fn draw_trash(rt: &ID2D1RenderTarget, bx: RectF, full: bool) {
    let s = bx.right - bx.left;
    let cx = (bx.left + bx.right) / 2.0;
    let (top, bottom) = (bx.top + 0.14 * s, bx.bottom - 0.04 * s);
    let (wt, wb) = (0.62 * s, 0.50 * s);
    let Ok(g) = d2d().CreatePathGeometry() else { return };
    let Ok(sk) = g.Open() else { return };
    sk.BeginFigure(pt(cx - wt / 2.0, top), D2D1_FIGURE_BEGIN_FILLED);
    sk.AddLine(pt(cx + wt / 2.0, top));
    sk.AddLine(pt(cx + wb / 2.0, bottom));
    sk.AddLine(pt(cx - wb / 2.0, bottom));
    sk.EndFigure(D2D1_FIGURE_END_CLOSED);
    let _ = sk.Close();
    let Ok(br) = rt.CreateSolidColorBrush(&col(0.86, 0.88, 0.90, 0.55), None) else { return };
    if full {
        // papéis amassados aparecendo por cima
        br.SetColor(&col(0.97, 0.97, 0.96, 1.0));
        rt.FillEllipse(&ell(pt(cx - 0.10 * s, top + 0.02 * s), 0.15 * s, 0.10 * s), &br);
        br.SetColor(&col(0.90, 0.92, 0.95, 1.0));
        rt.FillEllipse(&ell(pt(cx + 0.10 * s, top + 0.04 * s), 0.14 * s, 0.09 * s), &br);
        br.SetColor(&col(0.86, 0.88, 0.90, 0.55));
    }
    rt.FillGeometry(&g, &br, None);
    br.SetColor(&col(0.55, 0.58, 0.62, 0.85)); // tela: linhas verticais
    for k in 1..7 {
        let t = k as f32 / 7.0;
        rt.DrawLine(pt(cx - wt / 2.0 + wt * t, top + 0.06 * s), pt(cx - wb / 2.0 + wb * t, bottom - 0.02 * s), &br, (0.012 * s).max(0.8), None);
    }
    rt.DrawGeometry(&g, &br, (0.02 * s).max(1.0), None);
    br.SetColor(&col(0.78, 0.80, 0.83, 1.0)); // aro
    rt.FillRoundedRectangle(&comum::rr(rf(cx - wt / 2.0 - 0.03 * s, top - 0.035 * s, cx + wt / 2.0 + 0.03 * s, top + 0.035 * s), 0.03 * s, 0.03 * s), &br);
}
/// reduz (média por área, sem serrilhado) se passar de max_side
pub fn downscale(img: &mut Img, max_side: u32) {
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 || (w <= max_side && h <= max_side) || img.px.len() < (w * h * 4) as usize {
        return;
    }
    let k = max_side as f64 / w.max(h) as f64;
    let (nw, nh) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
    let (sx, sy) = (w as f64 / nw as f64, h as f64 / nh as f64);
    let mut out = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        let (y0, y1) = (y as f64 * sy, y as f64 * sy + sy);
        for x in 0..nw {
            let (x0, x1) = (x as f64 * sx, x as f64 * sx + sx);
            let (mut acc, mut area) = ([0f64; 4], 0f64);
            let mut yy = y0 as u32;
            while yy < h && (yy as f64) < y1 {
                let wy = ((yy + 1) as f64).min(y1) - (yy as f64).max(y0);
                let mut xx = x0 as u32;
                while xx < w && (xx as f64) < x1 {
                    let wg = wy * (((xx + 1) as f64).min(x1) - (xx as f64).max(x0));
                    let p = ((yy * w + xx) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += img.px[p + c] as f64 * wg;
                    }
                    area += wg;
                    xx += 1;
                }
                yy += 1;
            }
            let o = ((y * nw + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (acc[c] / area).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    img.px = out;
    img.w = nw;
    img.h = nh;
}

/// chave dos caches de bitmaps: o dispositivo da GPU quando o alvo é um contexto dele (a superfície do vidro devolve um
/// contexto novo a cada BeginDraw, e o cache por contexto era jogado fora a cada quadro: ícones piscando), senão o alvo
pub fn chave_alvo(rt: &ID2D1RenderTarget) -> usize {
    rt.cast::<ID2D1DeviceContext>()
        .ok()
        .and_then(|dc| unsafe { dc.GetDevice() }.ok())
        .map(|d| d.as_raw() as usize)
        .unwrap_or(rt.as_raw() as usize)
}