macro_rules! re {
    ($s:literal) => {{
        static R: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($s).unwrap());
        &*R
    }};
}
pub fn s(v: &serde_json::Value) -> &str {
    v.as_str().unwrap_or_default()
}

/// Accept only complete UTF-8 Journal Article records emitted by metadata::encode.
/// Check record boundaries separately so a truncated last entry cannot be ignored.
pub fn validate_batch(bytes: &[u8], tagged: bool, expected: usize) -> anyhow::Result<()> {
    let text = std::str::from_utf8(bytes)?;
    let valid = if tagged {
        re!(
            r"\A%0 (?:Journal Article|Preprint|Electronic Article|Book|Book Section|Conference Paper|Thesis|Report|Web Page|Dataset|Computer Program)\r\n(?:%A [^\r\n\x00]+\r\n)+%D [1-9][0-9]{3}\r\n%T [^\r\n\x00]+(?:\r\n%J [^\r\n\x00]+)?(?:\r\n%[VNPR@U] [^\r\n\x00]+)*\z"
        )
    } else {
        re!(
            r"\ATY  - JOUR\r\n(?:AU  - [^\r\n\x00]+\r\n)+TI  - [^\r\n\x00]+\r\nT2  - [^\r\n\x00]+\r\nPY  - [1-9][0-9]{3}(?:\r\n(?:VL|IS|SP|EP|DO|UR|SN)  - [^\r\n\x00]+)*\r\nER  - \z"
        )
    };
    let mut n = 0;
    for row in text.split_terminator("\r\n\r\n") {
        anyhow::ensure!(valid.is_match(row), "Invalid delivery record {}", n + 1);
        n += 1;
    }
    anyhow::ensure!(
        text.ends_with("\r\n\r\n") && n > 0 && n == expected,
        "Incomplete delivery batch"
    );
    Ok(())
}
