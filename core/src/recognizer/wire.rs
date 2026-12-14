//! The shared private wire foundation of the recognizer's artifact formats.
//!
//! Two deployed formats travel over this wire: the PYGRUN plan envelope owned by
//! the parent module and the PYGSAN scanner-table envelope owned by
//! [`scanner`](super::scanner). Each keeps its own magic, section identity, payload
//! layout and canonicalization rules, because those are format semantics; what they
//! share is the *uninterpreted* layer beneath both: the bounds-checking byte cursor,
//! the checked writer, and the three allocation/count bounds those two codecs
//! enforce in the same way. Sharing only that layer is the point — an earlier layout
//! had the scanner codec reach into the plan module for these primitives, which made
//! the second format a client of the first format's owner instead of a sibling.
//!
//! Two things deliberately do not live here:
//!
//! - **Framing.** `frame_envelope`/`DecodedEnvelope` (PYGRUN) and
//!   `frame_scanner_envelope` (PYGSAN) name a magic, a version, a backend tag and a
//!   section identity. They are format owners and stay with their formats.
//! - **The reported error type.** [`ArtifactError`] is public API whose variants name
//!   the plan envelope (`InvalidMagic`, `WrongSection`, `InvalidPlan(PlanValidationError)`,
//!   `TrailingBytes`), so the envelope owner keeps it. The primitives here produce only
//!   the structural subset — `Truncated`, `InvalidLength`, `TooLarge`, `InvalidUtf8`,
//!   `InvalidTag` — and the scanner codec maps them into its own typed answer.
//!
//! Plan-layout-specific writer/reader operations (the PLAN payload length offset and
//! the plan's symbol encoding) are inherent impls in the parent module for the same
//! reason: the wire layer must not learn what a plan is.

use super::ArtifactError;

pub(in crate::recognizer) const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;
// Counts alone are not a memory bound: a tiny artifact can request many
// zero-length strings, each consuming a String slot in a Vec's backing array.
pub(in crate::recognizer) const MAX_DECODED_ALLOCATION_BYTES: usize = 64 * 1024 * 1024;
pub(in crate::recognizer) const MAX_ITEMS: usize = 1_000_000;

pub(in crate::recognizer) struct Writer(Vec<u8>);
impl Writer {
	pub(in crate::recognizer) fn u8(&mut self, n: u8) { self.0.push(n); }
	pub(in crate::recognizer) fn u16(&mut self, n: u16) { self.0.extend_from_slice(&n.to_le_bytes()); }
	pub(in crate::recognizer) fn u32(&mut self, n: u32) { self.0.extend_from_slice(&n.to_le_bytes()); }
	pub(in crate::recognizer) fn count(&mut self, n: usize) -> Result<(), ArtifactError> {
		if n > MAX_ITEMS {
			return Err(ArtifactError::TooLarge);
		}
		self.u32(u32::try_from(n).map_err(|_| ArtifactError::TooLarge)?);
		Ok(())
	}
	pub(in crate::recognizer) fn string(&mut self, s: &str) -> Result<(), ArtifactError> {
		self.count(s.len())?;
		self.0.extend_from_slice(s.as_bytes());
		Ok(())
	}
	pub(in crate::recognizer) fn strings(&mut self, ss: &[String]) -> Result<(), ArtifactError> {
		self.count(ss.len())?;
		for s in ss {
			self.string(s)?;
		}
		Ok(())
	}
	pub(in crate::recognizer) fn words(&mut self, values: &[u32]) -> Result<(), ArtifactError> {
		self.count(values.len())?;
		for &value in values {
			self.u32(value);
		}
		Ok(())
	}
	pub(in crate::recognizer) fn option_u32(&mut self, value: Option<u32>) {
		match value {
			Some(value) => {
				self.u8(1);
				self.u32(value);
			}
			None => self.u8(0),
		}
	}
}

