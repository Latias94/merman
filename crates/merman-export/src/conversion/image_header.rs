//! Read raster dimensions while the data URL decoder streams past the payload.

pub(super) struct RasterHeader {
    prefix: [u8; 33],
    len: usize,
    jpeg: Option<JpegHeader>,
}

impl RasterHeader {
    pub(super) fn new(jpeg: bool) -> Self {
        Self {
            prefix: [0; 33],
            len: 0,
            jpeg: jpeg.then(JpegHeader::default),
        }
    }

    pub(super) fn push(&mut self, chunk: &[u8]) {
        if let Some(jpeg) = &mut self.jpeg {
            jpeg.push(chunk);
        } else {
            let count = (self.prefix.len() - self.len).min(chunk.len());
            self.prefix[self.len..self.len + count].copy_from_slice(&chunk[..count]);
            self.len += count;
        }
    }

    pub(super) fn pixels(&self) -> u64 {
        let prefix = &self.prefix[..self.len];
        match prefix {
            [
                b'\x89',
                b'P',
                b'N',
                b'G',
                b'\r',
                b'\n',
                b'\x1a',
                b'\n',
                0,
                0,
                0,
                13,
                b'I',
                b'H',
                b'D',
                b'R',
                w0,
                w1,
                w2,
                w3,
                h0,
                h1,
                h2,
                h3,
                ..,
            ] if prefix.len() == self.prefix.len() => {
                let width = u32::from_be_bytes([*w0, *w1, *w2, *w3]);
                let height = u32::from_be_bytes([*h0, *h1, *h2, *h3]);
                u64::from(width) * u64::from(height)
            }
            [
                b'G',
                b'I',
                b'F',
                b'8',
                b'7' | b'9',
                b'a',
                w0,
                w1,
                h0,
                h1,
                ..,
            ] => pixels_u16([*w0, *w1], [*h0, *h1]),
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                b'V',
                b'P',
                b'8',
                ..,
            ] => webp_pixels(prefix),
            _ => self.jpeg.as_ref().map_or(0, |jpeg| jpeg.pixels),
        }
    }
}

fn pixels_u16(width: [u8; 2], height: [u8; 2]) -> u64 {
    u64::from(u16::from_le_bytes(width)) * u64::from(u16::from_le_bytes(height))
}

fn webp_pixels(prefix: &[u8]) -> u64 {
    match (prefix.get(15), prefix.get(20..)) {
        (Some(b'X'), Some([_, _, _, _, w0, w1, w2, h0, h1, h2, ..])) => {
            let width = u32::from_le_bytes([*w0, *w1, *w2, 0]) + 1;
            let height = u32::from_le_bytes([*h0, *h1, *h2, 0]) + 1;
            u64::from(width) * u64::from(height)
        }
        (Some(b'L'), Some([0x2f, a, b, c, d, ..])) => {
            let dims = u32::from_le_bytes([*a, *b, *c, *d]);
            u64::from((dims & 0x3fff) + 1) * u64::from(((dims >> 14) & 0x3fff) + 1)
        }
        (Some(b' '), Some([_, _, _, 0x9d, 0x01, 0x2a, w0, w1, h0, h1, ..])) => {
            pixels_u16([*w0, *w1 & 0x3f], [*h0, *h1 & 0x3f])
        }
        _ => 0,
    }
}

#[derive(Default)]
struct JpegHeader {
    // SOI and ordinary markers need 2 or 4 bytes. A frame header needs 9.
    window: [u8; 9],
    len: usize,
    skip: usize,
    started: bool,
    finished: bool,
    pixels: u64,
}

impl JpegHeader {
    fn push(&mut self, mut chunk: &[u8]) {
        while !self.finished && !chunk.is_empty() {
            if self.skip != 0 {
                let count = self.skip.min(chunk.len());
                self.skip -= count;
                chunk = &chunk[count..];
                continue;
            }
            self.window[self.len] = chunk[0];
            self.len += 1;
            chunk = &chunk[1..];
            self.advance();
        }
    }

    fn advance(&mut self) {
        if self.len < 2 {
            return;
        }
        let [prefix, marker, hi, lo, _, h0, h1, w0, w1] = self.window;
        if !self.started {
            self.finished = [prefix, marker] != [0xff, 0xd8];
            self.started = true;
            self.len = 0;
            return;
        }
        if prefix != 0xff || matches!(marker, 0x00 | 0xd9 | 0xda) {
            self.finished = true;
            return;
        }
        if marker == 0xff {
            self.len = 1;
            return;
        }
        if matches!(marker, 0x01 | 0xd0..=0xd7) {
            self.len = 0;
            return;
        }
        if self.len < 4 {
            return;
        }
        let length = usize::from(u16::from_be_bytes([hi, lo]));
        if length < 2 {
            self.finished = true;
        } else if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            if length < 7 || self.len == self.window.len() {
                self.finished = true;
                if length >= 7 {
                    self.pixels = pixels_u16([w1, w0], [h1, h0]);
                }
            }
        } else {
            self.skip = length - 2;
            self.len = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_dimensions_without_retaining_raster_payloads() {
        let mut png = *b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x02\0\0\0\x03\x08\x06\0\0\0\0\0\0\0";
        let gif = b"GIF89a\x02\0\x03\0";
        let webp = b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x01\0\0\x02\0\0";
        let mut jpeg = b"\xff\xd8\xff\xe0\x10\x02".to_vec();
        jpeg.extend([0; 4096]);
        jpeg.extend(b"\xff\xc0\0\x0b\x08\0\x03\0\x02\x01\x01\x11\0");
        for (data, is_jpeg) in [
            (png.as_slice(), false),
            (gif, false),
            (webp, false),
            (&jpeg, true),
        ] {
            for chunk_size in [1, 3, 128] {
                let mut header = RasterHeader::new(is_jpeg);
                for chunk in data.chunks(chunk_size) {
                    header.push(chunk);
                }
                assert_eq!(header.pixels(), 6);
            }
        }
        png[0] = 0;
        let mut invalid = RasterHeader::new(false);
        invalid.push(&png);
        assert_eq!(invalid.pixels(), 0);
    }
}
