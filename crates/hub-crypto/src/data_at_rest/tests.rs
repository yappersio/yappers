use std::{
    fs,
    path::{Path, PathBuf},
};

use aes::{
    Aes128, Aes256,
    cipher::{KeyInit, generic_array::GenericArray},
};
use redb::{Database, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};
use xts_mode::{Xts128, get_tweak_default};
use zeroize::Zeroizing;

use super::*;
use crate::entropy::OsEntropy;

fn hex(text: &str) -> Vec<u8> {
    data_encoding::HEXLOWER.decode(text.as_bytes()).unwrap()
}

/// A scratch folder removed when dropped (hub-crypto has no tempfile dependency).
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let mut suffix = [0_u8; 8];
        OsEntropy.fill(&mut suffix).unwrap();
        let path = std::env::temp_dir().join(format!(
            "hub-data-at-rest-{name}-{}",
            data_encoding::HEXLOWER.encode(&suffix)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

use crate::entropy::EntropySource;

fn xts128(key1: &str, key2: &str) -> Xts128<Aes128> {
    Xts128::new(
        Aes128::new(GenericArray::from_slice(&hex(key1))),
        Aes128::new(GenericArray::from_slice(&hex(key2))),
    )
}

/// IEEE 1619-2007 annex B, vectors 1 to 3 (XTS-AES-128, 32-byte data units). They check the
/// mode itself: the tweak schedule and GF(2^128) multiplication are the same for AES-256.
#[test]
fn xts_mode_matches_ieee_1619_vectors_1_to_3() {
    let cases = [
        (
            "00000000000000000000000000000000",
            "00000000000000000000000000000000",
            0_u128,
            "0000000000000000000000000000000000000000000000000000000000000000",
            "917cf69ebd68b2ec9b9fe9a3eadda692cd43d2f59598ed858c02c2652fbf922e",
        ),
        (
            "11111111111111111111111111111111",
            "22222222222222222222222222222222",
            0x33_3333_3333,
            "4444444444444444444444444444444444444444444444444444444444444444",
            "c454185e6a16936e39334038acef838bfb186fff7480adc4289382ecd6d394f0",
        ),
        (
            "fffefdfcfbfaf9f8f7f6f5f4f3f2f1f0",
            "22222222222222222222222222222222",
            0x33_3333_3333,
            "4444444444444444444444444444444444444444444444444444444444444444",
            "af85336b597afc1a900b2eb21ec949d292df4c047e0b21532186a5971a227a89",
        ),
    ];
    for (key1, key2, unit, plaintext, ciphertext) in cases {
        let xts = xts128(key1, key2);
        let mut sector = hex(plaintext);
        xts.encrypt_sector(&mut sector, get_tweak_default(unit));
        assert_eq!(sector, hex(ciphertext));
        xts.decrypt_sector(&mut sector, get_tweak_default(unit));
        assert_eq!(sector, hex(plaintext));
    }
}

/// IEEE 1619-2007 annex B, vector 10 (XTS-AES-256, a 512-byte data unit, sequence number 0xff).
/// XTS encrypts each 16-byte block on its own, so the first two ciphertext blocks are checked.
#[test]
fn sector_cipher_matches_ieee_1619_vector_10() {
    let mut keys = Zeroizing::new([0_u8; 64]);
    keys[..32].copy_from_slice(&hex(
        "2718281828459045235360287471352662497757247093699959574966967627",
    ));
    keys[32..].copy_from_slice(&hex(
        "3141592653589793238462643383279502884197169399375105820974944592",
    ));
    let cipher = SectorCipher::new(&keys);
    let plaintext: Vec<u8> = (0..512_u32).map(|index| (index % 256) as u8).collect();
    let mut sector = plaintext.clone();
    cipher.encrypt_sector(&mut sector, 0xff);
    assert_eq!(
        sector[..32],
        hex("1c3b3a102f770386e4836c99e370cf9bea00803f5e482357a4ae12d414a3e63b")[..]
    );
    cipher.decrypt_sector(&mut sector, 0xff);
    assert_eq!(sector, plaintext);
    let direct = Xts128::new(
        Aes256::new(GenericArray::from_slice(&keys[..32])),
        Aes256::new(GenericArray::from_slice(&keys[32..])),
    );
    let mut again = plaintext.clone();
    direct.encrypt_sector(&mut again, get_tweak_default(0xff));
    let mut ours = plaintext;
    cipher.encrypt_sector(&mut ours, 0xff);
    assert_eq!(again, ours);
}

/// The full IEEE 1619-2007 vector 10 ciphertext (XTS-AES-256, sequence 0xff): the same fixed
/// bytes from software and AES intrinsic builds.
#[test]
fn sector_cipher_writes_the_full_ieee_1619_vector_10_ciphertext() {
    let mut keys = Zeroizing::new([0_u8; 64]);
    keys[..32].copy_from_slice(&hex(
        "2718281828459045235360287471352662497757247093699959574966967627",
    ));
    keys[32..].copy_from_slice(&hex(
        "3141592653589793238462643383279502884197169399375105820974944592",
    ));
    let cipher = SectorCipher::new(&keys);
    let plaintext: Vec<u8> = (0..512_u32).map(|index| (index % 256) as u8).collect();
    let mut sector = plaintext.clone();
    cipher.encrypt_sector(&mut sector, 0xff);
    let expected = hex(concat!(
        "1c3b3a102f770386e4836c99e370cf9bea00803f5e482357a4ae12d414a3e63b",
        "5d31e276f8fe4a8d66b317f9ac683f44680a86ac35adfc3345befecb4bb188fd",
        "5776926c49a3095eb108fd1098baec70aaa66999a72a82f27d848b21d4a741b0",
        "c5cd4d5fff9dac89aeba122961d03a757123e9870f8acf1000020887891429ca",
        "2a3e7a7d7df7b10355165c8b9a6d0a7de8b062c4500dc4cd120c0f7418dae3d0",
        "b5781c34803fa75421c790dfe1de1834f280d7667b327f6c8cd7557e12ac3a0f",
        "93ec05c52e0493ef31a12d3d9260f79a289d6a379bc70c50841473d1a8cc81ec",
        "583e9645e07b8d9670655ba5bbcfecc6dc3966380ad8fecb17b6ba02469a020a",
        "84e18e8f84252070c13e9f1f289be54fbc481457778f616015e1327a02b140f1",
        "505eb309326d68378f8374595c849d84f4c333ec4423885143cb47bd71c5edae",
        "9be69a2ffeceb1bec9de244fbe15992b11b77c040f12bd8f6a975a44a0f90c29",
        "a9abc3d4d893927284c58754cce294529f8614dcd2aba991925fedc4ae74ffac",
        "6e333b93eb4aff0479da9a410e4450e0dd7ae4c6e2910900575da401fc07059f",
        "645e8b7e9bfdef33943054ff84011493c27b3429eaedb4ed5376441a77ed4385",
        "1ad77f16f541dfd269d50d6a5f14fb0aab1cbb4c1550be97f7ab4066193c4caa",
        "773dad38014bd2092fa755c824bb5e54c4f36ffda9fcea70b9c6e693e148c151",
    ));
    assert_eq!(sector, expected);
    cipher.decrypt_sector(&mut sector, 0xff);
    assert_eq!(sector, plaintext);
}

#[test]
fn subkeys_differ_per_purpose_and_sector_keys_per_file() {
    let key = DataAtRestKey::generate(&mut OsEntropy).unwrap();
    assert_ne!(
        *key.subkey(DataPurpose::JsonDocs),
        *key.subkey(DataPurpose::Avatars)
    );
    let mut first = vec![7_u8; SECTOR_BYTES];
    let mut second = first.clone();
    key.sector_cipher(DataPurpose::Blobs, "blobs.db")
        .encrypt_sector(&mut first, 3);
    key.sector_cipher(DataPurpose::Blobs, "pin-journal.redb")
        .encrypt_sector(&mut second, 3);
    assert_ne!(first, second);
    assert_eq!(key.log_tag(b"peer"), key.log_tag(b"peer"));
    assert_eq!(key.log_tag(b"peer").len(), 8);
}

#[test]
fn a_sealed_file_opens_only_with_its_key_and_purpose() {
    let scratch = Scratch::new("sealed");
    let key = DataAtRestKey::generate(&mut OsEntropy).unwrap();
    let files = key.sealed_files(DataPurpose::JsonDocs);
    let path = scratch.path().join("doc.json");
    files
        .write(&path, "device-book", b"{\"secret\":\"plaintext-marker\"}")
        .unwrap();
    let raw = fs::read(&path).unwrap();
    assert!(!contains(&raw, b"plaintext-marker"));
    assert_eq!(
        &files.read(&path, "device-book").unwrap().unwrap()[..],
        b"{\"secret\":\"plaintext-marker\"}"
    );
    assert_eq!(
        files.read(&path, "dm-call-log").unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
    let other = DataAtRestKey::generate(&mut OsEntropy).unwrap();
    assert!(
        other
            .sealed_files(DataPurpose::JsonDocs)
            .read(&path, "device-book")
            .is_err()
    );
    assert!(
        key.sealed_files(DataPurpose::Avatars)
            .read(&path, "device-book")
            .is_err()
    );
    assert!(
        files
            .read(&scratch.path().join("missing"), "x")
            .unwrap()
            .is_none()
    );
    fs::write(&path, b"{\"plain\":true}").unwrap();
    assert!(files.read(&path, "device-book").is_err());
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

const TABLE: TableDefinition<u64, &str> = TableDefinition::new("messages");

fn open_encrypted(path: &Path, key: &DataAtRestKey) -> Result<Database, redb::DatabaseError> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    redb::Builder::new().create_with_backend(EncryptedFileBackend::new(
        file,
        key.sector_cipher(DataPurpose::DbPages, "hub.redb"),
    )?)
}

#[test]
fn an_encrypted_redb_round_trips_and_shows_no_plaintext() {
    let scratch = Scratch::new("redb");
    let path = scratch.path().join("hub.redb");
    let key = DataAtRestKey::generate(&mut OsEntropy).unwrap();
    {
        let database = open_encrypted(&path, &key).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut table = write.open_table(TABLE).unwrap();
            for index in 0..2_000_u64 {
                table
                    .insert(index, format!("hello plaintext-marker {index}").as_str())
                    .unwrap();
            }
        }
        write.commit().unwrap();
    }
    let raw = fs::read(&path).unwrap();
    assert_eq!(raw.len() % SECTOR_BYTES, 0);
    assert!(!contains(&raw, b"plaintext-marker"));
    assert!(!contains(&raw, b"messages"));
    assert!(!contains(&raw, b"redb"));
    let database = open_encrypted(&path, &key).unwrap();
    let read = database.begin_read().unwrap();
    let table = read.open_table(TABLE).unwrap();
    assert_eq!(table.len().unwrap(), 2_000);
    assert_eq!(
        table.get(1_234).unwrap().unwrap().value(),
        "hello plaintext-marker 1234"
    );
}

#[test]
fn a_wrong_key_or_a_damaged_sector_fails_without_a_panic() {
    let scratch = Scratch::new("damage");
    let path = scratch.path().join("hub.redb");
    let key = DataAtRestKey::generate(&mut OsEntropy).unwrap();
    {
        let database = open_encrypted(&path, &key).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut table = write.open_table(TABLE).unwrap();
            for index in 0..500_u64 {
                table.insert(index, "value").unwrap();
            }
        }
        write.commit().unwrap();
    }
    let wrong = DataAtRestKey::generate(&mut OsEntropy).unwrap();
    let opened = std::panic::catch_unwind(|| open_encrypted(&path, &wrong).map(drop));
    assert!(matches!(opened, Ok(Err(_)) | Err(_)), "a wrong key opened");

    let mut raw = fs::read(&path).unwrap();
    let last = raw.len() - SECTOR_BYTES;
    for byte in &mut raw[last..last + 64] {
        *byte ^= 0x5a;
    }
    raw[10] ^= 0xff;
    fs::write(&path, &raw).unwrap();
    let damaged = std::panic::catch_unwind(|| {
        let database = open_encrypted(&path, &key).map_err(|error| error.to_string())?;
        let read = database.begin_read().map_err(|error| error.to_string())?;
        let table = read.open_table(TABLE).map_err(|error| error.to_string())?;
        table.len().map_err(|error| error.to_string())?;
        Ok::<(), String>(())
    });
    // The open reports the damage or redb panics on it (the store turns that panic into Corrupt);
    // what it must never do is read the damaged bytes back as data.
    if let Ok(Ok(())) = damaged {
        panic!("a damaged header opened");
    }
}

#[test]
fn unaligned_reads_and_writes_keep_their_neighbours() {
    let scratch = Scratch::new("unaligned");
    let path = scratch.path().join("raw.bin");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .unwrap();
    let key = DataAtRestKey::generate(&mut OsEntropy).unwrap();
    let backend =
        EncryptedFileBackend::new(file, key.sector_cipher(DataPurpose::DbPages, "raw")).unwrap();
    use redb::StorageBackend;
    backend.set_len(3 * SECTOR as u64).unwrap();
    let mut zeros = vec![1_u8; 100];
    backend.read(5_000, &mut zeros).unwrap();
    assert!(zeros.iter().all(|byte| *byte == 0));
    backend.write(4_090, b"across-the-boundary").unwrap();
    backend.write(0, b"head").unwrap();
    let mut out = vec![0_u8; 19];
    backend.read(4_090, &mut out).unwrap();
    assert_eq!(&out, b"across-the-boundary");
    let mut head = [0_u8; 6];
    backend.read(0, &mut head).unwrap();
    assert_eq!(&head, b"head\0\0");
    assert!(backend.set_len(100).is_err());
    let mut past = [0_u8; 8];
    assert!(backend.read(3 * SECTOR as u64 - 4, &mut past).is_err());
}

const SECTOR: usize = SECTOR_BYTES;

/// A read-only view that shrinks its file and grows it again reads the regrown space as
/// zeros, as the file itself would, never as the sectors the shrink dropped.
#[test]
fn a_snapshot_regrown_after_a_shrink_reads_zeros() {
    use redb::StorageBackend;
    let scratch = Scratch::new("snapshot-regrow");
    let path = scratch.path().join("raw.bin");
    let open = || {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap()
    };
    let key = DataAtRestKey::generate(&mut OsEntropy).unwrap();
    let writer =
        EncryptedFileBackend::new(open(), key.sector_cipher(DataPurpose::DbPages, "raw")).unwrap();
    writer.set_len(2 * SECTOR as u64).unwrap();
    writer.write(0, &[7_u8; 2 * SECTOR]).unwrap();
    drop(writer);

    let snapshot =
        SnapshotBackend::new(open(), key.sector_cipher(DataPurpose::DbPages, "raw")).unwrap();
    let mut second = vec![0_u8; SECTOR];
    snapshot.read(SECTOR as u64, &mut second).unwrap();
    assert!(second.iter().all(|byte| *byte == 7));
    snapshot.set_len(SECTOR as u64).unwrap();
    snapshot.set_len(2 * SECTOR as u64).unwrap();
    snapshot.read(SECTOR as u64, &mut second).unwrap();
    assert!(
        second.iter().all(|byte| *byte == 0),
        "stale sector came back"
    );
    let mut first = vec![0_u8; SECTOR];
    snapshot.read(0, &mut first).unwrap();
    assert!(first.iter().all(|byte| *byte == 7));
}

/// The cost of the encrypted backend: a database open, 10 000 messages written in 100 durable
/// commits, and all of them read back, plain file against encrypted. Run it in release:
/// `cargo test -p hub-crypto --release --lib data_at_rest::tests::bench -- --ignored --nocapture`.
#[test]
#[ignore = "a benchmark, run on request"]
fn bench_store_open_and_ten_thousand_messages() {
    use std::time::Instant;
    fn run(path: &Path, key: Option<&DataAtRestKey>) -> [u128; 4] {
        let open = |path: &Path| match key {
            Some(key) => open_encrypted(path, key).unwrap(),
            None => redb::Database::create(path).unwrap(),
        };
        let started = Instant::now();
        let database = open(path);
        let created = started.elapsed().as_micros();
        let text = "a chat message of a typical length, about a hundred bytes, said in passing ok";
        let started = Instant::now();
        for batch in 0..100_u64 {
            let write = database.begin_write().unwrap();
            {
                let mut table = write.open_table(TABLE).unwrap();
                for index in 0..100_u64 {
                    table.insert(batch * 100 + index, text).unwrap();
                }
            }
            write.commit().unwrap();
        }
        let written = started.elapsed().as_micros();
        drop(database);
        let started = Instant::now();
        let database = open(path);
        let reopened = started.elapsed().as_micros();
        let started = Instant::now();
        let read = database.begin_read().unwrap();
        let table = read.open_table(TABLE).unwrap();
        let mut bytes = 0;
        for row in table.iter().unwrap() {
            bytes += row.unwrap().1.value().len();
        }
        assert_eq!(bytes, 10_000 * text.len());
        [created, written, reopened, started.elapsed().as_micros()]
    }
    let scratch = Scratch::new("bench");
    let key = DataAtRestKey::generate(&mut OsEntropy).unwrap();
    for round in 0..3 {
        let plain = run(&scratch.path().join(format!("plain-{round}.redb")), None);
        let encrypted = run(
            &scratch.path().join(format!("enc-{round}.redb")),
            Some(&key),
        );
        println!(
            "round {round}: plain create/write/reopen/read us {plain:?}; encrypted {encrypted:?}"
        );
    }
}
