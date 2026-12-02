//! Minimal, zero-dependency QR Code encoder (Byte mode, ECC Level L, Versions 1–5, up to 106 bytes).
//!
//! Used to render the pairing URL directly inside the Remote modal in egui so the user can scan
//! it from their phone camera without adding any external crate.

/// Square QR matrix (`true` = dark module).
#[derive(Clone, Debug)]
pub struct QrMatrix {
    pub size: usize,
    modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, row: usize, col: usize) -> bool {
        self.modules[row * self.size + col]
    }
}

/// (version, size, data_codewords, ecc_codewords, alignment_center)
const VERSIONS: &[(usize, usize, usize, usize, Option<usize>)] = &[
    (1, 21, 19, 7, None),
    (2, 25, 34, 10, Some(18)),
    (3, 29, 55, 15, Some(22)),
    (4, 33, 80, 20, Some(26)),
    (5, 37, 108, 26, Some(30)),
];

/// Encodes `data` into a QR Code (Byte mode, ECC Level L). Returns `None` if `data` exceeds 106 bytes.
pub fn encode(data: &[u8]) -> Option<QrMatrix> {
    // 4-bit mode + 8-bit length + 8*len payload bits must fit in data_codewords * 8.
    let &(ver, size, data_cw, ecc_cw, align) = VERSIONS.iter().find(|&&(_, _, dcw, _, _)| data.len() + 2 <= dcw)?;

    // Build bit stream: mode=0100 (Byte), 8-bit length, payload, terminator, pad bytes.
    let mut bits = Vec::with_capacity(data_cw * 8);
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, data.len() as u32, 8);
    for &b in data {
        push_bits(&mut bits, b as u32, 8);
    }
    let cap_bits = data_cw * 8;
    let term = (cap_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut codewords: Vec<u8> =
        bits.as_chunks::<8>().0.iter().map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | u8::from(b))).collect();
    let pad = [0xECu8, 0x11u8];
    let mut pi = 0;
    while codewords.len() < data_cw {
        codewords.push(pad[pi & 1]);
        pi += 1;
    }

    // Append Reed-Solomon ECC codewords (single block for Versions 1–5 ECC-L).
    let ecc = rs_remainder(&codewords, ecc_cw);
    codewords.extend_from_slice(&ecc);

    // Place fixed function patterns on a template grid.
    let mut fixed = vec![false; size * size];
    let mut base = vec![false; size * size];
    place_finder(&mut base, &mut fixed, size, 0, 0);
    place_finder(&mut base, &mut fixed, size, 0, size - 7);
    place_finder(&mut base, &mut fixed, size, size - 7, 0);
    if let Some(c) = align {
        place_alignment(&mut base, &mut fixed, size, c, c);
    }
    for i in 8..(size - 8) {
        let dark = i % 2 == 0;
        set_fixed(&mut base, &mut fixed, size, 6, i, dark);
        set_fixed(&mut base, &mut fixed, size, i, 6, dark);
    }
    // Dark module.
    set_fixed(&mut base, &mut fixed, size, 4 * ver + 9, 8, true);
    // Reserve format info cells.
    reserve_format(&mut fixed, size);

    // Place data + ECC bits in zigzag columns right-to-left.
    let mut raw_bits = Vec::with_capacity(codewords.len() * 8);
    for &cw in &codewords {
        for shift in (0..8).rev() {
            raw_bits.push(((cw >> shift) & 1) != 0);
        }
    }
    let mut bit_idx = 0usize;
    let mut col = size as isize - 1;
    let mut upward = true;
    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let row = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let c = (col - dx) as usize;
                if !fixed[row * size + c] {
                    base[row * size + c] = raw_bits.get(bit_idx).copied().unwrap_or(false);
                    bit_idx += 1;
                }
            }
        }
        col -= 2;
        upward = !upward;
    }

    // Evaluate all 8 mask patterns and pick the lowest penalty.
    let mut best_score = u32::MAX;
    let mut best_modules = Vec::new();
    for mask in 0..8u8 {
        let mut grid = base.clone();
        for r in 0..size {
            for c in 0..size {
                if !fixed[r * size + c] && mask_bit(mask, r, c) {
                    grid[r * size + c] = !grid[r * size + c];
                }
            }
        }
        write_format(&mut grid, size, mask);
        let score = penalty(&grid, size);
        if score < best_score {
            best_score = score;
            best_modules = grid;
        }
    }

    Some(QrMatrix { size, modules: best_modules })
}

fn push_bits(out: &mut Vec<bool>, val: u32, len: usize) {
    for i in (0..len).rev() {
        out.push(((val >> i) & 1) != 0);
    }
}

fn set_fixed(grid: &mut [bool], fixed: &mut [bool], size: usize, r: usize, c: usize, dark: bool) {
    grid[r * size + c] = dark;
    fixed[r * size + c] = true;
}

