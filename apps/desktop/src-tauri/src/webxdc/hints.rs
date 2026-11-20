//! Resource hints a mini app may never use. WebKit opens a socket for
//! `<link rel=preconnect>` from its network process, past the proxy and the
//! content rule list (Mac check, 2026-11-20), and a raw connection to a chosen
//! host leaks the user's address. Every HTML document the `xdc:` handler
//! serves is rewritten here before the engine's preload scanner sees it; the
//! prelude (`hints.js`) covers what a script adds later.
//!
//! The rewrite is deliberately overbroad and shape-preserving. Every `<link`
//! in the text, wherever it stands (a comment, a script, another tag's value),
//! is read as a start tag with the HTML tokenizer's attribute rules, and in
//! each `rel` value a hint token is overwritten with `x` letters of the same
//! length, and every `&` of a token that holds one becomes `x` (a character
//! reference could spell a hint after decoding). Only letters, `-` and `&`
//! ever change, and none of them moves a tag, quote or comment boundary, so
//! the browser tokenizes the rewritten page exactly as the original, minus the
//! hints.

/// The `rel` tokens that make an engine resolve, connect or fetch ahead of
/// use. Compared ASCII case-insensitively, as the engine does.
pub(crate) const HINT_TOKENS: [&str; 6] = [
    "preconnect",
    "dns-prefetch",
    "prefetch",
    "preload",
    "modulepreload",
    "prerender",
];

/// Put first in every served document, so even a hint the rewrite missed
/// cannot resolve a name.
pub(crate) const DNS_PREFETCH_OFF_META: &str =
    "<meta http-equiv=\"x-dns-prefetch-control\" content=\"off\">";

/// Work allowed per input byte, plus a floor. Nested `<link` text can make one
/// byte part of several candidate tags; a page past this bound is refused
/// rather than served with its hints unchecked.
const WORK_PER_BYTE: usize = 8;
const WORK_FLOOR: usize = 1 << 20;

/// The page with every resource hint neutralised, or `None` when the page is
/// shaped to make the scan super-linear (the caller refuses it).
pub(crate) fn neutralize(html: &[u8]) -> Option<Vec<u8>> {
    let mut output = html.to_vec();
    let mut budget = html
        .len()
        .saturating_mul(WORK_PER_BYTE)
        .saturating_add(WORK_FLOOR);
    let mut at = 0;
    while let Some(offset) = html.get(at..).and_then(|rest| find(rest, b'<')) {
        let open = at + offset;
        at = open + 1;
        if link_start_tag(html, open) {
            neutralize_tag(html, open + "<link".len(), &mut output, &mut budget)?;
        }
    }
    Some(output)
}

/// `<link` followed by what ends a tag name: whitespace, `/` or `>`.
fn link_start_tag(html: &[u8], open: usize) -> bool {
    html.get(open..open + 5)
        .is_some_and(|name| name.eq_ignore_ascii_case(b"<link"))
        && html
            .get(open + 5)
            .is_some_and(|&byte| is_space(byte) || byte == b'/' || byte == b'>')
}

/// Walk one candidate tag's attributes from `at` (just past the tag name) to
/// its `>` or the end of input, with the tokenizer's attribute states, and
/// neutralise the hint tokens of every `rel` value.
fn neutralize_tag(html: &[u8], mut at: usize, output: &mut [u8], budget: &mut usize) -> Option<()> {
    let end = html.len();
    loop {
        // Before attribute name: whitespace and a stray `/` are skipped.
        let skipped = run(html, at, |byte| is_space(byte) || byte == b'/');
        spend(budget, skipped + 1)?;
        at += skipped;
        if at >= end || html[at] == b'>' {
            return Some(());
        }
        // The first name character is taken whatever it is, `=` included.
        let name_start = at;
        at += 1;
        let name = run(html, at, |byte| {
            !(is_space(byte) || byte == b'/' || byte == b'>' || byte == b'=')
        });
        spend(budget, name)?;
        at += name;
        let is_rel = html[name_start..at].eq_ignore_ascii_case(b"rel");
        let gap = run(html, at, is_space);
        spend(budget, gap)?;
        at += gap;
        if at >= end || html[at] != b'=' {
            continue;
        }
        at += 1;
        let gap = run(html, at, is_space);
        spend(budget, gap)?;
        at += gap;
        let (value_start, value_end, next) = match html.get(at) {
            None | Some(b'>') => return Some(()),
            Some(&quote @ (b'"' | b'\'')) => {
                let start = at + 1;
                let close = html.get(start..).and_then(|rest| find(rest, quote));
                let value_end = close.map_or(end, |offset| start + offset);
                spend(budget, value_end - start)?;
                (start, value_end, value_end + 1)
            }
            Some(_) => {
                let length = run(html, at, |byte| !(is_space(byte) || byte == b'>'));
                spend(budget, length)?;
                (at, at + length, at + length)
            }
        };
        if is_rel {
            neutralize_value(html, value_start, value_end, output);
        }
        if next >= end {
            return Some(());
        }
        at = next;
    }
}

