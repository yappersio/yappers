//! Takes the secrets out of the text "Save logs" writes (test round 1, T26).
//!
//! The log lines and the diagnostics are made of fields that carry no secret, and the types that
//! do hold one print `[REDACTED]`. This pass is the second line: it cuts whatever is *shaped* like
//! a secret out of the finished text, so a line added tomorrow cannot leak one. Six passes, each
//! over the text the one before left:
//!
//! 1. links: the whole body of every link -- a deep link (an invite or a join link is a secret in
//!    itself) and any web link, whose host and path tell what was visited or used -- except a
//!    link to our own servers (`yappers.io` and its subdomains: the bundled relays), which only
//!    loses its user info;
//! 2. IP addresses: IPv4 dotted quads with or without a port, and bracketed or bare IPv6
//!    addresses with or without a port (PRIV-4). A third-party warning line often prints the
//!    socket it failed to reach; none of that address survives into a log or the diagnostics;
//! 3. word lists: twelve or more lowercase words of three to eight letters in a row -- the shape
//!    of recovery words. This runs before the named secrets, whose value ends at a blank and
//!    would leave the eleven words after the first one to be found here;
//! 4. named secrets: the value after a name that says it is one (`password`, `seed`, `token`,
//!    `authorization`, anything ending in `key`, ...) and an `=` or a `:`, quoted or not;
//! 5. byte arrays: a list of 16 or more numbers 0 to 255, which is how `Debug` prints a key or an
//!    id -- cut to its first four bytes, the short form an id has everywhere else in Hub;
//! 6. long tokens: a run of 32 or more letters, digits, `_` and `-`. A hex run keeps its first
//!    eight digits (the ids of a log line stay comparable between two devices), any other run
//!    with both letters and digits goes whole.
//!
//! A seventh pass, [`tag_ids`], runs where lines are kept (ADR 0067): the value of a field that
//! names an account, a peer, a room, a device, an endpoint or an origin becomes a short salted
//! tag (`~1a2b3c4d`). Lines of one install stay correlatable; the stored log names no one.
//!
//! Message text and recovery words are never written to a log in the first place; that is the
//! rule, and this pass only catches a slip of it. The result of a pass is stable: redacting
//! redacted text changes nothing.

const REDACTED: &str = "[redacted]";
const REDACTED_IP: &str = "[redacted ip]";
const REDACTED_WORDS: &str = "[redacted words]";
/// The characters of a hex run that stay.
const HEX_KEPT: usize = 8;
/// A run this long, of letters and digits, is taken for a key or a token.
const MIN_TOKEN_LEN: usize = 32;
/// A list this long, of small numbers, is taken for a key or an id.
const MIN_BYTE_ARRAY: usize = 16;
/// The numbers of a byte array that stay.
const BYTES_KEPT: usize = 4;
/// A run this long, of short lowercase words, is taken for recovery words.
const MIN_RECOVERY_WORDS: usize = 12;
/// What a name must contain to be taken for the name of a secret (lowercase).
const SECRET_NAME_PARTS: [&str; 15] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "seed",
    "mnemonic",
    "token",
    "credential",
    "authorization",
    "cookie",
    "bearer",
    "private",
    "phrase",
    "words",
    "pairingcode",
];
/// The codes of a friend, an invite, a join or a Space, which anyone holding can use.
const SECRET_CODE_NAMES: [&str; 5] = [
    "invitecode",
    "friendcode",
    "joincode",
    "shortcode",
    "spacecode",
];
/// Content fields are forbidden by the logging rules; also remove an accidental field on export.
const CONTENT_NAMES: [&str; 10] = [
    "message",
    "messagetext",
    "messagebody",
    "body",
    "text",
    "content",
    "payload",
    "plaintext",
    "ciphertext",
    "caption",
];

