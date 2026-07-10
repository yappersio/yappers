use argon2::{Algorithm, Argon2, AssociatedData, Block, ParamsBuilder, Version};
use zeroize::Zeroizing;

use super::PasswordKdfParamsV1;

const ARGON2_VECTOR: &str = include_str!("../../../../testdata/crypto-v1/argon2id-v19-kat.txt");

#[test]
fn argon2id_v19_reference_kat_and_hub_policy_are_exact() {
    let memory_kib = decimal("memory_kib");
    let iterations = decimal("iterations");
    let parallelism = decimal("parallelism");
    let mut builder = ParamsBuilder::new();
    builder
        .m_cost(memory_kib)
        .t_cost(iterations)
        .p_cost(parallelism)
        .data(AssociatedData::new(&decode_hex("associated_data")).unwrap());
    let params = builder.build().unwrap();
    let secret = decode_hex("secret");
    let argon =
        Argon2::new_with_secret(&secret, Algorithm::Argon2id, Version::V0x13, params.clone())
            .unwrap();
    let mut memory = Zeroizing::new(vec![Block::default(); params.block_count()]);
    let mut output = Zeroizing::new([0_u8; 32]);
    argon
        .hash_password_into_with_memory(
            &decode_hex("password"),
            &decode_hex("salt"),
            &mut output[..],
            memory.as_mut_slice(),
        )
        .unwrap();
    assert_eq!(&output[..], decode_hex("output"));

    assert_eq!(PasswordKdfParamsV1::CURRENT.memory_kib(), 65_536);
    assert_eq!(PasswordKdfParamsV1::CURRENT.iterations(), 3);
    assert_eq!(PasswordKdfParamsV1::CURRENT.parallelism(), 4);
    PasswordKdfParamsV1::CURRENT.validate_bounded().unwrap();
}

fn decimal(name: &str) -> u32 {
    field(name).parse().unwrap()
}

fn decode_hex(name: &str) -> Vec<u8> {
    data_encoding::HEXLOWER
        .decode(field(name).as_bytes())
        .unwrap()
}

fn field(name: &str) -> &str {
    ARGON2_VECTOR
        .lines()
        .find_map(|line| line.split_once('=').filter(|(key, _)| *key == name))
        .map(|(_, value)| value)
        .unwrap()
}
