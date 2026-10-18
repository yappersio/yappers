use hub_core::channel_reaction::*;

const THUMBS_UP: &str = "\u{1F44D}";

#[test]
fn reaction_emoji_is_exactly_one_grapheme_free_of_whitespace_and_controls() {
    for valid in [
        THUMBS_UP,
        // A skin tone modifier, a family ZWJ sequence, a flag's regional
        // indicator pair, a heart with its emoji presentation selector and
        // a keycap: each one extended grapheme cluster.
        "\u{1F44D}\u{1F3FD}",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
        "\u{1F1F9}\u{1F1F7}",
        "\u{2764}\u{FE0F}",
        "1\u{FE0F}\u{20E3}",
    ] {
        assert_eq!(validate_reaction_emoji(valid), Ok(()), "{valid:?}");
        assert!(ChannelReactionEmoji::new(valid.to_owned()).is_ok());
    }
    for invalid in [
        "",
        "\u{1F44D}\u{1F44E}",
        "\u{1F1F9}\u{1F1F7}\u{1F1F9}",
        "ab",
        " ",
        "\u{A0}",
        "\t",
        "\n",
        "\u{7}",
        "\u{1F44D} ",
    ] {
        assert_eq!(
            validate_reaction_emoji(invalid),
            Err(ChannelReactionError::InvalidEmoji),
            "{invalid:?}"
        );
    }
    assert!(ChannelReactionEmoji::new("x".repeat(CHANNEL_REACTION_EMOJI_BYTES + 1)).is_err());
}
