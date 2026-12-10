//! Small `SkSL` fills drawn on the reception screen.

use skia_safe::{Data, RuntimeEffect};

/// The uniform block of `effect` with each named value written in; names
/// the effect does not declare are skipped.
#[must_use]
pub fn uniforms(effect: &RuntimeEffect, values: &[(&str, &[f32])]) -> Data {
    let mut block = vec![0_u8; effect.uniform_size()];
    for uniform in effect.uniforms() {
        let Some((_, floats)) = values.iter().find(|(name, _)| *name == uniform.name()) else {
            continue;
        };
        let at = uniform.offset();
        for (i, value) in floats.iter().enumerate() {
            let start = at + i * 4;
            if let Some(slot) = block.get_mut(start..start + 4) {
                slot.copy_from_slice(&value.to_ne_bytes());
            }
        }
    }
    Data::new_copy(&block)
}
