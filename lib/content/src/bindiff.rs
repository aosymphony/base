//! Forward binary delta codec (#4).
//!
//! An rsync-style **copy/insert** diff: index the base in fixed-size blocks by a
//! sliding (Rabin-Karp polynomial) rolling hash, scan the target byte-by-byte,
//! and emit `Copy{base_off,len}` for regions that match a base block (extended as
//! far as the bytes agree) or `Insert(literal bytes)` otherwise. `apply` replays
//! the ops against the base to reconstruct the target exactly.
//!
//! Self-inverse by construction: `apply(base, &diff(base, target)) == target` for
//! all inputs (covered by the roundtrip tests). The patch is content-addressed
//! like any other blob; the container stores it under its own key, and the file's
//! `content_ref` stays the whole-target hash so change-detection / dedup /
//! integrity are unchanged.

const BLOCK: usize = 2048;
// Rolling-hash modulus + base (a Rabin-Karp polynomial hash over a BLOCK window).
const MOD: u64 = 1_000_000_007;
const BASE: u64 = 257;
// Cap a single decoded op so a hostile/corrupt patch cannot force a huge
// allocation; legitimate patches never approach this (1 GiB per op).
const MAX_OP_LEN: u64 = 1 << 30;
// Cap weak-hash collision candidates examined per target window so a crafted
// all-colliding base cannot make `diff` quadratic.
const MAX_COLLISIONS_PER_HASH: usize = 100;

/// One delta op. `Copy` reuses a run of base bytes; `Insert` carries literals.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Copy { off: u64, len: u64 },
    Insert(Vec<u8>),
}

/// Polynomial hash of a fixed `BLOCK`-byte window, with O(1) slide.
struct Roll {
    hash: u64,
    pow: u64, // BASE^(BLOCK-1) mod MOD, for removing the leaving byte
}
impl Roll {
    fn new(window: &[u8]) -> Self {
        let mut hash = 0u64;
        for &b in window {
            hash = (hash * BASE + b as u64) % MOD;
        }
        let mut pow = 1u64;
        for _ in 0..window.len().saturating_sub(1) {
            pow = (pow * BASE) % MOD;
        }
        Self { hash, pow }
    }
    /// Slide the window one byte right: drop `out`, add `inp`.
    fn roll(&mut self, out: u8, inp: u8) {
        // hash = ((hash - out*pow) * BASE + inp) mod MOD
        let drop = (out as u64 * self.pow) % MOD;
        self.hash = (self.hash + MOD - drop) % MOD;
        self.hash = (self.hash * BASE + inp as u64) % MOD;
    }
}

fn block_hash(window: &[u8]) -> u64 {
    Roll::new(window).hash
}

/// Compute a forward binary patch turning `base` into `target`.
pub fn diff(base: &[u8], target: &[u8]) -> Vec<u8> {
    use std::collections::HashMap;
    let mut ops: Vec<Op> = Vec::new();

    // Index base blocks at offsets 0, BLOCK, 2*BLOCK, … by their window hash.
    // weak hash → candidate offsets (collisions confirmed by byte compare).
    let mut index: HashMap<u64, Vec<usize>> = HashMap::new();
    if base.len() >= BLOCK {
        let mut off = 0usize;
        while off + BLOCK <= base.len() {
            index.entry(block_hash(&base[off..off + BLOCK])).or_default().push(off);
            off += BLOCK;
        }
    }

    let mut i = 0usize;
    let mut lit_start = 0usize;
    let mut roll: Option<Roll> = None;
    while i < target.len() {
        if index.is_empty() || i + BLOCK > target.len() {
            i += 1;
            roll = None;
            continue;
        }
        // Maintain the rolling hash of target[i..i+BLOCK].
        let h = match &mut roll {
            Some(r) => {
                r.roll(target[i - 1], target[i + BLOCK - 1]);
                r.hash
            }
            None => {
                let r = Roll::new(&target[i..i + BLOCK]);
                let h = r.hash;
                roll = Some(r);
                h
            }
        };
        // A candidate match? Confirm the block bytes, then extend the run.
        let mut matched: Option<(usize, usize)> = None; // (base_off, len)
        if let Some(cands) = index.get(&h) {
            for &boff in cands.iter().take(MAX_COLLISIONS_PER_HASH) {
                if base[boff..boff + BLOCK] == target[i..i + BLOCK] {
                    // Extend the match past the block as far as bytes agree.
                    let mut len = BLOCK;
                    while boff + len < base.len()
                        && i + len < target.len()
                        && base[boff + len] == target[i + len]
                    {
                        len += 1;
                    }
                    matched = Some((boff, len));
                    break;
                }
            }
        }
        if let Some((boff, len)) = matched {
            if lit_start < i {
                ops.push(Op::Insert(target[lit_start..i].to_vec()));
            }
            ops.push(Op::Copy { off: boff as u64, len: len as u64 });
            i += len;
            lit_start = i;
            roll = None; // restart the window after a jump
        } else {
            i += 1;
        }
    }
    if lit_start < target.len() {
        ops.push(Op::Insert(target[lit_start..].to_vec()));
    }
    encode(&ops)
}

