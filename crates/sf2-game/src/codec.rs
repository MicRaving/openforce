// SPDX-License-Identifier: GPL-3.0-or-later
//! The binary encoding of the world's state, for OpenForce's own save format
//! (`SF2-SAVE-CODEC`, `docs/spec/SF2-SAVE.md`). It is not the original's `.sav` format.
//!
//! Every value is little-endian, floats are their bits, a sequence is a `u32` count followed by
//! the items, and a map is a sequence of pairs in strictly increasing key order. The reader never
//! panics: a count larger than the bytes that remain, a tag no variant has, text that is not
//! UTF-8 and a key out of order are all [`CodecError`]s.
//!
//! The impls live beside the types (the state is private to its modules) and are written through
//! [`codec_struct`] and [`codec_enum`], which destructure exhaustively: a field or a variant added
//! to a saved type does not compile until it is saved.

use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use std::error::Error;
use std::fmt;

/// Why a byte stream did not decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    /// The stream ended inside a value.
    Truncated,
    /// A value that cannot be: what was wrong.
    Invalid(&'static str),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("the data ends too early"),
            Self::Invalid(what) => write!(f, "invalid data: {what}"),
        }
    }
}

impl Error for CodecError {}

/// Collects the encoded bytes.
#[derive(Debug, Default)]
pub struct Writer(Vec<u8>);

impl Writer {
    /// An empty writer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Append raw bytes.
    pub fn raw(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    /// Append a value.
    pub fn put<T: Codec>(&mut self, value: &T) {
        value.put(self);
    }

    /// The bytes.
    #[must_use]
    pub fn finish(self) -> Vec<u8> {
        self.0
    }
}

/// Reads values back out of a byte slice.
#[derive(Debug)]
pub struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    /// A reader over `bytes`.
    #[must_use]
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// Bytes not yet read.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.bytes.len()
    }

    /// The next `count` bytes.
    ///
    /// # Errors
    ///
    /// [`CodecError::Truncated`] when fewer remain.
    pub fn take(&mut self, count: usize) -> Result<&'a [u8], CodecError> {
        let (head, tail) = self
            .bytes
            .split_at_checked(count)
            .ok_or(CodecError::Truncated)?;
        self.bytes = tail;
        Ok(head)
    }

    /// The next value.
    ///
    /// # Errors
    ///
    /// [`CodecError`] when the bytes do not hold one.
    pub fn get<T: Codec>(&mut self) -> Result<T, CodecError> {
        T::get(self)
    }

    /// A sequence's count. Every item takes at least one byte, so a count above the bytes that
    /// remain is damage, and is refused before anything is allocated.
    ///
    /// # Errors
    ///
    /// [`CodecError`] for a count the data cannot hold.
    pub fn count(&mut self) -> Result<usize, CodecError> {
        let count = usize::try_from(u32::get(self)?)
            .map_err(|_| CodecError::Invalid("a count too large"))?;
        if count > self.remaining() {
            return Err(CodecError::Truncated);
        }
        Ok(count)
    }
}

/// A value with an encoding.
pub trait Codec {
    /// Append the value.
    fn put(&self, w: &mut Writer);

    /// Read one value.
    ///
    /// # Errors
    ///
    /// [`CodecError`] when the bytes do not hold one.
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError>
    where
        Self: Sized;
}

macro_rules! number {
    ($($t:ty),*) => {$(
        impl Codec for $t {
            fn put(&self, w: &mut Writer) {
                w.raw(&self.to_le_bytes());
            }
            fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
                let bytes = r.take(std::mem::size_of::<$t>())?;
                Ok(<$t>::from_le_bytes(
                    bytes.try_into().map_err(|_| CodecError::Truncated)?,
                ))
            }
        }
    )*};
}

number!(u8, u16, u32, u64, i32, i64);

impl Codec for usize {
    fn put(&self, w: &mut Writer) {
        (*self as u64).put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        usize::try_from(u64::get(r)?).map_err(|_| CodecError::Invalid("an index too large"))
    }
}

