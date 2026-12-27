//! H.264 from Windows' own encoder (Media Foundation), for the phone as a second monitor (ADR-075).

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{E_FAIL, VARIANT_TRUE};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264EncoderMFT, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFMediaType,
    IMFSample, IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE,
    MF_MT_SUBTYPE, MF_VERSION, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video,
    MFSTARTUP_LITE, MFShutdown, MFStartup, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_OUTPUT_DATA_BUFFER, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    eAVEncH264VProfile_Base,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_UI4};
use windows::core::{GUID, Interface, Result};

/// COM and Media Foundation for one thread; ends after everything made with it.
struct Runtime;

impl Runtime {
    fn start() -> Result<Runtime> {
        // SAFETY: undone in Drop, on the same thread (Encoder is not Send).
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                CoUninitialize();
                return Err(e);
            }
        }
        Ok(Runtime)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: undoes `start`.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub struct Encoder {
    transform: IMFTransform,
    w: usize,
    h: usize,
    fps: u32,
    frames: i64,
    /// The stream's parameters are still to be sent.
    first: bool,
    // Last: dropped after `transform`.
    _runtime: Runtime,
}

fn video(subtype: &GUID, w: u32, h: u32, fps: u32) -> Result<IMFMediaType> {
    // SAFETY: plain calls on an object made here.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, u64::from(w) << 32 | u64::from(h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, u64::from(fps) << 32 | 1)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(t)
    }
}

/// BGRA to NV12 (BT.709, video range), what the encoder takes. Width and height are even.
fn nv12(bgra: &[u8], w: usize, h: usize, out: &mut [u8]) {
    let (luma, chroma) = out.split_at_mut(w * h);
    let bgr = |p: &[u8]| (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
    for (row, line) in bgra.chunks_exact(w * 4).zip(luma.chunks_exact_mut(w)) {
        for (p, y) in row.as_chunks::<4>().0.iter().zip(line) {
            let (b, g, r) = bgr(p);
            *y = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16) as u8;
        }
    }
    for (rows, line) in bgra.chunks_exact(w * 8).zip(chroma.chunks_exact_mut(w)) {
        let (top, bottom) = rows.split_at(w * 4);
        for ((t, u), uv) in top.as_chunks::<8>().0.iter().zip(bottom.as_chunks::<8>().0).zip(line.as_chunks_mut::<2>().0) {
            let (mut b, mut g, mut r) = (0, 0, 0);
            for p in [&t[..4], &t[4..], &u[..4], &u[4..]] {
                let c = bgr(p);
                (b, g, r) = (b + c.0, g + c.1, r + c.2);
            }
            uv[0] = (((-26 * r - 86 * g + 112 * b + 512) >> 10) + 128) as u8;
            uv[1] = (((112 * r - 102 * g - 10 * b + 512) >> 10) + 128) as u8;
        }
    }
}

/// Whether an H.264 stream has its parameters (a unit of type 7) in it.
fn has_parameters(h264: &[u8]) -> bool {
    h264.windows(4).any(|u| u[..3] == [0, 0, 1] && u[3] & 31 == 7)
}

impl Encoder {
    /// Width and height must be even.
    pub fn new(w: u32, h: u32, fps: u32) -> std::result::Result<Encoder, String> {
        Self::make(w, h, fps).map_err(|e| format!("Windows' video encoder: {}", e.message()))
    }

    fn make(w: u32, h: u32, fps: u32) -> Result<Encoder> {
        let runtime = Runtime::start()?;
        // SAFETY: COM calls on objects made here; the variants hold plain numbers.
        let transform = unsafe {
            let t: IMFTransform = CoCreateInstance(&CLSID_MSH264EncoderMFT, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(api) = t.cast::<ICodecAPI>() {
                // Without these it still works, later or with rarer whole pictures.
                let mut yes = VARIANT::default();
                (*yes.Anonymous.Anonymous).vt = VT_BOOL;
                (*yes.Anonymous.Anonymous).Anonymous.boolVal = VARIANT_TRUE;
                let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &yes);
                let mut gop = VARIANT::default();
                (*gop.Anonymous.Anonymous).vt = VT_UI4;
                (*gop.Anonymous.Anonymous).Anonymous.ulVal = fps * 2;
                let _ = api.SetValue(&CODECAPI_AVEncMPVGOPSize, &gop);
            }
            let out = video(&MFVideoFormat_H264, w, h, fps)?;
            // 8 Mbit/s at 1080p, for text.
            out.SetUINT32(&MF_MT_AVG_BITRATE, w * h * 4)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
            t.SetOutputType(0, &out, 0)?;
            t.SetInputType(0, &video(&MFVideoFormat_NV12, w, h, fps)?, 0)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            t
        };
        Ok(Encoder { transform, w: w as usize, h: h as usize, fps, frames: 0, first: true, _runtime: runtime })
    }

