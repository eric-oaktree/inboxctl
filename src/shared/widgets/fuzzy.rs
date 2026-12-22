//! Matching a typed query against a list of names.

/// Case-insensitive fuzzy match: every whitespace-separated query word must
/// appear as a subsequence of the label. Lower scores are better; contiguous
/// and early matches in short labels win.
pub fn fuzzy_score(query: &str, label: &str) -> Option<usize> {
    let hay = label.to_lowercase().chars().collect::<Vec<_>>();
    let mut total = 0;
    for word in query.split_whitespace() {
        let word = word.to_lowercase().chars().collect::<Vec<_>>();
        total += word_score(&word, &hay)?;
    }
    Some(total * 4 + hay.len())
}

/// Greedy first subsequence match; scores by gap size plus start position.
///
/// A match that begins a word of the label is as early as the word is,
/// not as far in as its first character: "Przemysław" in "Alexander
/// Przemysław <przemyslaw@example.com>" is the label's second word, and
/// costs 1, not 10. What was typed is a word in the making, so the reader
/// looking for it starts at the word starts.
fn word_score(word: &[char], hay: &[char]) -> Option<usize> {
    let mut position = 0;
    let mut first = None;
    for &wanted in word {
        let found = hay[position..].iter().position(|&c| c == wanted)? + position;
        first.get_or_insert(found);
        position = found + 1;
    }
    let first = first?;
    let span = position - first;
    Some((span - word.len()) * 2 + start_cost(hay, first))
}

/// How far into the label a match starting at `at` is: its word's index
/// when it starts one, its character offset otherwise.
fn start_cost(hay: &[char], at: usize) -> usize {
    let boundary = |i: usize| i == 0 || !hay[i - 1].is_alphanumeric();
    if !boundary(at) {
        return at;
    }
    (0..at).filter(|&i| hay[i].is_alphanumeric() && boundary(i)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_match_at_a_word_start_is_not_charged_for_the_words_before_it() {
        // Same length, same characters matched; only where the word
        // begins differs.
        let at_word = fuzzy_score("work", "Personal/Work").unwrap();
        let mid_word = fuzzy_score("work", "Personalxwork").unwrap();
        assert!(at_word < mid_word);
        // Nearer words still come first.
        assert!(fuzzy_score("bo", "bo ann <a@b.c>").unwrap() < fuzzy_score("bo", "ann bo <a@b.c>").unwrap());
    }
}
