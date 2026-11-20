use hub_core::giphy::{
    GIPHY_GIF_BYTES, GIPHY_MEDIA_HOSTS, GiphyGif, GiphyGifId, GiphyMediaKind, GiphyMediaUrl,
    GiphyRating, GiphyTitle,
};
use hub_core::wire::WireVersion;

fn at_rest(value: &str) -> GiphyMediaUrl {
    postcard::from_bytes(&postcard::to_allocvec(value).unwrap()).unwrap()
}

fn accepts(value: &str, kind: GiphyMediaKind) -> bool {
    GiphyMediaUrl::parse(value).is_ok_and(|url| url.validate(kind).is_ok())
}

/// The hostile-URL table of the design: only an exact allowlisted media host
/// with a rendition path may become a GIF reference.
#[test]
fn media_urls_accept_only_the_allowlisted_rendition_shape() {
    for value in [
        "https://media.giphy.com/media/abc/giphy.gif",
        "https://media3.giphy.com/media/v1.YWJj/giphy.webp",
        "https://i.giphy.com/abc.gif",
        "https://i.giphy.com/media/v1.YWJj/giphy.webp",
    ] {
        assert!(accepts(value, GiphyMediaKind::Animated), "{value}");
    }
    for value in [
        "https://media.giphy.com/media/abc/giphy_s.png",
        "https://media.giphy.com/media/abc/giphy_s.jpg",
        "https://media.giphy.com/media/abc/giphy_s.jpeg",
    ] {
        assert!(accepts(value, GiphyMediaKind::Still), "{value}");
        assert!(!accepts(value, GiphyMediaKind::Animated), "{value}");
    }

    for value in [
        "http://media.giphy.com/media/abc/giphy.gif",
        "https://media.giphy.com.evil.test/media/abc/giphy.gif",
        "https://evil.test/?u=https://media.giphy.com/x.gif",
        "https://user@media.giphy.com/media/abc/giphy.gif",
        "https://media.giphy.com:443/media/abc/giphy.gif",
        "https://media.giphy.com:8443/media/abc/giphy.gif",
        "https://media.giphy.com@evil.test/media/abc/giphy.gif",
        "https://media.giphy.com/media/../../evil.gif",
        "https://media.giphy.com/media/abc/../evil.gif",
        "https://media.giphy.com/%2f%2fevil.test/x.gif",
        "https://media.giphy.com/media/abc/%2e%2e/x.gif",
        "https://media.giphy.com./media/abc/giphy.gif",
        "https://api.giphy.com/v1/gifs/x",
        "https://giphy.com/gifs/abc",
        "https://media.giphy.com/media/abc/giphy.mp4",
        "blob:https://media.giphy.com/x",
        "data:image/gif;base64,AAAA",
        "https://m\u{e9}di\u{e1}.giphy.com/media/abc/giphy.gif",
        "//media.giphy.com/media/abc/giphy.gif",
        "https://media.giphy.com/media/abc\\giphy.gif",
        "https://media.giphy.com/media/abc/giphy.gif\n",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "ftp://media.giphy.com/media/abc/giphy.gif",
        "",
    ] {
        assert!(!accepts(value, GiphyMediaKind::Animated), "{value}");
    }
}

/// Authoring strips a tracking query and lowercases scheme and host; the
/// stored form is canonical, and a non-canonical stored value is refused.
#[test]
fn media_urls_are_canonicalized_on_authoring_and_checked_at_rest() {
    let parsed =
        GiphyMediaUrl::parse("HTTPS://MEDIA.GIPHY.COM/media/abc/giphy.gif?cid=tracking#frag")
            .unwrap();
    assert_eq!(
        parsed.as_str(),
        "https://media.giphy.com/media/abc/giphy.gif"
    );
    assert!(parsed.validate(GiphyMediaKind::Animated).is_ok());

    assert_eq!(
        at_rest("https://media.giphy.com/media/abc/giphy.gif?cid=1")
            .validate(GiphyMediaKind::Animated),
        Err(hub_core::giphy::GiphyUrlError::NotCanonical)
    );
    assert_eq!(
        at_rest("https://media.giphy.com/media/abc/giphy.gif#x").validate(GiphyMediaKind::Animated),
        Err(hub_core::giphy::GiphyUrlError::NotCanonical)
    );
    assert_eq!(
        at_rest("https://MEDIA.giphy.com/media/abc/giphy.gif").validate(GiphyMediaKind::Animated),
        Err(hub_core::giphy::GiphyUrlError::NotCanonical)
    );

    let mut long = "https://media.giphy.com/media/".to_owned();
    long.push_str(&"a".repeat(513));
    long.push_str(".gif");
    assert!(GiphyMediaUrl::parse(&long).is_err());
}

