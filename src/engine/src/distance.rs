//! Optimal String Alignment (restricted Damerau-Levenshtein) edit distance.
//!
//! Insertions, deletions, substitutions and transpositions of two adjacent
//! characters each cost 1; no substring is edited more than once. This is the
//! metric SymSpell assumes and the one used to rank phonetic suggestions.

/// Rows up to this width live on the stack (dictionary words are <= 28 letters).
const STACK_ROW: usize = 64;

/// Full OSA distance between `a` and `b`.
pub fn damerau_levenshtein(a: &str, b: &str) -> usize {
    bounded_damerau_levenshtein(a, b, usize::MAX).unwrap_or(usize::MAX)
}

/// OSA distance between `a` and `b`, or `None` once it provably exceeds `max`.
///
/// ASCII input (the whole bundled dictionary) is compared byte-wise with no
/// heap allocation; other input falls back to `char` comparison.
pub fn bounded_damerau_levenshtein(a: &str, b: &str, max: usize) -> Option<usize> {
    if a.is_ascii() && b.is_ascii() {
        osa(a.as_bytes(), b.as_bytes(), max)
    } else {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        osa(&a, &b, max)
    }
}

fn osa<T: PartialEq>(a: &[T], b: &[T], max: usize) -> Option<usize> {
    let (n, m) = (a.len(), b.len());
    if n.abs_diff(m) > max {
        return None;
    }
    if n == 0 || m == 0 {
        let distance = n.max(m);
        return (distance <= max).then_some(distance);
    }
    if m < STACK_ROW {
        let mut rows = [[0usize; STACK_ROW]; 3];
        let [two_back, one_back, current] = &mut rows;
        osa_rows(
            a,
            b,
            max,
            &mut two_back[..=m],
            &mut one_back[..=m],
            &mut current[..=m],
        )
    } else {
        let (mut two_back, mut one_back, mut current) =
            (vec![0; m + 1], vec![0; m + 1], vec![0; m + 1]);
        osa_rows(a, b, max, &mut two_back, &mut one_back, &mut current)
    }
}

fn osa_rows<'a, T: PartialEq>(
    a: &[T],
    b: &[T],
    max: usize,
    mut two_back: &'a mut [usize],
    mut one_back: &'a mut [usize],
    mut current: &'a mut [usize],
) -> Option<usize> {
    let m = b.len();
    for (j, cell) in one_back.iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        current[0] = i;
        let mut row_min = i;
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut value = (one_back[j] + 1)
                .min(current[j - 1] + 1)
                .min(one_back[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                value = value.min(two_back[j - 2] + 1);
            }
            current[j] = value;
            row_min = row_min.min(value);
        }
        if row_min > max {
            return None;
        }
        // Rotate: two_back <- one_back <- current <- (old two_back, reused).
        std::mem::swap(&mut two_back, &mut one_back);
        std::mem::swap(&mut one_back, &mut current);
    }
    let distance = one_back[m];
    (distance <= max).then_some(distance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_and_empty() {
        assert_eq!(damerau_levenshtein("", ""), 0);
        assert_eq!(damerau_levenshtein("abc", "abc"), 0);
        assert_eq!(damerau_levenshtein("", "abc"), 3);
        assert_eq!(damerau_levenshtein("abc", ""), 3);
    }

    #[test]
    fn single_edits_cost_one() {
        assert_eq!(damerau_levenshtein("conectivity", "connectivity"), 1); // insert
        assert_eq!(damerau_levenshtein("algoritm", "algorithm"), 1); // insert
        assert_eq!(damerau_levenshtein("definately", "definitely"), 1); // substitute
        assert_eq!(damerau_levenshtein("teh", "the"), 1); // transpose
        assert_eq!(damerau_levenshtein("words", "word"), 1); // delete
    }

    #[test]
    fn osa_does_not_edit_a_substring_twice() {
        // True Damerau-Levenshtein gives 2; OSA gives 3.
        assert_eq!(damerau_levenshtein("ca", "abc"), 3);
        assert_eq!(damerau_levenshtein("kitten", "sitting"), 3);
        assert_eq!(damerau_levenshtein("kerrage", "courage"), 3);
    }

    #[test]
    fn bounded_variant_cuts_off() {
        assert_eq!(bounded_damerau_levenshtein("kitten", "sitting", 3), Some(3));
        assert_eq!(bounded_damerau_levenshtein("kitten", "sitting", 2), None);
        assert_eq!(bounded_damerau_levenshtein("a", "abcdef", 2), None);
        assert_eq!(bounded_damerau_levenshtein("abc", "acb", 1), Some(1));
    }

    #[test]
    fn non_ascii_and_long_inputs() {
        assert_eq!(damerau_levenshtein("café", "cafe"), 1);
        assert_eq!(damerau_levenshtein("算法", "算发"), 1);
        let long_a = "a".repeat(80);
        let long_b = format!("{}b", "a".repeat(79));
        assert_eq!(damerau_levenshtein(&long_a, &long_b), 1);
    }
}