    /// One picture in, and what the encoder has ready.
    pub fn encode(&mut self, bgra: &[u8]) -> std::result::Result<Vec<u8>, String> {
        self.step(bgra).map_err(|e| format!("Windows' video encoder: {}", e.message()))
    }

    fn step(&mut self, bgra: &[u8]) -> Result<Vec<u8>> {
        assert_eq!(bgra.len(), self.w * self.h * 4);
        let long = 10_000_000 / i64::from(self.fps);
        let mut out = Vec::new();
        // SAFETY: each buffer is used only while locked and within the size it was made with.
        unsafe {
            let sample = sample(self.w * self.h * 3 / 2, |b| nv12(bgra, self.w, self.h, b))?;
            sample.SetSampleTime(self.frames * long)?;
            sample.SetSampleDuration(long)?;
            self.frames += 1;
            self.transform.ProcessInput(0, &sample, 0)?;
            let size = self.transform.GetOutputStreamInfo(0)?.cbSize as usize;
            loop {
                let mut data = [MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(Some(self::sample(size.max(1 << 16), |_| ())?)),
                    ..Default::default()
                }];
                let mut status = 0;
                let done = self.transform.ProcessOutput(0, &mut data, &mut status);
                let [MFT_OUTPUT_DATA_BUFFER { pSample, pEvents, .. }] = data;
                drop(ManuallyDrop::into_inner(pEvents));
                let made = ManuallyDrop::into_inner(pSample);
                match done {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                    r => r?,
                }
                let buffer = made.ok_or(E_FAIL)?.ConvertToContiguousBuffer()?;
                let (mut p, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut p, None, Some(&mut len))?;
                out.extend_from_slice(std::slice::from_raw_parts(p, len as usize));
                buffer.Unlock()?;
            }
            if self.first && !out.is_empty() {
                self.first = false;
                if !has_parameters(&out) {
                    let t = self.transform.GetOutputCurrentType(0)?;
                    let mut header = vec![0; t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)? as usize];
                    t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)?;
                    out.splice(0..0, header);
                }
            }
        }
        Ok(out)
    }
}

/// A sample with one buffer of this size, filled by `fill`.
fn sample(size: usize, fill: impl FnOnce(&mut [u8])) -> Result<IMFSample> {
    // SAFETY: the buffer has `size` bytes and is written only while locked.
    unsafe {
        let buffer = MFCreateMemoryBuffer(size as u32)?;
        let mut p = std::ptr::null_mut();
        buffer.Lock(&mut p, None, None)?;
        // Its memory comes uninitialised.
        p.write_bytes(0, size);
        fill(std::slice::from_raw_parts_mut(p, size));
        buffer.Unlock()?;
        buffer.SetCurrentLength(size as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buffer)?;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_for_the_encoder() {
        for (bgra, want) in [
            ([0, 0, 0, 255], [16, 128, 128]),
            ([255, 255, 255, 255], [235, 128, 128]),
            ([0, 0, 255, 255], [63, 102, 240]),
            ([255, 0, 0, 255], [32, 240, 118]),
        ] {
            let mut out = [0; 12];
            nv12(&bgra.repeat(8), 4, 2, &mut out);
            assert_eq!(out[..8], [want[0]; 8]);
            assert_eq!(out[8..], [want[1], want[2], want[1], want[2]], "{bgra:?}");
        }
    }

    #[test]
    fn finds_the_parameters() {
        assert!(has_parameters(&[0, 0, 0, 1, 0x67, 1]));
        assert!(!has_parameters(&[0, 0, 0, 1, 0x65, 7]));
    }

    /// Windows without the encoder (N editions, Wine without GStreamer) says so instead.
    #[test]
    fn a_stream_starts_with_its_parameters() {
        let mut e = match Encoder::new(640, 360, 30) {
            Ok(e) => e,
            Err(why) => return println!("skipped: {why}"),
        };
        let mut out = Vec::new();
        for i in 0..60u8 {
            out.extend(e.encode(&[i * 4, 90, 200, 255].repeat(640 * 360)).unwrap());
        }
        assert!(has_parameters(&out[..out.len().min(64)]), "{} bytes", out.len());
        if let Some(to) = std::env::var_os("KNIT_H264") {
            std::fs::write(to, &out).unwrap();
        }
    }
}
