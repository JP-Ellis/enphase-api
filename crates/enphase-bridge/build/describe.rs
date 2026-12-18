//! Parsing of `git describe` output, shared by the build script and the
//! crate's unit tests.

/// Split `git describe --tags` output into the tag and the number of commits
/// since it.
///
/// # Arguments
///
/// * `describe` - Output such as `enphase-bridge/v0.1.0-3-gabc1234`, or the
///   bare tag when the commit is the tagged one.
///
/// # Returns
///
/// The tag and the distance, which is `0` for a bare tag.
pub(crate) fn split_describe(describe: &str) -> (&str, &str) {
    let suffix = describe.rsplitn(3, '-').collect::<Vec<_>>();
    match suffix.as_slice() {
        [hash, distance, tag]
            if hash.strip_prefix('g').is_some_and(|hex| {
                !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit())
            }) && !distance.is_empty()
                && distance.chars().all(|c| c.is_ascii_digit()) =>
        {
            (tag, distance)
        }
        _ => (describe, "0"),
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use rstest::rstest;

    #[rstest]
    #[case::after_tag("enphase-bridge/v0.1.0-3-gabc1234", ("enphase-bridge/v0.1.0", "3"))]
    #[case::at_tag("enphase-bridge/v0.1.0", ("enphase-bridge/v0.1.0", "0"))]
    fn splits_describe_output(#[case] describe: &str, #[case] expected: (&str, &str)) {
        assert_eq!(crate::describe::split_describe(describe), expected);
    }
}
