//! Reads and writes picture files with the codecs of Windows.

use crate::Result;
use std::path::Path;
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppRGBA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::{HSTRING, Interface};

/// Red, green, blue and alpha of each pixel, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

fn factory() -> windows::core::Result<IWICImagingFactory> {
    unsafe {
        // Each thread has to do this once, and doing it again is harmless.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
    }
}

impl Picture {
    /// Reads a picture file that is in memory.
    pub fn decode(data: &[u8]) -> Result<Self> {
        Self::decode_within(data, u32::MAX)
    }

    /// Reads a picture file and makes it smaller if one of its sides is longer than `limit`.
    pub fn decode_within(data: &[u8], limit: u32) -> Result<Self> {
        let decode = || unsafe {
            let factory = factory()?;
            let stream = factory.CreateStream()?;
            stream.InitializeFromMemory(data)?;
            let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let source: IWICBitmapSource = decoder.GetFrame(0)?.cast()?;
            let (mut width, mut height) = (0, 0);
            source.GetSize(&mut width, &mut height)?;
            let mut source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppRGBA, &source)?;
            let longest = width.max(height);
            if longest > limit {
                let scale =
                    |side: u32| ((u64::from(side) * u64::from(limit)).div_ceil(u64::from(longest)) as u32).max(1);
                (width, height) = (scale(width), scale(height));
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(&source, width, height, WICBitmapInterpolationModeFant)?;
                source = scaler.cast()?;
            }
            let mut pixels = vec![0; width as usize * height as usize * 4];
            source.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            windows::core::Result::Ok(Self { width, height, pixels })
        };
        decode().map_err(|error| format!("the picture cannot be read: {error}"))
    }

    /// Writes a PNG file, or a JPEG file when the name says so.
    pub fn save(&self, path: &Path) -> Result<()> {
        let jpeg =
            path.extension().is_some_and(|name| name.eq_ignore_ascii_case("jpg") || name.eq_ignore_ascii_case("jpeg"));
        let save = || unsafe {
            let factory = factory()?;
            let stream = factory.CreateStream()?;
            stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
            let container = if jpeg { GUID_ContainerFormatJpeg } else { GUID_ContainerFormatPng };
            let encoder = factory.CreateEncoder(&container, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.ok_or_else(windows::core::Error::empty)?;
            frame.Initialize(None)?;
            frame.SetSize(self.width, self.height)?;
            let mut format = if jpeg { GUID_WICPixelFormat24bppBGR } else { GUID_WICPixelFormat32bppBGRA };
            let bitmap = factory.CreateBitmapFromMemory(
                self.width,
                self.height,
                &GUID_WICPixelFormat32bppRGBA,
                self.width * 4,
                &self.pixels,
            )?;
            let source = WICConvertBitmapSource(&format, &bitmap)?;
            frame.SetPixelFormat(&mut format)?;
            frame.WriteSource(&source, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()
        };
        save().map_err(|error| format!("{} cannot be written: {error}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_its_pixels() {
        let path = std::env::temp_dir().join(format!("livewallpaper-rs-picture-{}.png", std::process::id()));
        let picture = Picture { width: 2, height: 2, pixels: (0..16).map(|value| value * 16).collect() };
        picture.save(&path).unwrap();
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(Picture::decode(&data).unwrap(), picture);
        let small = Picture::decode_within(&data, 1).unwrap();
        assert_eq!((small.width, small.height, small.pixels.len()), (1, 1, 4));
        assert!(Picture::decode(b"not a picture").is_err());
    }
}