/// `text` with everything shaped like a secret cut out (see the module doc).
pub(crate) fn redact_secrets(text: &str) -> String {
    let text = redact_links(text);
    let text = redact_profile_paths(&text);
    let text = redact_ip_addresses(&text);
    let text = redact_word_runs(&text);
    let text = redact_named_secrets(&text);
    let text = redact_byte_arrays(&text);
    redact_long_tokens(&text)
}

/// The folder name after `\Users\`, `/Users/` or `/home/` replaced by `[user]`: a data-folder path
/// in a log line names the operating-system account, which often is a real name.
fn redact_profile_paths(text: &str) -> String {
    const ROOTS: [&str; 3] = ["\\users\\", "/users/", "/home/"];
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut index = 0;
    while index < text.len() {
        let Some(root) = ROOTS
            .iter()
            .find(|root| lower.as_bytes()[index..].starts_with(root.as_bytes()))
        else {
            index += 1;
            continue;
        };
        let name_start = index + root.len();
        let name_end = text[name_start..]
            .find(['\\', '/', '\n', '\r', '"', '\''])
            .map_or(text.len(), |offset| name_start + offset);
        if name_end > name_start {
            out.push_str(&text[copied..name_start]);
            out.push_str("[user]");
            copied = name_end;
        }
        index = name_end.max(name_start);
    }
    out.push_str(&text[copied..]);
    out
}

/// A text copied with some of its ranges replaced. Ranges come in order and never overlap, and
/// always begin and end next to an ASCII byte, so they are on character boundaries.
struct Rewrite<'a> {
    text: &'a str,
    out: String,
    copied: usize,
}

impl<'a> Rewrite<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            out: String::with_capacity(text.len()),
            copied: 0,
        }
    }

    fn replace(&mut self, start: usize, end: usize, with: &str) {
        if let Some(kept) = self.text.get(self.copied..start) {
            self.out.push_str(kept);
            self.out.push_str(with);
            self.copied = end;
        }
    }

    fn finish(mut self) -> String {
        if let Some(rest) = self.text.get(self.copied..) {
            self.out.push_str(rest);
        }
        self.out
    }
}

/// The field names (lowercase, without `_`) whose value is an id or an address of someone.
const ID_FIELD_NAMES: [&str; 26] = [
    "account",
    "accountid",
    "peer",
    "peerid",
    "room",
    "roomid",
    "space",
    "spaceid",
    "device",
    "deviceid",
    "endpoint",
    "endpointid",
    "origin",
    "node",
    "nodeid",
    "member",
    "sender",
    "owner",
    "author",
    "contact",
    "friend",
    "holder",
    "remote",
    "target",
    "addr",
    "address",
];

/// Whether `name` is the name of an id field ([`ID_FIELD_NAMES`]).
fn is_id_name(name: &str) -> bool {
    let plain = name.to_ascii_lowercase().replace('_', "");
    ID_FIELD_NAMES.contains(&plain.as_str())
}

/// Replaces the value of every id field in `text` with its salted tag under `salt` (see the
/// module doc). A value already redacted or tagged stays as it is.
pub(crate) fn tag_ids(text: &str, salt: &[u8; 32]) -> String {
    let bytes = text.as_bytes();
    let mut rewrite = Rewrite::new(text);
    let mut at = 0;
    while at < bytes.len() {
        if !is_ident_byte(bytes[at]) {
            at += 1;
            continue;
        }
        let name_end = at + run_len(bytes, at, is_ident_byte);
        let preceded = at > 0 && is_ident_byte(bytes[at - 1]);
        let start = if !preceded && text.get(at..name_end).is_some_and(is_id_name) {
            value_start(bytes, name_end)
        } else {
            None
        };
        at = match start {
            Some(start) => {
                let end = value_end(bytes, start);
                let value = text.get(start..end).unwrap_or("");
                if !value.is_empty() && !value.starts_with('[') && !value.starts_with('~') {
                    let tag = format!(
                        "~{}",
                        hub_crypto::data_at_rest::log_tag_with(salt, value.as_bytes())
                    );
                    rewrite.replace(start, end, &tag);
                }
                end.max(name_end)
            }
            None => name_end,
        };
    }
    rewrite.finish()
}

