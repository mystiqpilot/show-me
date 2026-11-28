//! Turns a captured frame into RGBA pixels for the screen.

use std::borrow::Cow;

use anyhow::{anyhow, bail};
use egui::Color32;
use yuv::{YuvBiPlanarImage, YuvConversionMode, YuvPackedImage, YuvRange, YuvStandardMatrix};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::capture::{PixFmt, RawFrame};

pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<Color32>,
}

pub fn decode(frame: &RawFrame) -> anyhow::Result<Picture> {
    if frame.fmt == PixFmt::Mjpeg {
        return decode_jpeg(&frame.data);
    }

    let (w, h) = (frame.width as usize, frame.height as usize);
    let need = frame.fmt.frame_bytes(frame.width, frame.height).unwrap_or(0);
    if w == 0 || h == 0 || frame.data.len() < need {
        bail!("short frame: {} of {need} bytes", frame.data.len());
    }
    let data = &frame.data[..need];
    let mut pixels = vec![Color32::BLACK; w * h];
    let out: &mut [u8] = bytemuck::cast_slice_mut(&mut pixels);
    let stride = frame.width * 4;
    // Standard definition video is BT.601, everything larger BT.709.
    let matrix = if h > 576 { YuvStandardMatrix::Bt709 } else { YuvStandardMatrix::Bt601 };
    let range = YuvRange::Limited;

    let result = match frame.fmt {
        PixFmt::Yuyv | PixFmt::Uyvy => {
            let image = YuvPackedImage {
                yuy: data,
                yuy_stride: frame.width * 2,
                width: frame.width,
                height: frame.height,
            };
            if frame.fmt == PixFmt::Yuyv {
                yuv::yuyv422_to_rgba(&image, out, stride, range, matrix)
            } else {
                yuv::uyvy422_to_rgba(&image, out, stride, range, matrix)
            }
        }
        PixFmt::Nv12 => {
            let image = YuvBiPlanarImage {
                y_plane: &data[..w * h],
                y_stride: frame.width,
                uv_plane: &data[w * h..],
                uv_stride: frame.width,
                width: frame.width,
                height: frame.height,
            };
            yuv::yuv_nv12_to_rgba(&image, out, stride, range, matrix, YuvConversionMode::Balanced)
        }
        PixFmt::Mjpeg => unreachable!(),
    };
    result.map_err(|e| anyhow!("colour conversion failed: {e:?}"))?;
    Ok(Picture { width: w, height: h, pixels })
}

fn jpeg_options() -> DecoderOptions {
    DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA).set_strict_mode(false)
}

fn decode_jpeg(data: &[u8]) -> anyhow::Result<Picture> {
    let data = with_huffman_tables(data);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(&data[..]), jpeg_options());
    decoder.decode_headers().map_err(|e| anyhow!("bad JPEG header: {e:?}"))?;
    let info = decoder.info().ok_or_else(|| anyhow!("JPEG without a frame header"))?;
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 {
        bail!("empty JPEG");
    }
    let mut pixels = vec![Color32::BLACK; w * h];
    decoder
        .decode_into(bytemuck::cast_slice_mut(&mut pixels))
        .map_err(|e| anyhow!("bad JPEG data: {e:?}"))?;
    Ok(Picture { width: w, height: h, pixels })
}

/// Width and height of a JPEG without decoding the picture.
pub fn jpeg_size(data: &[u8]) -> anyhow::Result<(u32, u32)> {
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), jpeg_options());
    decoder.decode_headers().map_err(|e| anyhow!("bad JPEG header: {e:?}"))?;
    let info = decoder.info().ok_or_else(|| anyhow!("JPEG without a frame header"))?;
    Ok((info.width as u32, info.height as u32))
}

/// Position of the first start-of-scan marker and whether a Huffman table
/// came before it. `None` if the data is not a JPEG with a scan.
fn scan_header(data: &[u8]) -> Option<(usize, bool)> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut pos = 2;
    let mut has_tables = false;
    while pos + 4 <= data.len() {
        if data[pos] != 0xFF {
            return None;
        }
        let marker = data[pos + 1];
        match marker {
            0xFF => {
                pos += 1; // padding
                continue;
            }
            0xDA => return Some((pos, has_tables)),
            0xC4 => has_tables = true,
            0x01 | 0xD0..=0xD8 => {
                pos += 2; // markers without a length
                continue;
            }
            _ => {}
        }
        let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        if len < 2 {
            return None;
        }
        pos += 2 + len;
    }
    None
}

/// Many UVC devices send JPEG frames without Huffman tables, as the MJPEG
/// convention allows. Such a frame gets the standard tables put in before its
/// scan, so any JPEG decoder accepts it. Other frames come back untouched.
pub fn with_huffman_tables(data: &[u8]) -> Cow<'_, [u8]> {
    match scan_header(data) {
        Some((scan, false)) => {
            let tables = standard_huffman_segment();
            let mut out = Vec::with_capacity(data.len() + tables.len());
            out.extend_from_slice(&data[..scan]);
            out.extend_from_slice(&tables);
            out.extend_from_slice(&data[scan..]);
            Cow::Owned(out)
        }
        _ => Cow::Borrowed(data),
    }
}

