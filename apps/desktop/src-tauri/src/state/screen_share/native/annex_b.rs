//! VideoToolbox's H.264 output as a share sends it: VideoToolbox writes each
//! frame as AVCC, NAL units behind big-endian length prefixes, and keeps the
//! parameter sets (SPS, PPS) apart in the format description. A share sends
//! Annex B (`docs/design/screen-share.md`, "Encoding"): every NAL unit behind
//! a start code, and every keyframe led by its parameter sets, so a viewer
//! that joins needs no separate decoder description.

/// The start code before each NAL unit.
const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// Why a frame did not convert.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnnexBError {
    /// The length prefix is not 1, 2 or 4 bytes long.
    LengthSize,
    /// A NAL unit runs past the end of the frame, or a prefix is cut off.
    Truncated,
    /// The frame holds no NAL unit.
    Empty,
}

/// `avcc`, NAL units behind `length_size`-byte prefixes, as Annex B, led by
/// `parameter_sets` (pass the SPS and PPS for a keyframe, none otherwise).
pub(crate) fn avcc_to_annex_b(
    avcc: &[u8],
    length_size: usize,
    parameter_sets: &[&[u8]],
) -> Result<Vec<u8>, AnnexBError> {
    if !matches!(length_size, 1 | 2 | 4) {
        return Err(AnnexBError::LengthSize);
    }
    let lead: usize = parameter_sets
        .iter()
        .map(|set| START_CODE.len() + set.len())
        .sum();
    let mut out = Vec::with_capacity(lead + avcc.len() + avcc.len() / 64);
    for set in parameter_sets.iter().filter(|set| !set.is_empty()) {
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(set);
    }
    let mut rest = avcc;
    let mut units = 0_usize;
    while !rest.is_empty() {
        let (prefix, tail) = rest
            .split_at_checked(length_size)
            .ok_or(AnnexBError::Truncated)?;
        let length = prefix
            .iter()
            .fold(0_usize, |length, byte| (length << 8) | usize::from(*byte));
        let (unit, tail) = tail
            .split_at_checked(length)
            .ok_or(AnnexBError::Truncated)?;
        if !unit.is_empty() {
            out.extend_from_slice(&START_CODE);
            out.extend_from_slice(unit);
            units += 1;
        }
        rest = tail;
    }
    if units == 0 {
        return Err(AnnexBError::Empty);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPS: &[u8] = &[0x67, 0x64, 0x00, 0x28, 0xac];
    const PPS: &[u8] = &[0x68, 0xee, 0x3c, 0x80];

    #[test]
    fn length_prefixed_units_get_start_codes() {
        let avcc = [0, 0, 0, 3, 0x41, 0x9a, 0x01, 0, 0, 0, 2, 0x01, 0x02];
        assert_eq!(
            avcc_to_annex_b(&avcc, 4, &[]).unwrap(),
            [0, 0, 0, 1, 0x41, 0x9a, 0x01, 0, 0, 0, 1, 0x01, 0x02]
        );
    }

    #[test]
    fn a_keyframe_is_led_by_its_parameter_sets() {
        let avcc = [0, 0, 0, 2, 0x65, 0x88];
        let annex_b = avcc_to_annex_b(&avcc, 4, &[SPS, PPS]).unwrap();
        let mut expected = vec![0, 0, 0, 1];
        expected.extend_from_slice(SPS);
        expected.extend_from_slice(&[0, 0, 0, 1]);
        expected.extend_from_slice(PPS);
        expected.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88]);
        assert_eq!(annex_b, expected);
    }

    #[test]
    fn short_prefixes_are_read_big_endian() {
        let unit = vec![0xaa; 0x0102];
        let mut avcc = vec![0x01, 0x02];
        avcc.extend_from_slice(&unit);
        avcc.extend_from_slice(&[0x00, 0x01, 0x05]);
        let annex_b = avcc_to_annex_b(&avcc, 2, &[]).unwrap();
        assert_eq!(annex_b.len(), 4 + 0x0102 + 4 + 1);
        assert_eq!(&annex_b[..4], &START_CODE);
        assert_eq!(&annex_b[4 + 0x0102..], &[0, 0, 0, 1, 0x05]);
        assert_eq!(
            avcc_to_annex_b(&[1, 0x09, 2, 0x41, 0x42], 1, &[]).unwrap(),
            [0, 0, 0, 1, 0x09, 0, 0, 0, 1, 0x41, 0x42]
        );
    }

    #[test]
    fn a_unit_past_the_end_or_a_cut_prefix_is_refused() {
        assert_eq!(
            avcc_to_annex_b(&[0, 0, 0, 9, 0x41], 4, &[]),
            Err(AnnexBError::Truncated)
        );
        assert_eq!(
            avcc_to_annex_b(&[0, 0, 0, 1, 0x41, 0, 0], 4, &[]),
            Err(AnnexBError::Truncated)
        );
    }

    #[test]
    fn a_frame_without_units_or_with_an_odd_prefix_is_refused() {
        assert_eq!(avcc_to_annex_b(&[], 4, &[SPS]), Err(AnnexBError::Empty));
        assert_eq!(
            avcc_to_annex_b(&[0, 0, 0, 0], 4, &[]),
            Err(AnnexBError::Empty)
        );
        assert_eq!(
            avcc_to_annex_b(&[0, 0, 1, 0x41], 3, &[]),
            Err(AnnexBError::LengthSize)
        );
    }
}
