pub fn temps(t: &str) -> impl Iterator<Item = regex::Match<'_>> {
    re!(r"\{[^{}\r\n]*#\d+[^{}\r\n]*\}")
        .find_iter(t)
        .filter(move |m| {
            !(t[..m.start()].ends_with('{') && re!(r"(?i)^\{cite:").is_match(m.as_str()))
        })
}
