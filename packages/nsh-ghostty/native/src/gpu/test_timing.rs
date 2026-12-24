//! Frame deadlines for headless GPU tests.

use wgpu::{AdapterInfo, DeviceType};

pub(crate) fn assert_gpu_p95(adapter: &AdapterInfo, p95_ms: f64, budget_ms: f64) {
    assert!(
        p95_ms.is_finite() && p95_ms > 0.0,
        "invalid p95: {p95_ms}ms"
    );

    // Software and virtual adapters include host scheduling in wall-clock frame times.
    // Metal reports Apple's paravirtual device as an integrated or discrete GPU.
    if matches!(
        adapter.device_type,
        DeviceType::Cpu | DeviceType::VirtualGpu
    ) || adapter.name.contains("Apple Paravirtual")
    {
        eprintln!("GPU p95 {p95_ms:.3}ms on {} (timing only)", adapter.name);
        return;
    }

    assert!(
        p95_ms < budget_ms,
        "GPU p95 {p95_ms:.3}ms exceeded {budget_ms}ms budget on {}",
        adapter.name
    );
}