/// Overwrite each hint token of one `rel` value in place, and the `&` of any
/// token that holds one.
fn neutralize_value(html: &[u8], start: usize, end: usize, output: &mut [u8]) {
    let mut at = start;
    while at < end {
        at += run(&html[..end], at, is_space);
        let token_start = at;
        at += run(&html[..end], at, |byte| !is_space(byte));
        let token = &html[token_start..at];
        if token.is_empty() {
            continue;
        }
        let target = &mut output[token_start..at];
        if is_hint(token) {
            target.fill(b'x');
        } else if token.contains(&b'&') {
            for byte in target.iter_mut().filter(|byte| **byte == b'&') {
                *byte = b'x';
            }
        }
    }
}

/// Whether one `rel` token is a resource hint.
pub(crate) fn is_hint(token: &[u8]) -> bool {
    HINT_TOKENS
        .iter()
        .any(|hint| token.eq_ignore_ascii_case(hint.as_bytes()))
}

/// HTML whitespace after input preprocessing (CR counts: it becomes LF).
fn is_space(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

/// How many bytes from `from` satisfy `keep`.
fn run(bytes: &[u8], from: usize, keep: impl Fn(u8) -> bool) -> usize {
    bytes.get(from..).map_or(0, |rest| {
        rest.iter().take_while(|&&byte| keep(byte)).count()
    })
}

fn find(bytes: &[u8], wanted: u8) -> Option<usize> {
    bytes.iter().position(|&byte| byte == wanted)
}

fn spend(budget: &mut usize, work: usize) -> Option<()> {
    *budget = budget.checked_sub(work)?;
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewrite(html: &str) -> String {
        String::from_utf8(neutralize(html.as_bytes()).expect("within the work bound"))
            .expect("the rewrite keeps UTF-8")
    }

    #[test]
    fn every_hint_token_is_neutralised_and_other_tokens_stay() {
        for hint in HINT_TOKENS {
            let page = format!("<link rel=\"{hint}\" href=\"http://127.0.0.1:9/\">");
            let out = rewrite(&page);
            assert!(!out.contains(hint), "{hint} must be gone: {out}");
            assert_eq!(out.len(), page.len(), "the rewrite keeps the length");
        }
        assert_eq!(
            rewrite("<link rel=\"stylesheet preload icon\" href=a.css>"),
            "<link rel=\"stylesheet xxxxxxx icon\" href=a.css>"
        );
    }

    #[test]
    fn odd_casing_quotes_and_token_order_are_covered() {
        for (page, kept) in [
            (
                "<LINK REL=PreConnect HREF=//x>",
                "<LINK REL=xxxxxxxxxx HREF=//x>",
            ),
            (
                "<Link\trel='icon\nDNS-Prefetch'>",
                "<Link\trel='icon\nxxxxxxxxxxxx'>",
            ),
            ("<link/rel=prefetch />", "<link/rel=xxxxxxxx />"),
            ("<link/rel=prefetch/>", "<link/rel=prefetch/>"),
            (
                "<link rel = \"modulepreload\">",
                "<link rel = \"xxxxxxxxxxxxx\">",
            ),
            (
                "<link href=x rel=\"prerender  PRELOAD\">",
                "<link href=x rel=\"xxxxxxxxx  xxxxxxx\">",
            ),
            (
                "<link title=\"rel=preconnect\" rel=icon>",
                "<link title=\"rel=preconnect\" rel=icon>",
            ),
        ] {
            assert_eq!(rewrite(page), kept, "{page}");
        }
    }

    #[test]
    fn a_duplicate_rel_and_an_unquoted_value_ending_at_the_tag_are_covered() {
        assert_eq!(
            rewrite("<link rel=icon rel=preconnect>"),
            "<link rel=icon rel=xxxxxxxxxx>"
        );
        assert_eq!(rewrite("<link rel=preconnect>x"), "<link rel=xxxxxxxxxx>x");
    }

    #[test]
    fn a_character_reference_in_a_rel_token_is_disarmed() {
        for page in [
            "<link rel=\"&#112;reconnect\">",
            "<link rel='&#x70;&#x72;eload'>",
            "<link rel=x&#32;preconnect>",
            "<link rel=\"pre&NewLine;connect\">",
        ] {
            let out = rewrite(page);
            assert!(!out.contains('&'), "{page} -> {out}");
            assert_eq!(out.len(), page.len());
        }
    }

    #[test]
    fn link_text_in_comments_cdata_and_scripts_is_neutralised_too() {
        let page = "<!-- <link rel=preconnect href=//a> --><svg><![CDATA[<link rel=preload>]]></svg>\
<script>var s = '<link rel=\"prefetch\" href=//b>';</script>";
        let out = rewrite(page);
        for hint in ["preconnect", "preload", "prefetch"] {
            assert!(!out.contains(hint), "{hint} in {out}");
        }
        assert!(out.starts_with("<!-- <link rel=xxxxxxxxxx href=//a> -->"));
    }

    #[test]
    fn a_fake_tag_inside_a_comment_cannot_hide_a_real_one() {
        // The comment's `<link` reads as a tag whose quoted rel runs over the
        // real tag; the real tag is still a candidate of its own.
        let page = "<!-- <link rel='preconnect --> <link rel=preconnect href=//x>'";
        let out = rewrite(page);
        assert!(
            out.contains("<link rel=xxxxxxxxxx href=//x>"),
            "the real tag must be neutralised: {out}"
        );
        assert!(out.contains("<!-- <link rel='"), "no boundary moved: {out}");
    }

    #[test]
    fn other_tags_and_near_misses_are_untouched() {
        for page in [
            "<a rel=prefetch href=x>",
            "<linkx rel=preconnect>",
            "<link",
            "<link rel",
            "<link rel=",
            "text with preconnect and preload words",
            "</link rel=preconnect>",
            "if (a<linkCount) {}",
        ] {
            assert_eq!(rewrite(page), page, "{page}");
        }
    }

    #[test]
    fn an_unterminated_tag_is_still_neutralised_to_the_end() {
        assert_eq!(rewrite("<link rel=\"preload"), "<link rel=\"xxxxxxx");
        assert_eq!(rewrite("<link rel=preconnect"), "<link rel=xxxxxxxxxx");
    }

    #[test]
    fn multibyte_text_survives() {
        let page = "<p>çğü 🎉</p><link rel=\"préconnect preconnect\">";
        assert_eq!(
            rewrite(page),
            "<p>çğü 🎉</p><link rel=\"préconnect xxxxxxxxxx\">"
        );
    }

    #[test]
    fn a_huge_ordinary_page_is_scanned_within_the_bound() {
        let mut page = String::from("<!doctype html><head>");
        for index in 0..20_000 {
            page.push_str(&format!(
                "<link rel=\"stylesheet preload\" href=\"s{index}.css\"><p>{}</p>",
                "x".repeat(200)
            ));
        }
        let out = rewrite(&page);
        assert!(!out.contains("preload"));
        assert_eq!(out.len(), page.len());
    }

    #[test]
    fn a_page_shaped_for_quadratic_work_is_refused_without_panicking() {
        // No `>` ever closes a candidate, so each one runs to the end.
        for unit in ["<link a=", "<link a=\"", "<link a='"] {
            let page = unit.repeat(400_000);
            assert!(neutralize(page.as_bytes()).is_none(), "{unit}");
        }
    }

    #[test]
    fn arbitrary_bytes_never_panic() {
        let mut seed = 0x2545_f491_u32;
        for _ in 0..2_000 {
            let length = (seed % 64) as usize;
            let mut page = Vec::with_capacity(length);
            for _ in 0..length {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                page.push(b"<lInK rel=\"' &>/ \tpreconnect"[(seed % 28) as usize]);
            }
            let out = neutralize(&page).expect("short input is in bound");
            assert_eq!(out.len(), page.len());
        }
    }
}