impl Codec for bool {
    fn put(&self, w: &mut Writer) {
        u8::from(*self).put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        match u8::get(r)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(CodecError::Invalid("a flag that is neither 0 nor 1")),
        }
    }
}

impl Codec for f32 {
    fn put(&self, w: &mut Writer) {
        self.to_bits().put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        Ok(f32::from_bits(u32::get(r)?))
    }
}

impl Codec for f64 {
    fn put(&self, w: &mut Writer) {
        self.to_bits().put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        Ok(f64::from_bits(u64::get(r)?))
    }
}

fn put_count(w: &mut Writer, count: usize) {
    // A world never holds 4 billion of anything; saturating keeps the writer total.
    u32::try_from(count).unwrap_or(u32::MAX).put(w);
}

impl Codec for String {
    fn put(&self, w: &mut Writer) {
        put_count(w, self.len());
        w.raw(self.as_bytes());
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        let count = r.count()?;
        let bytes = r.take(count)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| CodecError::Invalid("text that is not UTF-8"))
    }
}

impl<T: Codec> Codec for Option<T> {
    fn put(&self, w: &mut Writer) {
        match self {
            None => 0u8.put(w),
            Some(value) => {
                1u8.put(w);
                value.put(w);
            }
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        match u8::get(r)? {
            0 => Ok(None),
            1 => Ok(Some(T::get(r)?)),
            _ => Err(CodecError::Invalid("an option tag")),
        }
    }
}

/// The largest capacity reserved from a count before the items are read.
const RESERVE: usize = 1024;

impl<T: Codec> Codec for Vec<T> {
    fn put(&self, w: &mut Writer) {
        put_count(w, self.len());
        for item in self {
            item.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        let count = r.count()?;
        let mut out = Vec::with_capacity(count.min(RESERVE));
        for _ in 0..count {
            out.push(T::get(r)?);
        }
        Ok(out)
    }
}

impl<T: Codec> Codec for VecDeque<T> {
    fn put(&self, w: &mut Writer) {
        put_count(w, self.len());
        for item in self {
            item.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        Ok(Vec::<T>::get(r)?.into())
    }
}

/// A heap is written as its items in ascending order, so equal heaps encode equally.
impl<T: Codec + Ord + Clone> Codec for BinaryHeap<T> {
    fn put(&self, w: &mut Writer) {
        let sorted = self.clone().into_sorted_vec();
        sorted.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        Ok(Vec::<T>::get(r)?.into())
    }
}

impl<T: Codec + Ord> Codec for std::cmp::Reverse<T> {
    fn put(&self, w: &mut Writer) {
        self.0.put(w);
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        Ok(std::cmp::Reverse(T::get(r)?))
    }
}

impl<K: Codec + Ord, V: Codec> Codec for BTreeMap<K, V> {
    fn put(&self, w: &mut Writer) {
        put_count(w, self.len());
        for (key, value) in self {
            key.put(w);
            value.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        let count = r.count()?;
        let mut out = BTreeMap::new();
        for _ in 0..count {
            let key = K::get(r)?;
            if out.last_key_value().is_some_and(|(last, _)| *last >= key) {
                return Err(CodecError::Invalid("map keys out of order"));
            }
            let value = V::get(r)?;
            out.insert(key, value);
        }
        Ok(out)
    }
}

impl<T: Codec + Ord> Codec for BTreeSet<T> {
    fn put(&self, w: &mut Writer) {
        put_count(w, self.len());
        for item in self {
            item.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        let count = r.count()?;
        let mut out = BTreeSet::new();
        for _ in 0..count {
            let item = T::get(r)?;
            if out.last().is_some_and(|last| *last >= item) {
                return Err(CodecError::Invalid("set items out of order"));
            }
            out.insert(item);
        }
        Ok(out)
    }
}

impl<T: Codec + Copy + Default, const N: usize> Codec for [T; N] {
    fn put(&self, w: &mut Writer) {
        for item in self {
            item.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        let mut out = [T::default(); N];
        for slot in &mut out {
            *slot = T::get(r)?;
        }
        Ok(out)
    }
}

macro_rules! tuple {
    ($($name:ident),*) => {
        impl<$($name: Codec),*> Codec for ($($name,)*) {
            #[allow(non_snake_case)]
            fn put(&self, w: &mut Writer) {
                let ($($name,)*) = self;
                $($name.put(w);)*
            }
            fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
                Ok(($($name::get(r)?,)*))
            }
        }
    };
}

tuple!(A, B);
tuple!(A, B, C);

/// The encoding of a struct: every field, in the order listed. Listing is exhaustive.
#[macro_export]
macro_rules! codec_struct {
    ($t:ty { $($field:ident),* $(,)? }) => {
        impl $crate::codec::Codec for $t {
            fn put(&self, w: &mut $crate::codec::Writer) {
                let Self { $($field),* } = self;
                $($crate::codec::Codec::put($field, w);)*
            }
            fn get(
                r: &mut $crate::codec::Reader<'_>,
            ) -> Result<Self, $crate::codec::CodecError> {
                Ok(Self { $($field: $crate::codec::Codec::get(r)?),* })
            }
        }
    };
}

/// The encoding of an enum: a tag byte, then the variant's fields. A tuple variant lists its
/// fields by number (`Figure { 0: id }`).
#[macro_export]
macro_rules! codec_enum {
    ($t:ty { $($tag:literal => $variant:ident { $($field:tt : $bind:ident),* }),* $(,)? }) => {
        impl $crate::codec::Codec for $t {
            fn put(&self, w: &mut $crate::codec::Writer) {
                match self {
                    $(Self::$variant { $($field: $bind),* } => {
                        $crate::codec::Codec::put(&($tag as u8), w);
                        $($crate::codec::Codec::put($bind, w);)*
                    })*
                }
            }
            fn get(
                r: &mut $crate::codec::Reader<'_>,
            ) -> Result<Self, $crate::codec::CodecError> {
                let tag: u8 = $crate::codec::Codec::get(r)?;
                Ok(match tag {
                    $($tag => Self::$variant { $($field: $crate::codec::Codec::get(r)?),* },)*
                    _ => return Err($crate::codec::CodecError::Invalid(
                        concat!("an unknown variant of ", stringify!($t)),
                    )),
                })
            }
        }
    };
}

pub use crate::{codec_enum, codec_struct};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn bytes_of<T: Codec>(value: &T) -> Vec<u8> {
        let mut w = Writer::new();
        w.put(value);
        w.finish()
    }

