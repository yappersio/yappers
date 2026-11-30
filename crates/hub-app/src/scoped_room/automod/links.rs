//! AutoMod's link rule (2026-11-27): the links a message carries, their
//! normalised hosts, and whether the Space's mode and domain list refuse
//! one. Domains are compared lowercased and punycoded, with `www.` and a
//! trailing dot removed; a listed domain covers its subdomains.
//!
//! External findings 5, B13: a link is judged by the host a browser opens.
//! A backslash ends a web address's authority as a slash does (the WHATWG
//! URL rules the desktop follows), so `https://evil.com\@allowed.com` opens
//! `evil.com`; and the markup the desktop strips from a word's edges --
//! `*`, `_`, `~`, `|` and the backtick -- never hides the address inside.

use hub_core::room_scoped_control::RoomAutoModLinkMode;

/// The normalized host of one URL token, if the token carries a link.
#[must_use]
pub(super) fn normalise_host(token: &str) -> Option<String> {
    let token = token.trim_matches(|character: char| {
        matches!(
            character,
            '(' | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | '"'
                | '\''
                | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '.'
                | '*'
                | '_'
                | '~'
                | '|'
                | '`'
        )
    });
    if token.is_empty() {
        return None;
    }
    if !token.contains("://") && token.contains('@') {
        return None;
    }
    let parsed = if let Some(rest) = token
        .strip_prefix("http://")
        .or_else(|| token.strip_prefix("https://"))
    {
        // A scheme names a link even when its authority is malformed.
        return Some(host_of(rest));
    } else if token.starts_with("www.") {
        url::Url::parse(&format!("http://{token}")).ok()
    } else if token.contains("://") {
        return Some(host_of(token.split_once("://")?.1));
    } else if (token.contains('/') && token.contains('.'))
        || looks_like_domain(token.split(':').next().unwrap_or(token))
    {
        url::Url::parse(&format!("http://{token}")).ok()
    } else {
        None
    }?;
    parsed.host_str().map(normalise_domain)
}

/// The authority before the first `/`, `\`, `?` or `#`, without userinfo or port,
/// normalized.
fn host_of(authority: &str) -> String {
    let authority = authority
        .split(['/', '\\', '?', '#'])
        .next()
        .unwrap_or(authority);
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let authority = if let Some(rest) = authority.strip_prefix('[') {
        // An IPv6 literal; keep the brackets' content only for matching.
        rest.split(']').next().unwrap_or(rest)
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    normalise_domain(authority)
}

/// `domain` lowercased and punycoded, without a leading `www.` or trailing
/// dot.
#[must_use]
pub(super) fn normalise_domain(domain: &str) -> String {
    let domain = domain.trim().trim_end_matches('.');
    let domain = domain
        .strip_prefix("www.")
        .or_else(|| domain.strip_prefix("WWW."))
        .unwrap_or(domain);
    // `idna` through `url` turns a Unicode host into its punycode form.
    url::Url::parse(&format!("http://{domain}/"))
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .map_or_else(
            || domain.to_ascii_lowercase(),
            |host| host.to_ascii_lowercase(),
        )
}

/// A domain list entry typed by a moderator, normalized; `None` when it is
/// not a host.
#[must_use]
pub fn domain_input(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let with_scheme = text.contains("://");
    let parsed = if with_scheme {
        url::Url::parse(text).ok()?
    } else {
        url::Url::parse(&format!("http://{text}/")).ok()?
    };
    let host = normalise_domain(parsed.host_str()?);
    if host.is_empty() || host.len() > hub_core::limits::ROOM_AUTOMOD_DOMAIN_BYTES {
        return None;
    }
    Some(host)
}

/// Whether `token` looks like a bare domain: a dotted name whose last label
/// is alphabetic and at least two characters long.
fn looks_like_domain(token: &str) -> bool {
    let mut labels = token.split('.');
    let first = labels.next().unwrap_or_default();
    let mut last = first;
    let mut count = 1;
    for label in labels {
        last = label;
        count += 1;
    }
    count >= 2
        && !first.is_empty()
        && !last.is_empty()
        && last
            .chars()
            .all(|character| character.is_ascii_alphabetic())
        && (2..=63).contains(&last.len())
}

/// The normalized hosts of every link in `text`.
#[must_use]
pub(super) fn hosts(text: &str) -> Vec<String> {
    text.split_whitespace().filter_map(normalise_host).collect()
}

/// Whether `host` is `domain` or one of its subdomains.
#[must_use]
pub(super) fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

/// Whether `text` breaks `mode` against `domains`.
#[must_use]
pub(super) fn violates(mode: RoomAutoModLinkMode, domains: &[&str], text: &str) -> bool {
    if mode == RoomAutoModLinkMode::OFF {
        return false;
    }
    let hosts = hosts(text);
    match mode {
        RoomAutoModLinkMode::BLOCK_ALL => !hosts.is_empty(),
        RoomAutoModLinkMode::ALLOW => hosts
            .iter()
            .any(|host| !domains.iter().any(|domain| domain_matches(host, domain))),
        RoomAutoModLinkMode::BLOCK => hosts
            .iter()
            .any(|host| domains.iter().any(|domain| domain_matches(host, domain))),
        _ => false,
    }
}
