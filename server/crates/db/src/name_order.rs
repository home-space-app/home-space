use std::cmp::Ordering;

pub(crate) const DEFAULT_COLLATION: &str = "default";

pub(crate) fn compare_names(left: &str, right: &str) -> Ordering {
    case_folded(left)
        .cmp(case_folded(right))
        .then_with(|| lowercase_before_uppercase(left, right))
}

fn case_folded(name: &str) -> impl Iterator<Item = char> + '_ {
    name.chars().flat_map(char::to_lowercase)
}

fn lowercase_before_uppercase(left: &str, right: &str) -> Ordering {
    right.cmp(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(names: &[&'static str]) -> Vec<&'static str> {
        let mut names = names.to_vec();
        names.sort_by(|left, right| compare_names(left, right));
        names
    }

    #[test]
    fn case_does_not_split_names_apart() {
        assert_eq!(
            sorted(&["banana", "Cherry", "apple", "Banana2"]),
            ["apple", "banana", "Banana2", "Cherry"]
        );
    }

    #[test]
    fn names_that_differ_only_in_case_put_lowercase_first() {
        assert_eq!(
            sorted(&["Notes", "notes", "NOTES"]),
            ["notes", "Notes", "NOTES"]
        );
    }

    #[test]
    fn letters_outside_ascii_are_folded_too() {
        assert_eq!(sorted(&["Ωmega", "ωa"]), ["ωa", "Ωmega"]);
    }
}
