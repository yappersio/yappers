//! One decoder per seed row. Each decoder checks that its row alone is well formed and that any
//! signature it carries verifies; a failure drops that row and the scan goes on.

use super::seeds::SeedDecoder;

/// Whether one row decodes and verifies. B1 counts rows without typed decoding; slice B2 fills
/// each decoder with the live codec for its table.
pub fn verify(_decoder: SeedDecoder, _key: &[u8], _value: &[u8]) -> bool {
    true
}