    #[test]
    fn values_read_back_and_every_truncation_is_refused() {
        type Value = (Vec<(String, Option<f32>)>, BTreeMap<u32, [f32; 2]>, bool);
        let value: Value = (
            vec![("a".into(), Some(f32::NAN)), ("ü".into(), None)],
            BTreeMap::from([(1, [0.5, -0.0]), (7, [3.0, 4.0])]),
            true,
        );
        let bytes = bytes_of(&value);
        let back: Value = Reader::new(&bytes).get().unwrap();
        assert_eq!(bytes_of(&back), bytes, "bit exact, NaN and -0.0 included");
        for cut in 0..bytes.len() {
            assert!(
                Reader::new(&bytes[..cut]).get::<Value>().is_err(),
                "cut {cut}"
            );
        }
    }

    #[test]
    fn a_huge_count_is_refused_before_it_allocates() {
        let bytes = u32::MAX.to_le_bytes();
        assert_eq!(
            Reader::new(&bytes).get::<Vec<u8>>(),
            Err(CodecError::Truncated)
        );
    }

    #[test]
    fn bad_flags_tags_and_key_order_are_errors() {
        assert!(Reader::new(&[2]).get::<bool>().is_err());
        assert!(Reader::new(&[2]).get::<Option<u8>>().is_err());
        let unordered = bytes_of(&vec![(2u8, 0u8), (1u8, 0u8)]);
        assert!(Reader::new(&unordered).get::<BTreeMap<u8, u8>>().is_err());
    }
}