/// How many bytes from `from` on satisfy `keep`.
fn run_len(bytes: &[u8], from: usize, keep: fn(u8) -> bool) -> usize {
    bytes.get(from..).map_or(0, |rest| {
        rest.iter().take_while(|&&byte| keep(byte)).count()
    })
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn is_blank(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

// -- Links --

fn is_scheme_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-')
}

/// Where a link ends: at the first space, quote, bracket or comma after `from`.
fn link_end(bytes: &[u8], from: usize) -> usize {
    let stop = |byte: u8| {
        byte.is_ascii_whitespace()
            || matches!(
                byte,
                b'"' | b'\'' | b'<' | b'>' | b')' | b']' | b'}' | b',' | b'\\'
            )
    };
    bytes.get(from..).map_or(from, |rest| {
        from + rest
            .iter()
            .position(|&byte| stop(byte))
            .unwrap_or(rest.len())
    })
}

/// The `@` that ends the user info of the link whose body spans `body..end`, if it has any.
fn userinfo_end(bytes: &[u8], body: usize, end: usize) -> Option<usize> {
    let authority = bytes.get(body..end)?;
    let authority_len = authority
        .iter()
        .position(|&byte| matches!(byte, b'/' | b'?' | b'#'))
        .unwrap_or(authority.len());
    let at = authority
        .get(..authority_len)?
        .iter()
        .rposition(|&byte| byte == b'@')?;
    (at > 0).then_some(body + at)
}

/// Whether the link whose body spans `body..end` names `yappers.io` or a subdomain of it.
fn is_our_host(text: &str, bytes: &[u8], body: usize, end: usize) -> bool {
    let start = userinfo_end(bytes, body, end).map_or(body, |at| at + 1);
    let Some(authority) = text.get(start..end) else {
        return false;
    };
    let host = authority
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host == "yappers.io" || host.ends_with(".yappers.io")
}

fn redact_links(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut rewrite = Rewrite::new(text);
    let mut from = 0;
    while let Some(found) = bytes
        .get(from..)
        .and_then(|rest| rest.windows(3).position(|window| window == b"://"))
    {
        let colon = from + found;
        let body = colon + 3;
        // A link this pass redacted already: its marker is not a body to redact again.
        if text
            .get(body..)
            .is_some_and(|rest| rest.starts_with(REDACTED))
        {
            from = body + REDACTED.len();
            continue;
        }
        let end = link_end(bytes, body);
        let scheme_start = bytes
            .get(..colon)
            .and_then(|head| head.iter().rposition(|&byte| !is_scheme_byte(byte)))
            .map_or(0, |at| at + 1);
        let scheme = text.get(scheme_start..colon).unwrap_or("");
        if end > body {
            let ours = !scheme.to_ascii_lowercase().ends_with("yappers")
                && is_our_host(text, bytes, body, end);
            if !ours {
                rewrite.replace(body, end, REDACTED);
            } else if let Some(at) = userinfo_end(bytes, body, end) {
                rewrite.replace(body, at, REDACTED);
            }
        }
        from = end.max(body);
    }
    rewrite.finish()
}

// -- IP addresses --

fn is_ip_start_boundary(byte: u8) -> bool {
    !byte.is_ascii_alphanumeric() && !matches!(byte, b'.' | b'_' | b'-')
}

/// The end of an IPv4 address at `start`, with an optional valid port.
fn ipv4_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut at = start;
    for octet in 0..4 {
        let digits = run_len(bytes, at, |byte| byte.is_ascii_digit());
        if digits == 0 || digits > 3 {
            return None;
        }
        let value = std::str::from_utf8(bytes.get(at..at + digits)?)
            .ok()?
            .parse::<u16>()
            .ok()?;
        if value > 255 {
            return None;
        }
        at += digits;
        if octet < 3 {
            if bytes.get(at) != Some(&b'.') {
                return None;
            }
            at += 1;
        }
    }
    let mut end = at;
    let mut has_port = false;
    if bytes.get(at) == Some(&b':') {
        let port_start = at + 1;
        let digits = run_len(bytes, port_start, |byte| byte.is_ascii_digit());
        if (1..=5).contains(&digits)
            && std::str::from_utf8(bytes.get(port_start..port_start + digits)?)
                .ok()?
                .parse::<u16>()
                .is_ok()
        {
            end = port_start + digits;
            has_port = true;
        }
    }
    // A further dotted number is a version, not this address followed by a
    // sentence dot. Every other following byte is outside the address.
    if !has_port
        && bytes.get(end) == Some(&b'.')
        && bytes.get(end + 1).is_some_and(u8::is_ascii_digit)
    {
        return None;
    }
    Some(end)
}

