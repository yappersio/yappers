//! Sender-made video posters (`hub_core::video_poster`), the desktop sender's half. The webview
//! draws a poster from a selected video's first frame and sends it beside the selection as a
//! [`VideoPosterInput`]; a poster is best effort, so an input that is not a good poster of a
//! selected video, or that would not fit the message's attachment maximum, is left out and the
//! video goes without one. Each kept poster is written to a file of its own in the staging
//! folder and goes out as one more attachment of the message, named by index in the message's
//! extension region; the file is deleted when the send ends.

use std::path::PathBuf;

use hub_core::video_poster::{
    VIDEO_POSTER_BYTES, VIDEO_POSTER_FILE_NAME, VIDEO_POSTER_MEDIA_TYPE, VideoPoster,
};
use serde::Deserialize;

use super::attachment_selections::SelectedAttachment;
use super::scoped_attachments::scoped_attachment_media_type;

/// The attachment maximum of a message, a DM's and a channel message's alike.
const MESSAGE_ATTACHMENTS_MAX: usize =
    hub_core::channel_message_payload::CHANNEL_MESSAGE_ATTACHMENT_REFS;

/// One poster the webview drew: the index of the selected file it is the poster of, and its
/// JPEG in base64.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoPosterInput {
    pub file_index: u32,
    pub jpeg: String,
}

/// One video and its poster as the timeline draws them: the indexes of two attachments of the
/// message, already checked by `hub_core::video_poster::readable_video_posters`. The row shows
/// the poster on the video and not as a file. Sent only for a message that has posters.
#[derive(Clone, Copy, Debug, serde::Serialize, PartialEq, Eq)]
pub struct VideoPosterSnapshot {
    pub video: u8,
    pub poster: u8,
}

impl From<&VideoPoster> for VideoPosterSnapshot {
    fn from(pair: &VideoPoster) -> Self {
        Self {
            video: pair.video,
            poster: pair.poster,
        }
    }
}

/// The poster files of one send, deleted when this is dropped.
#[derive(Debug, Default)]
pub(super) struct VideoPosterFiles {
    /// One file per kept poster, in the order they follow the selected files.
    pub(super) paths: Vec<PathBuf>,
    /// The pairs naming the video and its poster by index among all the message's attachments.
    pub(super) pairs: Vec<VideoPoster>,
}

impl VideoPosterFiles {
    /// The posters `inputs` give for `files`, written under `staging_directory`.
    pub(super) fn prepare(
        inputs: &[VideoPosterInput],
        files: &[SelectedAttachment],
        staging_directory: &std::path::Path,
    ) -> Self {
        let mut kept = Self::default();
        for input in inputs {
            if files.len() + kept.paths.len() + 1 > MESSAGE_ATTACHMENTS_MAX {
                break;
            }
            let Some(video) = files.get(input.file_index as usize) else {
                continue;
            };
            let Ok(video_index) = u8::try_from(input.file_index) else {
                continue;
            };
            if !scoped_attachment_media_type(video.file_name.as_str())
                .as_str()
                .starts_with("video/")
                || kept.pairs.iter().any(|pair| pair.video == video_index)
            {
                continue;
            }
            let Some(bytes) = decode_poster(&input.jpeg) else {
                continue;
            };
            let mut name = [0_u8; 16];
            if hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut name).is_err() {
                continue;
            }
            let path = staging_directory.join(format!(
                "poster-{}.jpg",
                data_encoding::HEXLOWER.encode(&name)
            ));
            if std::fs::write(&path, &bytes).is_err() {
                continue;
            }
            kept.pairs.push(VideoPoster {
                video: video_index,
                poster: (files.len() + kept.paths.len()) as u8,
            });
            kept.paths.push(path);
        }
        kept
    }

    /// The name and media type every poster file travels under.
    pub(super) fn travelling_names() -> (
        hub_core::content::ContentFileName,
        hub_core::wire::ContentType,
    ) {
        (
            hub_core::content::ContentFileName::new(VIDEO_POSTER_FILE_NAME.to_owned())
                .expect("the poster file name is a valid file name"),
            hub_core::wire::ContentType::new(VIDEO_POSTER_MEDIA_TYPE.to_owned())
                .expect("the poster media type is a valid media type"),
        )
    }
}

impl Drop for VideoPosterFiles {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A poster's bytes: base64 of a JPEG (its three-byte signature) of 1 to
/// [`VIDEO_POSTER_BYTES`] bytes.
fn decode_poster(jpeg: &str) -> Option<Vec<u8>> {
    if jpeg.len() > VIDEO_POSTER_BYTES * 4 / 3 + 8 {
        return None;
    }
    let bytes = data_encoding::BASE64.decode(jpeg.as_bytes()).ok()?;
    (!bytes.is_empty()
        && bytes.len() <= VIDEO_POSTER_BYTES
        && bytes.starts_with(&[0xff, 0xd8, 0xff]))
    .then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::content::ContentFileName;

    fn selected(name: &str) -> SelectedAttachment {
        SelectedAttachment {
            source_path: PathBuf::from(name),
            file_name: ContentFileName::new(name.to_owned()).unwrap(),
            size_bytes: 10,
            staged: false,
        }
    }

    fn jpeg(len: usize) -> String {
        let mut bytes = vec![0xff, 0xd8, 0xff];
        bytes.resize(len, 7);
        data_encoding::BASE64.encode(&bytes)
    }

    fn input(file_index: u32, jpeg: String) -> VideoPosterInput {
        VideoPosterInput { file_index, jpeg }
    }

    #[test]
    fn a_poster_of_a_selected_video_becomes_a_file_and_a_pair_and_is_deleted_with_the_send() {
        let dir = tempfile::tempdir().unwrap();
        let files = [selected("note.txt"), selected("clip.mp4")];
        let kept = VideoPosterFiles::prepare(&[input(1, jpeg(100))], &files, dir.path());
        assert_eq!(
            kept.pairs,
            vec![VideoPoster {
                video: 1,
                poster: 2
            }]
        );
        let path = kept.paths[0].clone();
        assert_eq!(std::fs::read(&path).unwrap().len(), 100);
        drop(kept);
        assert!(!path.exists());
    }

    #[test]
    fn a_poster_that_is_not_a_good_one_of_a_video_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let files = [selected("note.txt"), selected("clip.mp4")];
        let not_jpeg = data_encoding::BASE64.encode(b"PNG data");
        let inputs = [
            input(0, jpeg(100)),                    // not a video
            input(5, jpeg(100)),                    // no such file
            input(1, not_jpeg),                     // not a JPEG
            input(1, jpeg(VIDEO_POSTER_BYTES + 1)), // too big
            input(1, "!!not base64!!".to_owned()),  // not base64
        ];
        let kept = VideoPosterFiles::prepare(&inputs, &files, dir.path());
        assert!(kept.pairs.is_empty() && kept.paths.is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_video_gets_one_poster_and_posters_never_pass_the_attachment_maximum() {
        let dir = tempfile::tempdir().unwrap();
        let files: Vec<_> = (0..7).map(|i| selected(&format!("c{i}.mp4"))).collect();
        let inputs: Vec<_> = (0..7)
            .map(|i| input(i, jpeg(50)))
            .chain([input(0, jpeg(50))])
            .collect();
        let kept = VideoPosterFiles::prepare(&inputs, &files, dir.path());
        // Seven files leave room for one more attachment: the first video's poster.
        assert_eq!(kept.pairs.len(), 1);
        assert_eq!(kept.pairs[0].poster, 7);
    }
}
