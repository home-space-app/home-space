use std::collections::HashSet;

use db::PrefixQuery;

const MAX_QUERY_TERMS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Lower,
    Upper,
    Digit,
}

fn class(c: char) -> Class {
    if c.is_numeric() {
        Class::Digit
    } else if c.is_uppercase() {
        Class::Upper
    } else {
        Class::Lower
    }
}

fn runs(input: &str) -> impl Iterator<Item = &str> {
    input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|run| !run.is_empty())
}

fn splits_before(chars: &[char], index: usize) -> bool {
    match index
        .checked_sub(1)
        .map(|prev| (class(chars[prev]), class(chars[index])))
    {
        None => false,
        Some((Class::Lower, Class::Upper)) => true,
        Some((Class::Digit, Class::Lower | Class::Upper)) => true,
        Some((Class::Lower | Class::Upper, Class::Digit)) => true,
        Some((Class::Upper, Class::Upper)) => chars
            .get(index + 1)
            .is_some_and(|next| class(*next) == Class::Lower),
        Some(_) => false,
    }
}

fn parts(run: &str) -> Vec<String> {
    let chars = run.chars().collect::<Vec<_>>();
    let mut parts = Vec::<String>::new();
    for (index, c) in chars.iter().enumerate() {
        if index == 0 || splits_before(&chars, index) {
            parts.push(String::new());
        }
        if let Some(part) = parts.last_mut() {
            part.extend(c.to_lowercase());
        }
    }
    parts
}

fn push_unique(terms: &mut Vec<String>, seen: &mut HashSet<String>, term: String) {
    if !seen.contains(&term) {
        seen.insert(term.clone());
        terms.push(term);
    }
}

pub fn index_terms(text: &str, max_terms: usize) -> String {
    let mut terms = Vec::<String>::new();
    let mut seen = HashSet::<String>::new();
    for run in runs(text) {
        let pieces = parts(run);
        if pieces.len() > 1 {
            push_unique(&mut terms, &mut seen, run.to_lowercase());
        }
        for piece in pieces {
            push_unique(&mut terms, &mut seen, piece);
        }
        if terms.len() >= max_terms {
            terms.truncate(max_terms);
            break;
        }
    }
    terms.join(" ")
}

pub fn prefix_query(input: &str) -> PrefixQuery {
    let mut seen = HashSet::<String>::new();
    runs(input)
        .flat_map(parts)
        .filter(|term| seen.insert(term.clone()))
        .take(MAX_QUERY_TERMS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_LIMIT: usize = usize::MAX;

    fn terms(text: &str) -> Vec<String> {
        index_terms(text, NO_LIMIT)
            .split(' ')
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn separators_split_words_and_extension() {
        assert_eq!(
            terms("my-file_v2.txt"),
            ["my", "file", "v2", "v", "2", "txt"]
        );
    }

    #[test]
    fn camel_case_keeps_whole_word_and_parts() {
        assert_eq!(terms("holidayPhoto"), ["holidayphoto", "holiday", "photo"]);
    }

    #[test]
    fn acronyms_split_before_the_next_word() {
        assert_eq!(terms("HTMLParser"), ["htmlparser", "html", "parser"]);
    }

    #[test]
    fn digits_split_from_letters() {
        assert_eq!(terms("IMG_2024"), ["img", "2024"]);
        assert_eq!(terms("photo2024"), ["photo2024", "photo", "2024"]);
    }

    #[test]
    fn unicode_letters_are_lowercased() {
        assert_eq!(terms("Отчёт-Годовой"), ["отчёт", "годовой"]);
    }

    #[test]
    fn repeated_terms_are_indexed_once() {
        assert_eq!(terms("a a A"), ["a"]);
    }

    #[test]
    fn term_count_is_capped() {
        assert_eq!(index_terms("one two three four", 2), "one two");
    }

    #[test]
    fn blank_text_has_no_terms() {
        assert_eq!(index_terms(" - _ ", NO_LIMIT), "");
    }

    fn query(terms: &[&str]) -> PrefixQuery {
        terms.iter().copied().collect()
    }

    #[test]
    fn query_requires_every_word_as_prefix() {
        assert_eq!(prefix_query("holi pho"), query(&["holi", "pho"]));
    }

    #[test]
    fn query_splits_camel_case_like_the_index() {
        assert_eq!(prefix_query("holidayPhoto"), query(&["holiday", "photo"]));
    }

    #[test]
    fn query_drops_search_syntax() {
        assert_eq!(prefix_query("a' | !b & (c)"), query(&["a", "b", "c"]));
    }

    #[test]
    fn blank_query_is_empty() {
        assert!(prefix_query("  -- ").is_empty());
    }

    #[test]
    fn query_term_count_is_capped() {
        let letter = |n: u8| char::from(b'a' + n);
        let input = (0..40u8)
            .map(|n| format!("{}{}", letter(n / 26), letter(n % 26)))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(prefix_query(&input).len(), MAX_QUERY_TERMS);
    }
}