pub(in crate::recognizer) struct Reader<'a> {
	bytes: &'a [u8],
	pos: usize,
	allocated_bytes: usize,
}
impl<'a> Reader<'a> {
	pub(in crate::recognizer) fn take(&mut self, n: usize) -> Result<&'a [u8], ArtifactError> {
		let end = self.pos.checked_add(n).ok_or(ArtifactError::InvalidLength)?;
		if end > self.bytes.len() {
			return Err(ArtifactError::Truncated);
		}
		let out = &self.bytes[self.pos..end];
		self.pos = end;
		Ok(out)
	}
	pub(in crate::recognizer) fn u8(&mut self) -> Result<u8, ArtifactError> { Ok(self.take(1)?[0]) }
	pub(in crate::recognizer) fn u16(&mut self) -> Result<u16, ArtifactError> {
		Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
	}
	pub(in crate::recognizer) fn u32(&mut self) -> Result<u32, ArtifactError> {
		Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
	}
	pub(in crate::recognizer) fn bool(&mut self) -> Result<bool, ArtifactError> {
		match self.u8()? {
			0 => Ok(false),
			1 => Ok(true),
			n => Err(ArtifactError::InvalidTag(n)),
		}
	}
	pub(in crate::recognizer) fn count(&mut self) -> Result<usize, ArtifactError> {
		let n = self.u32()? as usize;
		if n > MAX_ITEMS { Err(ArtifactError::TooLarge) } else { Ok(n) }
	}
	pub(in crate::recognizer) fn charge(&mut self, bytes: usize) -> Result<(), ArtifactError> {
		let total = self.allocated_bytes.checked_add(bytes).ok_or(ArtifactError::TooLarge)?;
		if total > MAX_DECODED_ALLOCATION_BYTES {
			return Err(ArtifactError::TooLarge);
		}
		self.allocated_bytes = total;
		Ok(())
	}
	pub(in crate::recognizer) fn vector<T>(&mut self) -> Result<(Vec<T>, usize), ArtifactError> {
		let count = self.count()?;
		let requested = count.checked_mul(std::mem::size_of::<T>()).ok_or(ArtifactError::TooLarge)?;
		if self.allocated_bytes.checked_add(requested).ok_or(ArtifactError::TooLarge)?
			> MAX_DECODED_ALLOCATION_BYTES
		{
			return Err(ArtifactError::TooLarge);
		}
		let mut values = Vec::new();
		values.try_reserve_exact(count).map_err(|_| ArtifactError::TooLarge)?;
		let actual =
			values.capacity().checked_mul(std::mem::size_of::<T>()).ok_or(ArtifactError::TooLarge)?;
		self.charge(actual)?;
		Ok((values, count))
	}
	pub(in crate::recognizer) fn string(&mut self) -> Result<String, ArtifactError> {
		let n = self.count()?;
		if self.allocated_bytes.checked_add(n).ok_or(ArtifactError::TooLarge)?
			> MAX_DECODED_ALLOCATION_BYTES
		{
			return Err(ArtifactError::TooLarge);
		}
		let text = std::str::from_utf8(self.take(n)?).map_err(|_| ArtifactError::InvalidUtf8)?;
		let mut value = String::new();
		value.try_reserve_exact(n).map_err(|_| ArtifactError::TooLarge)?;
		self.charge(value.capacity())?;
		value.push_str(text);
		Ok(value)
	}
	pub(in crate::recognizer) fn strings(&mut self) -> Result<Vec<String>, ArtifactError> {
		let (mut out, n) = self.vector::<String>()?;
		for _ in 0..n {
			out.push(self.string()?);
		}
		Ok(out)
	}
	pub(in crate::recognizer) fn words(&mut self) -> Result<Vec<u32>, ArtifactError> {
		let (mut out, n) = self.vector::<u32>()?;
		for _ in 0..n {
			out.push(self.u32()?);
		}
		Ok(out)
	}
	pub(in crate::recognizer) fn option_u32(&mut self) -> Result<Option<u32>, ArtifactError> {
		match self.u8()? {
			0 => Ok(None),
			1 => Ok(Some(self.u32()?)),
			tag => Err(ArtifactError::InvalidTag(tag)),
		}
	}
}

// The wire primitives are constructed from a fresh buffer or a borrowed slice by the
// two format owners; keeping the constructors here rather than exposing the fields
// means a format can never bypass the bounds accounting by moving a cursor by hand.
impl Writer {
	/// Starts an empty artifact buffer.
	pub(in crate::recognizer) fn new() -> Self {
		Self(Vec::new())
	}

	/// Starts a buffer sized for a format owner that already knows the payload size.
	/// The capacity is an optimization only: the byte bound is still enforced by the
	/// owner's post-append length check, never by the allocation.
	pub(in crate::recognizer) fn with_capacity(capacity: usize) -> Self {
		Self(Vec::with_capacity(capacity))
	}

	/// Bytes appended so far.
	pub(in crate::recognizer) fn len(&self) -> usize {
		self.0.len()
	}

	/// Appends raw bytes the format owner has already serialized itself (a magic, a
	/// finished payload slice). Length is not bounded here: the bound is a format
	/// decision, applied by the owner against this length after appending.
	pub(in crate::recognizer) fn extend_from_slice(&mut self, bytes: &[u8]) {
		self.0.extend_from_slice(bytes);
	}

	/// Takes the finished bytes, consuming the writer.
	pub(in crate::recognizer) fn into_bytes(self) -> Vec<u8> {
		self.0
	}
}

impl<'a> Reader<'a> {
	/// Opens a cursor over the exact byte slice a format owner wants decoded; the
	/// cursor never owns bytes, so a decoded value cannot outlive the buffer.
	pub(in crate::recognizer) fn new(bytes: &'a [u8]) -> Self {
		Self { bytes, pos: 0, allocated_bytes: 0 }
	}

	/// Bytes not yet consumed, used by the format owners for their own
	/// trailing-section and exact-length checks.
	pub(in crate::recognizer) fn remaining(&self) -> usize {
		self.bytes.len() - self.pos
	}

	/// Absolute offset of the cursor inside the decoded slice, so a format owner can
	/// locate a section it is about to read from the raw buffer instead of re-walking
	/// the wire.
	pub(in crate::recognizer) fn position(&self) -> usize {
		self.pos
	}
}