/// Whether `body` is a colon-separated IPv6 address (`::` compression allowed).
fn is_ipv6_literal(body: &str) -> bool {
    if body.is_empty()
        || !body
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b':')
    {
        return false;
    }
    if body.starts_with(':') != body.starts_with("::")
        || body.ends_with(':') != body.ends_with("::")
    {
        return false;
    }
    if body.contains(":::") || body.matches("::").count() > 1 {
        return false;
    }
    let groups = body.split(':').filter(|group| !group.is_empty()).count();
    if body.split(':').any(|group| group.len() > 4) {
        return false;
    }
    if body.contains("::") {
        groups <= 7
    } else {
        groups == 8
    }
}

/// The end of a bracketed or bare IPv6 address at `start`, with an optional
/// port after the closing bracket.
fn ipv6_end(bytes: &[u8], start: usize) -> Option<usize> {
    let bracketed = bytes.get(start) == Some(&b'[');
    let body_start = if bracketed { start + 1 } else { start };
    let mut at = body_start;
    while bytes
        .get(at)
        .is_some_and(|byte| byte.is_ascii_hexdigit() || *byte == b':')
    {
        at += 1;
    }
    // A lone trailing colon is a sentence colon, not part of the address.
    while at > body_start && bytes.get(at - 1) == Some(&b':') && bytes.get(at - 2) != Some(&b':') {
        at -= 1;
    }
    let body = std::str::from_utf8(bytes.get(body_start..at)?).ok()?;
    if !is_ipv6_literal(body) {
        return None;
    }
    let mut end = at;
    if bracketed {
        if bytes.get(end) != Some(&b']') {
            return None;
        }
        end += 1;
        if bytes.get(end) == Some(&b':') {
            let port_start = end + 1;
            let digits = run_len(bytes, port_start, |byte| byte.is_ascii_digit());
            if (1..=5).contains(&digits)
                && std::str::from_utf8(bytes.get(port_start..port_start + digits)?)
                    .ok()?
                    .parse::<u16>()
                    .is_ok()
            {
                end = port_start + digits;
            }
        }
    }
    Some(end)
}

fn redact_ip_addresses(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut rewrite = Rewrite::new(text);
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'['
            && let Some(end) = ipv6_end(bytes, at)
        {
            rewrite.replace(at, end, REDACTED_IP);
            at = end;
            continue;
        }
        let start_ok = at == 0 || is_ip_start_boundary(bytes[at - 1]);
        if start_ok
            && bytes[at].is_ascii_digit()
            && let Some(end) = ipv4_end(bytes, at)
        {
            rewrite.replace(at, end, REDACTED_IP);
            at = end;
            continue;
        }
        if start_ok
            && (bytes[at].is_ascii_hexdigit() || bytes[at] == b':')
            && let Some(end) = ipv6_end(bytes, at)
        {
            rewrite.replace(at, end, REDACTED_IP);
            at = end;
            continue;
        }
        at += 1;
    }
    rewrite.finish()
}

// -- Named secrets --