/// Reconstruct the target from `base` and a patch produced by [`diff`].
pub fn apply(base: &[u8], patch: &[u8]) -> Result<Vec<u8>, String> {
    let ops = decode(patch)?;
    let mut out = Vec::new();
    for op in ops {
        match op {
            Op::Insert(bytes) => out.extend_from_slice(&bytes),
            Op::Copy { off, len } => {
                let (off, len) = (off as usize, len as usize);
                let end = off
                    .checked_add(len)
                    .ok_or_else(|| "patch copy overflow".to_string())?;
                if end > base.len() {
                    return Err(format!(
                        "patch copy {off}..{end} out of base bounds {}",
                        base.len()
                    ));
                }
                out.extend_from_slice(&base[off..end]);
            }
        }
    }
    Ok(out)
}

// ── wire format ────────────────────────────────────────────────
// repeated: tag(u8) then payload. Lengths are u64-le so files and runs
// larger than 4 GiB round-trip without truncation.
//   0x00 = Insert: u64-le len, then len bytes.
//   0x01 = Copy:   u64-le off, u64-le len.

fn encode(ops: &[Op]) -> Vec<u8> {
    let mut out = Vec::new();
    for op in ops {
        match op {
            Op::Insert(bytes) => {
                out.push(0x00);
                out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                out.extend_from_slice(bytes);
            }
            Op::Copy { off, len } => {
                out.push(0x01);
                out.extend_from_slice(&off.to_le_bytes());
                out.extend_from_slice(&len.to_le_bytes());
            }
        }
    }
    out
}

fn decode(buf: &[u8]) -> Result<Vec<Op>, String> {
    let mut ops = Vec::new();
    let mut p = 0usize;
    while p < buf.len() {
        let tag = buf[p];
        p += 1;
        match tag {
            0x00 => {
                let raw = read_u64(buf, &mut p)?;
                if raw > MAX_OP_LEN {
                    return Err(format!("insert length {raw} exceeds cap {MAX_OP_LEN}"));
                }
                let len = usize::try_from(raw)
                    .map_err(|_| "insert length exceeds usize".to_string())?;
                let end = p.checked_add(len).ok_or("insert length overflow")?;
                if end > buf.len() {
                    return Err("truncated insert".into());
                }
                ops.push(Op::Insert(buf[p..end].to_vec()));
                p = end;
            }
            0x01 => {
                let off = read_u64(buf, &mut p)?;
                let len = read_u64(buf, &mut p)?;
                if len > MAX_OP_LEN {
                    return Err(format!("copy length {len} exceeds cap {MAX_OP_LEN}"));
                }
                ops.push(Op::Copy { off, len });
            }
            other => return Err(format!("bad patch op tag {other}")),
        }
    }
    Ok(ops)
}

fn read_u64(buf: &[u8], p: &mut usize) -> Result<u64, String> {
    let end = p.checked_add(8).ok_or("read offset overflow")?;
    let b = buf.get(*p..end).ok_or("truncated u64")?;
    *p = end;
    let arr: [u8; 8] = b.try_into().map_err(|_| "u64 slice".to_string())?;
    Ok(u64::from_le_bytes(arr))
}

// ── streaming codec (big-file delta, Phase 2) ──────────────────────
//
// `diff` above holds the whole base + target + patch in memory. For a big file
// the base is a chunk recipe and the target is a stream; `diff_streaming` keeps
// only the block index (O(base/block)) + one target segment + O(block) base
// reads. The patch wire format is identical, so the existing `apply` (or a future
// streaming apply) decodes it unchanged.