#[test]
fn the_media_host_list_is_exactly_the_csp_list() {
    assert_eq!(
        GIPHY_MEDIA_HOSTS,
        [
            "media.giphy.com",
            "media0.giphy.com",
            "media1.giphy.com",
            "media2.giphy.com",
            "media3.giphy.com",
            "media4.giphy.com",
            "i.giphy.com",
        ]
    );
}

fn gif() -> GiphyGif {
    GiphyGif {
        id: GiphyGifId::parse("abc123").unwrap(),
        title: GiphyTitle::sanitized("A waving crab"),
        animated_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy.gif")
            .unwrap(),
        still_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy_s.gif")
            .unwrap(),
        width: 480,
        height: 270,
    }
}

#[test]
fn a_gif_validates_and_its_worst_case_is_the_stated_bound() {
    assert_eq!(gif().validate(), Ok(()));
    assert_eq!(gif().id.as_str(), "abc123", "the id stays plain provenance");
    assert!(postcard::to_allocvec(&gif()).unwrap().len() <= GIPHY_GIF_BYTES);

    let animated = format!("{}.gif", "f".repeat(60));
    let still = format!("{}.webp", "f".repeat(59));
    let segment = "s".repeat(128);
    let maximum = GiphyGif {
        id: GiphyGifId::parse(&"a".repeat(64)).unwrap(),
        title: GiphyTitle::sanitized(&"t".repeat(200)),
        animated_url: GiphyMediaUrl::parse(&format!(
            "https://media.giphy.com/media/{segment}/{animated}"
        ))
        .unwrap(),
        still_url: GiphyMediaUrl::parse(&format!(
            "https://media.giphy.com/media/{segment}/{still}"
        ))
        .unwrap(),
        width: 4_096,
        height: 4_096,
    };
    assert!(maximum.validate().is_ok());
    assert!(postcard::to_allocvec(&maximum).unwrap().len() <= GIPHY_GIF_BYTES);
}

#[test]
fn a_gif_refuses_bad_ids_titles_urls_and_dimensions() {
    let mut bad = gif();
    bad.id = at_rest_id("bad id");
    assert_eq!(bad.validate(), Err(hub_core::giphy::GiphyGifError::Id));

    let mut bad = gif();
    bad.title = postcard::from_bytes(&postcard::to_allocvec("bad\u{7}title").unwrap()).unwrap();
    assert_eq!(bad.validate(), Err(hub_core::giphy::GiphyGifError::Title));

    let mut bad = gif();
    bad.animated_url = at_rest("https://media.giphy.com/media/abc/giphy.mp4");
    assert_eq!(
        bad.validate(),
        Err(hub_core::giphy::GiphyGifError::AnimatedUrl)
    );

    let mut bad = gif();
    bad.still_url = at_rest("https://api.giphy.com/v1/gifs/x");
    assert_eq!(
        bad.validate(),
        Err(hub_core::giphy::GiphyGifError::StillUrl)
    );

    for (width, height) in [(0, 270), (480, 0), (4_097, 270), (480, 4_097)] {
        let mut bad = gif();
        bad.width = width;
        bad.height = height;
        assert_eq!(
            bad.validate(),
            Err(hub_core::giphy::GiphyGifError::Dimensions)
        );
    }
}

fn at_rest_id(value: &str) -> GiphyGifId {
    postcard::from_bytes(&postcard::to_allocvec(value).unwrap()).unwrap()
}

#[test]
fn titles_replace_control_characters_and_fit_the_byte_bound() {
    let title = GiphyTitle::sanitized("a\u{7}b\nc");
    assert_eq!(title.as_str(), "a b c");
    let long = GiphyTitle::sanitized(&"\u{1f980}".repeat(100));
    assert!(long.as_str().len() <= 200);
    assert!(long.as_str().is_char_boundary(long.as_str().len()));
}

#[test]
fn the_rating_is_an_open_code_whose_unknown_values_read_as_pg13() {
    assert_eq!(GiphyRating::G.as_api_value(), "g");
    assert_eq!(GiphyRating::PG.as_api_value(), "pg");
    assert_eq!(GiphyRating::PG_13.as_api_value(), "pg-13");
    let unknown: GiphyRating =
        postcard::from_bytes(&postcard::to_allocvec(&9_u16).unwrap()).unwrap();
    assert_eq!(unknown.effective(), GiphyRating::PG_13);
    assert_eq!(unknown.as_api_value(), "pg-13");
    assert_eq!(
        postcard::to_allocvec(&unknown).unwrap(),
        postcard::to_allocvec(&9_u16).unwrap(),
        "an unknown code is kept, not rewritten"
    );
}

#[test]
fn a_wire_gif_has_no_nested_version_of_its_own() {
    let gif = gif();
    let channel = hub_core::giphy::ChannelMessageGif {
        version: WireVersion::new(),
        gif,
    };
    assert_eq!(
        postcard::from_bytes::<hub_core::giphy::ChannelMessageGif>(
            &postcard::to_allocvec(&channel).unwrap()
        )
        .unwrap(),
        channel
    );
}
