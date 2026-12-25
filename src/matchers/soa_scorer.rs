//! `rapidfuzz`-compatible Indel similarity metrics and Struct-of-Arrays (SoA) batch scorer.
//!
//! All scores lie in `[0.0, 100.0]` using normalized LCS length:
//! `200.0 * lcs_len(a, b) / (a.len() + b.len())`.

use std::collections::BTreeSet;

/// Compute Longest Common Subsequence length using a reusable scratch buffer.
pub fn lcs_len_with_scratch(a: &[u32], b: &[u32], scratch: &mut Vec<u32>) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    // Ensure the shorter slice is the inner row for minimal cache footprint.
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let cols = short.len() + 1;
    scratch.clear();
    scratch.resize(cols, 0);
    for &ca in long {
        let mut prev_diag = 0u32;
        for (j, &cb) in short.iter().enumerate() {
            let cur = scratch[j + 1];
            let next = if ca == cb {
                prev_diag + 1
            } else {
                cur.max(scratch[j])
            };
            prev_diag = cur;
            scratch[j + 1] = next;
        }
    }
    scratch[short.len()] as usize
}

/// Normalized Indel similarity over pre-decoded codepoint slices (`0.0..=100.0`).
pub fn ratio_codepoints(a: &[u32], b: &[u32], scratch: &mut Vec<u32>) -> f64 {
    let total = a.len() + b.len();
    if total == 0 {
        return 100.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let lcs = lcs_len_with_scratch(a, b, scratch) as f64;
    (200.0 * lcs) / (total as f64)
}

/// Normalized Indel similarity equivalent to `rapidfuzz.fuzz.ratio`.
///
/// ```
/// use steam_deal_hunter::matchers::soa_scorer::fuzz_ratio;
/// assert_eq!(fuzz_ratio("terraria", "terraria"), 100.0);
/// assert!(fuzz_ratio("witcher", "witchers") > 90.0);
/// ```
pub fn fuzz_ratio(a: &str, b: &str) -> f64 {
    let ca: Vec<u32> = a.chars().map(u32::from).collect();
    let cb: Vec<u32> = b.chars().map(u32::from).collect();
    let mut scratch = Vec::with_capacity(ca.len().min(cb.len()) + 1);
    ratio_codepoints(&ca, &cb, &mut scratch)
}

/// Sliding-window partial similarity equivalent to `rapidfuzz.fuzz.partial_ratio`.
pub fn fuzz_partial_ratio(a: &str, b: &str) -> f64 {
    let ca: Vec<u32> = a.chars().map(u32::from).collect();
    let cb: Vec<u32> = b.chars().map(u32::from).collect();
    if ca.is_empty() || cb.is_empty() {
        return if ca.is_empty() && cb.is_empty() {
            100.0
        } else {
            0.0
        };
    }
    let (shorter, longer) = if ca.len() <= cb.len() {
        (&ca, &cb)
    } else {
        (&cb, &ca)
    };
    let win = shorter.len();
    let mut scratch = Vec::with_capacity(win + 1);
    let mut best = 0.0f64;
    for start in 0..=(longer.len() - win) {
        let s = ratio_codepoints(shorter, &longer[start..start + win], &mut scratch);
        if s > best {
            best = s;
            if best >= 99.999 {
                return 100.0;
            }
        }
    }
    best
}

fn sorted_tokens_joined(s: &str) -> String {
    let mut toks: Vec<&str> = s.split_whitespace().collect();
    toks.sort_unstable();
    toks.join(" ")
}

/// Token-sorted similarity equivalent to `rapidfuzz.fuzz.token_sort_ratio`.
///
/// ```
/// use steam_deal_hunter::matchers::soa_scorer::fuzz_token_sort_ratio;
/// assert_eq!(fuzz_token_sort_ratio("wild hunt witcher", "witcher wild hunt"), 100.0);
/// ```
pub fn fuzz_token_sort_ratio(a: &str, b: &str) -> f64 {
    let sa = sorted_tokens_joined(a);
    let sb = sorted_tokens_joined(b);
    fuzz_ratio(&sa, &sb)
}

/// Token-set similarity equivalent to `rapidfuzz.fuzz.token_set_ratio`.
///
/// ```
/// use steam_deal_hunter::matchers::soa_scorer::fuzz_token_set_ratio;
/// assert_eq!(fuzz_token_set_ratio("against storm", "against storm keepers of stone"), 100.0);
/// ```
pub fn fuzz_token_set_ratio(a: &str, b: &str) -> f64 {
    let set_a: BTreeSet<&str> = a.split_whitespace().collect();
    let set_b: BTreeSet<&str> = b.split_whitespace().collect();
    if set_a.is_empty() && set_b.is_empty() {
        return 100.0;
    }
    if set_a.is_empty() || set_b.is_empty() {
        return 0.0;
    }
    let inter: Vec<&str> = set_a.intersection(&set_b).copied().collect();
    let diff_a: Vec<&str> = set_a.difference(&set_b).copied().collect();
    let diff_b: Vec<&str> = set_b.difference(&set_a).copied().collect();

    let inter_s = inter.join(" ");
    let mut t1_parts = inter.clone();
    t1_parts.extend(diff_a);
    let t1 = t1_parts.join(" ");
    let mut t2_parts = inter;
    t2_parts.extend(diff_b);
    let t2 = t2_parts.join(" ");

    let ca: Vec<u32> = inter_s.chars().map(u32::from).collect();
    let c1: Vec<u32> = t1.chars().map(u32::from).collect();
    let c2: Vec<u32> = t2.chars().map(u32::from).collect();
    let mut scratch = Vec::with_capacity(c1.len().max(c2.len()) + 1);

    let r0 = ratio_codepoints(&ca, &c1, &mut scratch);
    let r1 = ratio_codepoints(&ca, &c2, &mut scratch);
    let r2 = ratio_codepoints(&c1, &c2, &mut scratch);
    r0.max(r1).max(r2)
}

/// Struct-of-Arrays (SoA) contiguous offer batch for zero-allocation fuzzy scoring.
pub struct SoaOfferBatch {
    pub codepoints: Vec<u32>,
    pub core_spans: Vec<(usize, usize)>,
    pub prices: Vec<f64>,
    pub flags: Vec<u8>,
    pub lcs_scratch: Vec<u32>,
}

/// Precomputed bitflags stored per offer in [`SoaOfferBatch::flags`].
pub const FLAG_VALID_URL: u8 = 1 << 0;
pub const FLAG_HAS_PRICE: u8 = 1 << 1;

impl SoaOfferBatch {
    /// Build a contiguous SoA arena from `(core_title, price_rub, has_valid_url)` tuples.
    pub fn from_items(items: &[(String, f64, bool)]) -> Self {
        let mut codepoints = Vec::with_capacity(items.len() * 24);
        let mut core_spans = Vec::with_capacity(items.len());
        let mut prices = Vec::with_capacity(items.len());
        let mut flags = Vec::with_capacity(items.len());

        for (core, price, valid_url) in items {
            let start = codepoints.len();
            codepoints.extend(core.chars().map(u32::from));
            let end = codepoints.len();
            core_spans.push((start, end));
            prices.push(*price);
            let mut f = 0u8;
            if *valid_url {
                f |= FLAG_VALID_URL;
            }
            if *price > 0.0 {
                f |= FLAG_HAS_PRICE;
            }
            flags.push(f);
        }
        Self {
            codepoints,
            core_spans,
            prices,
            flags,
            lcs_scratch: Vec::with_capacity(128),
        }
    }

    /// Score every offer against `query_codepoints`, writing similarity into `out_scores`.
    pub fn score_all(&mut self, query_cp: &[u32], out_scores: &mut Vec<f64>) {
        out_scores.clear();
        out_scores.reserve(self.core_spans.len());
        for i in 0..self.core_spans.len() {
            if (self.flags[i] & (FLAG_VALID_URL | FLAG_HAS_PRICE))
                != (FLAG_VALID_URL | FLAG_HAS_PRICE)
            {
                out_scores.push(0.0);
                continue;
            }
            let (s, e) = self.core_spans[i];
            let score = ratio_codepoints(query_cp, &self.codepoints[s..e], &mut self.lcs_scratch);
            out_scores.push(score);
        }
    }
}
