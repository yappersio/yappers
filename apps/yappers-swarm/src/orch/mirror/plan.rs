//! The mirror step's seeded plan: its six dedicated accounts, one device
//! each (the Space's owner, two uploaders, the mirror, a plain member who
//! hides its status, and the newcomer who joins through the mirror alone),
//! the files the uploaders send before the mirror turns on and while the
//! mirror device is offline, and the text history written first. Written to
//! `mirror-plan.json`; the chatter while the mirror works is drawn as it
//! runs.

use serde::{Deserialize, Serialize};

use crate::{
    config::Config,
    nonce,
    orch::plan::{PlanFile, words},
    prng::Rng,
};

pub const OWNER: &str = "mo";
pub const UPLOADERS: [&str; 2] = ["mu1", "mu2"];
pub const MIRROR: &str = "mm";
/// The plain member, which hides its status (live presence's HIDDEN).
pub const MEMBER: &str = "mp";
pub const NEWCOMER: &str = "mn";

/// The members that write: the owner, the uploaders and the plain member.
pub const WRITERS: [&str; 4] = [OWNER, UPLOADERS[0], UPLOADERS[1], MEMBER];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorPlan {
    pub space_name: String,
    /// The Space's text channels: `general-chat`, then this one.
    pub second_channel: String,
    pub accounts: Vec<MirrorAccount>,
    /// Both waves, the first in order first.
    pub files: Vec<MirrorFile>,
    pub history: Vec<MirrorText>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorAccount {
    pub id: String,
    pub display_name: String,
    pub device: String,
}

/// One message with a file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorFile {
    pub key: String,
    pub nonce: String,
    pub uploader: String,
    /// Index into the Space's text channels.
    pub channel: u32,
    /// Sent while the mirror device is offline.
    pub offline: bool,
    pub text: String,
    pub file: PlanFile,
}

/// One text message.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorText {
    pub key: String,
    pub nonce: String,
    pub author: String,
    pub channel: u32,
    pub text: String,
}

impl MirrorPlan {
    /// Every device of the step, for the fleet.
    #[must_use]
    pub fn devices(&self) -> Vec<String> {
        self.accounts
            .iter()
            .map(|account| account.device.clone())
            .collect()
    }

    /// The device of `account`.
    #[must_use]
    pub fn device(&self, account: &str) -> String {
        self.accounts
            .iter()
            .find(|candidate| candidate.id == account)
            .map_or_else(|| format!("{account}-d1"), |found| found.device.clone())
    }

    #[must_use]
    pub fn display_name(&self, account: &str) -> String {
        self.accounts
            .iter()
            .find(|candidate| candidate.id == account)
            .map_or_else(|| account.to_owned(), |found| found.display_name.clone())
    }
}

/// The text of a message keyed `key`: its item marker, then words.
#[must_use]
pub fn marked_text(seed: u64, key: &str, rng: &mut Rng) -> (String, String) {
    let nonce = nonce::item_nonce(seed, key);
    let count = rng.range(2, 10);
    let text = format!(
        "{} mirror {}",
        nonce::item_marker(&nonce),
        words(rng, count)
    );
    (nonce, text)
}

/// Generates the step's plan for `config`.
#[must_use]
pub fn generate(config: &Config) -> MirrorPlan {
    let mirror = &config.mirror;
    let seed = config.seed;
    let mut rng = Rng::stream(seed, "mirror");
    let accounts = [
        (OWNER, "Keeper"),
        (UPLOADERS[0], "Uplink"),
        (UPLOADERS[1], "Upriver"),
        (MIRROR, "Mirror"),
        (MEMBER, "Quiet"),
        (NEWCOMER, "Newcomer"),
    ]
    .into_iter()
    .map(|(id, name)| MirrorAccount {
        id: id.to_owned(),
        display_name: format!("{name}-{id}"),
        device: format!("{id}-d1"),
    })
    .collect();
    let max = mirror.max_file_bytes.max(mirror.min_file_bytes);
    let mut files = Vec::new();
    for wave in [false, true] {
        let count = if wave {
            mirror.offline_files
        } else {
            mirror.files
        };
        let first = files.len();
        for index in 0..count {
            let key = format!("mx-file-{:02}", files.len());
            let size = match (wave, index) {
                (false, 0) => max,
                (false, 1) | (true, 0) => (max / 2).max(mirror.min_file_bytes),
                _ => rng.skewed_size(
                    mirror.min_file_bytes,
                    (max / 4).max(mirror.min_file_bytes),
                    2.0,
                ),
            };
            let (nonce, text) = marked_text(seed, &key, &mut rng);
            files.push(MirrorFile {
                uploader: UPLOADERS[files.len() % UPLOADERS.len()].to_owned(),
                channel: u32::from(rng.chance(mirror.second_channel_share)),
                offline: wave,
                file: PlanFile {
                    name: format!("{nonce}-0.bin"),
                    size,
                    seed: rng.next_u64(),
                    kind: None,
                },
                key,
                nonce,
                text,
            });
        }
        // Each wave of two or more files reaches both channels.
        let wave_files = &mut files[first..];
        if wave_files.len() >= 2 {
            let last = wave_files.len() - 1;
            if wave_files.iter().all(|file| file.channel == 0) {
                wave_files[last].channel = 1;
            } else if wave_files.iter().all(|file| file.channel == 1) {
                wave_files[0].channel = 0;
            }
        }
    }
    let history = (0..mirror.history_messages)
        .map(|index| {
            let key = format!("mx-text-{index:02}");
            let (nonce, text) = marked_text(seed, &key, &mut rng);
            MirrorText {
                author: WRITERS[rng.index(WRITERS.len())].to_owned(),
                channel: u32::from(rng.chance(mirror.second_channel_share)),
                key,
                nonce,
                text,
            }
        })
        .collect();
    MirrorPlan {
        space_name: format!("Mirror {}", words(&mut rng, 1)),
        second_channel: "chat-2".to_owned(),
        accounts,
        files,
        history,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_is_seeded_and_spreads_both_waves_over_both_channels() {
        let config = Config::mirror_smoke();
        let plan = generate(&config);
        assert_eq!(
            serde_json::to_string(&plan).unwrap(),
            serde_json::to_string(&generate(&config)).unwrap()
        );
        assert_eq!(plan.devices().len(), 6);
        assert_eq!(plan.device(MIRROR), "mm-d1");
        let first: Vec<&MirrorFile> = plan.files.iter().filter(|file| !file.offline).collect();
        let offline: Vec<&MirrorFile> = plan.files.iter().filter(|file| file.offline).collect();
        assert_eq!(first.len(), config.mirror.files as usize);
        assert_eq!(offline.len(), config.mirror.offline_files as usize);
        assert_eq!(first[0].file.size, config.mirror.max_file_bytes);
        assert_eq!(offline[0].file.size, config.mirror.max_file_bytes / 2);
        for wave in [&first, &offline] {
            assert!(wave.iter().any(|file| file.channel == 0));
            assert!(wave.iter().any(|file| file.channel == 1));
            assert!(wave.iter().any(|file| file.uploader == UPLOADERS[0]));
            assert!(wave.iter().any(|file| file.uploader == UPLOADERS[1]));
        }
        assert!(plan.files.iter().all(|file| {
            (config.mirror.min_file_bytes..=config.mirror.max_file_bytes).contains(&file.file.size)
                && nonce::item_of(&file.text).as_deref() == Some(file.nonce.as_str())
        }));
        assert_eq!(plan.history.len(), config.mirror.history_messages as usize);
        assert!(plan.history.iter().all(|text| text.author != MIRROR));
    }
}