use std::io::{Read, Write};

/// Random-access + sequential byte source for a delta base, served in bounded
/// memory (implemented by `ctnr_container::ChunkedBaseReader` over a chunk
/// recipe). Defined here so the codec stays in `pkng-content` (no container dep).
pub trait BaseSource {
    /// Total base length in bytes.
    fn len(&self) -> u64;
    /// Read exactly `[off, off+len)` of the base. Errors if out of bounds.
    fn read_at(&self, off: u64, len: usize) -> Result<Vec<u8>, String>;
    /// Stream the base sequentially (for the signature pass); `f` sees each
    /// underlying chunk's bytes in order.
    fn for_each_chunk(
        &self,
        f: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<(), String>;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

const OP_COPY_SIZE: u64 = 1 + 8 + 8;
const EXTEND_STEP: usize = 8192; // block-wise match extension granularity

fn op_insert_size(lit_len: usize) -> u64 {
    1 + 8 + lit_len as u64
}

fn write_insert(out: &mut impl Write, bytes: &[u8]) -> Result<(), String> {
    out.write_all(&[0x00]).map_err(|e| e.to_string())?;
    out.write_all(&(bytes.len() as u64).to_le_bytes()).map_err(|e| e.to_string())?;
    out.write_all(bytes).map_err(|e| e.to_string())
}

fn write_copy(out: &mut impl Write, off: u64, len: u64) -> Result<(), String> {
    out.write_all(&[0x01]).map_err(|e| e.to_string())?;
    out.write_all(&off.to_le_bytes()).map_err(|e| e.to_string())?;
    out.write_all(&len.to_le_bytes()).map_err(|e| e.to_string())
}

/// Signature block size scaled to the base length so the index stays bounded:
/// roughly `len / TARGET_ENTRIES`, rounded up to a power of two, clamped to
/// `[BLOCK, MAX_BLOCK]`. Bigger files get coarser blocks (fewer index entries) at
/// some delta-granularity cost; small files keep the fine `BLOCK`.
pub fn block_for_len(len: u64) -> usize {
    const TARGET_ENTRIES: u64 = 1 << 20; // ~1M index entries cap
    const MAX_BLOCK: usize = 64 * 1024;
    let ideal = len / TARGET_ENTRIES;
    if ideal <= BLOCK as u64 {
        return BLOCK;
    }
    let mut b = (BLOCK as u64).max(1);
    while b < ideal && (b as usize) < MAX_BLOCK {
        b <<= 1;
    }
    (b as usize).min(MAX_BLOCK)
}

/// Read up to `buf.len()` bytes, looping over short reads; returns bytes read
/// (`< buf.len()` only at EOF).
fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> Result<usize, String> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]).map_err(|e| e.to_string())? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Build the base block index (block_hash → base offsets at 0, block, 2*block, …)
/// by streaming the base; keeps only the index (the trailing `< block` bytes are
/// unindexed, matching `diff`).
fn build_base_index(
    base: &dyn BaseSource,
    block: usize,
) -> Result<std::collections::HashMap<u64, Vec<u64>>, String> {
    use std::collections::HashMap;
    let mut index: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut carry: Vec<u8> = Vec::new();
    let mut base_off = 0u64;
    base.for_each_chunk(&mut |chunk| {
        carry.extend_from_slice(chunk);
        let mut p = 0;
        while p + block <= carry.len() {
            index.entry(block_hash(&carry[p..p + block])).or_default().push(base_off);
            base_off += block as u64;
            p += block;
        }
        carry.drain(..p);
        Ok(())
    })?;
    Ok(index)
}