/// Whether `name` (an identifier) says its value is a secret.
fn is_secret_name(name: &str) -> bool {
    if name.len() < 3 || name.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let plain = lower.replace('_', "");
    lower.ends_with("key")
        || CONTENT_NAMES.contains(&plain.as_str())
        || SECRET_NAME_PARTS.iter().any(|part| plain.contains(part))
        || SECRET_CODE_NAMES.iter().any(|part| plain.contains(part))
}

/// Where the value of a secret begins, if `name_end` (the end of its name) is followed by an `=`
/// or a `:`: after a closing quote (JSON prints the name in quotes), the separator and blanks.
fn value_start(bytes: &[u8], name_end: usize) -> Option<usize> {
    let mut at = name_end;
    if bytes.get(at) == Some(&b'"') {
        at += 1;
    }
    at += run_len(bytes, at, is_blank);
    match bytes.get(at) {
        Some(b'=') => at += 1,
        // `::` is a path, not a separator.
        Some(b':') if bytes.get(at + 1) != Some(&b':') => at += 1,
        _ => return None,
    }
    Some(at + run_len(bytes, at, is_blank))
}

/// Where a quoted piece ends. A multiline value is private too; an unterminated one
/// conservatively consumes the remaining input.
fn quoted_end(bytes: &[u8], open: usize) -> usize {
    let quote = bytes.get(open).copied().unwrap_or(b'"');
    let mut at = open + 1;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'\\' => {
                at += 1;
                if bytes.get(at).is_none() {
                    return at;
                }
                at += 1;
            }
            _ if byte == quote => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

/// Where a value that begins at `start` ends: at the first blank, comma, semicolon or `&` outside
/// brackets and quotes, at a bracket that closes something the value did not open, or at the end
/// of the line. `Some("x")` and `Token(a b)` are one value each.
fn value_end(bytes: &[u8], start: usize) -> usize {
    let mut depth = 0_usize;
    let mut at = start;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'\n' | b'\r' => break,
            b'"' | b'\'' => {
                at = quoted_end(bytes, at);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            b' ' | b'\t' | b',' | b';' | b'&' | b'<' | b'>' if depth == 0 => break,
            _ => {}
        }
        at += 1;
    }
    at
}

fn redact_named_secrets(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut rewrite = Rewrite::new(text);
    let mut at = 0;
    while at < bytes.len() {
        if !is_ident_byte(bytes[at]) {
            at += 1;
            continue;
        }
        let name_end = at + run_len(bytes, at, is_ident_byte);
        let secret = text.get(at..name_end).is_some_and(is_secret_name);
        let start = if secret {
            value_start(bytes, name_end)
        } else {
            None
        };
        at = match start {
            Some(start) => {
                let mut end = value_end(bytes, start);
                let plain = text[at..name_end].to_ascii_lowercase().replace('_', "");
                if CONTENT_NAMES.contains(&plain.as_str()) {
                    // Unquoted message-like prose can contain blanks. Drop the whole remainder
                    // of that line, including other fields, rather than guessing its boundary.
                    end = end.max(
                        bytes[start..]
                            .iter()
                            .position(|&byte| byte == b'\n')
                            .map_or(bytes.len(), |length| start + length),
                    );
                }
                // "Authorization: Bearer abc": the scheme is not the secret, what follows it is.
                let scheme = text.get(start..end).unwrap_or("");
                if scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic") {
                    let next = end + run_len(bytes, end, is_blank);
                    end = value_end(bytes, next);
                }
                if end > start {
                    rewrite.replace(start, end, REDACTED);
                }
                end.max(name_end)
            }
            None => name_end,
        };
    }
    rewrite.finish()
}

// -- Byte arrays --

/// A list of small numbers, `[171, 205, ...]`, as `Debug` prints a byte array.
struct ByteArray {
    /// One past its closing bracket.
    end: usize,
    count: usize,
    head: [u8; BYTES_KEPT],
}

