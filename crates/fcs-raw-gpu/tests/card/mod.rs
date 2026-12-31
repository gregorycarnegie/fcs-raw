use crate::Gpu;

/// The computer's card, or else a processor that acts as one, as CI's do. `FCS_RAW_GPU_NAME` chooses one by a
/// part of its name.
pub(crate) fn any_card() -> Gpu {
    let part = std::env::var("FCS_RAW_GPU_NAME").unwrap_or_default();
    let gpu = Gpu::new();
    match part.is_empty() && gpu.name().is_some() {
        true => gpu,
        false => Gpu::named(&part),
    }
}