/// Scan one in-memory target segment, emitting ops to `out`. Mirrors `diff`'s
/// scan but reads the base on demand via `read_at` and never extends a match past
/// the segment end (a match spanning the boundary is split / re-found in the next
/// segment — a minor compression cost for bounded memory). Adds emitted op bytes
/// to `emitted`.
#[allow(clippy::too_many_arguments)]
fn scan_segment(
    base: &dyn BaseSource,
    base_len: u64,
    index: &std::collections::HashMap<u64, Vec<u64>>,
    seg: &[u8],
    block: usize,
    out: &mut impl Write,
    emitted: &mut u64,
) -> Result<(), String> {
    let mut i = 0usize;
    let mut lit_start = 0usize;
    let mut roll: Option<Roll> = None;
    while i < seg.len() {
        if index.is_empty() || i + block > seg.len() {
            i += 1;
            roll = None;
            continue;
        }
        let h = match &mut roll {
            Some(r) => {
                r.roll(seg[i - 1], seg[i + block - 1]);
                r.hash
            }
            None => {
                let r = Roll::new(&seg[i..i + block]);
                let h = r.hash;
                roll = Some(r);
                h
            }
        };
        let mut matched: Option<(u64, usize)> = None;
        if let Some(cands) = index.get(&h) {
            for &boff in cands.iter().take(MAX_COLLISIONS_PER_HASH) {
                let bblock = base.read_at(boff, block)?;
                if bblock == seg[i..i + block] {
                    // Extend the match block-wise, capped at the segment / base end.
                    let mut len = block;
                    loop {
                        let bpos = boff + len as u64;
                        if bpos >= base_len || i + len >= seg.len() {
                            break;
                        }
                        let step = EXTEND_STEP
                            .min((base_len - bpos) as usize)
                            .min(seg.len() - (i + len));
                        let bext = base.read_at(bpos, step)?;
                        let text = &seg[i + len..i + len + step];
                        let mut k = 0;
                        while k < step && bext[k] == text[k] {
                            k += 1;
                        }
                        len += k;
                        if k < step {
                            break;
                        }
                    }
                    matched = Some((boff, len));
                    break;
                }
            }
        }
        if let Some((boff, len)) = matched {
            if lit_start < i {
                write_insert(out, &seg[lit_start..i])?;
                *emitted += op_insert_size(i - lit_start);
            }
            write_copy(out, boff, len as u64)?;
            *emitted += OP_COPY_SIZE;
            i += len;
            lit_start = i;
            roll = None;
        } else {
            i += 1;
        }
    }
    if lit_start < seg.len() {
        write_insert(out, &seg[lit_start..])?;
        *emitted += op_insert_size(seg.len() - lit_start);
    }
    Ok(())
}

/// Streaming forward binary diff: turn `base` (random-access, bounded memory) into
/// `target` (a stream of `target_len` bytes), writing the patch to `out`. `block`
/// is the signature block size (see [`block_for_len`]); `segment` bounds the
/// in-memory target window. Returns `Ok(true)` if the patch came out **smaller**
/// than `target_len` (a win — keep it), `Ok(false)` if it reached/exceeded it (no
/// win — the caller should store the file whole instead; the partial patch on
/// `out` is meaningless and must be discarded). The produced patch is decodable by
/// [`apply`]. Memory: the block index + one `segment` + O(block) base reads.
pub fn diff_streaming(
    base: &dyn BaseSource,
    mut target: impl Read,
    target_len: u64,
    out: &mut impl Write,
    block: usize,
    segment: usize,
) -> Result<bool, String> {
    let block = block.max(1);
    // Round the segment down to a whole number of blocks (≥ 1) so segment starts
    // align with indexed base-block boundaries for cleaner matches.
    let segment = (segment.max(block) / block) * block;
    let index = build_base_index(base, block)?;
    let base_len = base.len();

    let mut emitted = 0u64;
    let mut buf = vec![0u8; segment];
    loop {
        let n = read_up_to(&mut target, &mut buf)?;
        if n == 0 {
            break;
        }
        scan_segment(base, base_len, &index, &buf[..n], block, out, &mut emitted)?;
        if emitted >= target_len {
            return Ok(false); // no win — caller discards `out` and stores whole
        }
        if n < segment {
            break; // EOF
        }
    }
    Ok(emitted < target_len)
}

const APPLY_STEP: usize = 1 << 16; // 64 KiB — bounded copy/insert streaming buffer

/// Read exactly `buf.len()` bytes. `Ok(true)` if filled, `Ok(false)` on a clean
/// EOF at the very start (no bytes read — the gap between ops), `Err` on EOF mid-
/// buffer (a truncated patch).
fn read_exact_or_eof(r: &mut impl Read, buf: &mut [u8]) -> Result<bool, String> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]).map_err(|e| e.to_string())? {
            0 => {
                if n == 0 {
                    return Ok(false);
                }
                return Err("unexpected EOF in patch".into());
            }
            k => n += k,
        }
    }
    Ok(true)
}

