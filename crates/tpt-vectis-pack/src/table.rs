// SPDX-License-Identifier: MIT OR Apache-2.0
//! Table bodies: an ordered list of named byte blobs.
//!
//! Encoding (all little-endian): `u32 count`, then per entry `u32 name_len, name bytes
//! (UTF-8), u64 data_len, data bytes`. Decoding rejects duplicates, truncation, and
//! trailing bytes.

use crate::PackError;

/// A named, ordered collection of byte blobs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    entries: Vec<(String, Vec<u8>)>,
}

impl Table {
    /// Empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append an entry. Names must be unique and non-empty.
    pub fn push(
        &mut self,
        name: impl Into<String>,
        data: impl Into<Vec<u8>>,
    ) -> Result<(), PackError> {
        let name = name.into();
        if name.is_empty() {
            return Err(PackError::BadTable("entry name is empty".into()));
        }
        if self.get(&name).is_some() {
            return Err(PackError::BadTable(format!("duplicate entry `{name}`")));
        }
        self.entries.push((name, data.into()));
        Ok(())
    }

    /// Look up an entry by name.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| d.as_slice())
    }

    /// Entries in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.entries.iter().map(|(n, d)| (n.as_str(), d.as_slice()))
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Serialize to the canonical byte form.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (name, data) in &self.entries {
            out.extend_from_slice(&(name.len() as u32).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&(data.len() as u64).to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    /// Parse the canonical byte form.
    pub fn decode(bytes: &[u8]) -> Result<Self, PackError> {
        let mut cur = Cursor { bytes, pos: 0 };
        let count = cur.u32()?;
        let mut table = Table::new();
        for _ in 0..count {
            let name_len = cur.u32()? as usize;
            let name = std::str::from_utf8(cur.take(name_len)?)
                .map_err(|_| PackError::BadTable("entry name is not UTF-8".into()))?
                .to_owned();
            let data_len = cur.u64()?;
            let data_len = usize::try_from(data_len)
                .map_err(|_| PackError::BadTable("entry length exceeds address space".into()))?;
            let data = cur.take(data_len)?.to_vec();
            table.push(name, data)?;
        }
        if cur.pos != bytes.len() {
            return Err(PackError::BadTable(
                "trailing bytes after last entry".into(),
            ));
        }
        Ok(table)
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], PackError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| PackError::BadTable("entry runs past the end of the table".into()))?;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32, PackError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, PackError> {
        let b = self.take(8)?;
        let mut arr = [0u8; 8];
        arr.copy_from_slice(b);
        Ok(u64::from_le_bytes(arr))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_preserves_order_and_bytes() {
        let mut t = Table::new();
        t.push("b", vec![1, 2, 3]).unwrap();
        t.push("a", Vec::new()).unwrap();
        let decoded = Table::decode(&t.encode()).unwrap();
        assert_eq!(decoded, t);
        let names: Vec<&str> = decoded.iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["b", "a"]);
    }

    #[test]
    fn duplicates_and_trailing_bytes_are_rejected() {
        let mut t = Table::new();
        t.push("x", vec![0]).unwrap();
        assert!(t.push("x", vec![1]).is_err());

        let mut bytes = t.encode();
        bytes.push(0);
        assert!(Table::decode(&bytes).is_err());
    }

    #[test]
    fn truncated_tables_never_panic() {
        let mut t = Table::new();
        t.push("name", vec![9; 20]).unwrap();
        let bytes = t.encode();
        for cut in 0..bytes.len() {
            assert!(Table::decode(&bytes[..cut]).is_err(), "cut at {cut}");
        }
    }
}