/// The byte array opened at `open` (a `[`), if it is one of [`MIN_BYTE_ARRAY`] numbers or more.
fn parse_byte_array(bytes: &[u8], open: usize) -> Option<ByteArray> {
    let mut at = open + 1;
    let mut count = 0_usize;
    let mut head = [0_u8; BYTES_KEPT];
    loop {
        at += run_len(bytes, at, |byte| byte.is_ascii_whitespace());
        if bytes.get(at) == Some(&b']') && count > 0 {
            return (count >= MIN_BYTE_ARRAY).then_some(ByteArray {
                end: at + 1,
                count,
                head,
            });
        }
        let digits = run_len(bytes, at, |byte| byte.is_ascii_digit());
        if digits == 0 {
            return None;
        }
        let value = std::str::from_utf8(bytes.get(at..at + digits)?)
            .ok()?
            .parse::<u8>()
            .ok()?;
        if let Some(slot) = head.get_mut(count) {
            *slot = value;
        }
        count += 1;
        at += digits;
        at += run_len(bytes, at, |byte| byte.is_ascii_whitespace());
        match bytes.get(at) {
            Some(b',') => at += 1,
            Some(b']') => {}
            _ => return None,
        }
    }
}

fn redact_byte_arrays(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut rewrite = Rewrite::new(text);
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'[' {
            at += 1;
            continue;
        }
        match parse_byte_array(bytes, at) {
            Some(array) => {
                let head = array.head.map(|byte| byte.to_string()).join(", ");
                let summary = format!("[{head}, ...redacted ({} bytes)]", array.count);
                rewrite.replace(at, array.end, &summary);
                at = array.end;
            }
            None => at += 1,
        }
    }
    rewrite.finish()
}

// -- Long tokens --

fn redact_long_tokens(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut rewrite = Rewrite::new(text);
    let mut at = 0;
    while at < bytes.len() {
        if !is_token_byte(bytes[at]) {
            at += 1;
            continue;
        }
        let end = at + run_len(bytes, at, is_token_byte);
        let run = bytes.get(at..end).unwrap_or(&[]);
        if run.len() >= MIN_TOKEN_LEN {
            if run.iter().all(u8::is_ascii_hexdigit) {
                let kept = text.get(at..at + HEX_KEPT).unwrap_or("");
                rewrite.replace(at, end, &format!("{kept}...{REDACTED}"));
            } else if run.iter().any(u8::is_ascii_digit) && run.iter().any(u8::is_ascii_alphabetic)
            {
                rewrite.replace(at, end, REDACTED);
            }
        }
        at = end;
    }
    rewrite.finish()
}

// -- Word lists --

/// The words, single-spaced and all lowercase, from `start` on: where they end and how many.
fn word_run(bytes: &[u8], start: usize) -> (usize, usize) {
    let mut at = start;
    let mut end = start;
    let mut words = 0;
    loop {
        let len = run_len(bytes, at, |byte| byte.is_ascii_lowercase());
        let after = at + len;
        let whole = bytes
            .get(after)
            .is_none_or(|&byte| !is_token_byte(byte) && byte != b'\'');
        if !(3..=8).contains(&len) || !whole {
            break;
        }
        words += 1;
        end = after;
        let more = bytes.get(after) == Some(&b' ')
            && bytes.get(after + 1).is_some_and(u8::is_ascii_lowercase);
        if !more {
            break;
        }
        at = after + 1;
    }
    (end, words)
}

fn redact_word_runs(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut rewrite = Rewrite::new(text);
    let mut at = 0;
    while at < bytes.len() {
        let starts_word =
            bytes[at].is_ascii_lowercase() && (at == 0 || !is_token_byte(bytes[at - 1]));
        if !starts_word {
            at += 1;
            continue;
        }
        let (end, words) = word_run(bytes, at);
        if words >= MIN_RECOVERY_WORDS {
            rewrite.replace(at, end, REDACTED_WORDS);
            at = end;
        } else {
            at += run_len(bytes, at, |byte| byte.is_ascii_lowercase()).max(1);
        }
    }
    rewrite.finish()
}

#[cfg(test)]
#[path = "log_redaction_tests.rs"]
mod tests;
