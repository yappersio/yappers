//! Page and oEmbed parsing: the fallbacks, image urls, entities, a cut page and odd markup.

use super::*;

fn base() -> Url {
    Url::parse("https://www.example.test/articles/one?x=1").unwrap()
}

fn page(html: &str) -> PageMetadata {
    parse_page(html.as_bytes(), &base())
}

#[test]
fn open_graph_wins_over_twitter_and_the_head() {
    let metadata = page(
        "<html><head><title>Head title</title>\
         <meta name=\"twitter:title\" content=\"Twitter title\">\
         <meta property=\"og:title\" content=\"OG title\">\
         <meta name=\"description\" content=\"Plain description\">\
         <meta name=\"twitter:description\" content=\"Twitter description\">\
         <meta property=\"og:description\" content=\"OG description\">\
         <meta property=\"og:site_name\" content=\"Example\">\
         <meta name=\"twitter:image\" content=\"https://cdn.example.test/twitter.png\">\
         <meta property=\"og:image\" content=\"https://cdn.example.test/og.png\">\
         <meta property=\"og:image:secure_url\" content=\"https://cdn.example.test/secure.png\">",
    );
    assert_eq!(
        metadata,
        PageMetadata {
            title: Some("OG title".to_owned()),
            description: Some("OG description".to_owned()),
            site_name: Some("Example".to_owned()),
            image_url: Some("https://cdn.example.test/secure.png".to_owned()),
        }
    );
}

#[test]
fn twitter_then_the_head_fill_what_open_graph_leaves_out() {
    let metadata = page(
        "<title>Head title</title>\
         <meta name=\"twitter:title\" content=\"Twitter title\">\
         <meta name=\"description\" content=\"Plain description\">\
         <meta name=\"twitter:image\" content=\"https://cdn.example.test/twitter.png\">",
    );
    assert_eq!(metadata.title.as_deref(), Some("Twitter title"));
    assert_eq!(metadata.description.as_deref(), Some("Plain description"));
    assert_eq!(metadata.site_name, None);
    assert_eq!(
        metadata.image_url.as_deref(),
        Some("https://cdn.example.test/twitter.png")
    );
    let metadata = page("<html><head><title lang=\"en\">\n  Head &amp; title </title></head>");
    assert_eq!(metadata.title.as_deref(), Some("\n  Head & title "));
    assert_eq!(page("<titlefoo>x</titlefoo>").title, None);
    assert_eq!(page("<title>never closed").title, None);
}

#[test]
fn image_urls_resolve_against_the_page_and_stay_on_the_web() {
    let image =
        |value: &str| page(&format!("<meta property=\"og:image\" content=\"{value}\">")).image_url;
    assert_eq!(
        image("/img/a.png").as_deref(),
        Some("https://www.example.test/img/a.png")
    );
    assert_eq!(
        image("b.png").as_deref(),
        Some("https://www.example.test/articles/b.png")
    );
    assert_eq!(
        image("//cdn.example.test/c.png").as_deref(),
        Some("https://cdn.example.test/c.png")
    );
    assert_eq!(
        image("/a.png?x=1&amp;y=2").as_deref(),
        Some("https://www.example.test/a.png?x=1&y=2")
    );
    for refused in [
        "javascript:alert(1)",
        "data:image/png;base64,AAAA",
        "ftp://cdn.example.test/a.png",
        "https://user:pass@cdn.example.test/a.png",
        "",
    ] {
        assert_eq!(image(refused), None, "{refused}");
    }
    // A refused first candidate leaves the next one.
    let metadata = page(
        "<meta property=\"og:image\" content=\"javascript:alert(1)\">\
         <meta name=\"twitter:image\" content=\"/fallback.png\">",
    );
    assert_eq!(
        metadata.image_url.as_deref(),
        Some("https://www.example.test/fallback.png")
    );
}

#[test]
fn entities_decode_once() {
    assert_eq!(
        decode_entities("Tom &amp; Jerry &lt;3 &gt; &quot;x&quot; &#39;y&apos; &#233;&#xE9;&#XE9;"),
        "Tom & Jerry <3 > \"x\" 'y' \u{e9}\u{e9}\u{e9}"
    );
    assert_eq!(decode_entities("&amp;lt;"), "&lt;");
    let unknown = "a &unknown; b & c &#0; &#x110000; &#xZZ;";
    assert_eq!(decode_entities(unknown), unknown);
    assert_eq!(decode_entities("&nbsp;"), "\u{a0}");
    assert_eq!(decode_entities("trailing &"), "trailing &");
}

/// A page cut at the cap may end inside a character or a tag: the tags before the cut count,
/// a cut tag does not.
#[test]
fn a_cut_page_yields_the_tags_before_the_cut() {
    let mut bytes = "<meta property='og:title' content='Kanal \u{e7}ay'>\
<meta property='og:image' content='https://cdn.example.test/poster.jpg'>\
<meta property='og:description' content='cut here"
        .as_bytes()
        .to_vec();
    bytes.extend_from_slice("\u{e7}".as_bytes());
    bytes.pop();
    let metadata = parse_page(&bytes, &base());
    assert_eq!(metadata.title.as_deref(), Some("Kanal \u{e7}ay"));
    assert_eq!(
        metadata.image_url.as_deref(),
        Some("https://cdn.example.test/poster.jpg")
    );
    assert_eq!(metadata.description, None);
}

