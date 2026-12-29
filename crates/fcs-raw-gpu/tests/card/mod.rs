use crate::Gpu;

/// The computer's card, or else a processor that acts as one, as CI's do.
pub(crate) fn any_card() -> Gpu {
    let gpu = Gpu::new();
    if gpu.name().is_some() {
        return gpu;
    }
    let instance = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    let instance = wgpu::Instance::new(instance);
    let opened = pollster::block_on(async {
        let adapter = instance.request_adapter(&Default::default()).await.ok()?;
        let wanted = wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        };
        adapter.request_device(&wanted).await.ok()
    });
    opened.map_or(Gpu::none(), |(device, queue)| Gpu::on(device, queue))
}
