//! Writes the thumbnails a DLL gives for a file, asking for them as File
//! Explorer does (`IInitializeWithStream`, then `IThumbnailProvider`), with
//! nothing registered:
//!
//!   cargo run --release --example thumbnail -- <mdz_win_prev.dll> <file.mdz> <out folder> [size...]
//!
//! Each is `<out folder>\<file>-<size>.png`; the time each took is printed.

use std::ffi::c_void;
use std::time::Instant;

use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Gdi::{HBITMAP, HPALETTE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IClassFactory, IStream, STGM_READ,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::PropertiesSystem::IInitializeWithStream;
use windows::Win32::UI::Shell::{BHID_Stream, IShellItem, IThumbnailProvider, SHCreateItemFromParsingName, WTS_ALPHATYPE};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCSTR, Result};

const CLSID: GUID = GUID::from_u128(0xBCF97231_E9B4_4860_8093_C871C0F4CB6D);

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dll, file, out, sizes @ ..] = args.as_slice() else {
        eprintln!("usage: thumbnail <mdz_win_prev.dll> <file.mdz> <out folder> [size...]");
        std::process::exit(2);
    };
    let sizes: Vec<u32> = if sizes.is_empty() { vec![48, 96, 256] } else { sizes.iter().map(|s| s.parse().unwrap()).collect() };
    let stem = std::path::Path::new(file).file_stem().unwrap().to_string_lossy().into_owned();
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let module = LoadLibraryW(&HSTRING::from(std::path::absolute(dll).unwrap().as_os_str()))?;
        let get = GetProcAddress(module, PCSTR(c"DllGetClassObject".as_ptr().cast())).expect("DllGetClassObject");
        let get: GetClassObject = std::mem::transmute(get);
        let mut factory: *mut c_void = std::ptr::null_mut();
        get(&CLSID, &IClassFactory::IID, &mut factory).ok()?;
        let factory = IClassFactory::from_raw(factory);
        let file = std::path::absolute(file).unwrap();
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(file.as_os_str()), None)?;
        for size in sizes {
            let start = Instant::now();
            let provider: IThumbnailProvider = factory.CreateInstance(None)?;
            let stream: IStream = item.BindToHandler(None, &BHID_Stream)?;
            provider.cast::<IInitializeWithStream>()?.Initialize(&stream, STGM_READ.0)?;
            let (mut bitmap, mut alpha) = (HBITMAP::default(), WTS_ALPHATYPE::default());
            provider.GetThumbnail(size, &mut bitmap, &mut alpha)?;
            let path = format!("{out}\\{stem}-{size}.png");
            println!("{path}: {} ms", start.elapsed().as_millis());
            save(bitmap, &path)?;
        }
    }
    Ok(())
}

unsafe fn save(bitmap: HBITMAP, path: &str) -> Result<()> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let source = wic.CreateBitmapFromHBITMAP(bitmap, HPALETTE::default(), WICBitmapUsePremultipliedAlpha)?;
        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.unwrap();
        frame.Initialize(None)?;
        frame.WriteSource(&source, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()
    }
}