#[test]
fn odd_markup_is_read_or_skipped_but_never_trusted() {
    let metadata = page(
        "<META PROPERTY=og:title CONTENT=Unquoted>\
         <metadata property=\"og:description\" content=\"not a meta tag\">\
         <meta content='Reversed &amp; single' property='og:site_name'/>\
         <meta property=\"og:description\" content=\"a > b\">",
    );
    assert_eq!(metadata.title.as_deref(), Some("Unquoted"));
    assert_eq!(metadata.site_name.as_deref(), Some("Reversed & single"));
    assert_eq!(metadata.description.as_deref(), Some("a > b"));
    assert_eq!(
        page("<meta property='og:title' content='<script>'>")
            .title
            .as_deref(),
        Some("<script>")
    );
    // An empty value leaves the next source.
    let metadata = page("<meta property='og:title' content='  '><title>Head</title>");
    assert_eq!(metadata.title.as_deref(), Some("Head"));
    // A huge value is bounded, at a character boundary.
    let title = page(&format!("<title>{}</title>", "\u{e7}".repeat(1500)))
        .title
        .unwrap();
    assert!(title.len() <= VALUE_MAX_BYTES);
    assert!(title.chars().all(|character| character == '\u{e7}'));
    // A tag longer than the bound is skipped; the scan goes on after it.
    let metadata = page(&format!(
        "<meta property='og:description' content='{}'><meta property='og:title' content='After'>",
        "a".repeat(TAG_MAX_BYTES)
    ));
    assert_eq!(metadata.description, None);
    assert_eq!(metadata.title.as_deref(), Some("After"));
}

#[test]
fn only_the_known_providers_have_an_oembed_endpoint() {
    for url in [
        "https://youtu.be/dQw4w9WgXcQ",
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        "https://vimeo.com/123",
        "https://soundcloud.com/a/b",
        "https://open.spotify.com/track/abc",
        "https://dai.ly/abc",
        "https://streamable.com/abc",
    ] {
        assert!(
            oembed_endpoint(&Url::parse(url).unwrap()).is_some(),
            "{url}"
        );
    }
    let youtube = oembed_endpoint(&Url::parse("https://youtu.be/abc").unwrap()).unwrap();
    assert_eq!(youtube.host_str(), Some("www.youtube.com"));
    assert!(
        youtube
            .query_pairs()
            .any(|(key, value)| key == "url" && value == "https://youtu.be/abc")
    );
    assert_eq!(
        oembed_endpoint(&Url::parse("https://streamable.com/abc").unwrap())
            .unwrap()
            .as_str(),
        "https://api.streamable.com/videos/abc"
    );
    for url in [
        "https://youtube.com.evil.test/watch?v=abc",
        "https://user@youtube.com/watch",
        "https://youtube.com:8080/watch",
        "http://youtube.com/watch",
        "https://streamable.com/../a/b",
        "https://example.test/",
    ] {
        assert!(
            oembed_endpoint(&Url::parse(url).unwrap()).is_none(),
            "{url}"
        );
    }
}

#[test]
fn oembed_gives_title_provider_and_thumbnail_but_never_html() {
    let endpoint = Url::parse("https://api.streamable.com/videos/abc").unwrap();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "title": "A clip",
        "provider_name": "Streamable",
        "thumbnail_url": "//cdn.example.test/thumb.jpg",
        "html": "<script>bridge()</script>",
    }))
    .unwrap();
    assert_eq!(
        parse_oembed(&bytes, &endpoint),
        Some(PageMetadata {
            title: Some("A clip".to_owned()),
            description: None,
            site_name: Some("Streamable".to_owned()),
            image_url: Some("https://cdn.example.test/thumb.jpg".to_owned()),
        })
    );
    let bytes = serde_json::to_vec(&serde_json::json!({
        "thumbnail_url": "javascript:alert(1)",
        "html": "<script>bridge()</script>",
    }))
    .unwrap();
    assert_eq!(parse_oembed(&bytes, &endpoint), None);
    assert_eq!(parse_oembed(b"not JSON", &endpoint), None);
}

/// Every `<meta` opening counts toward the bound, read or skipped: a page of unclosed or
/// bogus tags is cut short, so its cost stays small.
#[test]
fn junk_meta_tags_are_bounded() {
    for junk in [
        "<meta '",
        "<metax",
        "<meta>",
        "<meta property='og:title' content='x'>",
    ] {
        let mut html = junk.repeat(100_000);
        html.push_str("<meta property='og:description' content='late'>");
        let started = std::time::Instant::now();
        let metadata = page(&html);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{junk}: {:?}",
            started.elapsed()
        );
        assert_eq!(metadata.description, None, "{junk}");
    }
}
