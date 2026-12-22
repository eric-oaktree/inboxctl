//! The scanning every language built on the rules engine shares: how a
//! `/regexp/` literal is written. The rule parser walks characters and a
//! display rule slices text, so the reader comes in both shapes.

/// Why no regex literal could be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegexLiteralError {
    /// The text does not start with `/`.
    Missing,
    /// The text ran out before the closing `/`.
    Unterminated,
}

/// Reads the pattern of a `/regexp/` whose opening slash is already taken:
/// `\/` is a literal slash and every other escape passes through for the
/// regex compiler to read. Gives the pattern and how many characters it
/// took, closing slash included; `None` when no slash closes it.
pub fn regex_body(chars: impl Iterator<Item = char>) -> Option<(String, usize)> {
    let mut pattern = String::new();
    let mut taken = 0;
    let mut chars = chars.inspect(|_| taken += 1);
    loop {
        match chars.next()? {
            '/' => break,
            '\\' => match chars.next()? {
                '/' => pattern.push('/'),
                escaped => {
                    pattern.push('\\');
                    pattern.push(escaped);
                }
            },
            plain => pattern.push(plain),
        }
    }
    drop(chars);
    Some((pattern, taken))
}

/// Reads one `/regexp/` off the front of `text`: the pattern, and what
/// follows the closing slash.
pub fn read_regex(text: &str) -> Result<(String, &str), RegexLiteralError> {
    let rest = text.strip_prefix('/').ok_or(RegexLiteralError::Missing)?;
    let (pattern, taken) = regex_body(rest.chars()).ok_or(RegexLiteralError::Unterminated)?;
    let end = rest.char_indices().nth(taken).map_or(rest.len(), |(at, _)| at);
    Ok((pattern, &rest[end..]))
}

#[cfg(test)]
mod tests {
    use super::{RegexLiteralError, read_regex, regex_body};

    #[test]
    fn an_escaped_slash_is_a_slash_and_other_escapes_reach_the_compiler() {
        assert_eq!(read_regex(r"/a\/b\d\\/ rest"), Ok((r"a/b\d\\".to_string(), " rest")));
    }

    #[test]
    fn what_follows_is_cut_on_a_character_boundary() {
        assert_eq!(read_regex("/żółw/ę"), Ok(("żółw".to_string(), "ę")));
        assert_eq!(read_regex("//"), Ok((String::new(), "")));
    }

    #[test]
    fn a_literal_that_never_closes_or_never_opens_says_which() {
        assert_eq!(read_regex("/abc"), Err(RegexLiteralError::Unterminated));
        assert_eq!(read_regex(r"/abc\"), Err(RegexLiteralError::Unterminated));
        assert_eq!(read_regex(r"/abc\/"), Err(RegexLiteralError::Unterminated));
        assert_eq!(read_regex("abc/"), Err(RegexLiteralError::Missing));
    }

    #[test]
    fn the_count_covers_the_closing_slash_and_both_halves_of_an_escape() {
        assert_eq!(regex_body(r"a\/b/tail".chars()), Some(("a/b".to_string(), 5)));
    }
}