fn read_u64_stream(r: &mut impl Read) -> Result<u64, String> {
    let mut b = [0u8; 8];
    if !read_exact_or_eof(r, &mut b)? {
        return Err("truncated u64 in patch".into());
    }
    Ok(u64::from_le_bytes(b))
}

/// Stream exactly `n` bytes from `r` to `out` in bounded steps.
fn stream_n(r: &mut impl Read, out: &mut impl Write, n: u64) -> Result<(), String> {
    let mut remaining = n;
    let mut buf = [0u8; APPLY_STEP];
    while remaining > 0 {
        let want = APPLY_STEP.min(remaining as usize);
        let mut got = 0;
        while got < want {
            match r.read(&mut buf[got..want]).map_err(|e| e.to_string())? {
                0 => return Err("truncated insert in patch".into()),
                k => got += k,
            }
        }
        out.write_all(&buf[..want]).map_err(|e| e.to_string())?;
        remaining -= want as u64;
    }
    Ok(())
}

/// Streaming inverse of [`diff_streaming`] (also decodes whole-buffer [`diff`]
/// patches): replay the patch ops against `base` (random-access, bounded memory),
/// writing the reconstructed target to `out`. `Copy{off,len}` reads the base range
/// via `read_at` in bounded steps; `Insert` streams its literals straight from the
/// patch. Memory is O(`APPLY_STEP`) — never buffers a whole op, the base, or the
/// target. The same caps as [`apply`] guard against hostile patches.
pub fn apply_streaming(
    base: &dyn BaseSource,
    mut patch: impl Read,
    out: &mut impl Write,
) -> Result<(), String> {
    let base_len = base.len();
    loop {
        let mut tag = [0u8; 1];
        if !read_exact_or_eof(&mut patch, &mut tag)? {
            break; // clean EOF between ops — done
        }
        match tag[0] {
            0x00 => {
                let len = read_u64_stream(&mut patch)?;
                if len > MAX_OP_LEN {
                    return Err(format!("insert length {len} exceeds cap {MAX_OP_LEN}"));
                }
                stream_n(&mut patch, out, len)?;
            }
            0x01 => {
                let off = read_u64_stream(&mut patch)?;
                let len = read_u64_stream(&mut patch)?;
                if len > MAX_OP_LEN {
                    return Err(format!("copy length {len} exceeds cap {MAX_OP_LEN}"));
                }
                let end = off.checked_add(len).ok_or("patch copy overflow")?;
                if end > base_len {
                    return Err(format!("patch copy {off}..{end} out of base bounds {base_len}"));
                }
                let mut pos = off;
                while pos < end {
                    let step = APPLY_STEP.min((end - pos) as usize);
                    let bytes = base.read_at(pos, step)?;
                    out.write_all(&bytes).map_err(|e| e.to_string())?;
                    pos += step as u64;
                }
            }
            other => return Err(format!("bad patch op tag {other}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// In-memory `BaseSource` for codec tests: random-access slice + sequential
    /// streaming in `chunk`-sized pieces (to exercise index building across
    /// arbitrary chunk boundaries).
    struct MemBase {
        bytes: Vec<u8>,
        chunk: usize,
    }
    impl BaseSource for MemBase {
        fn len(&self) -> u64 {
            self.bytes.len() as u64
        }
        fn read_at(&self, off: u64, len: usize) -> Result<Vec<u8>, String> {
            let end = (off as usize).checked_add(len).ok_or("oob")?;
            if end > self.bytes.len() {
                return Err("read_at oob".into());
            }
            Ok(self.bytes[off as usize..end].to_vec())
        }
        fn for_each_chunk(
            &self,
            f: &mut dyn FnMut(&[u8]) -> Result<(), String>,
        ) -> Result<(), String> {
            if self.bytes.is_empty() {
                return Ok(());
            }
            for c in self.bytes.chunks(self.chunk.max(1)) {
                f(c)?;
            }
            Ok(())
        }
    }

    /// Stream a diff of `target` against `base` (base streamed in `bchunk`-sized
    /// pieces, target windowed by `segment`, signature `block`). When it's a win,
    /// the patch must `apply` back to `target` exactly; when not, the partial patch
    /// is meaningless (caller stores whole) — just assert the no-win signal.
    fn check_streaming(base: &[u8], target: &[u8], block: usize, segment: usize, bchunk: usize) {
        let mb = MemBase { bytes: base.to_vec(), chunk: bchunk };
        let mut patch = Vec::new();
        let win = diff_streaming(
            &mb,
            Cursor::new(target.to_vec()),
            target.len() as u64,
            &mut patch,
            block,
            segment,
        )
        .expect("diff_streaming");
        if win {
            let back = apply(base, &patch).expect("apply streamed patch");
            assert_eq!(back, target, "streaming roundtrip mismatch b={block} s={segment} c={bchunk}");
            assert!((patch.len() as u64) < target.len() as u64, "win must be smaller");
        } else {
            assert!(
                (patch.len() as u64) >= target.len() as u64 || target.len() <= 64,
                "no-win should mean the patch wasn't smaller"
            );
        }
    }

    /// Deterministic pseudo-random bytes — an integer hash mix so different seeds
    /// give genuinely independent sequences (not near-duplicates).
    fn gen(n: usize, seed: u32) -> Vec<u8> {
        (0..n as u32)
            .map(|i| {
                let mut x = i.wrapping_add(seed.wrapping_mul(0x9E37_79B1)).wrapping_add(0x1234_5678);
                x ^= x >> 16;
                x = x.wrapping_mul(0x7FEB_352D);
                x ^= x >> 15;
                x = x.wrapping_mul(0x846C_A68B);
                x ^= x >> 16;
                (x & 0xff) as u8
            })
            .collect()
    }

    #[test]
    fn streaming_small_edit_is_a_win_and_roundtrips() {
        let base = gen(200_000, 1);
        let mut target = base.clone();
        for k in 0..32 {
            target[100_000 + k] ^= 0xff; // localized 32-byte edit
        }
        // default block, and across many small segments / base chunks.
        check_streaming(&base, &target, BLOCK, 1 << 16, 65536);
        check_streaming(&base, &target, BLOCK, 4096, 1000); // tiny segment + odd base chunk
        check_streaming(&base, &target, 4096, 8192, 4096); // coarser block
    }

    #[test]
    fn streaming_identical_roundtrips() {
        let base = gen(120_000, 7);
        check_streaming(&base, &base.clone(), BLOCK, 8192, 7777);
    }

    #[test]
    fn streaming_append_and_prefix_insert_roundtrip() {
        let base = gen(150_000, 3);
        // Append.
        let mut appended = base.clone();
        appended.extend_from_slice(&gen(500, 9));
        check_streaming(&base, &appended, BLOCK, 1 << 15, 50000);
        // Prefix insert (shifts everything — rolling hash must still find the run).
        let mut prefixed = gen(777, 9);
        prefixed.extend_from_slice(&base);
        check_streaming(&base, &prefixed, BLOCK, 1 << 15, 50000);
    }

    #[test]
    fn streaming_unrelated_is_no_win() {
        let base = gen(80_000, 1);
        let target = gen(80_000, 999); // independent → no usable matches
        let mb = MemBase { bytes: base.clone(), chunk: 4096 };
        let mut patch = Vec::new();
        let win = diff_streaming(&mb, Cursor::new(target.clone()), target.len() as u64, &mut patch, BLOCK, 1 << 15).unwrap();
        assert!(!win, "unrelated content must not be a win");
    }

    #[test]
    fn streaming_empty_edges() {
        check_streaming(b"", b"", BLOCK, 4096, 16);
        // empty base, non-empty target → all literals → no win (patch > target)
        check_streaming(b"", &gen(100, 1), BLOCK, 4096, 16);
    }

    #[test]
    fn apply_streaming_matches_whole_buffer() {
        let base = gen(60_000, 5);
        let mut target = base.clone();
        for k in 0..50 {
            target[30_000 + k] ^= 0x3c;
        }
        let patch = diff(&base, &target); // whole-buffer patch
        let whole = apply(&base, &patch).unwrap();
        let mb = MemBase { bytes: base.clone(), chunk: 4096 };
        let mut streamed = Vec::new();
        apply_streaming(&mb, Cursor::new(patch), &mut streamed).unwrap();
        assert_eq!(whole, target);
        assert_eq!(streamed, target, "apply_streaming must match whole-buffer apply");
    }

    #[test]
    fn full_streaming_both_sides_roundtrips() {
        let base = gen(250_000, 11);
        let mut target = base.clone();
        for k in 0..64 {
            target[123_000 + k] ^= 0x9e;
        }
        target.extend_from_slice(&gen(300, 2)); // edit + append
        let mb = MemBase { bytes: base.clone(), chunk: 9000 };
        let mut patch = Vec::new();
        let win = diff_streaming(
            &mb,
            Cursor::new(target.clone()),
            target.len() as u64,
            &mut patch,
            block_for_len(base.len() as u64),
            1 << 14,
        )
        .unwrap();
        assert!(win);
        let mut out = Vec::new();
        apply_streaming(&mb, Cursor::new(patch), &mut out).unwrap();
        assert_eq!(out, target, "diff_streaming -> apply_streaming roundtrip");
    }

    #[test]
    fn apply_streaming_rejects_bad_patches() {
        let mb = MemBase { bytes: gen(1000, 1), chunk: 256 };
        // Copy out of base bounds.
        let mut p = vec![0x01u8];
        p.extend_from_slice(&0u64.to_le_bytes());
        p.extend_from_slice(&5000u64.to_le_bytes());
        assert!(apply_streaming(&mb, Cursor::new(p), &mut Vec::new()).is_err());
        // Truncated length field.
        assert!(apply_streaming(&mb, Cursor::new(vec![0x00u8, 1, 2]), &mut Vec::new()).is_err());
        // Bad op tag.
        assert!(apply_streaming(&mb, Cursor::new(vec![0x09u8]), &mut Vec::new()).is_err());
        // Empty patch → empty output, clean.
        let mut out = Vec::new();
        apply_streaming(&mb, Cursor::new(Vec::new()), &mut out).unwrap();
        assert!(out.is_empty());
    }

    fn roundtrip(base: &[u8], target: &[u8]) {
        let patch = diff(base, target);
        let back = apply(base, &patch).expect("apply");
        assert_eq!(back, target, "roundtrip mismatch");
    }

    #[test]
    fn empty_and_tiny() {
        roundtrip(b"", b"");
        roundtrip(b"", b"hello");
        roundtrip(b"hello", b"");
        roundtrip(b"abc", b"abc");
        roundtrip(b"abc", b"xyz");
    }

    #[test]
    fn append_and_edit_shares_base() {
        let base: Vec<u8> = (0..100_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        // Append: target = base ++ extra. The patch should be far smaller than target.
        let mut appended = base.clone();
        appended.extend_from_slice(b"NEW TAIL DATA repeated".repeat(50).as_slice());
        roundtrip(&base, &appended);
        let patch = diff(&base, &appended);
        assert!(patch.len() < appended.len() / 2, "append patch should reuse the base");

        // Middle edit: flip a region; the rest copies from base.
        let mut edited = base.clone();
        for b in edited[40_000..41_000].iter_mut() {
            *b = b.wrapping_add(7);
        }
        roundtrip(&base, &edited);
        let patch = diff(&base, &edited);
        assert!(patch.len() < edited.len() / 2, "middle-edit patch should reuse the base");
    }

    #[test]
    fn prepend_shifts() {
        let base: Vec<u8> = (0..50_000u32).map(|i| (i >> 3) as u8).collect();
        let mut prepended = b"PREFIX-INSERTED".repeat(100);
        prepended.extend_from_slice(&base);
        // Content-defined block matching still finds the shifted base blocks.
        roundtrip(&base, &prepended);
    }

    #[test]
    fn decode_rejects_oversized_and_truncated_ops() {
        // Insert claiming a length above the per-op cap → error, not a huge alloc.
        let mut p = vec![0x00];
        p.extend_from_slice(&((MAX_OP_LEN + 1).to_le_bytes()));
        assert!(apply(b"", &p).is_err(), "oversized insert must be rejected");

        // Insert claiming more bytes than the patch carries → truncation error.
        let mut p = vec![0x00];
        p.extend_from_slice(&(16u64.to_le_bytes()));
        p.extend_from_slice(b"only4"); // fewer than 16 bytes follow
        assert!(apply(b"", &p).is_err(), "truncated insert must be rejected");

        // Copy claiming a length above the cap → error.
        let mut p = vec![0x01];
        p.extend_from_slice(&(0u64.to_le_bytes()));
        p.extend_from_slice(&((MAX_OP_LEN + 1).to_le_bytes()));
        assert!(apply(b"base", &p).is_err(), "oversized copy must be rejected");
    }
}
