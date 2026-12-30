// Adapted from gelenmedya/rustyfiles v1.3.5, crates/rf-core/src/panecompare.rs
// Copyright (c) 2026 Özer Güzel (gelenmedya) · MIT, see LICENSE-MIT.
use std::io::Read;
pub(super) fn same_reader(
    a: &mut dyn Read,
    b: &mut dyn Read,
    progress: &mut dyn FnMut(u64),
    cancelled: &dyn Fn() -> bool,
) -> std::io::Result<Option<bool>> {
    const CHUNK: usize = 64 * 1024;
    let mut x = vec![0u8; CHUNK];
    let mut y = vec![0u8; CHUNK];
    loop {
        if cancelled() {
            return Ok(None);
        }
        let n = fill(a, &mut x)?;
        let m = fill(b, &mut y)?;
        if n != m || x[..n] != y[..m] {
            return Ok(Some(false));
        }
        if n == 0 {
            return Ok(Some(true));
        }
        progress(n as u64);
    }
}

/// Reads until `buf` is full or the reader ends: a reader may give less than asked for before its end (a network file does),
/// and the two sides' chunks must line up.
fn fill(r: &mut dyn Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}
