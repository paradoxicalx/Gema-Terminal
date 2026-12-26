/*
Copyright (c) 2016  whitequark <whitequark@whitequark.org>
Permission is hereby granted, free of charge, to any
person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the
Software without restriction, including without
limitation the rights to use, copy, modify, merge,
publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software
is furnished to do so, subject to the following
conditions:
The above copyright notice and this permission notice
shall be included in all copies or substantial portions
of the Software.
THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF
ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED
TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A
PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT
SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY
CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR
IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
*/

use std::io::{Read, Result};

/// How much is inflated at once. Pixels are read a few bytes at a time, and
/// entering the decompressor costs far more than copying those bytes.
const BLOCK: usize = 16 * 1024;

/// Reads the inflated contents of one rect. The zlib stream itself continues
/// over many rects, so [`ZlibReader::into_inner`] hands the decompressor back.
pub struct ZlibReader<'a> {
    decompressor: flate2::Decompress,
    input: &'a [u8],
    /// Inflated bytes; those from `start` to `end` were not read yet.
    block: Vec<u8>,
    start: usize,
    end: usize,
    #[cfg(test)]
    inflate_calls: usize,
}

impl<'a> ZlibReader<'a> {
    pub fn new(decompressor: flate2::Decompress, input: &'a [u8]) -> ZlibReader<'a> {
        ZlibReader {
            decompressor,
            input,
            block: vec![0; BLOCK],
            start: 0,
            end: 0,
            #[cfg(test)]
            inflate_calls: 0,
        }
    }

    /// Fails when the rect held more data than was read: it would otherwise be
    /// mistaken for the beginning of the next rect.
    pub fn into_inner(mut self) -> Result<flate2::Decompress> {
        // Also consumes the end-of-block marker that may follow the last byte.
        if self.start == self.end {
            self.refill()?;
        }
        if self.start == self.end && self.input.is_empty() {
            Ok(self.decompressor)
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "leftover zlib byte data",
            ))
        }
    }

    #[inline]
    pub fn read_u8(&mut self) -> Result<u8> {
        let mut buf = [0; 1];
        self.read_exact(&mut buf)?;
        Ok(buf[0])
    }

    /// Inflates the next block. It stays empty at the end of the input.
    fn refill(&mut self) -> Result<()> {
        #[cfg(test)]
        {
            self.inflate_calls += 1;
        }
        let in_before = self.decompressor.total_in();
        let out_before = self.decompressor.total_out();
        let result = self.decompressor.decompress(
            self.input,
            &mut self.block,
            flate2::FlushDecompress::None,
        );
        let consumed = (self.decompressor.total_in() - in_before) as usize;
        let produced = (self.decompressor.total_out() - out_before) as usize;

        self.input = &self.input[consumed..];
        self.start = 0;
        self.end = 0;
        match result {
            Ok(flate2::Status::Ok) => {
                self.end = produced;
                Ok(())
            }
            Ok(flate2::Status::BufError) => Ok(()),
            Err(error) => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
            Ok(flate2::Status::StreamEnd) => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "zlib stream end",
            )),
        }
    }
}

impl Read for ZlibReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> Result<usize> {
        if self.start == self.end {
            self.refill()?;
        }
        let count = output.len().min(self.end - self.start);
        output[..count].copy_from_slice(&self.block[self.start..self.start + count]);
        self.start += count;
        Ok(count)
    }

    #[inline]
    fn read_exact(&mut self, mut output: &mut [u8]) -> Result<()> {
        // Nearly every read is a few bytes that are already in the block.
        if let Some(ready) = self.block[self.start..self.end].get(..output.len()) {
            output.copy_from_slice(ready);
            self.start += output.len();
            return Ok(());
        }
        while !output.is_empty() {
            let count = self.read(output)?;
            if count == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            output = &mut output[count..];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, Decompress, FlushCompress};

    fn noise(len: usize, seed: u32) -> Vec<u8> {
        let mut state = seed;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8 & 0x3f
        };
        (0..len).map(|_| next()).collect()
    }

    /// One rect of a persistent stream, ended with a sync flush like servers do.
    fn deflate(compressor: &mut Compress, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() * 2 + 1024);
        compressor
            .compress_vec(data, &mut out, FlushCompress::Sync)
            .unwrap();
        out
    }

    #[test]
    fn small_reads_do_not_each_call_the_decompressor() {
        let data = noise(64 * 64 * 3, 1);
        let packed = deflate(&mut Compress::new(Compression::default(), true), &data);
        let mut reader = ZlibReader::new(Decompress::new(true), &packed);
        let mut pixel = [0; 3];
        for expected in data.chunks(3) {
            reader.read_exact(&mut pixel).unwrap();
            assert_eq!(pixel, expected);
        }
        assert!(reader.inflate_calls < 10, "{} calls", reader.inflate_calls);
        reader.into_inner().unwrap();
    }

    #[test]
    fn one_stream_continues_across_rects_of_any_size_and_read_length() {
        let mut compressor = Compress::new(Compression::default(), true);
        let mut decompressor = Decompress::new(true);
        for (n, len) in [1, 16_383, 16_384, 16_385, 32_768, 100_003, 5]
            .into_iter()
            .enumerate()
        {
            let data = noise(len, n as u32);
            let packed = deflate(&mut compressor, &data);
            let mut reader = ZlibReader::new(decompressor, &packed);
            let mut out = Vec::new();
            for step in [1usize, 3, 4, 777, 20_000].into_iter().cycle() {
                let mut part = vec![0; step.min(len - out.len())];
                reader.read_exact(&mut part).unwrap();
                out.extend(part);
                if out.len() == len {
                    break;
                }
            }
            assert!(out == data, "rect {n} differs");
            decompressor = reader.into_inner().unwrap();
        }
    }

    #[test]
    fn too_much_or_too_little_data_is_an_error() {
        let data = noise(5_000, 3);
        let packed = deflate(&mut Compress::new(Compression::default(), true), &data);
        let mut reader = ZlibReader::new(Decompress::new(true), &packed);
        reader.read_exact(&mut vec![0; 4_999]).unwrap();
        assert!(reader.into_inner().is_err(), "a byte was left over");

        let mut reader = ZlibReader::new(Decompress::new(true), &packed);
        assert!(reader.read_exact(&mut vec![0; 5_001]).is_err());
        let mut reader = ZlibReader::new(Decompress::new(true), &[0xff; 64]);
        assert!(reader.read_u8().is_err());
    }
}
