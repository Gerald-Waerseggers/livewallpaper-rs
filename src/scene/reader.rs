//! Reads the numbers and texts in the binary files of a scene. Everything in them is little-endian.

use crate::Result;

pub struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    pub fn position(&self) -> usize {
        self.at
    }

    pub fn seek(&mut self, to: usize) -> Result<()> {
        if to > self.data.len() {
            return Err(format!("the file ends before byte {to}"));
        }
        self.at = to;
        Ok(())
    }

    pub fn left(&self) -> usize {
        self.data.len() - self.at
    }

    pub fn bytes(&mut self, count: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(count).filter(|&end| end <= self.data.len());
        let end =
            end.ok_or_else(|| format!("the file ends at byte {}, inside a part of {count} bytes", self.data.len()))?;
        let bytes = &self.data[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.bytes(N).map(|bytes| bytes.try_into().expect("bytes() returns as many as asked"))
    }

    pub fn u8(&mut self) -> Result<u8> {
        self.array().map(|[byte]| byte)
    }

    pub fn u16(&mut self) -> Result<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Result<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn i32(&mut self) -> Result<i32> {
        self.array().map(i32::from_le_bytes)
    }

    pub fn f32(&mut self) -> Result<f32> {
        self.array().map(f32::from_le_bytes)
    }

    pub fn floats<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut values = [0.0; N];
        for value in &mut values {
            *value = self.f32()?;
        }
        Ok(values)
    }

    /// A count that is about to be used to reserve memory: refuses one that the rest of the file cannot hold.
    pub fn count(&mut self, smallest_item: usize) -> Result<usize> {
        let count = self.u32()? as usize;
        if count.saturating_mul(smallest_item) > self.left() {
            return Err(format!("the file says it has {count} parts, more than fit in it"));
        }
        Ok(count)
    }

    /// Text with a zero byte at the end.
    pub fn text(&mut self) -> Result<&'a str> {
        let rest = &self.data[self.at..];
        let length = rest.iter().position(|&byte| byte == 0).ok_or("a text in the file has no end")?;
        self.at += length + 1;
        std::str::from_utf8(&rest[..length]).map_err(|_| "a text in the file is not UTF-8".to_owned())
    }

    /// Text with its length in front of it.
    pub fn sized_text(&mut self) -> Result<String> {
        let length = self.count(1)?;
        Ok(String::from_utf8_lossy(self.bytes(length)?).into_owned())
    }

    /// The mark in front of a part of a file, such as `TEXB0003`. Returns its number, or an error for another mark.
    pub fn mark(&mut self, name: &str) -> Result<u32> {
        let at = self.at;
        let mark = self.text()?;
        let number = mark.strip_prefix(name).and_then(|number| number.parse().ok());
        number.ok_or_else(|| format!("expected {name} at byte {at}, but found {mark:?}"))
    }
}