/// The DHT segment with the four standard tables of JPEG Annex K.3.
fn standard_huffman_segment() -> Vec<u8> {
    const DC_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
    const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
    const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D];
    const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
    const AC_LUMA_VALUES: [u8; 162] = [
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22,
        0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33,
        0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x34,
        0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55,
        0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76,
        0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96,
        0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5,
        0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4,
        0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1,
        0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
    ];
    const AC_CHROMA_VALUES: [u8; 162] = [
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13,
        0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0, 0x15, 0x62,
        0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26, 0x27, 0x28, 0x29,
        0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54,
        0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75,
        0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94,
        0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3,
        0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2,
        0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA,
        0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
    ];

    // Table class (0 = DC, 1 = AC) in the high nibble, table id in the low one.
    let tables: [(u8, &[u8; 16], &[u8]); 4] = [
        (0x00, &DC_LUMA_BITS, &DC_VALUES),
        (0x10, &AC_LUMA_BITS, &AC_LUMA_VALUES),
        (0x01, &DC_CHROMA_BITS, &DC_VALUES),
        (0x11, &AC_CHROMA_BITS, &AC_CHROMA_VALUES),
    ];
    let body: usize = tables.iter().map(|(_, bits, values)| 1 + bits.len() + values.len()).sum();
    let mut out = Vec::with_capacity(body + 4);
    out.extend_from_slice(&[0xFF, 0xC4]);
    out.extend_from_slice(&((body + 2) as u16).to_be_bytes());
    for (id, bits, values) in tables {
        out.push(id);
        out.extend_from_slice(bits);
        out.extend_from_slice(values);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const FIXTURE: &[u8] = include_bytes!("../tests/data/std_huffman.jpg");

    /// The fixture as a UVC device would send it: without its Huffman tables.
    fn without_tables(jpeg: &[u8]) -> Vec<u8> {
        let mut out = jpeg[..2].to_vec();
        let mut pos = 2;
        loop {
            let marker = jpeg[pos + 1];
            if marker == 0xDA {
                out.extend_from_slice(&jpeg[pos..]);
                return out;
            }
            let len = u16::from_be_bytes([jpeg[pos + 2], jpeg[pos + 3]]) as usize;
            if marker != 0xC4 {
                out.extend_from_slice(&jpeg[pos..pos + 2 + len]);
            }
            pos += 2 + len;
        }
    }

    #[test]
    fn frame_without_tables_decodes_to_the_same_picture() {
        let reference = decode_jpeg(FIXTURE).unwrap();
        assert_eq!((reference.width, reference.height), (64, 48));

        let stripped = without_tables(FIXTURE);
        assert!(stripped.len() < FIXTURE.len());
        assert_eq!(scan_header(&stripped).map(|s| s.1), Some(false));

        let fixed = with_huffman_tables(&stripped);
        assert!(matches!(fixed, Cow::Owned(_)));
        let picture = decode_jpeg(&stripped).unwrap();
        assert!(picture.pixels == reference.pixels);
    }

    #[test]
    fn frame_with_tables_is_left_alone() {
        assert!(matches!(with_huffman_tables(FIXTURE), Cow::Borrowed(_)));
        assert!(matches!(with_huffman_tables(b"not a jpeg"), Cow::Borrowed(_)));
    }

    #[test]
    fn standard_segment_has_the_documented_length() {
        let segment = standard_huffman_segment();
        assert_eq!(&segment[..4], &[0xFF, 0xC4, 0x01, 0xA2]);
        assert_eq!(segment.len(), 2 + 0x01A2);
    }

    fn raw(fmt: PixFmt, width: u32, height: u32, data: Vec<u8>) -> RawFrame {
        RawFrame { fmt, width, height, data, ts: Instant::now(), generation: 0 }
    }

    #[test]
    fn yuv_formats_decode_to_grey_and_white() {
        // Limited-range luma 235 with neutral chroma is white, 16 is black.
        let yuyv = raw(PixFmt::Yuyv, 4, 2, [235, 128].repeat(8));
        let picture = decode(&yuyv).unwrap();
        assert!(picture.pixels.iter().all(|p| p.r() > 250 && p.g() > 250 && p.b() > 250));

        let uyvy = raw(PixFmt::Uyvy, 4, 2, [128, 16].repeat(8));
        let picture = decode(&uyvy).unwrap();
        assert!(picture.pixels.iter().all(|p| p.r() < 5 && p.g() < 5 && p.b() < 5));

        let mut nv12 = vec![235u8; 8];
        nv12.extend_from_slice(&[128; 4]);
        let picture = decode(&raw(PixFmt::Nv12, 4, 2, nv12)).unwrap();
        assert!(picture.pixels.iter().all(|p| p.r() > 250 && p.a() == 255));
    }

    #[test]
    fn short_frame_is_an_error_not_a_panic() {
        assert!(decode(&raw(PixFmt::Yuyv, 640, 480, vec![0; 100])).is_err());
        assert!(decode(&raw(PixFmt::Mjpeg, 640, 480, vec![0xFF, 0xD8, 0xFF])).is_err());
    }
}
