//! The five-byte header used by the holder and viewer streams.

use std::io;

pub(crate) const HEADER: usize = 5;

pub(crate) fn encode(tag: u8, payload: &[u8], into: &mut impl Extend<u8>) {
    into.extend([tag]);
    into.extend((payload.len() as u32).to_be_bytes());
    into.extend(payload.iter().copied());
}

#[derive(Debug, Default)]
pub(crate) struct FrameDecoder {
    buffer: Vec<u8>,
}

impl FrameDecoder {
    pub(crate) fn extend(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    pub(crate) fn next<T>(
        &mut self,
        parse: impl FnOnce(u8) -> Option<T>,
        limit: usize,
        protocol: &str,
    ) -> io::Result<Option<(T, Vec<u8>)>> {
        if self.buffer.len() < HEADER {
            return Ok(None);
        }
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
        let tag =
            parse(self.buffer[0]).ok_or_else(|| invalid(format!("unknown {protocol} frame")))?;
        let length = u32::from_be_bytes(
            self.buffer[1..HEADER]
                .try_into()
                .expect("four length bytes"),
        ) as usize;
        if length > limit {
            return Err(invalid(format!("{protocol} frame too large")));
        }
        let end = HEADER + length;
        if self.buffer.len() < end {
            return Ok(None);
        }
        let payload = self.buffer[HEADER..end].to_vec();
        self.buffer.drain(..end);
        Ok(Some((tag, payload)))
    }
}