fn place_finder(grid: &mut [bool], fixed: &mut [bool], size: usize, top: usize, left: usize) {
    for dr in -1isize..=7 {
        for dc in -1isize..=7 {
            let r = top as isize + dr;
            let c = left as isize + dc;
            if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                continue;
            }
            let dark = (0..=6).contains(&dr)
                && (0..=6).contains(&dc)
                && (dr == 0 || dr == 6 || dc == 0 || dc == 6 || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
            set_fixed(grid, fixed, size, r as usize, c as usize, dark);
        }
    }
}

fn place_alignment(grid: &mut [bool], fixed: &mut [bool], size: usize, cr: usize, cc: usize) {
    for dr in -2isize..=2 {
        for dc in -2isize..=2 {
            let dark = dr.abs().max(dc.abs()) != 1;
            set_fixed(grid, fixed, size, (cr as isize + dr) as usize, (cc as isize + dc) as usize, dark);
        }
    }
}

fn reserve_format(fixed: &mut [bool], size: usize) {
    for i in 0..=8 {
        if i != 6 {
            fixed[8 * size + i] = true;
            fixed[i * size + 8] = true;
        }
    }
    for i in 0..8 {
        fixed[8 * size + (size - 1 - i)] = true;
    }
    for i in 0..7 {
        fixed[(size - 1 - i) * size + 8] = true;
    }
}

fn write_format(grid: &mut [bool], size: usize, mask: u8) {
    // ECC Level L = 0b01.
    let data = (0b01u32 << 3) | u32::from(mask);
    let mut rem = data << 10;
    for i in (10..15).rev() {
        if ((rem >> i) & 1) != 0 {
            rem ^= 0x537 << (i - 10);
        }
    }
    let bits = ((data << 10) | rem) ^ 0x5412;
    let bit = |i: u32| ((bits >> i) & 1) != 0;

    // Copy 1 (around top-left finder).
    for i in 0..=5 {
        grid[8 * size + i] = bit(14 - i as u32);
    }
    grid[8 * size + 7] = bit(8);
    grid[8 * size + 8] = bit(7);
    grid[7 * size + 8] = bit(6);
    for i in 0..=5 {
        grid[(5 - i) * size + 8] = bit(5 - i as u32);
    }

    // Copy 2 (bottom-left and top-right).
    for i in 0..7 {
        grid[(size - 1 - i) * size + 8] = bit(14 - i as u32);
    }
    for i in 0..8 {
        grid[8 * size + (size - 8 + i)] = bit(7 - i as u32);
    }
}

fn mask_bit(mask: u8, r: usize, c: usize) -> bool {
    match mask {
        0 => (r + c).is_multiple_of(2),
        1 => r.is_multiple_of(2),
        2 => c.is_multiple_of(3),
        3 => (r + c).is_multiple_of(3),
        4 => ((r / 2) + (c / 3)).is_multiple_of(2),
        5 => (r * c).is_multiple_of(2) && (r * c).is_multiple_of(3),
        6 => (((r * c) % 2) + ((r * c) % 3)).is_multiple_of(2),
        _ => (((r + c) % 2) + ((r * c) % 3)).is_multiple_of(2),
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    res
}

fn rs_remainder(data: &[u8], ecc_len: usize) -> Vec<u8> {
    let mut poly = vec![0u8; ecc_len + 1];
    poly[0] = 1;
    let mut root = 1u8;
    for deg in 1..=ecc_len {
        for i in (1..=deg).rev() {
            poly[i] ^= gf_mul(poly[i - 1], root);
        }
        root = gf_mul(root, 2);
    }
    let mut rem = vec![0u8; ecc_len];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[ecc_len - 1] = 0;
        for (r, &g) in rem.iter_mut().zip(&poly[1..]) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

fn penalty(grid: &[bool], size: usize) -> u32 {
    let mut score = 0u32;
    // Rule 1: runs of 5+ identical modules in rows and cols.
    for r in 0..size {
        let mut run = 1u32;
        for c in 1..size {
            if grid[r * size + c] == grid[r * size + c - 1] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    for c in 0..size {
        let mut run = 1u32;
        for r in 1..size {
            if grid[r * size + c] == grid[(r - 1) * size + c] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    // Rule 2: 2x2 blocks of same color.
    for r in 0..(size - 1) {
        for c in 0..(size - 1) {
            let v = grid[r * size + c];
            if grid[r * size + c + 1] == v && grid[(r + 1) * size + c] == v && grid[(r + 1) * size + c + 1] == v {
                score += 3;
            }
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_pairing_urls_and_keeps_finders() {
        let url = "http://100.64.10.20:7681/?t=0123456789abcdef0123456789abcdef";
        let qr = encode(url.as_bytes()).expect("URL fits in Version 4");
        assert_eq!(qr.size, 33);
        // Top-left finder corners and center.
        assert!(qr.get(0, 0) && qr.get(0, 6) && qr.get(6, 0) && qr.get(3, 3));
        assert!(!qr.get(1, 1) && !qr.get(0, 7));
        // Timing pattern at row 6.
        assert!(qr.get(6, 8) && !qr.get(6, 9) && qr.get(6, 10));
    }

    #[test]
    fn rejects_payload_over_v5_capacity() {
        assert!(encode(&[b'a'; 106]).is_some());
        assert!(encode(&[b'a'; 107]).is_none());
    }
}
